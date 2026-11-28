//! adverse_selection.rs — protect LPs from unfavorable flow.
//!
//! Heuristic indicators, bounded and advisory: they score risk and
//! recommend fee/spread/restriction responses. They cannot identify
//! a toxic actor with certainty and never move funds directly;
//! the risk layer independently authorizes any response.

use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::math;
use crate::state::{Pool, Q32};

pub const MAX_ADVERSE_SCORE: u64 = 10_000;

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, Default)]
pub struct AdverseSelectionInputs {
    /// Verified oracle price, Q32.
    pub oracle_price_x32: u128,
    /// Pool's current spot price, Q32.
    pub pool_price_x32: u128,
    /// Trade size in input-token units.
    pub trade_amount: u64,
    /// Reserve on the side the trade hits.
    pub reserve_in: u64,
    /// Age of the oracle print in seconds.
    pub oracle_age_seconds: u64,
    /// EWMA volatility in bps.
    pub volatility_bps: u64,
    /// Does the trade push inventory further from balance?
    pub increases_inventory_risk: bool,
}

/// Stale reference price: deviation computed against a stale
/// oracle says more about the oracle than the flow.
pub fn reference_is_stale(
    inputs: &AdverseSelectionInputs,
    max_age_seconds: u64,
) -> bool {
    inputs.oracle_age_seconds > max_age_seconds
}

/// Oracle-to-pool deviation in bps. Legitimate corrective
/// arbitrage also scores here; it is distinguished later by
/// direction relative to inventory risk.
pub fn oracle_pool_deviation_bps(
    inputs: &AdverseSelectionInputs,
) -> Result<u64> {
    require!(
        inputs.oracle_price_x32 > 0,
        AmmError::InvalidOraclePrice
    );

    require!(
        inputs.pool_price_x32 > 0,
        AmmError::InvalidSqrtPrice
    );

    math::deviation_bps(
        inputs.pool_price_x32,
        inputs.oracle_price_x32
    )
}

/// Trade size relative to the available liquidity, in bps.
pub fn trade_intensity_bps(
    inputs: &AdverseSelectionInputs,
) -> Result<u64> {
    require!(
        inputs.reserve_in > 0,
        AmmError::InsufficientLiquidity
    );

    Ok(math::percentage_bps(
        inputs.trade_amount as u128,
        inputs.reserve_in as u128
    )?.min(10_000))
}

/// Composite adverse-selection risk score, 0..=10_000, built from
/// bounded sub-indicators. No single factor dominates.
pub fn adverse_risk_score(
    inputs: &AdverseSelectionInputs,
    maximum_deviation_bps: u64,
) -> Result<u64> {
    let deviation = oracle_pool_deviation_bps(inputs)?;

    // Sub-score 1: pool has drifted from the oracle.
    let deviation_score = math::percentage_bps(
        deviation as u128,
        maximum_deviation_bps.max(1) as u128
    )?.min(10_000);

    // Sub-score 2: trade eats a meaningful share of the book.
    let intensity_score = trade_intensity_bps(inputs)?;

    // Sub-score 3: fast markets are harder to quote.
    let volatility_score = (inputs.volatility_bps * 10).min(10_000);

    let composite = math::weighted_average(
        deviation_score as u128,
        4, // deviation weighs most
        (intensity_score as u128 + volatility_score as u128) / 2,
        2,
    )?;

    Ok(math::to_u64(composite.min(MAX_ADVERSE_SCORE as u128))?)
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
pub enum AdverseResponse {
    None,
    WidenSpread,
    DirectionalFeeSurcharge,
    TemporaryRestriction,
}

/// Recommendation policy: corrective arbitrage that *reduces*
/// inventory risk is tolerated even at moderate deviation — that
/// is the flow that keeps the pool priced. Flow that increases
/// inventory risk at high deviation is the classic toxic pattern.
pub fn recommend_response(
    inputs: &AdverseSelectionInputs,
    maximum_deviation_bps: u64,
    score_threshold_bps: u64,
) -> Result<AdverseResponse> {
    let deviation = oracle_pool_deviation_bps(inputs)?;
    let score = adverse_risk_score(inputs, maximum_deviation_bps)?;

    // Corrective arbitrage: pool far from oracle, but the trade
    // moves inventory back toward balance.
    let corrective = deviation > maximum_deviation_bps
        && !inputs.increases_inventory_risk;

    if corrective {
        // Still price the externality, but do not block it.
        return Ok(AdverseResponse::DirectionalFeeSurcharge);
    }

    if score >= score_threshold_bps
        && inputs.increases_inventory_risk
    {
        let intensity = trade_intensity_bps(inputs)?;

        if intensity >= 2_000 {
            return Ok(AdverseResponse::TemporaryRestriction);
        }

        return Ok(AdverseResponse::WidenSpread);
    }

    Ok(AdverseResponse::None)
}

/// Estimated loss-versus-rebalancing, in bps of trade value:
/// how much worse this execution price is than the oracle price
/// an LP could have rebalanced at.
pub fn loss_versus_rebalancing_bps(
    inputs: &AdverseSelectionInputs,
) -> Result<u64> {
    require!(
        inputs.trade_amount > 0,
        AmmError::InvalidAmount
    );

    oracle_pool_deviation_bps(inputs)
}

/// Execution markout: realized adverse move after the trade,
/// where subsequent price data exists. Bounded, advisory.
pub fn markout_bps(
    entry_price_x32: u128,
    subsequent_price_x32: u128,
) -> Result<u64> {
    require!(
        entry_price_x32 > 0 && subsequent_price_x32 > 0,
        AmmError::InvalidOraclePrice
    );

    Ok(math::deviation_bps(
        subsequent_price_x32,
        entry_price_x32
    )?.min(10_000))
}

/// Full advisory evaluation against a pool. Convenience wrapper.
pub fn evaluate(
    pool: &Pool,
    inputs: &AdverseSelectionInputs,
    maximum_deviation_bps: u64,
    score_threshold_bps: u64,
) -> Result<(u64, AdverseResponse)> {
    if reference_is_stale(inputs, pool.config.max_oracle_age) {
        // Stale oracle: the deviation signal is untrustworthy;
        // recommend restriction rather than surcharge.
        let score = adverse_risk_score(
            inputs,
            maximum_deviation_bps
        )?;

        return Ok((score, AdverseResponse::TemporaryRestriction));
    }

    let score = adverse_risk_score(inputs, maximum_deviation_bps)?;

    let response =
        recommend_response(inputs, maximum_deviation_bps, score_threshold_bps)?;

    Ok((score, response))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs() -> AdverseSelectionInputs {
        AdverseSelectionInputs {
            oracle_price_x32: Q32,
            pool_price_x32: Q32,
            trade_amount: 1_000,
            reserve_in: 1_000_000,
            oracle_age_seconds: 5,
            volatility_bps: 10,
            increases_inventory_risk: true,
        }
    }

    #[test]
    fn aligned_market_scores_low() {
        let i = inputs();

        assert!(adverse_risk_score(&i, 1_000).unwrap() < 500);
        assert_eq!(
            recommend_response(&i, 1_000, 5_000).unwrap(),
            AdverseResponse::None
        );
    }

    #[test]
    fn corrective_arbitrage_is_surcharge_not_block() {
        let mut i = inputs();
        i.pool_price_x32 = Q32 + Q32 / 10; // 10% deviation
        i.increases_inventory_risk = false;

        assert_eq!(
            recommend_response(&i, 1_000, 5_000).unwrap(),
            AdverseResponse::DirectionalFeeSurcharge
        );
    }

    #[test]
    fn toxic_flow_is_restricted() {
        let mut i = inputs();
        i.pool_price_x32 = Q32 + Q32 / 10;
        i.trade_amount = 300_000; // 30% of the book
        i.volatility_bps = 800;

        assert_eq!(
            recommend_response(&i, 1_000, 3_000).unwrap(),
            AdverseResponse::TemporaryRestriction
        );
    }

    #[test]
    fn stale_oracle_recommends_restriction() {
        let mut i = inputs();
        i.oracle_age_seconds = 10_000;

        let (_, response) = evaluate(&Pool::test_fixture(), &i, 1_000, 5_000).unwrap();

        assert_eq!(response, AdverseResponse::TemporaryRestriction);
    }

    #[test]
    fn markout_is_bounded_deviation() {
        assert_eq!(markout_bps(Q32, Q32).unwrap(), 0);
        assert!(markout_bps(Q32, 2 * Q32).unwrap() <= 10_000);
        assert!(markout_bps(0, Q32).is_err());
    }
}
