//! volatility.rs — deterministic volatility estimation and regime
//! classification. All fixed-point, no floating point, bounded
//! loops. These are statistical estimators, not trained models.

use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::math;
use crate::state::{BPS, Q32};

/// Same-slot observations carry no information about movement;
/// accepting them would let a spammer suppress the estimate.
pub const MIN_OBSERVATION_SPACING: i64 = 1;
pub const MIN_OBSERVATIONS: usize = 2;
/// A window with no update for this many seconds is stale.
pub const STALE_AFTER_SECONDS: i64 = 3_600;

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, Default)]
pub struct VolatilityState {
    pub last_timestamp: i64,
    pub last_price_x32: u128,

    /// EWMA of squared bps returns, in bps^2 units.
    pub ewma_variance_bps_sq: u64,

    pub observation_count: u64,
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
pub enum VolatilityRegime {
    InsufficientData,
    Calm,
    Normal,
    Trending,
    Volatile,
    Stressed,
}

/// EWMA update with alpha = weight_bps / 10_000.
/// v_new = alpha * r^2 + (1 - alpha) * v_old
fn update_variance(
    previous_variance_bps_sq: u64,
    return_bps: u64,
    weight_bps: u16,
) -> Result<u64> {
    require!(
        weight_bps > 0 && weight_bps <= 10_000,
        AmmError::InvalidConfiguration
    );

    let squared = math::mul(
        return_bps as u128,
        return_bps as u128
    )?;

    let weighted_sample = math::mul_div(
        squared,
        weight_bps as u128,
        BPS
    )?;

    let weighted_old = math::mul_div(
        previous_variance_bps_sq as u128,
        (BPS - weight_bps as u128) as u128,
        BPS
    )?;

    math::to_u64(math::add(weighted_sample, weighted_old)?)
}

/// Record one observation. Returns Err on same-timestamp spam or
/// on going backwards in time.
pub fn record_observation(
    state: &mut VolatilityState,
    price_x32: u128,
    now: i64,
    ewma_weight_bps: u16,
) -> Result<()> {
    require!(
        price_x32 > 0 && now > 0,
        AmmError::InvalidOraclePrice
    );

    if state.last_price_x32 == 0 {
        state.last_timestamp = now;
        state.last_price_x32 = price_x32;
        state.observation_count = 1;

        return Ok(());
    }

    require!(
        now > state.last_timestamp + MIN_OBSERVATION_SPACING - 1
            && now > state.last_timestamp,
        AmmError::InvalidTimestamp
    );

    // Return in bps relative to the previous price.
    let return_bps = math::deviation_bps(
        price_x32,
        state.last_price_x32
    )?;

    // Outlier clamp: a single print cannot dominate the estimate.
    let return_bps = return_bps.min(10_000);

    state.ewma_variance_bps_sq = update_variance(
        state.ewma_variance_bps_sq,
        return_bps,
        ewma_weight_bps
    )?;

    state.last_timestamp = now;
    state.last_price_x32 = price_x32;

    state.observation_count = math::add_u64(
        state.observation_count,
        1
    )?;

    Ok(())
}

/// Realized volatility: sqrt(EWMA variance), in bps.
pub fn realized_volatility_bps(
    state: &VolatilityState,
) -> Result<u64> {
    require!(
        state.observation_count >= MIN_OBSERVATIONS as u64,
        AmmError::InsufficientObservations
    );

    math::to_u64(math::sqrt(
        state.ewma_variance_bps_sq as u128
    ))
}

/// Staleness: no update within the window means the estimate
/// no longer describes current conditions.
pub fn is_stale(
    state: &VolatilityState,
    now: i64,
) -> Result<bool> {
    if state.last_timestamp == 0 {
        return Ok(true);
    }

    Ok(now - state.last_timestamp > STALE_AFTER_SECONDS)
}

/// Regime classification from realized volatility (bps) and the
/// directional consistency of recent movement.
pub fn classify_regime(
    state: &VolatilityState,
    now: i64,
    recent_directional_bps: u64,
) -> Result<VolatilityRegime> {
    if is_stale(state, now)?
        || state.observation_count < MIN_OBSERVATIONS as u64
    {
        return Ok(VolatilityRegime::InsufficientData);
    }

    let volatility = realized_volatility_bps(state)?;

    // Trending: small per-print variance but large net movement.
    if volatility < 150 && recent_directional_bps >= 300 {
        return Ok(VolatilityRegime::Trending);
    }

    Ok(match volatility {
        0..=29 => VolatilityRegime::Calm,
        30..=149 => VolatilityRegime::Normal,
        150..=499 => VolatilityRegime::Volatile,
        _ => VolatilityRegime::Stressed,
    })
}

/// Bounded short-term projection: the next-period expected
/// magnitude of movement is the current realized volatility
/// (a random-walk forecast), scaled toward a stress ceiling.
/// Deterministic; not a trained model.
pub fn project_short_term_bps(
    state: &VolatilityState,
    horizon_multiplier: u32,
) -> Result<u64> {
    let volatility = realized_volatility_bps(state)?;

    let projection = math::mul_div(
        volatility as u128,
        horizon_multiplier as u128,
        100
    )?;

    // Cap projections at a full depeg-scale move.
    let capped = projection.min(10_000);

    Ok(math::to_u64(capped)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> VolatilityState {
        VolatilityState::default()
    }

    #[test]
    fn first_observation_seeds_only() {
        let mut s = state();

        record_observation(&mut s, Q32, 100, 2_000).unwrap();

        assert_eq!(s.observation_count, 1);
        assert_eq!(s.ewma_variance_bps_sq, 0);
    }

    #[test]
    fn same_timestamp_rejected() {
        let mut s = state();

        record_observation(&mut s, Q32, 100, 2_000).unwrap();

        assert!(
            record_observation(&mut s, 2 * Q32, 100, 2_000).is_err()
        );
    }

    #[test]
    fn calm_market_low_volatility() {
        let mut s = state();

        record_observation(&mut s, Q32, 100, 5_000).unwrap();
        record_observation(&mut s, Q32 + Q32 / 10_000, 120, 5_000).unwrap();
        record_observation(&mut s, Q32, 140, 5_000).unwrap();

        let vol = realized_volatility_bps(&s).unwrap();

        assert!(vol < 100);

        assert_eq!(
            classify_regime(&s, 150, 0).unwrap(),
            VolatilityRegime::Calm
        );
    }

    #[test]
    fn wild_market_is_stressed() {
        let mut s = state();

        record_observation(&mut s, Q32, 100, 5_000).unwrap();
        record_observation(&mut s, Q32 / 2, 120, 5_000).unwrap();

        let vol = realized_volatility_bps(&s).unwrap();

        assert!(vol > 1_000);

        assert_eq!(
            classify_regime(&s, 130, 0).unwrap(),
            VolatilityRegime::Stressed
        );
    }

    #[test]
    fn stale_data_is_insufficient() {
        let mut s = state();

        record_observation(&mut s, Q32, 100, 5_000).unwrap();
        record_observation(&mut s, Q32, 120, 5_000).unwrap();

        assert_eq!(
            classify_regime(&s, 100 + STALE_AFTER_SECONDS, 0).unwrap(),
            VolatilityRegime::InsufficientData
        );
    }

    #[test]
    fn trend_detected_from_direction() {
        let mut s = state();

        record_observation(&mut s, Q32, 100, 5_000).unwrap();
        record_observation(&mut s, Q32 + Q32 / 2_000, 120, 5_000).unwrap();

        assert_eq!(
            classify_regime(&s, 130, 500).unwrap(),
            VolatilityRegime::Trending
        );
    }
}
