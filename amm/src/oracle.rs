
use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::math;

use crate::state::{
    Observation,
    OracleSnapshot,
    PoolConfig,
    Q32,
    BPS,
};

pub const TWAP_WINDOW: i64 = 60;

const PYTH_RECEIVER: &str =
    "rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ";

const PRICE_UPDATE_DISCRIMINATOR: [u8; 8] =
    [34, 241, 35, 99, 157, 126, 244, 205];

#[derive(Clone, Copy, Debug)]
pub struct VerifiedPrice {
    pub price: i64,
    pub confidence: u64,
    pub exponent: i32,
    pub publish_time: i64,
}

fn read_bytes<const N: usize>(
    data: &[u8],
    offset: usize,
) -> Result<[u8; N]> {
    let end = offset
        .checked_add(N)
        .ok_or_else(|| error!(AmmError::InvalidOracle))?;

    let bytes = data
        .get(offset..end)
        .ok_or_else(|| error!(AmmError::InvalidOracle))?;

    bytes.try_into()
        .map_err(|_| error!(AmmError::InvalidOracle))
}

pub fn verify_price(
    account: &AccountInfo,
    expected_feed: &[u8; 32],
    now: i64,
    max_age: u64,
    max_confidence_bps: u16,
) -> Result<VerifiedPrice> {
    let receiver = PYTH_RECEIVER
        .parse::<Pubkey>()
        .map_err(|_| error!(AmmError::InvalidOracle))?;

    require_keys_eq!(
        *account.owner,
        receiver,
        AmmError::InvalidOracle
    );

    let data = account.try_borrow_data()?;

    // PriceUpdateV2 with Full verification occupies
    // at least 133 serialized bytes.
    require!(
        data.len() >= 133,
        AmmError::InvalidOracle
    );

    require!(
        read_bytes::<8>(&data, 0)?
            == PRICE_UPDATE_DISCRIMINATOR,
        AmmError::InvalidOracle
    );

    // 8-byte discriminator + 32-byte write authority.
    // VerificationLevel::Full is Borsh variant 1.
    require!(
        data[40] == 1,
        AmmError::OracleUnverified
    );

    let feed_id = read_bytes::<32>(
        &data,
        41
    )?;

    require!(
        &feed_id == expected_feed,
        AmmError::InvalidFeed
    );

    let price = i64::from_le_bytes(
        read_bytes::<8>(&data, 73)?
    );

    let confidence = u64::from_le_bytes(
        read_bytes::<8>(&data, 81)?
    );

    let exponent = i32::from_le_bytes(
        read_bytes::<4>(&data, 89)?
    );

    let publish_time = i64::from_le_bytes(
        read_bytes::<8>(&data, 93)?
    );

    require!(
        price > 0,
        AmmError::InvalidOraclePrice
    );

    require!(
        (-18..=18).contains(&exponent),
        AmmError::InvalidOraclePrice
    );

    validate_timestamp(
        publish_time,
        now,
        max_age
    )?;

    let confidence_bps = math::percentage_bps(
        confidence as u128,
        price as u128
    )?;

    require!(
        confidence_bps <= max_confidence_bps as u64,
        AmmError::OracleConfidence
    );

    Ok(VerifiedPrice {
        price,
        confidence,
        exponent,
        publish_time,
    })
}

pub fn validate_timestamp(
    publish_time: i64,
    now: i64,
    max_age: u64,
) -> Result<()> {
    require!(
        publish_time > 0 && publish_time <= now,
        AmmError::InvalidTimestamp
    );

    let elapsed = now
        .checked_sub(publish_time)
        .ok_or_else(|| error!(AmmError::InvalidTimestamp))?;

    require!(
        elapsed as u64 <= max_age,
        AmmError::StaleOracle
    );

    Ok(())
}

pub fn cross_price(
    price_a: VerifiedPrice,
    price_b: VerifiedPrice,
) -> Result<u128> {
    require!(
        price_a.price > 0 && price_b.price > 0,
        AmmError::InvalidOraclePrice
    );

    let exponent_delta = price_a.exponent
        .checked_sub(price_b.exponent)
        .ok_or_else(|| error!(AmmError::MathOverflow))?;

    let mut numerator = price_a.price as u128;
    let mut denominator = price_b.price as u128;

    if exponent_delta >= 0 {
        numerator = math::mul(
            numerator,
            math::pow10(exponent_delta as u32)?
        )?;
    } else {
        denominator = math::mul(
            denominator,
            math::pow10(exponent_delta.unsigned_abs())?
        )?;
    }

    let result = math::q32_ratio(
        numerator,
        denominator
    )?;

    require!(
        result > 0,
        AmmError::InvalidOraclePrice
    );

    Ok(result)
}

pub fn update_snapshot(
    current: &mut OracleSnapshot,
    config: &PoolConfig,
    account_a: &AccountInfo,
    account_b: &AccountInfo,
    now: i64,
) -> Result<()> {
    require!(
        config.oracle_enabled,
        AmmError::InvalidConfiguration
    );

    let a = verify_price(
        account_a,
        &config.oracle_feed_a,
        now,
        config.max_oracle_age,
        config.max_confidence_bps
    )?;

    let b = verify_price(
        account_b,
        &config.oracle_feed_b,
        now,
        config.max_oracle_age,
        config.max_confidence_bps
    )?;

    require!(
        a.publish_time >= current.publish_time_a
            && b.publish_time >= current.publish_time_b,
        AmmError::OracleReplay
    );

    let confidence_a = math::percentage_bps(
        a.confidence as u128,
        a.price as u128
    )?;

    let confidence_b = math::percentage_bps(
        b.confidence as u128,
        b.price as u128
    )?;

    let combined = math::add_u64(
        confidence_a,
        confidence_b
    )?;

    require!(
        combined <= config.max_confidence_bps as u64,
        AmmError::OracleConfidence
    );

    current.price_x32 = cross_price(a, b)?;
    current.publish_time_a = a.publish_time;
    current.publish_time_b = b.publish_time;
    current.confidence_bps = combined;

    Ok(())
}

pub fn validate_snapshot(
    snapshot: &OracleSnapshot,
    config: &PoolConfig,
    now: i64,
) -> Result<()> {
    if !config.oracle_enabled {
        return Ok(());
    }

    require!(
        snapshot.price_x32 > 0,
        AmmError::InvalidOraclePrice
    );

    validate_timestamp(
        snapshot.publish_time_a,
        now,
        config.max_oracle_age
    )?;

    validate_timestamp(
        snapshot.publish_time_b,
        now,
        config.max_oracle_age
    )?;

    require!(
        snapshot.confidence_bps
            <= config.max_confidence_bps as u64,
        AmmError::OracleConfidence
    );

    Ok(())
}

pub fn record_observation(
    observation: &mut Observation,
    new_price_x32: u128,
    now: i64,
) -> Result<()> {
    require!(
        now > 0,
        AmmError::InvalidTimestamp
    );

    if new_price_x32 == 0 {
        *observation = Observation::default();
        return Ok(());
    }

    if observation.last_timestamp == 0
        || observation.last_price_x32 == 0
    {
        observation.last_timestamp = now;
        observation.last_price_x32 = new_price_x32;
        observation.checkpoint_timestamp = now;
        observation.observation_count = 1;

        return Ok(());
    }

    require!(
        now >= observation.last_timestamp,
        AmmError::InvalidTimestamp
    );

    let elapsed = (
        now - observation.last_timestamp
    ) as u128;

    let accumulated = math::mul(
        observation.last_price_x32,
        elapsed
    )?;

    observation.cumulative_price = math::add(
        observation.cumulative_price,
        accumulated
    )?;

    let window_elapsed = now
        .checked_sub(observation.checkpoint_timestamp)
        .ok_or_else(|| error!(AmmError::InvalidTimestamp))?;

    if window_elapsed >= TWAP_WINDOW {
        let cumulative_delta = math::sub(
            observation.cumulative_price,
            observation.checkpoint_cumulative
        )?;

        observation.twap_x32 = math::div(
            cumulative_delta,
            window_elapsed as u128
        )?;

        observation.twap_timestamp = now;

        observation.checkpoint_timestamp = now;
        observation.checkpoint_cumulative =
            observation.cumulative_price;
    }

    let movement = math::mul_div(
        math::abs_diff(
            new_price_x32,
            observation.last_price_x32
        ),
        BPS,
        observation.last_price_x32
    )?.min(10_000) as u64;

    observation.volatility_bps = math::ewma(
        observation.volatility_bps,
        movement,
        1_500
    )?;

    observation.last_price_x32 = new_price_x32;
    observation.last_timestamp = now;

    observation.observation_count = math::add_u64(
        observation.observation_count,
        1
    )?;

    Ok(())
}

pub fn stablecoin_deviation(
    price_x32: u128,
) -> Result<u64> {
    math::deviation_bps(
        price_x32,
        Q32
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cross_price_normalization() {
        let a = VerifiedPrice {
            price: 150_000_000,
            confidence: 100,
            exponent: -6,
            publish_time: 100,
        };

        let b = VerifiedPrice {
            price: 100_000_000,
            confidence: 100,
            exponent: -8,
            publish_time: 100,
        };

        assert_eq!(
            cross_price(a, b).unwrap(),
            150 * Q32
        );
    }

    #[test]
    fn stale_price_rejected() {
        assert!(
            validate_timestamp(100, 200, 30).is_err()
        );

        assert!(
            validate_timestamp(190, 200, 30).is_ok()
        );
    }

    #[test]
    fn twap_accumulates_previous_price() {
        let mut observation = Observation::default();

        record_observation(
            &mut observation,
            Q32,
            100
        ).unwrap();

        record_observation(
            &mut observation,
            2 * Q32,
            160
        ).unwrap();

        assert_eq!(
            observation.twap_x32,
            Q32
        );
    }
}
