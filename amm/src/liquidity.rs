
use anchor_lang::prelude::*;

use anchor_spl::token::{
    self,
    TransferChecked,
    MintTo,
    Burn,
};

use crate::errors::AmmError;

use crate::{
    constant_product,
    stable_swap,
    concentrated_liquidity,
    math,
    fees,
    risk,
};

use crate::state::{
    Pool,
    PoolType,
    TickBook,
    MAX_RESERVE,
    MAX_LIQUIDITY,
    MIN_INITIAL_SHARES,
};

#[derive(Clone, Copy, Debug, Default)]
pub struct LiquidityQuote {
    pub amount_a: u64,
    pub amount_b: u64,
    pub shares: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SwapQuote {
    pub gross_input: u64,
    pub net_input: u64,
    pub amount_out: u64,
    pub total_fee: u64,
    pub protocol_fee: u64,
    pub lp_fee: u64,
}

pub fn pool_spot_price(pool: &Pool) -> Result<u128> {
    if pool.is_concentrated() {
        if pool.active_liquidity == 0 {
            return Ok(0);
        }

        return math::price_from_sqrt(
            pool.sqrt_price_x32
        );
    }

    if pool.reserve_a == 0 || pool.reserve_b == 0 {
        return Ok(0);
    }

    match pool.config.pool_type {
        PoolType::ConstantProduct
        | PoolType::Adaptive => {
            constant_product::spot_price(
                pool.reserve_a,
                pool.reserve_b
            )
        }

        PoolType::StableSwap => {
            stable_swap::spot_price(
                pool.reserve_a,
                pool.reserve_b,
                pool.config.amplification
            )
        }

        PoolType::ConcentratedLiquidity => {
            err!(AmmError::UnsupportedPoolType)
        }
    }
}

pub fn quote_add_liquidity(
    pool: &Pool,
    maximum_a: u64,
    maximum_b: u64,
) -> Result<LiquidityQuote> {
    require!(
        !pool.is_concentrated(),
        AmmError::UnsupportedPoolType
    );

    risk::validate_amount(maximum_a)?;
    risk::validate_amount(maximum_b)?;

    if pool.lp_supply == 0 {
        require!(
            pool.reserve_a == 0
                && pool.reserve_b == 0,
            AmmError::InvariantViolation
        );

        let shares =
            constant_product::initial_liquidity(
                maximum_a,
                maximum_b
            )?;

        require!(
            shares >= MIN_INITIAL_SHARES,
            AmmError::InsufficientShares
        );

        return Ok(LiquidityQuote {
            amount_a: maximum_a,
            amount_b: maximum_b,
            shares,
        });
    }

    require!(
        pool.reserve_a > 0
            && pool.reserve_b > 0,
        AmmError::InsufficientLiquidity
    );

    let shares_a = math::mul_div(
        maximum_a as u128,
        pool.lp_supply as u128,
        pool.reserve_a as u128
    )?;

    let shares_b = math::mul_div(
        maximum_b as u128,
        pool.lp_supply as u128,
        pool.reserve_b as u128
    )?;

    let shares = math::to_u64(
        shares_a.min(shares_b)
    )?;

    require!(
        shares > 0,
        AmmError::InsufficientShares
    );

    let amount_a = math::to_u64(
        math::mul_div_ceil(
            shares as u128,
            pool.reserve_a as u128,
            pool.lp_supply as u128
        )?
    )?;

    let amount_b = math::to_u64(
        math::mul_div_ceil(
            shares as u128,
            pool.reserve_b as u128,
            pool.lp_supply as u128
        )?
    )?;

    require!(
        amount_a <= maximum_a
            && amount_b <= maximum_b,
        AmmError::SlippageExceeded
    );

    Ok(LiquidityQuote {
        amount_a,
        amount_b,
        shares,
    })
}

pub fn add_liquidity(
    pool: &mut Pool,
    maximum_a: u64,
    maximum_b: u64,
    minimum_shares: u64,
) -> Result<LiquidityQuote> {
    risk::ensure_active(pool)?;

    let quote = quote_add_liquidity(
        pool,
        maximum_a,
        maximum_b
    )?;

    require!(
        quote.shares >= minimum_shares,
        AmmError::SlippageExceeded
    );

    pool.reserve_a = math::add_u64(
        pool.reserve_a,
        quote.amount_a
    )?;

    pool.reserve_b = math::add_u64(
        pool.reserve_b,
        quote.amount_b
    )?;

    pool.lp_supply = math::add_u64(
        pool.lp_supply,
        quote.shares
    )?;

    require!(
        pool.lp_supply <= MAX_LIQUIDITY,
        AmmError::LiquidityLimit
    );

    risk::validate_pool_accounting(pool)?;

    if pool.config.pool_type.is_stable() {
        let _ = stable_swap::invariant(
            pool.reserve_a,
            pool.reserve_b,
            pool.config.amplification
        )?;
    }

    Ok(quote)
}

pub fn quote_remove_liquidity(
    pool: &Pool,
    shares: u64,
) -> Result<LiquidityQuote> {
    require!(
        !pool.is_concentrated(),
        AmmError::UnsupportedPoolType
    );

    require!(
        shares > 0
            && shares <= pool.lp_supply,
        AmmError::InsufficientShares
    );

    let amount_a = math::to_u64(
        math::mul_div(
            shares as u128,
            pool.reserve_a as u128,
            pool.lp_supply as u128
        )?
    )?;

    let amount_b = math::to_u64(
        math::mul_div(
            shares as u128,
            pool.reserve_b as u128,
            pool.lp_supply as u128
        )?
    )?;

    Ok(LiquidityQuote {
        amount_a,
        amount_b,
        shares,
    })
}

pub fn remove_liquidity(
    pool: &mut Pool,
    shares: u64,
    minimum_a: u64,
    minimum_b: u64,
) -> Result<LiquidityQuote> {
    let quote = quote_remove_liquidity(
        pool,
        shares
    )?;

    require!(
        quote.amount_a >= minimum_a
            && quote.amount_b >= minimum_b,
        AmmError::SlippageExceeded
    );

    pool.reserve_a = math::sub_u64(
        pool.reserve_a,
        quote.amount_a
    )?;

    pool.reserve_b = math::sub_u64(
        pool.reserve_b,
        quote.amount_b
    )?;

    pool.lp_supply = math::sub_u64(
        pool.lp_supply,
        shares
    )?;

    if pool.lp_supply == 0 {
        require!(
            pool.reserve_a == 0
                && pool.reserve_b == 0,
            AmmError::InvariantViolation
        );
    }

    risk::validate_pool_accounting(pool)?;

    Ok(quote)
}

pub fn quote_fungible_swap(
    pool: &Pool,
    amount_in: u64,
    a_to_b: bool,
    fee_bps: u16,
) -> Result<SwapQuote> {
    require!(
        !pool.is_concentrated(),
        AmmError::UnsupportedPoolType
    );

    risk::validate_amount(amount_in)?;

    let fee = fees::calculate(
        amount_in,
        fee_bps,
        pool.config.protocol_fee_share_bps
    )?;

    require!(
        fee.net_input > 0,
        AmmError::InvalidAmount
    );

    let (reserve_in, reserve_out) = if a_to_b {
        (pool.reserve_a, pool.reserve_b)
    } else {
        (pool.reserve_b, pool.reserve_a)
    };

    let amount_out = match pool.config.pool_type {
        PoolType::ConstantProduct
        | PoolType::Adaptive => {
            constant_product::quote_exact_input(
                reserve_in,
                reserve_out,
                fee.net_input
            )?.amount_out
        }

        PoolType::StableSwap => {
            stable_swap::quote_exact_input(
                reserve_in,
                reserve_out,
                fee.net_input,
                pool.config.amplification
            )?
        }

        PoolType::ConcentratedLiquidity => {
            return err!(
                AmmError::UnsupportedPoolType
            );
        }
    };

    Ok(SwapQuote {
        gross_input: amount_in,
        net_input: fee.net_input,
        amount_out,

        total_fee: fee.total_fee,
        protocol_fee: fee.protocol_fee,
        lp_fee: fee.lp_fee,
    })
}

pub fn execute_fungible_swap(
    pool: &mut Pool,
    amount_in: u64,
    a_to_b: bool,
    fee_bps: u16,
) -> Result<SwapQuote> {
    let before_a = pool.reserve_a;
    let before_b = pool.reserve_b;

    let quote = quote_fungible_swap(
        pool,
        amount_in,
        a_to_b,
        fee_bps
    )?;

    // Fungible LP fees compound into pool reserves.
    // Protocol fees remain separately accounted.
    let reserve_credit = math::add_u64(
        quote.net_input,
        quote.lp_fee
    )?;

    if a_to_b {
        pool.reserve_a = math::add_u64(
            pool.reserve_a,
            reserve_credit
        )?;

        pool.reserve_b = math::sub_u64(
            pool.reserve_b,
            quote.amount_out
        )?;
    } else {
        pool.reserve_b = math::add_u64(
            pool.reserve_b,
            reserve_credit
        )?;

        pool.reserve_a = math::sub_u64(
            pool.reserve_a,
            quote.amount_out
        )?;
    }

    fees::accrue_protocol(
        pool,
        a_to_b,
        quote.protocol_fee
    )?;

    match pool.config.pool_type {
        PoolType::ConstantProduct
        | PoolType::Adaptive => {
            constant_product::verify_invariant(
                before_a,
                before_b,
                pool.reserve_a,
                pool.reserve_b
            )?;
        }

        PoolType::StableSwap => {
            stable_swap::verify_invariant(
                before_a,
                before_b,
                pool.reserve_a,
                pool.reserve_b,
                pool.config.amplification
            )?;
        }

        _ => {
            return err!(
                AmmError::UnsupportedPoolType
            );
        }
    }

    risk::validate_pool_accounting(pool)?;

    Ok(quote)
}

pub fn execute_swap(
    pool: &mut Pool,
    book: &mut TickBook,
    amount_in: u64,
    a_to_b: bool,
    fee_bps: u16,
    sqrt_price_limit_x32: u64,
) -> Result<SwapQuote> {
    if pool.is_concentrated() {
        let result =
            concentrated_liquidity::swap_exact_input(
                pool,
                book,
                amount_in,
                a_to_b,
                fee_bps,
                sqrt_price_limit_x32
            )?;

        return Ok(SwapQuote {
            gross_input: amount_in,

            net_input: math::sub_u64(
                amount_in,
                result.total_fee
            )?,

            amount_out: result.amount_out,

            total_fee: result.total_fee,
            protocol_fee: result.protocol_fee,
            lp_fee: result.lp_fee,
        });
    }

    execute_fungible_swap(
        pool,
        amount_in,
        a_to_b,
        fee_bps
    )
}

pub fn collect_protocol_fees(
    pool: &mut Pool,
    amount_a: u64,
    amount_b: u64,
) -> Result<()> {
    require!(
        amount_a <= pool.protocol_fees_a
            && amount_b <= pool.protocol_fees_b,
        AmmError::InvalidAmount
    );

    pool.protocol_fees_a = math::sub_u64(
        pool.protocol_fees_a,
        amount_a
    )?;

    pool.protocol_fees_b = math::sub_u64(
        pool.protocol_fees_b,
        amount_b
    )?;

    Ok(())
}

pub fn transfer_tokens<'info>(
    token_program: Pubkey,
    source: AccountInfo<'info>,
    destination: AccountInfo<'info>,
    mint: AccountInfo<'info>,
    authority: AccountInfo<'info>,
    decimals: u8,
    amount: u64,
) -> Result<()> {
    if amount == 0 {
        return Ok(());
    }

    let accounts = TransferChecked {
        from: source,
        mint,
        to: destination,
        authority,
    };

    token::transfer_checked(
        CpiContext::new(
            token_program,
            accounts
        ),
        amount,
        decimals
    )
}

pub fn transfer_from_vault<'info>(
    token_program: Pubkey,
    source: AccountInfo<'info>,
    destination: AccountInfo<'info>,
    mint: AccountInfo<'info>,
    pool_authority: AccountInfo<'info>,
    signer_seeds: &[&[&[u8]]],
    decimals: u8,
    amount: u64,
) -> Result<()> {
    if amount == 0 {
        return Ok(());
    }

    let accounts = TransferChecked {
        from: source,
        mint,
        to: destination,
        authority: pool_authority,
    };

    token::transfer_checked(
        CpiContext::new_with_signer(
            token_program,
            accounts,
            signer_seeds
        ),
        amount,
        decimals
    )
}

pub fn mint_lp_tokens<'info>(
    token_program: Pubkey,
    lp_mint: AccountInfo<'info>,
    recipient: AccountInfo<'info>,
    authority: AccountInfo<'info>,
    signer_seeds: &[&[&[u8]]],
    amount: u64,
) -> Result<()> {
    require!(
        amount > 0,
        AmmError::InvalidAmount
    );

    let accounts = MintTo {
        mint: lp_mint,
        to: recipient,
        authority,
    };

    token::mint_to(
        CpiContext::new_with_signer(
            token_program,
            accounts,
            signer_seeds
        ),
        amount
    )
}

pub fn burn_lp_tokens<'info>(
    token_program: Pubkey,
    lp_mint: AccountInfo<'info>,
    source: AccountInfo<'info>,
    authority: AccountInfo<'info>,
    amount: u64,
) -> Result<()> {
    require!(
        amount > 0,
        AmmError::InvalidAmount
    );

    let accounts = Burn {
        mint: lp_mint,
        from: source,
        authority,
    };

    token::burn(
        CpiContext::new(
            token_program,
            accounts
        ),
        amount
    )
}

pub fn validate_lp_supply(
    tracked_supply: u64,
    actual_supply: u64,
) -> Result<()> {
    // External token burns must not create an
    // unearned claim on the pool's reserves.
    require!(
        actual_supply <= tracked_supply,
        AmmError::InvariantViolation
    );

    Ok(())
}

/// Reconcile external SPL burns before pricing deposits or withdrawals.
/// Remaining LPs own all accounted reserves pro rata. If every share is
/// burned, preserve orphaned reserves and pause; do not grant them to a
/// new depositor or administrator. A separate recovery design is required.
pub fn reconcile_lp_supply(pool: &mut Pool, actual_supply: u64) -> Result<()> {
    require!(!pool.is_concentrated(), AmmError::UnsupportedPoolType);
    validate_lp_supply(pool.lp_supply, actual_supply)?;
    pool.lp_supply = actual_supply;
    if actual_supply == 0 && (pool.reserve_a != 0 || pool.reserve_b != 0) {
        pool.paused = true;
    }
    Ok(())
}

pub fn validate_pool_limits(pool: &Pool) -> Result<()> {
    require!(
        pool.reserve_a <= MAX_RESERVE
            && pool.reserve_b <= MAX_RESERVE,
        AmmError::AmountTooLarge
    );

    risk::validate_pool_accounting(pool)
}

#[cfg(test)]
mod lp_burn_regressions {
    use super::*;
    #[test]
    fn remaining_shares_retain_pro_rata_claim() {
        let mut pool = Pool::test_fixture();
        reconcile_lp_supply(&mut pool, 500_000).unwrap();
        let quote = quote_remove_liquidity(&pool, 500_000).unwrap();
        assert_eq!((quote.amount_a, quote.amount_b),(1_000_000,1_000_000));
        assert!(reconcile_lp_supply(&mut pool, 500_001).is_err());
    }
    #[test]
    fn all_burned_reserves_are_not_reassigned() {
        let mut pool = Pool::test_fixture();
        reconcile_lp_supply(&mut pool, 0).unwrap();
        assert!(pool.paused);
        assert_eq!(pool.reserve_a,1_000_000);
        assert!(add_liquidity(&mut pool, 1000,1000,1).is_err());
    }
}
