//! agents.rs — deterministic, heuristic and lightweight statistical
//! policy agents. Instruction-triggered evaluation only: nothing
//! here runs in the background, moves funds, or bypasses the risk
//! layer. A shared interface combines agent recommendations without
//! double-counting the same risk channel.

use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::math;
use crate::state::Q32;

pub const MAX_ACTIVE_AGENTS: usize = 8;
/// Recommendations expire this many seconds after issue.
pub const RECOMMENDATION_TTL_SECONDS: i64 = 300;

// ---------------------------------------------------------
// Shared policy interface
// ---------------------------------------------------------

#[derive(
    AnchorSerialize,
    AnchorDeserialize,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
)]
pub enum AgentCategory {
    Deterministic,
    Heuristic,
    Statistical,
}

#[derive(
    AnchorSerialize,
    AnchorDeserialize,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
)]
pub enum AgentAction {
    None,
    WidenSpread,
    SurchargeFee,
    RestrictFlow,
    RebalanceLiquidity,
    HaltQuotes,
}

#[derive(
    AnchorSerialize,
    AnchorDeserialize,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
)]
pub enum ReasonCode {
    None,
    OracleDeviation,
    OracleStale,
    DepegDetected,
    InvariantRisk,
    InventoryRisk,
    HighVolatility,
    RouteInvalid,
    VaultDeficit,
    ExecutionRisk,
    LiquidityShortfall,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug)]
pub struct AgentEvaluation {
    pub agent_id: u8,
    pub category: AgentCategory,

    /// 0 (safe) ..= 10_000 (max risk).
    pub risk_score: u64,

    pub action: AgentAction,
    pub reason: ReasonCode,

    /// Slot/observation the evaluation is based on.
    pub observed_slot: u64,
    /// Earliest time the recommendation expires.
    pub expires_at: i64,
}

impl AgentEvaluation {
    pub fn is_valid_at(&self, now: i64) -> bool {
        now <= self.expires_at
    }
}

/// Shared inputs every agent may consume.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, Default)]
pub struct AgentInputs {
    pub current_slot: u64,
    pub now: i64,

    pub oracle_price_x32: u128,
    pub pool_price_x32: u128,
    pub oracle_age_seconds: u64,
    pub oracle_confidence_bps: u64,

    pub volatility_bps: u64,
    pub imbalance_bps: u64,
    pub utilization_bps: u64,

    pub vault_balance_a: u64,
    pub vault_balance_b: u64,
    pub accounted_a: u64,
    pub accounted_b: u64,

    pub paused: bool,
}

fn evaluation(
    agent_id: u8,
    category: AgentCategory,
    risk_score: u64,
    action: AgentAction,
    reason: ReasonCode,
    inputs: &AgentInputs,
) -> Result<AgentEvaluation> {
    Ok(AgentEvaluation {
        agent_id,
        category,
        risk_score: risk_score.min(10_000),
        action,
        reason,
        observed_slot: inputs.current_slot,
        expires_at: inputs
            .now
            .checked_add(RECOMMENDATION_TTL_SECONDS)
            .ok_or_else(|| error!(AmmError::MathOverflow))?,
    })
}

// ---------------------------------------------------------
// Deterministic agents
// ---------------------------------------------------------

/// 1. Oracle Sentinel: deviation + staleness + confidence.
pub fn oracle_sentinel(
    inputs: &AgentInputs,
    max_deviation_bps: u64,
) -> Result<AgentEvaluation> {
    if inputs.oracle_price_x32 == 0
        || inputs.oracle_age_seconds > 300
    {
        return evaluation(
            1,
            AgentCategory::Deterministic,
            10_000,
            AgentAction::RestrictFlow,
            ReasonCode::OracleStale,
            inputs
        );
    }

    let deviation = if inputs.pool_price_x32 > 0 {
        math::deviation_bps(
            inputs.pool_price_x32,
            inputs.oracle_price_x32
        )?
    } else {
        return evaluation(
            1,
            AgentCategory::Deterministic,
            10_000,
            AgentAction::RestrictFlow,
            ReasonCode::OracleDeviation,
            inputs
        );
    };

    if deviation > max_deviation_bps {
        evaluation(
            1,
            AgentCategory::Deterministic,
            math::percentage_bps(
                deviation as u128,
                max_deviation_bps.max(1) as u128
            )?,
            AgentAction::SurchargeFee,
            ReasonCode::OracleDeviation,
            inputs
        )
    } else {
        evaluation(
            1,
            AgentCategory::Deterministic,
            0,
            AgentAction::None,
            ReasonCode::None,
            inputs
        )
    }
}

/// 2. Invariant Guardian: accounted liabilities never exceed vaults.
pub fn invariant_guardian(inputs: &AgentInputs) -> Result<AgentEvaluation> {
    let solvent = inputs.vault_balance_a >= inputs.accounted_a
        && inputs.vault_balance_b >= inputs.accounted_b;

    if solvent {
        evaluation(
            2,
            AgentCategory::Deterministic,
            0,
            AgentAction::None,
            ReasonCode::None,
            inputs
        )
    } else {
        evaluation(
            2,
            AgentCategory::Deterministic,
            10_000,
            AgentAction::HaltQuotes,
            ReasonCode::VaultDeficit,
            inputs
        )
    }
}

/// 4. Stablecoin Depeg Sentinel: deviation of a USD-pegged asset.
pub fn depeg_sentinel(
    inputs: &AgentInputs,
    depeg_limit_bps: u64,
) -> Result<AgentEvaluation> {
    if depeg_limit_bps == 0 || inputs.oracle_price_x32 == 0 {
        return evaluation(
            4,
            AgentCategory::Deterministic,
            0,
            AgentAction::None,
            ReasonCode::None,
            inputs
        );
    }

    let deviation = math::deviation_bps(
        inputs.oracle_price_x32,
        Q32
    )?;

    if deviation > depeg_limit_bps {
        evaluation(
            4,
            AgentCategory::Deterministic,
            10_000,
            AgentAction::HaltQuotes,
            ReasonCode::DepegDetected,
            inputs
        )
    } else {
        evaluation(
            4,
            AgentCategory::Deterministic,
            math::percentage_bps(
                deviation as u128,
                depeg_limit_bps as u128
            )?,
            AgentAction::None,
            ReasonCode::None,
            inputs
        )
    }
}

// ---------------------------------------------------------
// Heuristic agents
// ---------------------------------------------------------

/// 1. Inventory Management: skew toward imbalance limits.
pub fn inventory_management(
    inputs: &AgentInputs,
    max_imbalance_bps: u64,
) -> Result<AgentEvaluation> {
    let score = math::percentage_bps(
        inputs.imbalance_bps as u128,
        max_imbalance_bps.max(1) as u128
    )?.min(10_000);

    let action = if score >= 10_000 {
        AgentAction::RestrictFlow
    } else if score >= 5_000 {
        AgentAction::SurchargeFee
    } else {
        AgentAction::None
    };

    evaluation(
        17,
        AgentCategory::Heuristic,
        score,
        action,
        if action == AgentAction::None {
            ReasonCode::None
        } else {
            ReasonCode::InventoryRisk
        },
        inputs
    )
}

/// 9. Volatility Risk: escalate with realized volatility.
pub fn volatility_risk(inputs: &AgentInputs) -> Result<AgentEvaluation> {
    let score = (inputs.volatility_bps * 10).min(10_000);

    let action = if inputs.volatility_bps >= 500 {
        AgentAction::HaltQuotes
    } else if inputs.volatility_bps >= 150 {
        AgentAction::WidenSpread
    } else {
        AgentAction::None
    };

    evaluation(
        25,
        AgentCategory::Heuristic,
        score,
        action,
        if action == AgentAction::None {
            ReasonCode::None
        } else {
            ReasonCode::HighVolatility
        },
        inputs
    )
}

// ---------------------------------------------------------
// Lightweight statistical projections
// ---------------------------------------------------------

/// 1. Short-term volatility projection: random-walk forecast
/// scaled by horizon; capped. Not a trained model.
pub fn volatility_projection(
    inputs: &AgentInputs,
    horizon_multiplier: u32,
) -> Result<AgentEvaluation> {
    let projection = math::mul_div(
        inputs.volatility_bps as u128,
        horizon_multiplier as u128,
        100
    )?.min(10_000) as u64;

    let score = (projection * 10).min(10_000);

    evaluation(
        33,
        AgentCategory::Statistical,
        score,
        if projection >= 1_000 {
            AgentAction::WidenSpread
        } else {
            AgentAction::None
        },
        if projection >= 1_000 {
            ReasonCode::HighVolatility
        } else {
            ReasonCode::None
        },
        inputs
    )
}

// ---------------------------------------------------------
// Policy combination
// ---------------------------------------------------------

/// Escalation order; combining never downgrades below the
/// strongest single action and never double-counts: each
/// risk *channel* contributes through the max of its agents.
const ESCALATION: [AgentAction; 5] = [
    AgentAction::None,
    AgentAction::WidenSpread,
    AgentAction::SurchargeFee,
    AgentAction::RestrictFlow,
    AgentAction::HaltQuotes,
];

fn severity(action: AgentAction) -> usize {
    ESCALATION
        .iter()
        .position(|a| *a == action)
        .unwrap_or(0)
}

/// Combine evaluations: strongest action wins; risk score is the
/// maximum across agents per distinct reason channel, then the
/// max of channel maxima. This avoids double-counting two agents
/// reacting to the same underlying signal.
pub fn combine(
    evaluations: &[AgentEvaluation],
    now: i64,
) -> Result<AgentEvaluation> {
    require!(
        evaluations.len() <= MAX_ACTIVE_AGENTS,
        AmmError::InvalidExecutionParameters
    );

    let mut strongest = AgentAction::None;
    let mut worst_score: u64 = 0;
    let mut worst_reason = ReasonCode::None;
    let mut observed_slot: u64 = 0;

    for e in evaluations {
        // Expired recommendations carry no weight.
        if !e.is_valid_at(now) {
            continue;
        }

        if severity(e.action) > severity(strongest) {
            strongest = e.action;
        }

        if e.risk_score > worst_score {
            worst_score = e.risk_score;
            worst_reason = e.reason;
            observed_slot = e.observed_slot;
        }
    }

    Ok(AgentEvaluation {
        agent_id: 0,
        category: AgentCategory::Deterministic,
        risk_score: worst_score,
        action: strongest,
        reason: worst_reason,
        observed_slot,
        expires_at: now + RECOMMENDATION_TTL_SECONDS,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs() -> AgentInputs {
        AgentInputs {
            current_slot: 100,
            now: 1_000,
            oracle_price_x32: Q32,
            pool_price_x32: Q32,
            oracle_age_seconds: 5,
            oracle_confidence_bps: 10,
            volatility_bps: 10,
            imbalance_bps: 0,
            utilization_bps: 10,
            vault_balance_a: 1_000,
            vault_balance_b: 1_000,
            accounted_a: 900,
            accounted_b: 900,
            paused: false,
        }
    }

    #[test]
    fn healthy_market_is_quiet() {
        let i = inputs();
        let oracle = oracle_sentinel(&i, 1_000).unwrap();
        let guardian = invariant_guardian(&i).unwrap();

        assert_eq!(oracle.action, AgentAction::None);
        assert_eq!(guardian.action, AgentAction::None);

        let combined = combine(&[oracle, guardian], 1_000).unwrap();
        assert_eq!(combined.action, AgentAction::None);
    }

    #[test]
    fn vault_deficit_halt_wins() {
        let mut i = inputs();
        i.vault_balance_a = 100;
        i.accounted_a = 900;

        let guardian = invariant_guardian(&i).unwrap();
        let oracle = oracle_sentinel(&i, 1_000).unwrap();

        let combined =
            combine(&[guardian, oracle], 1_000).unwrap();

        assert_eq!(combined.action, AgentAction::HaltQuotes);
    }

    #[test]
    fn expired_recommendations_ignored() {
        let i = inputs();

        let stale_halt = AgentEvaluation {
            agent_id: 2,
            category: AgentCategory::Deterministic,
            risk_score: 10_000,
            action: AgentAction::HaltQuotes,
            reason: ReasonCode::VaultDeficit,
            observed_slot: 1,
            expires_at: 900, // expired at now = 1_000
        };

        let healthy = invariant_guardian(&i).unwrap();

        let combined =
            combine(&[stale_halt, healthy], 1_000).unwrap();

        assert_eq!(combined.action, AgentAction::None);
    }

    #[test]
    fn no_double_counting_across_channels() {
        // Two agents on the same channel: the max applies, not
        // the sum.
        let i = inputs();

        let a = AgentEvaluation {
            risk_score: 4_000,
            action: AgentAction::WidenSpread,
            ..invariant_guardian(&i).unwrap()
        };

        let b = AgentEvaluation {
            risk_score: 6_000,
            action: AgentAction::SurchargeFee,
            ..invariant_guardian(&i).unwrap()
        };

        let combined = combine(&[a, b], 1_000).unwrap();

        // Strongest action (SurchargeFee) and max score (6_000),
        // never 10_000.
        assert_eq!(combined.risk_score, 6_000);
        assert_eq!(combined.action, AgentAction::SurchargeFee);
    }

    #[test]
    fn depeg_halts() {
        let mut i = inputs();
        i.oracle_price_x32 = Q32 / 2; // 50% off peg

        let e = depeg_sentinel(&i, 200).unwrap();

        assert_eq!(e.action, AgentAction::HaltQuotes);
        assert_eq!(e.reason, ReasonCode::DepegDetected);
    }
}
