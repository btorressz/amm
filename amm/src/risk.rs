
use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::math;
use crate::oracle;

use crate::state::{
    Pool,
    MAX_RESERVE,
    MAX_LIQUIDITY,
    Q32,
};

pub fn ensure_active(pool: &Pool) -> Result<()> {
    require!(
        !pool.paused,
        AmmError::PoolPaused
    );

    Ok(())
}

pub fn validate_deadline(
    deadline: i64,
    now: i64,
) -> Result<()> {
    require!(
        deadline >= now,
        AmmError::DeadlineExceeded
    );

    Ok(())
}

pub fn validate_amount(amount: u64) -> Result<()> {
    require!(
        amount > 0,
        AmmError::InvalidAmount
    );

    require!(
        amount <= MAX_RESERVE,
        AmmError::AmountTooLarge
    );

    Ok(())
}

pub fn validate_reserves(
    reserve_a: u64,
    reserve_b: u64,
) -> Result<()> {
    require!(
        reserve_a <= MAX_RESERVE
            && reserve_b <= MAX_RESERVE,
        AmmError::AmountTooLarge
    );

    Ok(())
}

pub fn validate_active_liquidity(
    liquidity: u64,
) -> Result<()> {
    require!(
        liquidity <= MAX_LIQUIDITY,
        AmmError::LiquidityLimit
    );

    Ok(())
}

pub fn validate_vaults(
    pool: &Pool,
    actual_a: u64,
    actual_b: u64,
) -> Result<()> {
    require!(
        actual_a >= pool.accounted_a()?
            && actual_b >= pool.accounted_b()?,
        AmmError::VaultDeficit
    );

    Ok(())
}

pub fn minimum_output(
    actual: u64,
    minimum: u64,
) -> Result<()> {
    require!(
        actual > 0,
        AmmError::ZeroOutput
    );

    require!(
        actual >= minimum,
        AmmError::SlippageExceeded
    );

    Ok(())
}

pub fn maximum_input(
    actual: u64,
    maximum: u64,
) -> Result<()> {
    require!(
        actual <= maximum,
        AmmError::SlippageExceeded
    );

    Ok(())
}

pub fn validate_oracle(
    pool: &Pool,
    now: i64,
) -> Result<()> {
    oracle::validate_snapshot(
        &pool.oracle,
        &pool.config,
        now
    )
}

pub fn validate_depeg(pool: &Pool) -> Result<()> {
    if !pool.config.pool_type.is_stable()
        || !pool.config.oracle_enabled
        || pool.config.depeg_limit_bps == 0
    {
        return Ok(());
    }

    let deviation = math::deviation_bps(
        pool.oracle.price_x32,
        Q32
    )?;

    require!(
        deviation <= pool.config.depeg_limit_bps as u64,
        AmmError::DepegDetected
    );

    Ok(())
}

pub fn validate_price_transition(
    pool: &Pool,
    before_price: u128,
    after_price: u128,
    now: i64,
) -> Result<()> {
    if !pool.config.oracle_enabled {
        return Ok(());
    }

    validate_oracle(pool, now)?;
    validate_depeg(pool)?;

    let reference = pool.oracle.price_x32;

    let before_deviation = math::deviation_bps(
        before_price,
        reference
    )?;

    let after_deviation = math::deviation_bps(
        after_price,
        reference
    )?;

    let maximum =
        pool.config.max_price_deviation_bps as u64;

    // Permit corrective arbitrage when the existing
    // pool price is already outside the allowed band.
    require!(
        after_deviation <= maximum
            || after_deviation < before_deviation,
        AmmError::PriceDeviation
    );

    Ok(())
}

pub fn validate_swap(
    pool: &Pool,
    amount: u64,
    deadline: i64,
    now: i64,
) -> Result<()> {
    ensure_active(pool)?;
    validate_amount(amount)?;
    validate_deadline(deadline, now)?;
    validate_oracle(pool, now)?;
    validate_depeg(pool)?;

    if pool.is_concentrated() {
        require!(
            pool.active_liquidity > 0,
            AmmError::InsufficientLiquidity
        );
    } else {
        require!(
            pool.reserve_a > 0 && pool.reserve_b > 0,
            AmmError::InsufficientLiquidity
        );
    }

    Ok(())
}

pub fn validate_pool_accounting(
    pool: &Pool,
) -> Result<()> {
    validate_reserves(
        pool.reserve_a,
        pool.reserve_b
    )?;

    validate_active_liquidity(
        pool.active_liquidity
    )?;

    if !pool.is_concentrated() {
        require!(
            pool.position_fees_a == 0
                && pool.position_fees_b == 0,
            AmmError::InvariantViolation
        );
    } else {
        require!(
            pool.lp_supply == 0,
            AmmError::InvariantViolation
        );
    }

    let _ = pool.accounted_a()?;
    let _ = pool.accounted_b()?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadlines() {
        assert!(validate_deadline(100, 100).is_ok());
        assert!(validate_deadline(99, 100).is_err());
    }

    #[test]
    fn slippage_protection() {
        assert!(minimum_output(100, 99).is_ok());
        assert!(minimum_output(98, 99).is_err());
        assert!(minimum_output(0, 0).is_err());
    }

    #[test]
    fn amount_limits() {
        assert!(validate_amount(0).is_err());
        assert!(validate_amount(MAX_RESERVE).is_ok());
        assert!(validate_amount(MAX_RESERVE + 1).is_err());
    }
}
