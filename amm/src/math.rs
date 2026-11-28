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

/// Exact conversion; multiplication rejects discarded high bits.
pub fn q64_from_q32(value_x32: u128) -> Result<u128> {
    mul(value_x32, Q32)
}

/// Nearest Q32 value, ties upward; retain the full u128 output domain.
pub fn q32_from_q64(value_x64: u128) -> Result<u128> {
    let whole = value_x64 >> 32;
    if value_x64 & (Q32 - 1) >= Q32 / 2 {
        add(whole, 1)
    } else {
        Ok(whole)
    }
}

/// Floor(numerator * 2^64 / denominator), without a 192-bit temporary.
/// Each of 64 binary fractional steps keeps remainder < denominator.
pub fn q64_ratio(numerator: u128, denominator: u128) -> Result<u128> {
    require!(denominator != 0, AmmError::DivisionByZero);
    let whole = mul(numerator / denominator, Q64)?;
    let mut rem = numerator % denominator;
    let mut fraction = 0u128;
    for _ in 0..64 {
        fraction <<= 1;
        let complement = denominator - rem;
        if rem >= complement {
            rem -= complement;
            fraction |= 1;
        } else {
            rem += rem; // strictly below denominator, hence cannot overflow
        }
    }
    add(whole, fraction)
}

/// Floor(a*b/2^64) using four 64-bit limbs.
/// All terms are nonnegative; checked additions reject unrepresentable results.
pub fn q64_mul(a_x64: u128, b_x64: u128) -> Result<u128> {
    let mask = u64::MAX as u128;
    let (ah, al) = (a_x64 >> 64, a_x64 & mask);
    let (bh, bl) = (b_x64 >> 64, b_x64 & mask);
    let high = mul(mul(ah, bh)?, Q64)?;
    let cross_a = mul(ah, bl)?;
    let cross_b = mul(al, bh)?;
    let low = mul(al, bl)? >> 64;
    add(add(add(high, cross_a)?, cross_b)?, low)
}

pub fn q64_div(a_x64: u128, b_x64: u128) -> Result<u128> {
    q64_ratio(a_x64, b_x64)
}

/// Floor(sqrt(value_x64 * 2^64)), a 192-bit radicand.
/// Restoring base-4 square root: 96 fixed iterations; root fits 96 bits,
/// remainder fits 98 bits. The low 64 radicand bits are implicit zeros.
pub fn q64_sqrt(value_x64: u128) -> Result<u128> {
    let mut root = 0u128;
    let mut rem = 0u128;
    for i in (0u32..96).rev() {
        let pair = if i >= 32 { (value_x64 >> (2 * (i - 32))) & 3 } else { 0 };
        rem = (rem << 2) | pair;
        let trial = (root << 2) | 1;
        root <<= 1;
        if rem >= trial {
            rem -= trial;
            root |= 1;
        }
    }
    Ok(root)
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

#[cfg(test)]
mod q64_regressions {
    use super::*;
    #[test]
    fn multiplication_identity_and_overflow() {
        assert_eq!(q64_mul(Q64, Q64).unwrap(), Q64);
        assert_eq!(q64_mul(3*Q64/2, 3*Q64/2).unwrap(), 9*Q64/4);
        assert_eq!(q64_mul(u128::MAX, Q64).unwrap(), u128::MAX);
        assert!(q64_mul(u128::MAX, 2*Q64).is_err());
        assert_eq!(q64_mul(1, 1).unwrap(), 0);
    }
    #[test]
    fn large_denominator_and_conversion() {
        assert_eq!(q64_div(Q64, 2*Q64).unwrap(), Q64/2);
        assert_eq!(q64_ratio(u128::MAX-1, u128::MAX).unwrap(), Q64-1);
        assert_eq!(q64_div(u128::MAX, u128::MAX).unwrap(), Q64);
        assert!(q64_div(u128::MAX, 1).is_err());
        assert!(q64_div(1, 0).is_err());
        assert!(q64_from_q32((u128::MAX >> 32)+1).is_err());
        assert_eq!(q32_from_q64(u128::MAX).unwrap(), 1u128 << 96);
    }
    #[test]
    fn scaled_sqrt_boundaries() {
        assert_eq!(q64_sqrt(0).unwrap(), 0);
        assert_eq!(q64_sqrt(1).unwrap(), 1u128 << 32);
        assert_eq!(q64_sqrt(Q64).unwrap(), Q64);
        assert_eq!(q64_sqrt(Q64/4).unwrap(), Q64/2);
        assert_eq!(q64_sqrt(u128::MAX).unwrap(), (1u128 << 96)-1);
    }
}
