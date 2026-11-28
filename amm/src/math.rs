use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::state::{BPS, Q32};

pub fn add(a: u128, b: u128) -> Result<u128> {
    a.checked_add(b)
        .ok_or_else(|| error!(AmmError::MathOverflow))
}

pub fn sub(a: u128, b: u128) -> Result<u128> {
    a.checked_sub(b)
        .ok_or_else(|| error!(AmmError::MathOverflow))
}

pub fn mul(a: u128, b: u128) -> Result<u128> {
    a.checked_mul(b)
        .ok_or_else(|| error!(AmmError::MathOverflow))
}

pub fn div(a: u128, b: u128) -> Result<u128> {
    require!(b != 0, AmmError::DivisionByZero);

    Ok(a / b)
}

pub fn add_u64(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b)
        .ok_or_else(|| error!(AmmError::MathOverflow))
}

pub fn sub_u64(a: u64, b: u64) -> Result<u64> {
    a.checked_sub(b)
        .ok_or_else(|| error!(AmmError::MathOverflow))
}

pub fn to_u64(value: u128) -> Result<u64> {
    u64::try_from(value)
        .map_err(|_| error!(AmmError::MathOverflow))
}

pub fn to_i64(value: u64) -> Result<i64> {
    i64::try_from(value)
        .map_err(|_| error!(AmmError::MathOverflow))
}

pub fn div_ceil(
    numerator: u128,
    denominator: u128,
) -> Result<u128> {
    require!(
        denominator != 0,
        AmmError::DivisionByZero
    );

    let quotient = numerator / denominator;
    let remainder = numerator % denominator;

    if remainder == 0 {
        Ok(quotient)
    } else {
        add(quotient, 1)
    }
}

pub fn mul_div(
    a: u128,
    b: u128,
    denominator: u128,
) -> Result<u128> {
    div(mul(a, b)?, denominator)
}

pub fn mul_div_ceil(
    a: u128,
    b: u128,
    denominator: u128,
) -> Result<u128> {
    div_ceil(mul(a, b)?, denominator)
}

pub fn abs_diff(a: u128, b: u128) -> u128 {
    a.abs_diff(b)
}

pub fn sqrt(value: u128) -> u128 {
    if value < 2 {
        return value;
    }

    let mut x = value;
    let mut y = value / 2 + 1;

    while y < x {
        x = y;
        y = (x + value / x) / 2;
    }

    x
}

pub fn pow10(exponent: u32) -> Result<u128> {
    require!(
        exponent <= 18,
        AmmError::MathOverflow
    );

    let mut result = 1u128;

    for _ in 0..exponent {
        result = mul(result, 10)?;
    }

    Ok(result)
}

pub fn q32_ratio(
    numerator: u128,
    denominator: u128,
) -> Result<u128> {
    require!(
        denominator > 0,
        AmmError::DivisionByZero
    );

    let integer = numerator / denominator;
    let remainder = numerator % denominator;

    let whole = mul(integer, Q32)?;
    let fraction = mul_div(
        remainder,
        Q32,
        denominator
    )?;

    add(whole, fraction)
}

pub fn q32_mul(
    a: u128,
    b: u128,
) -> Result<u128> {
    mul_div(a, b, Q32)
}

pub fn q32_div(
    a: u128,
    b: u128,
) -> Result<u128> {
    q32_ratio(a, b)
}

pub fn q32_pow(
    base: u128,
    mut exponent: u32,
) -> Result<u128> {
    let mut result = Q32;
    let mut factor = base;

    while exponent > 0 {
        if exponent & 1 == 1 {
            result = q32_mul(result, factor)?;
        }

        exponent >>= 1;

        if exponent > 0 {
            factor = q32_mul(factor, factor)?;
        }
    }

    Ok(result)
}

pub fn price_from_sqrt(
    sqrt_price_x32: u64,
) -> Result<u128> {
    require!(
        sqrt_price_x32 > 0,
        AmmError::InvalidSqrtPrice
    );

    q32_mul(
        sqrt_price_x32 as u128,
        sqrt_price_x32 as u128
    )
}

pub fn percentage_bps(
    numerator: u128,
    denominator: u128,
) -> Result<u64> {
    to_u64(mul_div(
        numerator,
        BPS,
        denominator
    )?)
}

pub fn deviation_bps(
    observed: u128,
    reference: u128,
) -> Result<u64> {
    require!(
        reference > 0,
        AmmError::InvalidOraclePrice
    );

    percentage_bps(
        abs_diff(observed, reference),
        reference
    )
}

pub fn apply_bps_floor(
    amount: u64,
    bps: u16,
) -> Result<u64> {
    to_u64(mul_div(
        amount as u128,
        bps as u128,
        BPS
    )?)
}

pub fn apply_bps_ceil(
    amount: u64,
    bps: u16,
) -> Result<u64> {
    to_u64(mul_div_ceil(
        amount as u128,
        bps as u128,
        BPS
    )?)
}

pub fn apply_signed_liquidity(
    liquidity: u64,
    delta: i64,
) -> Result<u64> {
    if delta >= 0 {
        add_u64(liquidity, delta as u64)
    } else {
        sub_u64(liquidity, delta.unsigned_abs())
    }
}

pub fn ewma(
    previous: u64,
    sample: u64,
    weight_bps: u16,
) -> Result<u64> {
    require!(
        weight_bps <= 10_000,
        AmmError::InvalidConfiguration
    );

    let old_weight = BPS - weight_bps as u128;

    let weighted_old = mul(
        previous as u128,
        old_weight
    )?;

    let weighted_new = mul(
        sample as u128,
        weight_bps as u128
    )?;

    to_u64(div(
        add(weighted_old, weighted_new)?,
        BPS
    )?)
}

// =========================================================
// Q64.64 FIXED-POINT ARITHMETIC
// New high-precision infrastructure for the advanced
// modules (market making, volatility, agents).
//
// Existing Q32 values are never silently reinterpreted
// as Q64.64; conversion is explicit.
// =========================================================

pub const Q64: u128 = 1u128 << 64;

pub fn q64_from_q32(value_x32: u128) -> Result<u128> {
    // x/2^32 -> x/2^64 is an exact left shift by 32.
    value_x32
        .checked_shl(32)
        .ok_or_else(|| error!(AmmError::MathOverflow))
}

pub fn q32_from_q64(value_x64: u128) -> Result<u128> {
    // Round toward the nearest Q32 value; ties round up.
    let integer = value_x64 >> 32;
    let fraction = value_x64 & 0xFFFF_FFFF;

    let rounded = if fraction >= 0x8000_0000 {
        integer.checked_add(1)
    } else {
        Some(integer)
    };

    let rounded = rounded
        .ok_or_else(|| error!(AmmError::MathOverflow))?;

    to_u64(rounded)
        .map(|v| v as u128)
}

pub fn q64_ratio(
    numerator: u128,
    denominator: u128,
) -> Result<u128> {
    require!(
        denominator > 0,
        AmmError::DivisionByZero
    );

    let integer = numerator / denominator;
    let remainder = numerator % denominator;

    let whole = mul(integer, Q64)?;
    let fraction = mul_div(
        remainder,
        Q64,
        denominator
    )?;

    add(whole, fraction)
}

pub fn q64_mul(
    a_x64: u128,
    b_x64: u128,
) -> Result<u128> {
    // a/2^64 * b/2^64 = a*b / 2^64, decomposed as
    // a = a_hi * 2^64 + a_lo so no intermediate exceeds
    // u128. Result rounds up on the dropped low half.
    let a_hi = a_x64 >> 64;
    let a_lo = a_x64 & u128::from(u64::MAX);

    let b_hi = b_x64 >> 64;
    let b_lo = b_x64 & u128::from(u64::MAX);

    if a_hi > 0 && b_hi > 0 {
        return err!(AmmError::MathOverflow);
    }

    let ll = mul(a_lo, b_lo)?;

    let cross = add(
        mul(a_hi, b_lo)?,
        mul(a_lo, b_hi)?
    )?;

    let ll_hi = ll >> 64;
    let ll_lo = ll & u128::from(u64::MAX);

    let result = add(mul(cross, Q64)?, ll_hi)?;

    // Conservative rounding on the dropped fraction.
    if ll_lo >= 0x8000_0000_0000_0000 {
        return add(result, 1);
    }

    Ok(result)
}

pub fn q64_div(
    a_x64: u128,
    b_x64: u128,
) -> Result<u128> {
    require!(
        b_x64 > 0,
        AmmError::DivisionByZero
    );

    // a/2^64 / (b/2^64) = a * 2^64 / b, computed as
    // (a/b) * 2^64 plus the remainder-scaled fraction.
    let integer = a_x64 / b_x64;
    let remainder = a_x64 % b_x64;

    let whole = mul(integer, Q64)?;

    if remainder == 0 {
        return Ok(whole);
    }

    // remainder * 2^64 may exceed u128 for very large b;
    // scale in two halves in that case.
    let scaled = if b_x64 <= (u128::MAX >> 64) {
        mul(remainder, Q64)? / b_x64
    } else {
        let hi = remainder >> 64;
        let lo = remainder & u128::from(u64::MAX);

        let partial_hi = mul(hi / b_x64, Q64)?;
        let partial_lo =
            mul(hi % b_x64, Q64)? / b_x64
            + mul(lo, Q64)? / b_x64;

        add(partial_hi, partial_lo)?
    };

    add(whole, scaled)
}

pub fn q64_sqrt(value_x64: u128) -> Result<u128> {
    if value_x64 == 0 {
        return Ok(0);
    }

    // sqrt(v / 2^128) * 2^64 = sqrt(v).
    Ok(sqrt(value_x64))
}

pub fn weighted_average(
    value_a: u128,
    weight_a: u128,
    value_b: u128,
    weight_b: u128,
) -> Result<u128> {
    let total_weight = add(weight_a, weight_b)?;

    require!(
        total_weight > 0,
        AmmError::DivisionByZero
    );

    let numerator = add(
        mul(value_a, weight_a)?,
        mul(value_b, weight_b)?
    )?;

    div(numerator, total_weight)
}

pub fn variance_bps(
    observations: &[u64],
) -> Result<u64> {
    require!(
        observations.len() >= 2,
        AmmError::InsufficientObservations
    );

    let count = observations.len() as u128;

    let mut sum: u128 = 0;

    for &observation in observations {
        sum = add(sum, observation as u128)?;
    }

    let mean = div(sum, count)?;

    let mut squared_deviation: u128 = 0;

    for &observation in observations {
        let deviation = abs_diff(
            observation as u128,
            mean
        );

        squared_deviation = add(
            squared_deviation,
            mul(deviation, deviation)?
        )?;
    }

    // Sample variance, in bps-squared units.
    to_u64(div(
        squared_deviation,
        count.checked_sub(1)
            .ok_or_else(|| error!(AmmError::DivisionByZero))?
    )?)
}

pub fn price_impact_bps(
    spot_price_x32: u128,
    execution_price_x32: u128,
) -> Result<u64> {
    deviation_bps(
        execution_price_x32,
        spot_price_x32
    )
}

pub fn spread_bps(
    best_ask_x32: u128,
    best_bid_x32: u128,
) -> Result<u64> {
    require!(
        best_ask_x32 >= best_bid_x32
            && best_bid_x32 > 0,
        AmmError::InvalidSpread
    );

    percentage_bps(
        sub(best_ask_x32, best_bid_x32)?,
        best_bid_x32
    )
}

pub fn mid_price(
    best_bid_x32: u128,
    best_ask_x32: u128,
) -> Result<u128> {
    require!(
        best_bid_x32 > 0
            && best_ask_x32 >= best_bid_x32,
        AmmError::InvalidSpread
    );

    div(
        add(best_bid_x32, best_ask_x32)?,
        2
    )
}

pub fn bound_u128(
    value: u128,
    minimum: u128,
    maximum: u128,
) -> Result<u128> {
    require!(
        minimum <= maximum,
        AmmError::InvalidConfiguration
    );

    Ok(value.max(minimum).min(maximum))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_square_root() {
        assert_eq!(sqrt(0), 0);
        assert_eq!(sqrt(1), 1);
        assert_eq!(sqrt(15), 3);
        assert_eq!(sqrt(16), 4);
        assert_eq!(sqrt(81), 9);
    }

    #[test]
    fn rounding() {
        assert_eq!(div_ceil(10, 3).unwrap(), 4);
        assert_eq!(div_ceil(9, 3).unwrap(), 3);
        assert_eq!(mul_div(5, 2, 3).unwrap(), 3);
        assert_eq!(mul_div_ceil(5, 2, 3).unwrap(), 4);
    }

    #[test]
    fn fixed_point_ratio() {
        assert_eq!(q32_ratio(1, 2).unwrap(), Q32 / 2);
        assert_eq!(q32_ratio(3, 2).unwrap(), Q32 + Q32 / 2);
    }

    #[test]
    fn overflow_rejected() {
        assert!(add(u128::MAX, 1).is_err());
        assert!(sub(0, 1).is_err());
        assert!(mul(u128::MAX, 2).is_err());
        assert!(div(1, 0).is_err());
    }

    #[test]
    fn q64_conversion_roundtrip() {
        let value_x32 = 3u128 * Q32 / 2;

        let value_x64 = q64_from_q32(value_x32).unwrap();

        assert_eq!(
            q32_from_q64(value_x64).unwrap(),
            value_x32
        );
    }

    #[test]
    fn q64_arithmetic_matches_q32() {
        let one = q64_from_q32(Q32).unwrap();
        let half = q64_from_q32(Q32 / 2).unwrap();

        let product = q64_mul(one, half).unwrap();

        assert_eq!(
            q32_from_q64(product).unwrap(),
            Q32 / 2
        );

        let quotient = q64_div(one, half).unwrap();

        assert_eq!(
            q32_from_q64(quotient).unwrap(),
            2 * Q32
        );
    }

    #[test]
    fn q64_sqrt_is_exact_for_squares() {
        let four = 4u128 * Q64;

        assert_eq!(q64_sqrt(four).unwrap(), 2 * Q64);
    }

    #[test]
    fn weighted_average() {
        assert_eq!(
            weighted_average(10, 1, 20, 3).unwrap(),
            17
        );

        assert!(
            weighted_average(10, 0, 20, 0).is_err()
        );
    }

    #[test]
    fn variance_of_constant_is_zero() {
        assert_eq!(
            variance_bps(&[100, 100, 100]).unwrap(),
            0
        );
    }

    #[test]
    fn spread_requires_ordering() {
        assert!(spread_bps(110, 100).is_ok());
        assert!(spread_bps(100, 110).is_err());
        assert!(spread_bps(110, 0).is_err());
    }
}
