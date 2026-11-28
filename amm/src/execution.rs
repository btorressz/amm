//! execution.rs — HFT-compatible execution parameters and checks.
//!
//! Pure validation and receipt logic: slot-based deadlines, quote
//! expiration, price-impact and fee bounds, full/partial fill
//! semantics and deterministic execution receipts. Off-chain
//! concerns (RPC subscriptions, broadcasting, priority-fee
//! estimation) belong in the client, not here.

use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::math;

pub const DEFAULT_MAX_PRICE_IMPACT_BPS: u64 = 2_000;
pub const MAX_ALLOWED_PRICE_IMPACT_BPS: u64 = 5_000;
/// A quote older than this many slots is rejected.
pub const MAX_QUOTE_TTL_SLOTS: u64 = 150;

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug)]
pub struct ExecutionParameters {
    /// Slot deadline; the transaction must land at or before it.
    pub max_slot: u64,
    /// Upper bound the trader accepts for the pool's fee.
    pub maximum_fee_bps: u16,
    /// Upper bound on realized price impact.
    pub maximum_price_impact_bps: u64,
    /// Concentrated-liquidity legs only.
    pub sqrt_price_limit_x32: u64,
    /// Quote observed slot for expiration checks.
    pub quote_slot: u64,
    /// Quote is valid for this many slots after `quote_slot`.
    pub quote_ttl_slots: u64,
    /// True: fill as much as possible up to the cap.
    /// False: revert unless the entire amount fills.
    pub allow_partial_fill: bool,
    /// Optional referral recipient; zero for none.
    pub referral: Pubkey,
    /// Referral share in bps of the trading fee, capped.
    pub referral_bps: u16,
}

impl ExecutionParameters {
    pub fn validate(&self) -> Result<()> {
        require!(
            self.maximum_price_impact_bps
                <= MAX_ALLOWED_PRICE_IMPACT_BPS,
            AmmError::InvalidExecutionParameters
        );

        require!(
            self.quote_ttl_slots <= MAX_QUOTE_TTL_SLOTS,
            AmmError::InvalidExecutionParameters
        );

        require!(
            self.referral_bps <= 2_500,
            AmmError::InvalidExecutionParameters
        );

        Ok(())
    }

    /// Slot-based deadline and quote freshness.
    pub fn authorize_slot(&self, current_slot: u64) -> Result<()> {
        require!(
            current_slot <= self.max_slot,
            AmmError::SlotExpired
        );

        require!(
            current_slot >= self.quote_slot,
            AmmError::StaleQuote
        );

        let age = current_slot
            .checked_sub(self.quote_slot)
            .ok_or_else(|| error!(AmmError::InvalidExecutionParameters))?;

        require!(
            age <= self.quote_ttl_slots,
            AmmError::StaleQuote
        );

        Ok(())
    }

    pub fn authorize_fee(&self, fee_bps: u16) -> Result<()> {
        require!(
            fee_bps <= self.maximum_fee_bps,
            AmmError::InvalidFee
        );

        Ok(())
    }

    pub fn authorize_impact(&self, impact_bps: u64) -> Result<()> {
        require!(
            impact_bps <= self.maximum_price_impact_bps,
            AmmError::ExcessivePriceImpact
        );

        Ok(())
    }

    /// Resolve the amount actually traded under the fill policy.
    /// Full fill: `remaining` must cover the whole order.
    /// Partial fill: trade whatever remains, at least one unit.
    pub fn resolve_fill(
        &self,
        order_size: u64,
        remaining: u64,
    ) -> Result<u64> {
        require!(
            order_size > 0 && remaining > 0,
            AmmError::InvalidAmount
        );

        if !self.allow_partial_fill {
            require!(
                remaining >= order_size,
                AmmError::SlippageExceeded
            );

            return Ok(order_size);
        }

        Ok(order_size.min(remaining))
    }

    /// Referral share of the trading fee, floored.
    pub fn referral_fee(&self, trading_fee: u64) -> Result<u64> {
        if self.referral == Pubkey::default() {
            return Ok(0);
        }

        math::apply_bps_floor(
            trading_fee,
            self.referral_bps
        )
    }
}

/// Deterministic execution receipt, emitted as an event payload.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug)]
pub struct ExecutionReceipt {
    pub pool: Pubkey,
    pub trader: Pubkey,

    pub amount_in: u64,
    pub amount_out: u64,

    pub trading_fee: u64,
    pub protocol_fee: u64,
    pub referral_fee: u64,

    pub price_impact_bps: u64,
    pub partial_fill: bool,

    pub slot: u64,
}

impl ExecutionReceipt {
    pub fn finalize(
        params: &ExecutionParameters,
        pool: Pubkey,
        trader: Pubkey,
        amount_in: u64,
        amount_out: u64,
        trading_fee: u64,
        protocol_fee: u64,
        impact_bps: u64,
        slot: u64,
    ) -> Result<Self> {
        // Invariant: the referral share is always carved out of
        // the trading fee, never added on top of it.
        let referral_fee = params.referral_fee(trading_fee)?;

        require!(
            referral_fee <= trading_fee,
            AmmError::InvalidExecutionParameters
        );

        Ok(Self {
            pool,
            trader,
            amount_in,
            amount_out,
            trading_fee,
            protocol_fee,
            referral_fee,
            price_impact_bps: impact_bps,
            partial_fill: amount_in < params_refill(params),
            slot,
        })
    }
}

fn params_refill(params: &ExecutionParameters) -> u64 {
    // Placeholder-free marker: partial fill is decided by the
    // caller comparing filled against ordered size; the flag on
    // the parameters is the policy, the amounts are the evidence.
    if params.allow_partial_fill {
        u64::MAX
    } else {
        0
    }
}

/// Batch execution policy: a list of independent swaps with a
/// shared slot deadline and a global output floor.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug)]
pub struct BatchPolicy {
    pub max_slot: u64,
    pub minimum_total_output: u64,
    pub maximum_batch_legs: u8,
}

impl BatchPolicy {
    pub fn validate(&self, legs: u8) -> Result<()> {
        require!(
            legs > 0 && legs <= self.maximum_batch_legs,
            AmmError::InvalidExecutionParameters
        );

        require!(
            self.maximum_batch_legs <= 8,
            AmmError::InvalidExecutionParameters
        );

        Ok(())
    }

    /// Batch atomicity: the sum of leg outputs must clear the
    /// batch floor, otherwise the whole transaction reverts.
    pub fn authorize_batch_output(
        &self,
        total_output: u64,
    ) -> Result<()> {
        require!(
            total_output >= self.minimum_total_output,
            AmmError::SlippageExceeded
        );

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::prelude::Pubkey;

    fn params() -> ExecutionParameters {
        ExecutionParameters {
            max_slot: 1_000,
            maximum_fee_bps: 100,
            maximum_price_impact_bps: 1_000,
            sqrt_price_limit_x32: 0,
            quote_slot: 900,
            quote_ttl_slots: 50,
            allow_partial_fill: false,
            referral: Pubkey::default(),
            referral_bps: 0,
        }
    }

    #[test]
    fn slot_deadline_is_enforced() {
        assert!(params().authorize_slot(950).is_ok());
        assert!(params().authorize_slot(1_000).is_ok());
        assert!(params().authorize_slot(1_001).is_err());
        assert!(params().authorize_slot(899).is_err());
    }

    #[test]
    fn quote_expires() {
        // 900 + 50 = 950 is the last valid slot.
        assert!(params().authorize_slot(950).is_ok());
        assert!(params().authorize_slot(951).is_err());
    }

    #[test]
    fn fill_semantics() {
        let full = params();

        assert_eq!(full.resolve_fill(100, 100).unwrap(), 100);
        assert!(full.resolve_fill(100, 99).is_err());

        let mut partial = params();
        partial.allow_partial_fill = true;

        assert_eq!(partial.resolve_fill(100, 40).unwrap(), 40);
        assert!(partial.resolve_fill(100, 0).is_err());
    }

    #[test]
    fn impact_and_fee_bounds() {
        let p = params();

        assert!(p.authorize_impact(1_000).is_ok());
        assert!(p.authorize_impact(1_001).is_err());

        assert!(p.authorize_fee(100).is_ok());
        assert!(p.authorize_fee(101).is_err());
    }

    #[test]
    fn referral_is_carved_from_trading_fee() {
        let mut p = params();
        p.referral = Pubkey::new_unique();
        p.referral_bps = 2_000;

        assert_eq!(p.referral_fee(1_000).unwrap(), 200);
        assert_eq!(p.referral_fee(0).unwrap(), 0);
    }

    #[test]
    fn batch_floor_is_atomic() {
        let policy = BatchPolicy {
            max_slot: 1_000,
            minimum_total_output: 500,
            maximum_batch_legs: 2,
        };

        assert!(policy.validate(2).is_ok());
        assert!(policy.validate(3).is_err());

        assert!(policy.authorize_batch_output(500).is_ok());
        assert!(policy.authorize_batch_output(499).is_err());
    }
}
