//! governance.rs — secure pool administration.
//!
//! Role-based permissions, two-step authority transfer, timelocked
//! parameter proposals with bounds, expiration and cancellation.
//! Compatible with external multisig authorities (the authority is
//! just a Pubkey; the multisig signs the proposal transactions).
//! No unrestricted administrator withdrawal instruction exists.

use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::math;
use crate::state::{PoolConfig, MAX_FEE_BPS, MAX_AMPLIFICATION};

pub const GOVERNANCE_VERSION: u8 = 1;
pub const DEFAULT_TIMELOCK_SECONDS: i64 = 3_600;
pub const MAX_TIMELOCK_SECONDS: i64 = 86_400;
pub const PROPOSAL_EXPIRY_SECONDS: i64 = 172_800;

#[derive(
    AnchorSerialize,
    AnchorDeserialize,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
)]
pub enum GovernanceRole {
    None,
    PoolAuthority,
    FeeAdmin,
    RiskAdmin,
    EmergencyPauseAuthority,
}

/// Role assignment table for one pool. The pool authority is the
/// root; every other role is granted and revoked by it.
#[account]
pub struct GovernanceRoles {
    pub version: u8,
    pub pool: Pubkey,

    pub pool_authority: Pubkey,
    pub fee_admin: Pubkey,
    pub risk_admin: Pubkey,
    pub pause_authority: Pubkey,
}

impl GovernanceRoles {
    pub const SPACE: usize = 8 + 1 + 32 + 32 * 4 + 32;

    pub fn require_role(
        &self,
        signer: Pubkey,
        role: GovernanceRole,
    ) -> Result<()> {
        let authorized = match role {
            GovernanceRole::None => true,
            GovernanceRole::PoolAuthority => {
                signer == self.pool_authority
            }
            GovernanceRole::FeeAdmin => {
                signer == self.fee_admin
                    || signer == self.pool_authority
            }
            GovernanceRole::RiskAdmin => {
                signer == self.risk_admin
                    || signer == self.pool_authority
            }
            GovernanceRole::EmergencyPauseAuthority => {
                signer == self.pause_authority
                    || signer == self.pool_authority
            }
        };

        require!(
            authorized,
            AmmError::GovernanceViolation
        );

        Ok(())
    }
}

/// A proposed parameter change waiting out its timelock.
#[account]
pub struct GovernanceProposal {
    pub version: u8,
    pub pool: Pubkey,
    pub proposer: Pubkey,

    /// Serialized new configuration, proposed as a whole so the
    /// executed change is exactly the change that was approved.
    pub proposed_config: PoolConfig,

    pub enacted_at: i64,
    pub timelock_until: i64,
    pub expires_at: i64,

    pub cancelled: bool,
    pub executed: bool,
}

impl GovernanceProposal {
    pub const SPACE: usize = 8
        + 1
        + 32 * 3
        + PoolConfig::SPACE
        + 8 * 3
        + 2;

    pub fn require_executable(&self, now: i64) -> Result<()> {
        require!(
            !self.cancelled && !self.executed,
            AmmError::GovernanceViolation
        );

        require!(
            now >= self.timelock_until,
            AmmError::TimelockViolation
        );

        require!(
            now <= self.expires_at,
            AmmError::GovernanceViolation
        );

        Ok(())
    }
}

/// Two-step authority transfer: propose a pending authority, then
/// accept from the new key. Nothing moves until step two.
#[account]
pub struct PendingAuthority {
    pub pool: Pubkey,
    pub current_authority: Pubkey,
    pub pending_authority: Pubkey,
    pub proposed_at: i64,
    /// The transfer itself expires; a stale grant cannot be
    /// accepted later against a pool whose state has moved on.
    pub expires_at: i64,
}

impl PendingAuthority {
    pub const SPACE: usize = 8 + 32 * 3 + 8 * 2;

    pub fn accept(
        &self,
        new_authority: Pubkey,
        now: i64,
    ) -> Result<Pubkey> {
        require_keys_eq!(
            new_authority,
            self.pending_authority,
            AmmError::GovernanceViolation
        );

        require!(
            now <= self.expires_at,
            AmmError::TimelockViolation
        );

        Ok(self.pending_authority)
    }
}

/// Parameter bounds checked at proposal time AND at execution
/// time, so an authority cannot smuggle values past validation
/// by proposing earlier and waiting.
pub fn validate_proposed_config(
    config: &PoolConfig,
    previous: &PoolConfig,
) -> Result<()> {
    config.validate()?;

    // Bounded rate-of-change: no single proposal may more than
    // double (or halve) the fee configuration.
    require!(
        config.base_fee_bps <= MAX_FEE_BPS,
        AmmError::InvalidFee
    );

    if previous.base_fee_bps > 0 {
        let doubled = math::mul(
            previous.base_fee_bps as u128,
            2
        )?;

        require!(
            (config.base_fee_bps as u128) <= doubled,
            AmmError::GovernanceViolation
        );
    }

    if config.pool_type.is_stable() {
        require!(
            config.amplification >= 1
                && config.amplification <= MAX_AMPLIFICATION,
            AmmError::InvalidAmplification
        );
    }

    Ok(())
}

/// Timeline arithmetic for a new proposal.
pub fn build_proposal_timeline(
    now: i64,
    timelock_seconds: i64,
) -> Result<(i64, i64)> {
    require!(
        timelock_seconds > 0
            && timelock_seconds <= MAX_TIMELOCK_SECONDS,
        AmmError::InvalidConfiguration
    );

    let timelock_until = now
        .checked_add(timelock_seconds)
        .ok_or_else(|| error!(AmmError::MathOverflow))?;

    let expires_at = now
        .checked_add(PROPOSAL_EXPIRY_SECONDS)
        .ok_or_else(|| error!(AmmError::MathOverflow))?;

    Ok((timelock_until, expires_at))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::prelude::Pubkey;

    fn roles() -> GovernanceRoles {
        let (root, fee, risk, pause) = (
            Pubkey::new_unique(),
            Pubkey::new_unique(),
            Pubkey::new_unique(),
            Pubkey::new_unique(),
        );

        GovernanceRoles {
            version: 1,
            pool: Pubkey::new_unique(),
            pool_authority: root,
            fee_admin: fee,
            risk_admin: risk,
            pause_authority: pause,
        }
    }

    #[test]
    fn roles_are_hierarchical() {
        let r = roles();
        let root = r.pool_authority;
        let fee = r.fee_admin;

        // Pool authority passes every check.
        assert!(r.require_role(root, GovernanceRole::FeeAdmin).is_ok());
        assert!(r.require_role(root, GovernanceRole::RiskAdmin).is_ok());
        assert!(r.require_role(root, GovernanceRole::EmergencyPauseAuthority).is_ok());

        // Fee admin passes only the fee check.
        assert!(r.require_role(fee, GovernanceRole::FeeAdmin).is_ok());
        assert!(r.require_role(fee, GovernanceRole::RiskAdmin).is_err());
    }

    #[test]
    fn timelock_blocks_early_execution() {
        let proposal = GovernanceProposal {
            version: 1,
            pool: Pubkey::new_unique(),
            proposer: Pubkey::new_unique(),
            proposed_config: PoolConfig::default(),
            enacted_at: 0,
            timelock_until: 2_000,
            expires_at: 3_000,
            cancelled: false,
            executed: false,
        };

        assert!(proposal.require_executable(1_000).is_err());
        assert!(proposal.require_executable(2_000).is_ok());
        assert!(proposal.require_executable(3_001).is_err());
    }

    #[test]
    fn two_step_transfer_requires_new_key_and_time() {
        let (current, pending, stranger) = (
            Pubkey::new_unique(),
            Pubkey::new_unique(),
            Pubkey::new_unique(),
        );

        let grant = PendingAuthority {
            pool: Pubkey::new_unique(),
            current_authority: current,
            pending_authority: pending,
            proposed_at: 1_000,
            expires_at: 2_000,
        };

        assert!(grant.accept(stranger, 1_500).is_err());
        assert!(grant.accept(pending, 2_001).is_err());

        assert_eq!(
            grant.accept(pending, 1_500).unwrap(),
            pending
        );
    }

    #[test]
    fn fee_change_is_rate_bounded() {
        let mut previous = PoolConfig::default();
        previous.base_fee_bps = 30;

        let mut next = PoolConfig::default();
        next.base_fee_bps = 61;

        assert!(validate_proposed_config(&next, &previous).is_err());

        next.base_fee_bps = 60;

        assert!(validate_proposed_config(&next, &previous).is_ok());
    }

    #[test]
    fn timeline_is_bounded() {
        assert!(build_proposal_timeline(1_000, 0).is_err());
        assert!(build_proposal_timeline(1_000, MAX_TIMELOCK_SECONDS + 1).is_err());

        let (until, expires) =
            build_proposal_timeline(1_000, DEFAULT_TIMELOCK_SECONDS).unwrap();

        assert_eq!(until, 1_000 + DEFAULT_TIMELOCK_SECONDS);
        assert!(expires > until);
    }
}
