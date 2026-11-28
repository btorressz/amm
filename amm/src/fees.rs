
use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::math;
use crate::state::{Pool, BPS, Q32, MAX_FEE_BPS};

#[derive(Clone, Copy, Debug, Default)]
pub struct FeeBreakdown {
    pub gross_input: u64,
    pub net_input: u64,
    pub total_fee: u64,
    pub protocol_fee: u64,
    pub lp_fee: u64,
}

pub fn calculate(
    amount: u64,
    fee_bps: u16,
    protocol_share_bps: u16,
) -> Result<FeeBreakdown> {
    require!(
        fee_bps <= MAX_FEE_BPS
            && protocol_share_bps <= 10_000,
        AmmError::InvalidFee
    );

    let total_fee = math::apply_bps_ceil(
        amount,
        fee_bps
    )?;

    let protocol_fee = math::apply_bps_floor(
        total_fee,
        protocol_share_bps
    )?;

    let lp_fee = math::sub_u64(
        total_fee,
        protocol_fee
    )?;

    let net_input = math::sub_u64(
        amount,
        total_fee
    )?;

    Ok(FeeBreakdown {
        gross_input: amount,
        net_input,
        total_fee,
        protocol_fee,
        lp_fee,
    })
}

pub fn gross_for_net(
    net_amount: u64,
    fee_bps: u16,
) -> Result<u64> {
    require!(
        fee_bps <= MAX_FEE_BPS,
        AmmError::InvalidFee
    );

    let denominator = BPS - fee_bps as u128;

    math::to_u64(
        math::mul_div_ceil(
            net_amount as u128,
            BPS,
            denominator
        )?
    )
}

pub fn accrue_protocol(
    pool: &mut Pool,
    a_to_b: bool,
    amount: u64,
) -> Result<()> {
    if a_to_b {
        pool.protocol_fees_a = math::add_u64(
            pool.protocol_fees_a,
            amount
        )?;
    } else {
        pool.protocol_fees_b = math::add_u64(
            pool.protocol_fees_b,
            amount
        )?;
    }

    Ok(())
}

pub fn accrue_concentrated(
    pool: &mut Pool,
    a_to_b: bool,
    fee: FeeBreakdown,
) -> Result<()> {
    require!(
        pool.active_liquidity > 0,
        AmmError::InsufficientLiquidity
    );

    accrue_protocol(
        pool,
        a_to_b,
        fee.protocol_fee
    )?;

    let growth = math::mul_div(
        fee.lp_fee as u128,
        Q32,
        pool.active_liquidity as u128
    )?;

    if a_to_b {
        pool.position_fees_a = math::add_u64(
            pool.position_fees_a,
            fee.lp_fee
        )?;

        pool.fee_growth_a_x32 = math::add(
            pool.fee_growth_a_x32,
            growth
        )?;
    } else {
        pool.position_fees_b = math::add_u64(
            pool.position_fees_b,
            fee.lp_fee
        )?;

        pool.fee_growth_b_x32 = math::add(
            pool.fee_growth_b_x32,
            growth
        )?;
    }

    Ok(())
}

pub fn position_fee_delta(
    liquidity: u64,
    current_growth: u128,
    previous_growth: u128,
) -> Result<u64> {
    let delta = math::sub(
        current_growth,
        previous_growth
    )?;

    math::to_u64(
        math::mul_div(
            liquidity as u128,
            delta,
            Q32
        )?
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fee_breakdown_is_balanced() {
        let fees = calculate(
            100_000,
            30,
            2_000
        ).unwrap();

        assert_eq!(fees.total_fee, 300);
        assert_eq!(fees.protocol_fee, 60);
        assert_eq!(fees.lp_fee, 240);
        assert_eq!(fees.net_input, 99_700);

        assert_eq!(
            fees.net_input
                + fees.protocol_fee
                + fees.lp_fee,
            fees.gross_input
        );
    }

    #[test]
    fn gross_input_roundtrip() {
        let gross = gross_for_net(
            100_000,
            30
        ).unwrap();

        let fee = calculate(
            gross,
            30,
            2_000
        ).unwrap();

        assert_eq!(fee.net_input, 100_000);
    }
}
