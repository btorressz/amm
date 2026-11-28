
use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::math;

use crate::state::{
    MAX_AMPLIFICATION,
    MAX_RESERVE,
    Q32,
};

const N_COINS: u128 = 2;
const MAX_ITERATIONS: usize = 64;

fn validate_amplification(
    amplification: u64,
) -> Result<u128> {
    require!(
        amplification > 0
            && amplification <= MAX_AMPLIFICATION,
        AmmError::InvalidAmplification
    );

    math::mul(
        amplification as u128,
        N_COINS
    )
}

pub fn invariant(
    reserve_a: u64,
    reserve_b: u64,
    amplification: u64,
) -> Result<u128> {
    let ann = validate_amplification(amplification)?;

    let x = reserve_a as u128;
    let y = reserve_b as u128;

    let sum = math::add(x, y)?;

    if sum == 0 {
        return Ok(0);
    }

    require!(
        x > 0 && y > 0,
        AmmError::InsufficientLiquidity
    );

    let mut d = sum;

    for _ in 0..MAX_ITERATIONS {
        let previous_d = d;

        let mut d_product = d;

        d_product = math::mul_div(
            d_product,
            d,
            math::mul(x, N_COINS)?
        )?;

        d_product = math::mul_div(
            d_product,
            d,
            math::mul(y, N_COINS)?
        )?;

        let numerator = math::mul(
            math::add(
                math::mul(ann, sum)?,
                math::mul(d_product, N_COINS)?
            )?,
            d
        )?;

        let denominator = math::add(
            math::mul(
                math::sub(ann, 1)?,
                d
            )?,
            math::mul(
                math::add(N_COINS, 1)?,
                d_product
            )?
        )?;

        d = math::div(
            numerator,
            denominator
        )?;

        if math::abs_diff(d, previous_d) <= 1 {
            return Ok(d);
        }
    }

    err!(AmmError::NonConvergence)
}

pub fn solve_y(
    new_x: u128,
    d: u128,
    amplification: u64,
) -> Result<u128> {
    require!(
        new_x > 0 && d > 0,
        AmmError::InvalidAmount
    );

    let ann = validate_amplification(amplification)?;

    let mut c = math::mul_div(
        d,
        d,
        math::mul(new_x, N_COINS)?
    )?;

    c = math::mul_div(
        c,
        d,
        math::mul(ann, N_COINS)?
    )?;

    let b = math::add(
        new_x,
        math::div(d, ann)?
    )?;

    let mut y = d;

    for _ in 0..MAX_ITERATIONS {
        let previous_y = y;

        let numerator = math::add(
            math::mul(y, y)?,
            c
        )?;

        let denominator = math::sub(
            math::add(
                math::mul(2, y)?,
                b
            )?,
            d
        )?;

        y = math::div(
            numerator,
            denominator
        )?;

        if math::abs_diff(y, previous_y) <= 1 {
            return Ok(y);
        }
    }

    err!(AmmError::NonConvergence)
}

pub fn quote_exact_input(
    reserve_in: u64,
    reserve_out: u64,
    amount_in: u64,
    amplification: u64,
) -> Result<u64> {
    require!(
        amount_in > 0,
        AmmError::InvalidAmount
    );

    require!(
        reserve_in > 0 && reserve_out > 0,
        AmmError::InsufficientLiquidity
    );

    let d = invariant(
        reserve_in,
        reserve_out,
        amplification
    )?;

    let new_x = math::add_u64(
        reserve_in,
        amount_in
    )?;

    require!(
        new_x <= MAX_RESERVE,
        AmmError::AmountTooLarge
    );

    let new_y = solve_y(
        new_x as u128,
        d,
        amplification
    )?;

    require!(
        new_y < reserve_out as u128,
        AmmError::ZeroOutput
    );

    // Conservative rounding protects pool reserves.
    let mut output = math::to_u64(
        math::sub(
            math::sub(
                reserve_out as u128,
                new_y
            )?,
            1
        )?
    )?;

    require!(
        output > 0 && output < reserve_out,
        AmmError::ZeroOutput
    );

    // Account for integer convergence error.
    for _ in 0..8 {
        let remaining = math::sub_u64(
            reserve_out,
            output
        )?;

        let after = invariant(
            new_x,
            remaining,
            amplification
        )?;

        if after >= d {
            return Ok(output);
        }

        output = math::sub_u64(output, 1)?;

        require!(
            output > 0,
            AmmError::ZeroOutput
        );
    }

    err!(AmmError::InvariantViolation)
}

pub fn spot_price(
    reserve_a: u64,
    reserve_b: u64,
    amplification: u64,
) -> Result<u128> {
    require!(
        reserve_a > 0 && reserve_b > 0,
        AmmError::InsufficientLiquidity
    );

    let x = reserve_a as u128;
    let y = reserve_b as u128;

    let ann = validate_amplification(amplification)?;

    let d = invariant(
        reserve_a,
        reserve_b,
        amplification
    )?;

    let mut dp = math::mul_div(
        d,
        d,
        math::mul(x, N_COINS)?
    )?;

    dp = math::mul_div(
        dp,
        d,
        math::mul(y, N_COINS)?
    )?;

    // Marginal price:
    // (Ann + Dp/x) / (Ann + Dp/y).

    let numerator = math::add(
        math::mul(ann, Q32)?,
        math::q32_ratio(dp, x)?
    )?;

    let denominator = math::add(
        math::mul(ann, Q32)?,
        math::q32_ratio(dp, y)?
    )?;

    math::q32_ratio(
        numerator,
        denominator
    )
}

pub fn verify_invariant(
    before_a: u64,
    before_b: u64,
    after_a: u64,
    after_b: u64,
    amplification: u64,
) -> Result<()> {
    let before = invariant(
        before_a,
        before_b,
        amplification
    )?;

    let after = invariant(
        after_a,
        after_b,
        amplification
    )?;

    require!(
        after >= before,
        AmmError::InvariantViolation
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balanced_invariant() {
        let d = invariant(
            1_000_000,
            1_000_000,
            100
        ).unwrap();

        assert_eq!(d, 2_000_000);
    }

    #[test]
    fn balanced_spot_price() {
        let price = spot_price(
            1_000_000,
            1_000_000,
            100
        ).unwrap();

        assert_eq!(price, Q32);
    }

    #[test]
    fn stable_swap_efficiency() {
        let out = quote_exact_input(
            1_000_000,
            1_000_000,
            10_000,
            100
        ).unwrap();

        assert!(out > 9_900);
        assert!(out < 10_000);
    }

    #[test]
    fn stable_swap_invariant_preserved() {
        let before = invariant(
            1_000_000,
            1_000_000,
            100
        ).unwrap();

        let output = quote_exact_input(
            1_000_000,
            1_000_000,
            10_000,
            100
        ).unwrap();

        let after = invariant(
            1_010_000,
            1_000_000 - output,
            100
        ).unwrap();

        assert!(after >= before);
    }

    #[test]
    fn invalid_amplification() {
        assert!(
            invariant(100, 100, 0).is_err()
        );
    }
}
