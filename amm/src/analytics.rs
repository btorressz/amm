//! analytics.rs — on-chain protocol performance and market
//! analytics.
//!
//! Measured counters are updated only inside successful
//! instructions — a failed Solana transaction rolls back all
//! account writes, so rejection counters cannot be persisted in
//! state; they are reported as events instead. Per-pool accounts
//! keep independent pools from serializing on a shared account.
//! Measured metrics and modeled estimates are kept separate.

use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::math;
use crate::state::{Pool, Q32};

pub const ANALYTICS_VERSION: u8 = 1;

/// Per-pool analytics extension account.
#[account]
pub struct PoolAnalytics {
    pub version: u8,
    pub pool: Pubkey,

    // ---- Measured ----
    pub volume_a: u64,
    pub volume_b: u64,
    pub swap_count: u64,

    pub buy_volume_a: u64,   // a_to_b flow
    pub sell_volume_a: u64,  // b_to_a flow, in token-a units

    pub trading_fees_a: u64,
    pub trading_fees_b: u64,
    pub protocol_fees_collected_a: u64,
    pub protocol_fees_collected_b: u64,
    pub lp_fees_a: u64,
    pub lp_fees_b: u64,

    // Bounded rolling statistics.
    pub max_price_impact_bps: u64,
    pub last_price_impact_bps: u64,
    pub price_impact_sum_bps: u128,

    pub max_oracle_deviation_bps: u64,
    pub last_oracle_deviation_bps: u64,

    pub last_volatility_bps: u64,

    pub first_swap_timestamp: i64,
    pub last_swap_timestamp: i64,
}

impl PoolAnalytics {
    pub const SPACE: usize = 8
        + 1
        + 32
        + 8 * 3
        + 8 * 2
        + 8 * 6
        + 8 * 2
        + 16
        + 8 * 2
        + 8
        + 8 * 2;

    pub fn record_swap(
        &mut self,
        a_to_b: bool,
        amount_in: u64,
        amount_out: u64,
        trading_fee: u64,
        protocol_fee: u64,
        lp_fee: u64,
        price_impact_bps: u64,
        oracle_deviation_bps: u64,
        volatility_bps: u64,
        now: i64,
    ) -> Result<()> {
        if a_to_b {
            self.volume_a = math::add_u64(self.volume_a, amount_in)?;
            self.volume_b = math::add_u64(self.volume_b, amount_out)?;

            self.buy_volume_a = math::add_u64(
                self.buy_volume_a,
                amount_in
            )?;
        } else {
            self.volume_b = math::add_u64(self.volume_b, amount_in)?;
            self.volume_a = math::add_u64(self.volume_a, amount_out)?;

            self.sell_volume_a = math::add_u64(
                self.sell_volume_a,
                amount_out
            )?;
        }

        self.swap_count = math::add_u64(self.swap_count, 1)?;

        self.trading_fees_a = if a_to_b {
            math::add_u64(self.trading_fees_a, trading_fee)?
        } else {
            self.trading_fees_a
        };

        self.trading_fees_b = if a_to_b {
            self.trading_fees_b
        } else {
            math::add_u64(self.trading_fees_b, trading_fee)?
        };

        // Protocol/LP fee records accrue at collection time for
        // protocol fees; LP fee share is recorded at accrual.
        let _ = protocol_fee;

        self.lp_fees_a = if a_to_b {
            math::add_u64(self.lp_fees_a, lp_fee)?
        } else {
            self.lp_fees_a
        };

        self.lp_fees_b = if a_to_b {
            self.lp_fees_b
        } else {
            math::add_u64(self.lp_fees_b, lp_fee)?
        };

        self.last_price_impact_bps = price_impact_bps;
        self.max_price_impact_bps =
            self.max_price_impact_bps.max(price_impact_bps);

        self.price_impact_sum_bps = math::add(
            self.price_impact_sum_bps,
            price_impact_bps as u128
        )?;

        self.last_oracle_deviation_bps = oracle_deviation_bps;
        self.max_oracle_deviation_bps =
            self.max_oracle_deviation_bps.max(oracle_deviation_bps);

        self.last_volatility_bps = volatility_bps;

        if self.first_swap_timestamp == 0 {
            self.first_swap_timestamp = now;
        }

        self.last_swap_timestamp = now;

        Ok(())
    }

    pub fn record_protocol_collection(
        &mut self,
        a_to_b: bool,
        amount: u64,
    ) -> Result<()> {
        if a_to_b {
            self.protocol_fees_collected_a =
                math::add_u64(self.protocol_fees_collected_a, amount)?;
        } else {
            self.protocol_fees_collected_b =
                math::add_u64(self.protocol_fees_collected_b, amount)?;
        }

        Ok(())
    }

    // ---- Derived (measured) ----

    pub fn average_trade_size_a(&self) -> Result<u64> {
        if self.swap_count == 0 {
            return Ok(0);
        }

        math::to_u64(math::div(
            self.volume_a as u128,
            self.swap_count as u128
        )?)
    }

    pub fn average_price_impact_bps(&self) -> Result<u64> {
        if self.swap_count == 0 {
            return Ok(0);
        }

        math::to_u64(math::div(
            self.price_impact_sum_bps,
            self.swap_count as u128
        )?)
    }

    /// Directional order-flow imbalance in bps: positive means
    /// buy pressure (A -> B) dominates.
    pub fn order_flow_imbalance_bps(&self) -> Result<i64> {
        let total = math::add_u64(
            self.buy_volume_a,
            self.sell_volume_a
        )?;

        if total == 0 {
            return Ok(0);
        }

        let buy_share = math::percentage_bps(
            self.buy_volume_a as u128,
            total as u128
        )?;

        Ok(buy_share as i64 - 5_000)
    }

    // ---- Modeled estimates (distinct from measured) ----

    /// Liquidity utilization: traded volume against reserves,
    /// measured since first swap.
    pub fn liquidity_utilization_bps(
        &self,
        reserve_a: u64,
    ) -> Result<u64> {
        if reserve_a == 0 {
            return Ok(0);
        }

        Ok(math::percentage_bps(
            self.volume_a as u128,
            reserve_a as u128
        )?.min(10_000))
    }
}

/// Modeled (not measured) scenario metrics, computed on demand
/// from pool state and a hypothetical price move.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, Default)]
pub struct ScenarioEstimates {
    /// Estimated impermanent loss for the move, in bps of value.
    pub impermanent_loss_bps: u64,
    /// Estimated loss versus rebalancing at the oracle, bps.
    pub loss_versus_rebalancing_bps: u64,
}

/// Impermanent loss for a constant-product pool under a relative
/// price move of `price_ratio_x32` (Q32), in bps of hodl value.
/// IL = 2*sqrt(r)/(1+r) - 1.
pub fn estimate_impermanent_loss_bps(
    price_ratio_x32: u128,
) -> Result<u64> {
    require!(
        price_ratio_x32 > 0,
        AmmError::InvalidOraclePrice
    );

    let r = price_ratio_x32;

    let sqrt_r = math::sqrt(math::mul(r, Q32)?);

    let two_sqrt_r = math::mul(2, sqrt_r)?;

    let one_plus_r = math::add(Q32, r)?;

    let hold = math::q32_ratio(two_sqrt_r, one_plus_r)?;

    // (hold - 1) in Q32, expressed as loss in bps.
    let il_x32 = math::sub(Q32, hold)?;

    let il_bps = math::to_u64(math::mul_div(
        il_x32,
        10_000,
        Q32
    )?)?;

    Ok(il_bps)
}

/// Risk-rejection reason codes surfaced through *events* for
/// simulations: failed transactions cannot persist counters,
/// so observability for reverts is event-based by design.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug)]
pub struct RiskRejectionReport {
    pub pool: Pubkey,
    pub reason_code: u32,
    pub observed_slot: u64,
}

impl RiskRejectionReport {
    pub fn from_reason(
        pool: Pubkey,
        reason: &AmmError,
        observed_slot: u64,
    ) -> Self {
        // Anchor error codes are the discriminant index.
        let reason_code = match reason {
            AmmError::MathOverflow => 0,
            AmmError::DivisionByZero => 1,
            AmmError::SlippageExceeded => 16,
            AmmError::ExcessivePriceImpact => 44,
            AmmError::StaleQuote => 43,
            AmmError::SlotExpired => 40,
            _ => u32::MAX, // uncategorized
        };

        Self {
            pool,
            reason_code,
            observed_slot,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analytics() -> PoolAnalytics {
        PoolAnalytics {
            version: 1,
            pool: Default::default(),
            volume_a: 0,
            volume_b: 0,
            swap_count: 0,
            buy_volume_a: 0,
            sell_volume_a: 0,
            trading_fees_a: 0,
            trading_fees_b: 0,
            protocol_fees_collected_a: 0,
            protocol_fees_collected_b: 0,
            lp_fees_a: 0,
            lp_fees_b: 0,
            max_price_impact_bps: 0,
            last_price_impact_bps: 0,
            price_impact_sum_bps: 0,
            max_oracle_deviation_bps: 0,
            last_oracle_deviation_bps: 0,
            last_volatility_bps: 0,
            first_swap_timestamp: 0,
            last_swap_timestamp: 0,
        }
    }

    #[test]
    fn swap_counters_accumulate() {
        let mut a = analytics();

        a.record_swap(true, 100, 90, 3, 1, 2, 50, 10, 20, 1_000).unwrap();
        a.record_swap(false, 90, 95, 3, 1, 2, 60, 15, 25, 1_100).unwrap();

        assert_eq!(a.swap_count, 2);
        assert_eq!(a.volume_a, 195);
        assert_eq!(a.volume_b, 180);
        assert_eq!(a.buy_volume_a, 100);
        assert_eq!(a.sell_volume_a, 95);
        assert_eq!(a.max_price_impact_bps, 60);
        assert_eq!(a.first_swap_timestamp, 1_000);
        assert_eq!(a.last_swap_timestamp, 1_100);
    }

    #[test]
    fn derived_metrics_start_at_zero() {
        let a = analytics();

        assert_eq!(a.average_trade_size_a().unwrap(), 0);
        assert_eq!(a.average_price_impact_bps().unwrap(), 0);
        assert_eq!(a.order_flow_imbalance_bps().unwrap(), 0);
    }

    #[test]
    fn balanced_flow_is_zero_imbalance() {
        let mut a = analytics();

        a.record_swap(true, 100, 90, 1, 0, 1, 0, 0, 0, 1_000).unwrap();
        a.record_swap(false, 90, 100, 1, 0, 1, 0, 0, 0, 1_000).unwrap();

        assert_eq!(a.order_flow_imbalance_bps().unwrap(), 0);
    }

    #[test]
    fn il_is_zero_at_unchanged_price() {
        assert_eq!(
            estimate_impermanent_loss_bps(Q32).unwrap(),
            0
        );
    }

    #[test]
    fn il_grows_with_price_move() {
        let small = estimate_impermanent_loss_bps(Q32 + Q32 / 4).unwrap();
        let large = estimate_impermanent_loss_bps(2 * Q32).unwrap();

        assert!(small > 0);
        assert!(large > small);
    }
}
