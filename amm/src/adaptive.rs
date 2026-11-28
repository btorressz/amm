
use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::math;
use crate::state::{Pool, Q32, BPS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarketRegime {
    Calm,
    Normal,
    Volatile,
    Stressed,
}

#[derive(Clone, Copy, Debug)]
pub struct AdaptiveQuote {
    pub fee_bps: u16,
    pub volatility_bps: u64,
    pub inventory_imbalance_bps: u64,
    pub regime: MarketRegime,
}

pub fn classify_regime(
    volatility_bps: u64,
    imbalance_bps: u64,
) -> MarketRegime {
    if volatility_bps >= 500
        || imbalance_bps >= 5_000
    {
        MarketRegime::Stressed

    } else if volatility_bps >= 150
        || imbalance_bps >= 2_500
    {
        MarketRegime::Volatile

    } else if volatility_bps >= 30
        || imbalance_bps >= 1_000
    {
        MarketRegime::Normal

    } else {
        MarketRegime::Calm
    }
}

pub fn inventory_imbalance_bps(
    reserve_a: u64,
    reserve_b: u64,
    reference_price_x32: u128,
) -> Result<u64> {
    require!(
        reference_price_x32 > 0,
        AmmError::InvalidOraclePrice
    );

    let value_a = math::mul_div(
        reserve_a as u128,
        reference_price_x32,
        Q32
    )?;

    let value_b = reserve_b as u128;

    let total = math::add(
        value_a,
        value_b
    )?;

    if total == 0 {
        return Ok(0);
    }

    math::percentage_bps(
        math::abs_diff(value_a, value_b),
        total
    )
}

pub fn reference_price(pool: &Pool) -> Result<u128> {
    if pool.config.oracle_enabled {
        require!(
            pool.oracle.price_x32 > 0,
            AmmError::InvalidOraclePrice
        );

        return Ok(pool.oracle.price_x32);
    }

    if pool.observation.twap_x32 > 0 {
        return Ok(pool.observation.twap_x32);
    }

    math::q32_ratio(
        pool.reserve_b as u128,
        pool.reserve_a as u128
    )
}

pub fn direction_worsens_inventory(
    pool: &Pool,
    a_to_b: bool,
    reference_x32: u128,
) -> Result<bool> {
    let value_a = math::mul_div(
        pool.reserve_a as u128,
        reference_x32,
        Q32
    )?;

    let value_b = pool.reserve_b as u128;

    if a_to_b {
        Ok(value_a >= value_b)
    } else {
        Ok(value_b >= value_a)
    }
}

pub fn calculate_fee(
    pool: &Pool,
    a_to_b: bool,
) -> Result<AdaptiveQuote> {
    let reference = reference_price(pool)?;

    let volatility = pool.observation
        .volatility_bps
        .min(10_000);

    let imbalance = inventory_imbalance_bps(
        pool.reserve_a,
        pool.reserve_b,
        reference
    )?;

    let volatility_surcharge = math::mul_div(
        volatility as u128,
        pool.config.volatility_weight_bps as u128,
        BPS
    )?;

    let inventory_surcharge = if
        direction_worsens_inventory(
            pool,
            a_to_b,
            reference
        )?
    {
        math::mul_div(
            imbalance as u128,
            pool.config.inventory_weight_bps as u128,
            BPS
        )?
    } else {
        0
    };

    let proposed_fee = math::add(
        pool.config.base_fee_bps as u128,
        math::add(
            volatility_surcharge,
            inventory_surcharge
        )?
    )?;

    let bounded_fee = proposed_fee
        .max(pool.config.base_fee_bps as u128)
        .min(pool.config.max_fee_bps as u128);

    Ok(AdaptiveQuote {
        fee_bps: bounded_fee as u16,
        volatility_bps: volatility,
        inventory_imbalance_bps: imbalance,

        regime: classify_regime(
            volatility,
            imbalance
        ),
    })
}

pub fn execution_fee(
    pool: &Pool,
    a_to_b: bool,
) -> Result<u16> {
    if pool.config.pool_type.is_adaptive() {
        Ok(calculate_fee(pool, a_to_b)?.fee_bps)
    } else {
        Ok(pool.config.base_fee_bps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_balance() {
        assert_eq!(
            inventory_imbalance_bps(
                1_000,
                1_000,
                Q32
            ).unwrap(),
            0
        );
    }

    #[test]
    fn inventory_imbalance() {
        assert_eq!(
            inventory_imbalance_bps(
                3_000,
                1_000,
                Q32
            ).unwrap(),
            5_000
        );
    }

    #[test]
    fn regime_classification() {
        assert_eq!(
            classify_regime(10, 100),
            MarketRegime::Calm
        );

        assert_eq!(
            classify_regime(600, 100),
            MarketRegime::Stressed
        );
    }
}
