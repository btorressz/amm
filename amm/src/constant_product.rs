
use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::math;
use crate::state::MAX_RESERVE;

#[derive(Clone, Copy, Debug)]
pub struct ConstantProductQuote {
    pub amount_in: u64,
    pub amount_out: u64,

    pub reserve_in_after: u64,
    pub reserve_out_after: u64,

    pub invariant_before: u128,
    pub invariant_after: u128,
}

pub fn invariant(
    reserve_a: u64,
    reserve_b: u64,
) -> Result<u128> {
    math::mul(
        reserve_a as u128,
        reserve_b as u128
    )
}

pub fn spot_price(
    reserve_a: u64,
    reserve_b: u64,
) -> Result<u128> {
    require!(
        reserve_a > 0 && reserve_b > 0,
        AmmError::InsufficientLiquidity
    );

    math::q32_ratio(
        reserve_b as u128,
        reserve_a as u128
    )
}

pub fn quote_exact_input(
    reserve_in: u64,
    reserve_out: u64,
    amount_in: u64,
) -> Result<ConstantProductQuote> {
    require!(
        amount_in > 0,
        AmmError::InvalidAmount
    );

    require!(
        reserve_in > 0 && reserve_out > 0,
        AmmError::InsufficientLiquidity
    );

    let new_reserve_in = math::add_u64(
        reserve_in,
        amount_in
    )?;

    require!(
        new_reserve_in <= MAX_RESERVE,
        AmmError::AmountTooLarge
    );

    let amount_out = math::to_u64(
        math::mul_div(
            reserve_out as u128,
            amount_in as u128,
            new_reserve_in as u128
        )?
    )?;

    require!(
        amount_out > 0,
        AmmError::ZeroOutput
    );

    require!(
        amount_out < reserve_out,
        AmmError::InsufficientLiquidity
    );

    let new_reserve_out = math::sub_u64(
        reserve_out,
        amount_out
    )?;

    let invariant_before = invariant(
        reserve_in,
        reserve_out
    )?;

    let invariant_after = invariant(
        new_reserve_in,
        new_reserve_out
    )?;

    require!(
        invariant_after >= invariant_before,
        AmmError::InvariantViolation
    );

    Ok(ConstantProductQuote {
        amount_in,
        amount_out,

        reserve_in_after: new_reserve_in,
        reserve_out_after: new_reserve_out,

        invariant_before,
        invariant_after,
    })
}

pub fn quote_exact_output(
    reserve_in: u64,
    reserve_out: u64,
    amount_out: u64,
) -> Result<u64> {
    require!(
        reserve_in > 0
            && amount_out > 0
            && amount_out < reserve_out,
        AmmError::InvalidAmount
    );

    let denominator = reserve_out - amount_out;

    let input = math::mul_div_ceil(
        reserve_in as u128,
        amount_out as u128,
        denominator as u128
    )?;

    let input = math::to_u64(input)?;

    require!(
        math::add_u64(reserve_in, input)? <= MAX_RESERVE,
        AmmError::AmountTooLarge
    );

    Ok(input)
}

pub fn initial_liquidity(
    amount_a: u64,
    amount_b: u64,
) -> Result<u64> {
    require!(
        amount_a > 0 && amount_b > 0,
        AmmError::InvalidAmount
    );

    math::to_u64(math::sqrt(
        invariant(amount_a, amount_b)?
    ))
}

pub fn price_impact_bps(
    reserve_in: u64,
    reserve_out: u64,
    amount_in: u64,
    amount_out: u64,
) -> Result<u64> {
    let spot = spot_price(
        reserve_in,
        reserve_out
    )?;

    let execution_price = math::q32_ratio(
        amount_out as u128,
        amount_in as u128
    )?;

    math::deviation_bps(
        execution_price,
        spot
    )
}

pub fn verify_invariant(
    before_a: u64,
    before_b: u64,
    after_a: u64,
    after_b: u64,
) -> Result<()> {
    let before = invariant(before_a, before_b)?;
    let after = invariant(after_a, after_b)?;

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
    fn swap_preserves_k() {
        let quote = quote_exact_input(
            1_000_000,
            1_000_000,
            10_000
        ).unwrap();

        assert_eq!(quote.amount_out, 9_900);

        assert!(
            quote.invariant_after
                >= quote.invariant_before
        );
    }

    #[test]
    fn initial_liquidity_calculation() {
        assert_eq!(
            initial_liquidity(
                1_000_000,
                1_000_000
            ).unwrap(),
            1_000_000
        );
    }

    #[test]
    fn exact_output_rounds_up() {
        let required = quote_exact_output(
            1_000_000,
            1_000_000,
            10_000
        ).unwrap();

        let result = quote_exact_input(
            1_000_000,
            1_000_000,
            required
        ).unwrap();

        assert!(result.amount_out >= 10_000);
    }

    #[test]
    fn invalid_swaps_fail() {
        assert!(
            quote_exact_input(0, 100, 1).is_err()
        );

        assert!(
            quote_exact_output(100, 100, 100).is_err()
        );
    }
}
