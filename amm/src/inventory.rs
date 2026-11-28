//! inventory.rs — inventory accounting and capital exposure.
//!
//! All valuations are oracle-normalized at Q32. Every function is
//! advisory: recommendations never authorize token transfers.

use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::math;
use crate::state::Q32;

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, Default)]
pub struct InventorySnapshot {
    /// Base-token inventory held, in token units.
    pub base_amount: u64,
    /// Quote-token inventory held, in token units.
    pub quote_amount: u64,
    /// Pending liabilities (owed_a + owed_b equivalents).
    pub pending_base: u64,
    pub pending_quote: u64,
    /// Verified reference price: quote units per base unit, Q32.
    pub reference_price_x32: u128,
}

impl InventorySnapshot {
    /// Solvency: inventory must cover pending liabilities.
    pub fn validate_solvency(&self) -> Result<()> {
        require!(
            self.base_amount >= self.pending_base,
            AmmError::VaultDeficit
        );

        require!(
            self.quote_amount >= self.pending_quote,
            AmmError::VaultDeficit
        );

        Ok(())
    }

    /// Net inventory after liabilities.
    pub fn net_base(&self) -> Result<u64> {
        math::sub_u64(self.base_amount, self.pending_base)
    }

    pub fn net_quote(&self) -> Result<u64> {
        math::sub_u64(self.quote_amount, self.pending_quote)
    }

    /// Both sides valued in quote units (u128 wide).
    pub fn valued(&self) -> Result<(u128, u128)> {
        let base_value = math::mul_div(
            self.net_base()? as u128,
            self.reference_price_x32,
            Q32
        )?;

        Ok((base_value, self.net_quote()? as u128))
    }
}

/// Inventory imbalance in bps: 0 = balanced, 10_000 = one-sided.
pub fn imbalance_bps(snapshot: &InventorySnapshot) -> Result<u64> {
    let (base_value, quote_value) = snapshot.valued()?;

    let total = math::add(base_value, quote_value)?;

    if total == 0 {
        return Ok(0);
    }

    math::percentage_bps(
        math::abs_diff(base_value, quote_value),
        total
    )
}

/// Directional exposure: positive = long base, negative = long quote.
pub fn directional_exposure_bps(
    snapshot: &InventorySnapshot,
) -> Result<i64> {
    let (base_value, quote_value) = snapshot.valued()?;

    let total = math::add(base_value, quote_value)?;

    if total == 0 {
        return Ok(0);
    }

    let long_base_bps = math::percentage_bps(
        base_value,
        total
    )?;

    // -5000..=5000 scale.
    Ok(long_base_bps as i64 - 5_000)
}

/// Risk score 0..=10_000 combining imbalance against a limit.
pub fn inventory_risk_score(
    snapshot: &InventorySnapshot,
    maximum_imbalance_bps: u64,
) -> Result<u64> {
    let imbalance = imbalance_bps(snapshot)?;

    require!(
        maximum_imbalance_bps > 0,
        AmmError::InvalidInventoryConfiguration
    );

    let score = math::percentage_bps(
        imbalance as u128,
        maximum_imbalance_bps as u128
    )?;

    Ok(score.min(10_000))
}

/// Capital utilization against a configured working capital budget.
pub fn capital_utilization_bps(
    deployed: u128,
    budget: u128,
) -> Result<u64> {
    require!(
        budget > 0,
        AmmError::InvalidInventoryConfiguration
    );

    Ok(math::percentage_bps(deployed, budget)?.min(10_000))
}

/// Classification of a proposed trade relative to inventory risk.
#[derive(
    AnchorSerialize,
    AnchorDeserialize,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
)]
pub enum TradeClassification {
    RiskReducing,
    RiskIncreasing,
    Neutral,
}

pub fn classify_trade(
    snapshot: &InventorySnapshot,
    base_in: bool,
) -> Result<TradeClassification> {
    let exposure = directional_exposure_bps(snapshot)?;

    if exposure.abs() < 100 {
        return Ok(TradeClassification::Neutral);
    }

    // Receiving base (base_in) reduces a long-base-short-quote skew.
    if (exposure > 0 && base_in)
        || (exposure < 0 && !base_in)
    {
        Ok(TradeClassification::RiskIncreasing)
    } else {
        Ok(TradeClassification::RiskReducing)
    }
}

/// Post-trade projection: inventory after settling a trade.
pub fn project_post_trade(
    snapshot: &InventorySnapshot,
    base_in: bool,
    amount: u64,
) -> Result<InventorySnapshot> {
    snapshot.validate_solvency()?;

    let mut projected = *snapshot;

    if base_in {
        projected.base_amount = math::add_u64(
            snapshot.base_amount,
            amount
        )?;
        projected.quote_amount = math::sub_u64(
            snapshot.quote_amount,
            math::to_u64(math::mul_div(
                amount as u128,
                snapshot.reference_price_x32,
                Q32
            )?)?
        )?;
    } else {
        projected.quote_amount = math::add_u64(
            snapshot.quote_amount,
            math::to_u64(math::mul_div(
                amount as u128,
                snapshot.reference_price_x32,
                Q32
            )?)?
        )?;
        projected.base_amount = math::sub_u64(
            snapshot.base_amount,
            amount
        )?;
    }

    projected.validate_solvency()?;

    Ok(projected)
}

/// Rebalancing recommendation: which side to shed and roughly how
/// much, to return toward balance. Advisory only.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug)]
pub struct RebalanceRecommendation {
    pub shed_base: bool,
    pub amount_quote_value: u128,
    pub urgency_bps: u64,
}

pub fn rebalance_recommendation(
    snapshot: &InventorySnapshot,
    maximum_imbalance_bps: u64,
) -> Result<RebalanceRecommendation> {
    let imbalance = imbalance_bps(snapshot)?;

    if imbalance <= maximum_imbalance_bps {
        return Ok(RebalanceRecommendation {
            shed_base: false,
            amount_quote_value: 0,
            urgency_bps: 0,
        });
    }

    let (base_value, quote_value) = snapshot.valued()?;

    let excess = math::abs_diff(base_value, quote_value)? / 2;

    Ok(RebalanceRecommendation {
        shed_base: base_value > quote_value,
        amount_quote_value: excess,
        urgency_bps: math::percentage_bps(
            imbalance as u128,
            maximum_imbalance_bps as u128
        )?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(
        base: u64,
        quote: u64,
        price: u128,
    ) -> InventorySnapshot {
        InventorySnapshot {
            base_amount: base,
            quote_amount: quote,
            pending_base: 0,
            pending_quote: 0,
            reference_price_x32: price,
        }
    }

    #[test]
    fn balanced_inventory_has_zero_imbalance() {
        let snap = snapshot(1_000, 1_000, Q32);

        assert_eq!(imbalance_bps(&snap).unwrap(), 0);
    }

    #[test]
    fn one_sided_inventory_scores_high() {
        let snap = snapshot(2_000, 0, Q32);

        assert_eq!(imbalance_bps(&snap).unwrap(), 5_000);
    }

    #[test]
    fn solvency_rejects_pending_exceeding_held() {
        let mut snap = snapshot(100, 100, Q32);
        snap.pending_base = 101;

        assert!(snap.validate_solvency().is_err());
    }

    #[test]
    fn trade_classification_directions() {
        let long_base = snapshot(2_000, 0, Q32);

        assert_eq!(
            classify_trade(&long_base, false).unwrap(),
            TradeClassification::RiskReducing
        );

        assert_eq!(
            classify_trade(&long_base, true).unwrap(),
            TradeClassification::RiskIncreasing
        );
    }

    #[test]
    fn projection_stays_solvent() {
        let snap = snapshot(1_000, 1_000, Q32);

        let after = project_post_trade(&snap, true, 500).unwrap();

        assert_eq!(after.base_amount, 1_500);
        assert_eq!(after.quote_amount, 500);
    }

    #[test]
    fn recommendation_fires_only_above_limit() {
        let snap = snapshot(2_000, 0, Q32);

        let quiet =
            rebalance_recommendation(&snap, 6_000).unwrap();

        assert_eq!(quiet.amount_quote_value, 0);

        let urgent =
            rebalance_recommendation(&snap, 1_000).unwrap();

        assert!(urgent.amount_quote_value > 0);
        assert!(urgent.shed_base);
    }
}
