//! market_making.rs — fifth AMM model: oracle-guided market making.
//!
//! Avellaneda–Stoikov-inspired quoting over oracle reference price:
//!
//!   r         = oracle reference price (Q32)
//!   gamma     = inventory risk aversion (Q32)
//!   sigma     = volatility (Q32, as a fraction of price)
//!   q         = signed inventory in token units (i64)
//!   reservation r* = r * exp(-gamma * q / I)  -- bounded, first-order
//!                 approximated as r * (1 - gamma * q / I)
//!   half-spread  = sigma/2 + gamma * sigma^2 * T / 2  (T = 1 slot unit)
//!   bid       = r* - half_spread;  ask = r* + half_spread
//!
//! Solvency: quotes are bounded by physically owned reserves.
//! Virtual reserves may only *price* trades; settlement always
//! debits the real vault balance, and quote sizes above reserve
//! holdings are rejected. The model is disabled by default and
//! must be explicitly enabled by pool authority.

use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::math;
use crate::state::{Pool, Q32};

pub const MODEL_VERSION: u8 = 1;

/// Hard bounds for risk parameters.
pub const MAX_GAMMA_X32: u128 = 1 << 24; // ~1/256 of inventory per unit
pub const MAX_SPREAD_BPS: u64 = 1_000;
pub const MIN_SPREAD_BPS: u64 = 1;
pub const MAX_QUOTE_FRACTION_BPS: u64 = 5_000; // of one side's reserve
pub const QUOTE_TTL_SLOTS: u64 = 25;

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug)]
pub struct MarketMakerConfig {
    pub enabled: bool,

    /// Inventory risk aversion, Q32 (bounded).
    pub gamma_x32: u128,

    /// Base half-spread in bps.
    pub base_spread_bps: u64,

    /// Weight of volatility in the spread, bps per bps (Q32).
    pub volatility_weight_x32: u128,

    /// Largest single quote as a fraction of the smaller
    /// reserve, in bps (capped at MAX_QUOTE_FRACTION_BPS).
    pub max_quote_bps: u64,

    /// Maximum tolerated inventory imbalance in bps.
    pub max_inventory_bps: u64,

    /// Slot of the last authorized configuration change;
    /// replay protection for config updates.
    pub config_slot: u64,
}

impl MarketMakerConfig {
    pub fn validate(&self) -> Result<()> {
        require!(
            self.gamma_x32 <= MAX_GAMMA_X32,
            AmmError::InvalidConfiguration
        );

        require!(
            self.base_spread_bps >= MIN_SPREAD_BPS
                && self.base_spread_bps <= MAX_SPREAD_BPS,
            AmmError::InvalidConfiguration
        );

        require!(
            self.max_quote_bps > 0
                && self.max_quote_bps <= MAX_QUOTE_FRACTION_BPS,
            AmmError::InvalidConfiguration
        );

        require!(
            self.max_inventory_bps <= 10_000,
            AmmError::InvalidConfiguration
        );

        Ok(())
    }
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, Default)]
pub struct Quote {
    pub bid_x32: u128,
    pub ask_x32: u128,
    pub reservation_x32: u128,
    pub half_spread_x32: u128,
    pub slot: u64,
}

/// Inventory-adjusted reservation price, first-order bounded:
/// r* = r * (1 - gamma * q / I), clamped to [r/2, 2r].
pub fn reservation_price(
    reference_x32: u128,
    inventory_signed: i64,
    inventory_total: u128,
    gamma_x32: u128,
) -> Result<u128> {
    require!(
        reference_x32 > 0,
        AmmError::InvalidOraclePrice
    );

    if inventory_total == 0 {
        return Ok(reference_x32);
    }

    let skew = math::mul_div(
        gamma_x32,
        inventory_signed.unsigned_abs() as u128,
        inventory_total
    )?;

    // First-order term bounded to half the reference price so the
    // linear approximation never produces a negative or explosive r*.
    let skew = skew.min(Q32 / 2);

    let adjustment = math::mul_div(
        reference_x32,
        skew,
        Q32
    )?;

    let r_star = if inventory_signed >= 0 {
        // Long inventory: quote lower to shed the risk.
        math::sub(reference_x32, adjustment)?
    } else {
        math::add(reference_x32, adjustment)?
    };

    // Hard clamp [r/2, 2r].
    math::bound_u128(
        r_star,
        reference_x32 / 2,
        reference_x32
            .checked_mul(2)
            .ok_or_else(|| error!(AmmError::MathOverflow))?
    )
}

/// Volatility-sensitive half-spread in Q32:
/// s = base + volatility_weight * sigma, in price fraction terms.
pub fn half_spread(
    config: &MarketMakerConfig,
    volatility_bps: u64,
) -> Result<u128> {
    let base = math::mul_div(
        config.base_spread_bps as u128,
        Q32,
        10_000
    )?;

    let vol_term = math::mul_div(
        volatility_bps as u128,
        config.volatility_weight_x32,
        10_000
    )?;

    let spread = math::add(base, vol_term)?;

    // Bound the spread to [1bps, 10bps].
    let minimum = math::mul_div(
        MIN_SPREAD_BPS as u128,
        Q32,
        10_000
    )?;

    let maximum = math::mul_div(
        MAX_SPREAD_BPS as u128,
        Q32,
        10_000
    )?;

    Ok(spread.max(minimum).min(maximum))
}

/// Full quote for the current pool and observation state.
pub fn quote(
    pool: &Pool,
    config: &MarketMakerConfig,
    reference_x32: u128,
    volatility_bps: u64,
    inventory_signed: i64,
    current_slot: u64,
) -> Result<Quote> {
    require!(
        config.enabled,
        AmmError::MarketMakingDisabled
    );

    config.validate()?;

    // Quote freshness: quotes expire quickly by design.
    require!(
        config.config_slot != 0
            && current_slot >= config.config_slot
            && current_slot - config.config_slot <= QUOTE_TTL_SLOTS,
        AmmError::StaleQuote
    );

    let reservation = reservation_price(
        reference_x32,
        inventory_signed,
        (pool.reserve_a.max(pool.reserve_b)) as u128,
        config.gamma_x32
    )?;

    // half_spread returns a dimensionless Q32 fraction, not a token price.
    let half = math::mul_div_ceil(reservation, half_spread(config, volatility_bps)?, Q32)?;

    let bid = math::sub(reservation, half)?;
    let ask = math::add(reservation, half)?;

    require!(
        bid > 0 && ask > bid,
        AmmError::InvalidSpread
    );

    Ok(Quote {
        bid_x32: bid,
        ask_x32: ask,
        reservation_x32: reservation,
        half_spread_x32: half,
        slot: current_slot,
    })
}

/// Solvency gate for a market-making fill: the quote size may
/// never exceed the bounded fraction of the physically owned
/// reserve, whatever virtual reserves imply.
pub fn authorize_quote_size(
    config: &MarketMakerConfig,
    reserve_in: u64,
    amount_in: u64,
) -> Result<()> {
    let cap = math::apply_bps_floor(
        reserve_in,
        config.max_quote_bps.min(MAX_QUOTE_FRACTION_BPS) as u16
    )?;

    require!(
        amount_in <= cap,
        AmmError::InventoryExposureExceeded
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> MarketMakerConfig {
        MarketMakerConfig {
            enabled: true,
            gamma_x32: 1 << 20,
            base_spread_bps: 10,
            volatility_weight_x32: Q32 / 10,
            max_quote_bps: 1_000,
            max_inventory_bps: 5_000,
            config_slot: 100,
        }
    }

    #[test]
    fn flat_inventory_keeps_reference() {
        let r = reservation_price(
            Q32,
            0,
            1_000_000,
            config().gamma_x32
        ).unwrap();

        assert_eq!(r, Q32);
    }

    #[test]
    fn long_inventory_quotes_lower() {
        let r = reservation_price(
            Q32,
            500_000,
            1_000_000,
            config().gamma_x32
        ).unwrap();

        assert!(r < Q32);
    }

    #[test]
    fn short_inventory_quotes_higher() {
        let r = reservation_price(
            Q32,
            -500_000,
            1_000_000,
            config().gamma_x32
        ).unwrap();

        assert!(r > Q32);
    }

    #[test]
    fn spread_grows_with_volatility() {
        let calm = half_spread(&config(), 10).unwrap();
        let wild = half_spread(&config(), 900).unwrap();

        assert!(wild > calm);
    }

    #[test]
    fn quote_size_is_solvency_bounded() {
        let cfg = config();

        assert!(authorize_quote_size(&cfg, 1_000_000, 100_000).is_ok());
        assert!(authorize_quote_size(&cfg, 1_000_000, 500_001).is_err());
    }

    #[test]
    fn disabled_model_rejects_quotes() {
        let mut cfg = config();
        cfg.enabled = false;

        assert!(quote(
            &Pool::test_fixture(),
            &cfg,
            Q32,
            10,
            0,
            1
        ).is_err());
    }
}

#[cfg(test)]
mod freshness_regressions {
    use super::*;
    #[test]
    fn rejects_expired_future_and_uninitialized_slots() {
        let pool = Pool::test_fixture();
        let mut cfg = MarketMakerConfig { enabled: true, gamma_x32: 0,
            base_spread_bps: 10, volatility_weight_x32: 0,
            max_quote_bps: 1000, max_inventory_bps: 5000, config_slot: 100 };
        assert!(quote(&pool,&cfg,10*Q32,0,0,99).is_err());
        assert!(quote(&pool,&cfg,10*Q32,0,0,125).is_ok());
        assert!(quote(&pool,&cfg,10*Q32,0,0,126).is_err());
        let q = quote(&pool,&cfg,10*Q32,0,0,100).unwrap();
        assert!(q.half_spread_x32 > Q32 / 200);
        cfg.config_slot = 0;
        assert!(quote(&pool,&cfg,Q32,0,0,1).is_err());
    }
}
