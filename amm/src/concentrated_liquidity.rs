
use anchor_lang::prelude::*;

use crate::errors::AmmError;
use crate::{fees, math, risk};

use crate::state::{
    Pool,
    Position,
    Tick,
    TickBook,
    Q32,
    MIN_TICK,
    MAX_TICK,
    TICK_SPACING,
    MAX_TICKS,
    MAX_LIQUIDITY,
};

const SQRT_TICK_BASE_X32: u128 = 4_295_182_039;
const MAX_CROSSINGS: usize = MAX_TICKS;

#[derive(Clone, Copy, Debug, Default)]
pub struct TokenAmounts {
    pub amount_a: u64,
    pub amount_b: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ConcentratedSwap {
    pub amount_in: u64,
    pub amount_out: u64,

    pub total_fee: u64,
    pub protocol_fee: u64,
    pub lp_fee: u64,

    pub sqrt_price_after_x32: u64,
    pub tick_after: i32,

    pub crossings: u16,
}

pub fn validate_tick(tick: i32) -> Result<()> {
    require!(
        (MIN_TICK..=MAX_TICK).contains(&tick),
        AmmError::InvalidTick
    );

    require!(
        tick % TICK_SPACING == 0,
        AmmError::InvalidTick
    );

    Ok(())
}

pub fn validate_range(
    lower_tick: i32,
    upper_tick: i32,
) -> Result<()> {
    validate_tick(lower_tick)?;
    validate_tick(upper_tick)?;

    require!(
        lower_tick < upper_tick,
        AmmError::InvalidTickRange
    );

    Ok(())
}

pub fn sqrt_price_at_tick(tick: i32) -> Result<u64> {
    require!(
        (MIN_TICK..=MAX_TICK).contains(&tick),
        AmmError::InvalidTick
    );

    let power = math::q32_pow(
        SQRT_TICK_BASE_X32,
        tick.unsigned_abs()
    )?;

    let result = if tick < 0 {
        math::q32_div(Q32, power)?
    } else {
        power
    };

    math::to_u64(result)
}

pub fn tick_at_sqrt_price(
    sqrt_price_x32: u64,
) -> Result<i32> {
    let minimum = sqrt_price_at_tick(MIN_TICK)?;
    let maximum = sqrt_price_at_tick(MAX_TICK)?;

    require!(
        sqrt_price_x32 >= minimum
            && sqrt_price_x32 <= maximum,
        AmmError::InvalidSqrtPrice
    );

    let mut low = MIN_TICK;
    let mut high = MAX_TICK;

    while low < high {
        let middle = low + (high - low + 1) / 2;

        let price = sqrt_price_at_tick(middle)?;

        if price <= sqrt_price_x32 {
            low = middle;
        } else {
            high = middle - 1;
        }
    }

    Ok(low)
}

pub fn amount_a_delta(
    liquidity: u64,
    sqrt_a_x32: u64,
    sqrt_b_x32: u64,
    round_up: bool,
) -> Result<u64> {
    let low = sqrt_a_x32.min(sqrt_b_x32) as u128;
    let high = sqrt_a_x32.max(sqrt_b_x32) as u128;

    require!(
        low > 0,
        AmmError::InvalidSqrtPrice
    );

    let difference = math::sub(high, low)?;

    let numerator = math::mul(
        math::mul(
            liquidity as u128,
            difference
        )?,
        Q32
    )?;

    let denominator = math::mul(low, high)?;

    let amount = if round_up {
        math::div_ceil(
            numerator,
            denominator
        )?
    } else {
        math::div(
            numerator,
            denominator
        )?
    };

    math::to_u64(amount)
}

pub fn amount_b_delta(
    liquidity: u64,
    sqrt_a_x32: u64,
    sqrt_b_x32: u64,
    round_up: bool,
) -> Result<u64> {
    let difference = (
        sqrt_a_x32.abs_diff(sqrt_b_x32)
    ) as u128;

    let amount = if round_up {
        math::mul_div_ceil(
            liquidity as u128,
            difference,
            Q32
        )?
    } else {
        math::mul_div(
            liquidity as u128,
            difference,
            Q32
        )?
    };

    math::to_u64(amount)
}

pub fn position_token_amounts(
    current_sqrt: u64,
    lower_tick: i32,
    upper_tick: i32,
    liquidity: u64,
    round_up: bool,
) -> Result<TokenAmounts> {
    validate_range(
        lower_tick,
        upper_tick
    )?;

    require!(
        liquidity <= MAX_LIQUIDITY,
        AmmError::LiquidityLimit
    );

    let lower = sqrt_price_at_tick(lower_tick)?;
    let upper = sqrt_price_at_tick(upper_tick)?;

    if current_sqrt <= lower {
        return Ok(TokenAmounts {
            amount_a: amount_a_delta(
                liquidity,
                lower,
                upper,
                round_up
            )?,
            amount_b: 0,
        });
    }

    if current_sqrt >= upper {
        return Ok(TokenAmounts {
            amount_a: 0,
            amount_b: amount_b_delta(
                liquidity,
                lower,
                upper,
                round_up
            )?,
        });
    }

    Ok(TokenAmounts {
        amount_a: amount_a_delta(
            liquidity,
            current_sqrt,
            upper,
            round_up
        )?,

        amount_b: amount_b_delta(
            liquidity,
            lower,
            current_sqrt,
            round_up
        )?,
    })
}

pub fn is_position_active(
    current_tick: i32,
    lower_tick: i32,
    upper_tick: i32,
) -> bool {
    current_tick >= lower_tick
        && current_tick < upper_tick
}

fn initialize_tick(
    pool: &Pool,
    tick: &mut Tick,
    index: i32,
) {
    *tick = Tick {
        initialized: true,
        index,
        liquidity_gross: 0,
        liquidity_net: 0,

        fee_growth_outside_a_x32:
            if index <= pool.current_tick {
                pool.fee_growth_a_x32
            } else {
                0
            },

        fee_growth_outside_b_x32:
            if index <= pool.current_tick {
                pool.fee_growth_b_x32
            } else {
                0
            },
    };
}

fn update_tick(
    pool: &Pool,
    book: &mut TickBook,
    index: i32,
    liquidity_delta: i64,
    upper: bool,
) -> Result<()> {
    validate_tick(index)?;

    let slot = match book.find(index) {
        Some(slot) => slot,

        None => {
            require!(
                liquidity_delta > 0,
                AmmError::TickNotInitialized
            );

            let slot = book.empty_slot()
                .ok_or_else(|| {
                    error!(AmmError::TickBookFull)
                })?;

            initialize_tick(
                pool,
                &mut book.entries[slot],
                index
            );

            slot
        }
    };

    let tick = &mut book.entries[slot];

    tick.liquidity_gross =
        math::apply_signed_liquidity(
            tick.liquidity_gross,
            liquidity_delta
        )?;

    require!(
        tick.liquidity_gross <= MAX_LIQUIDITY,
        AmmError::LiquidityLimit
    );

    let net_delta = if upper {
        liquidity_delta.checked_neg()
            .ok_or_else(|| {
                error!(AmmError::MathOverflow)
            })?
    } else {
        liquidity_delta
    };

    tick.liquidity_net = tick.liquidity_net
        .checked_add(net_delta)
        .ok_or_else(|| {
            error!(AmmError::MathOverflow)
        })?;

    require!(
        tick.liquidity_net.unsigned_abs()
            <= tick.liquidity_gross,
        AmmError::InvariantViolation
    );

    if tick.liquidity_gross == 0 {
        require!(
            tick.liquidity_net == 0,
            AmmError::InvariantViolation
        );

        *tick = Tick::default();
    }

    Ok(())
}

fn fee_growth_inside_single(
    global: u128,
    lower_outside: u128,
    upper_outside: u128,
    current_tick: i32,
    lower_tick: i32,
    upper_tick: i32,
) -> Result<u128> {
    let below = if current_tick >= lower_tick {
        lower_outside
    } else {
        math::sub(global, lower_outside)?
    };

    let above = if current_tick < upper_tick {
        upper_outside
    } else {
        math::sub(global, upper_outside)?
    };

    math::sub(
        math::sub(global, below)?,
        above
    )
}

pub fn fee_growth_inside(
    pool: &Pool,
    book: &TickBook,
    lower_tick: i32,
    upper_tick: i32,
) -> Result<(u128, u128)> {
    let lower_slot = book.find(lower_tick)
        .ok_or_else(|| {
            error!(AmmError::TickNotInitialized)
        })?;

    let upper_slot = book.find(upper_tick)
        .ok_or_else(|| {
            error!(AmmError::TickNotInitialized)
        })?;

    let lower = &book.entries[lower_slot];
    let upper = &book.entries[upper_slot];

    let inside_a = fee_growth_inside_single(
        pool.fee_growth_a_x32,
        lower.fee_growth_outside_a_x32,
        upper.fee_growth_outside_a_x32,
        pool.current_tick,
        lower_tick,
        upper_tick
    )?;

    let inside_b = fee_growth_inside_single(
        pool.fee_growth_b_x32,
        lower.fee_growth_outside_b_x32,
        upper.fee_growth_outside_b_x32,
        pool.current_tick,
        lower_tick,
        upper_tick
    )?;

    Ok((inside_a, inside_b))
}

pub fn settle_position_fees(
    pool: &Pool,
    book: &TickBook,
    position: &mut Position,
) -> Result<()> {
    if position.liquidity == 0 {
        return Ok(());
    }

    let (inside_a, inside_b) =
        fee_growth_inside(
            pool,
            book,
            position.lower_tick,
            position.upper_tick
        )?;

    let earned_a = fees::position_fee_delta(
        position.liquidity,
        inside_a,
        position.fee_checkpoint_a_x32
    )?;

    let earned_b = fees::position_fee_delta(
        position.liquidity,
        inside_b,
        position.fee_checkpoint_b_x32
    )?;

    position.owed_a = math::add_u64(
        position.owed_a,
        earned_a
    )?;

    position.owed_b = math::add_u64(
        position.owed_b,
        earned_b
    )?;

    position.fee_checkpoint_a_x32 = inside_a;
    position.fee_checkpoint_b_x32 = inside_b;

    Ok(())
}

pub fn modify_position(
    pool: &mut Pool,
    book: &mut TickBook,
    position: &mut Position,
    liquidity_delta: i64,
) -> Result<TokenAmounts> {
    require!(
        pool.is_concentrated(),
        AmmError::UnsupportedPoolType
    );

    require!(
        liquidity_delta != 0,
        AmmError::InvalidAmount
    );

    validate_range(
        position.lower_tick,
        position.upper_tick
    )?;

    let adding = liquidity_delta > 0;
    let absolute_delta = liquidity_delta.unsigned_abs();

    require!(
        absolute_delta <= MAX_LIQUIDITY,
        AmmError::LiquidityLimit
    );

    settle_position_fees(
        pool,
        book,
        position
    )?;

    let new_liquidity =
        math::apply_signed_liquidity(
            position.liquidity,
            liquidity_delta
        )?;

    require!(
        new_liquidity <= MAX_LIQUIDITY,
        AmmError::LiquidityLimit
    );

    let amounts = position_token_amounts(
        pool.sqrt_price_x32,
        position.lower_tick,
        position.upper_tick,
        absolute_delta,
        adding
    )?;

    if adding {
        require!(
            amounts.amount_a > 0
                || amounts.amount_b > 0,
            AmmError::InvalidAmount
        );
    }

    update_tick(
        pool,
        book,
        position.lower_tick,
        liquidity_delta,
        false
    )?;

    update_tick(
        pool,
        book,
        position.upper_tick,
        liquidity_delta,
        true
    )?;

    if is_position_active(
        pool.current_tick,
        position.lower_tick,
        position.upper_tick
    ) {
        pool.active_liquidity =
            math::apply_signed_liquidity(
                pool.active_liquidity,
                liquidity_delta
            )?;

        risk::validate_active_liquidity(
            pool.active_liquidity
        )?;
    }

    position.liquidity = new_liquidity;

    if new_liquidity > 0 {
        let (growth_a, growth_b) =
            fee_growth_inside(
                pool,
                book,
                position.lower_tick,
                position.upper_tick
            )?;

        position.fee_checkpoint_a_x32 = growth_a;
        position.fee_checkpoint_b_x32 = growth_b;

    } else {
        position.fee_checkpoint_a_x32 = 0;
        position.fee_checkpoint_b_x32 = 0;
    }

    if adding {
        pool.reserve_a = math::add_u64(
            pool.reserve_a,
            amounts.amount_a
        )?;

        pool.reserve_b = math::add_u64(
            pool.reserve_b,
            amounts.amount_b
        )?;

    } else {
        pool.reserve_a = math::sub_u64(
            pool.reserve_a,
            amounts.amount_a
        )?;

        pool.reserve_b = math::sub_u64(
            pool.reserve_b,
            amounts.amount_b
        )?;
    }

    risk::validate_pool_accounting(pool)?;

    Ok(amounts)
}

pub fn cross_tick(
    pool: &mut Pool,
    tick: &mut Tick,
    a_to_b: bool,
) -> Result<()> {
    require!(
        tick.initialized,
        AmmError::TickNotInitialized
    );

    tick.fee_growth_outside_a_x32 =
        math::sub(
            pool.fee_growth_a_x32,
            tick.fee_growth_outside_a_x32
        )?;

    tick.fee_growth_outside_b_x32 =
        math::sub(
            pool.fee_growth_b_x32,
            tick.fee_growth_outside_b_x32
        )?;

    let delta = if a_to_b {
        tick.liquidity_net
            .checked_neg()
            .ok_or_else(|| {
                error!(AmmError::MathOverflow)
            })?
    } else {
        tick.liquidity_net
    };

    pool.active_liquidity =
        math::apply_signed_liquidity(
            pool.active_liquidity,
            delta
        )?;

    risk::validate_active_liquidity(
        pool.active_liquidity
    )?;

    pool.current_tick = if a_to_b {
        tick.index - 1
    } else {
        tick.index
    };

    Ok(())
}

fn next_sqrt_from_amount_a(
    current_sqrt: u64,
    liquidity: u64,
    amount_in: u64,
) -> Result<u64> {
    require!(
        liquidity > 0 && current_sqrt > 0,
        AmmError::InsufficientLiquidity
    );

    let lq = math::mul(
        liquidity as u128,
        Q32
    )?;

    let numerator = math::mul(
        lq,
        current_sqrt as u128
    )?;

    let denominator = math::add(
        lq,
        math::mul(
            amount_in as u128,
            current_sqrt as u128
        )?
    )?;

    math::to_u64(
        math::div_ceil(
            numerator,
            denominator
        )?
    )
}

fn next_sqrt_from_amount_b(
    current_sqrt: u64,
    liquidity: u64,
    amount_in: u64,
) -> Result<u64> {
    require!(
        liquidity > 0,
        AmmError::InsufficientLiquidity
    );

    let movement = math::mul_div(
        amount_in as u128,
        Q32,
        liquidity as u128
    )?;

    math::to_u64(
        math::add(
            current_sqrt as u128,
            movement
        )?
    )
}

fn required_input_to_target(
    liquidity: u64,
    current: u64,
    target: u64,
    a_to_b: bool,
) -> Result<u64> {
    if a_to_b {
        amount_a_delta(
            liquidity,
            target,
            current,
            true
        )
    } else {
        amount_b_delta(
            liquidity,
            current,
            target,
            true
        )
    }
}

fn output_to_target(
    liquidity: u64,
    current: u64,
    target: u64,
    a_to_b: bool,
) -> Result<u64> {
    if a_to_b {
        amount_b_delta(
            liquidity,
            target,
            current,
            false
        )
    } else {
        amount_a_delta(
            liquidity,
            current,
            target,
            false
        )
    }
}

fn update_swap_reserves(
    pool: &mut Pool,
    a_to_b: bool,
    net_input: u64,
    amount_out: u64,
) -> Result<()> {
    if a_to_b {
        pool.reserve_a = math::add_u64(
            pool.reserve_a,
            net_input
        )?;

        pool.reserve_b = math::sub_u64(
            pool.reserve_b,
            amount_out
        )?;

    } else {
        pool.reserve_b = math::add_u64(
            pool.reserve_b,
            net_input
        )?;

        pool.reserve_a = math::sub_u64(
            pool.reserve_a,
            amount_out
        )?;
    }

    risk::validate_reserves(
        pool.reserve_a,
        pool.reserve_b
    )
}

pub fn swap_exact_input(
    pool: &mut Pool,
    book: &mut TickBook,
    amount_in: u64,
    a_to_b: bool,
    fee_bps: u16,
    sqrt_price_limit_x32: u64,
) -> Result<ConcentratedSwap> {
    require!(
        pool.is_concentrated(),
        AmmError::UnsupportedPoolType
    );

    risk::validate_amount(amount_in)?;

    let minimum_price =
        sqrt_price_at_tick(MIN_TICK)?;

    let maximum_price =
        sqrt_price_at_tick(MAX_TICK)?;

    require!(
        sqrt_price_limit_x32 >= minimum_price
            && sqrt_price_limit_x32 <= maximum_price,
        AmmError::InvalidSqrtPrice
    );

    if a_to_b {
        require!(
            sqrt_price_limit_x32
                < pool.sqrt_price_x32,
            AmmError::InvalidSqrtPrice
        );
    } else {
        require!(
            sqrt_price_limit_x32
                > pool.sqrt_price_x32,
            AmmError::InvalidSqrtPrice
        );
    }

    let mut remaining = amount_in;

    let mut result = ConcentratedSwap {
        amount_in,
        ..ConcentratedSwap::default()
    };

    while remaining > 0 {
        require!(
            result.crossings as usize <= MAX_CROSSINGS,
            AmmError::CrossingLimit
        );

        require!(
            pool.active_liquidity > 0,
            AmmError::InsufficientLiquidity
        );

        let current = pool.sqrt_price_x32;

        let next_slot = book.next_tick(
            pool.current_tick,
            a_to_b
        ).ok_or_else(|| {
            error!(AmmError::InsufficientLiquidity)
        })?;

        let next_tick =
            book.entries[next_slot].index;

        let boundary =
            sqrt_price_at_tick(next_tick)?;

        let target = if a_to_b {
            boundary.max(sqrt_price_limit_x32)
        } else {
            boundary.min(sqrt_price_limit_x32)
        };

        require!(
            if a_to_b {
                target <= current
            } else {
                target >= current
            },
            AmmError::InvariantViolation
        );

        // A position may start exactly on a tick.
        // Crossing that boundary requires no tokens.
        if target == current {
            require!(
                target == boundary,
                AmmError::SlippageExceeded
            );

            require!(
                (result.crossings as usize)
                    < MAX_CROSSINGS,
                AmmError::CrossingLimit
            );

            cross_tick(
                pool,
                &mut book.entries[next_slot],
                a_to_b
            )?;

            result.crossings += 1;
            continue;
        }

        let available = fees::calculate(
            remaining,
            fee_bps,
            pool.config.protocol_fee_share_bps
        )?;

        require!(
            available.net_input > 0,
            AmmError::InvalidAmount
        );

        let required = required_input_to_target(
            pool.active_liquidity,
            current,
            target,
            a_to_b
        )?;

        let reaches_target =
            available.net_input >= required;

        let step_gross = if reaches_target {
            fees::gross_for_net(
                required,
                fee_bps
            )?
        } else {
            remaining
        };

        require!(
            step_gross > 0
                && step_gross <= remaining,
            AmmError::InvalidAmount
        );

        let step_fee = fees::calculate(
            step_gross,
            fee_bps,
            pool.config.protocol_fee_share_bps
        )?;

        let next_price = if reaches_target {
            target
        } else if a_to_b {
            next_sqrt_from_amount_a(
                current,
                pool.active_liquidity,
                step_fee.net_input
            )?
        } else {
            next_sqrt_from_amount_b(
                current,
                pool.active_liquidity,
                step_fee.net_input
            )?
        };

        require!(
            next_price != current,
            AmmError::ZeroOutput
        );

        require!(
            if a_to_b {
                next_price >= target
                    && next_price < current
            } else {
                next_price <= target
                    && next_price > current
            },
            AmmError::InvariantViolation
        );

        let output = output_to_target(
            pool.active_liquidity,
            current,
            next_price,
            a_to_b
        )?;

        // Fees belong to the liquidity active
        // before crossing the next boundary.
        fees::accrue_concentrated(
            pool,
            a_to_b,
            step_fee
        )?;

        update_swap_reserves(
            pool,
            a_to_b,
            step_fee.net_input,
            output
        )?;

        pool.sqrt_price_x32 = next_price;

        result.amount_out = math::add_u64(
            result.amount_out,
            output
        )?;

        result.total_fee = math::add_u64(
            result.total_fee,
            step_fee.total_fee
        )?;

        result.protocol_fee = math::add_u64(
            result.protocol_fee,
            step_fee.protocol_fee
        )?;

        result.lp_fee = math::add_u64(
            result.lp_fee,
            step_fee.lp_fee
        )?;

        remaining = math::sub_u64(
            remaining,
            step_gross
        )?;

        if next_price == boundary {
            require!(
                (result.crossings as usize)
                    < MAX_CROSSINGS,
                AmmError::CrossingLimit
            );

            cross_tick(
                pool,
                &mut book.entries[next_slot],
                a_to_b
            )?;

            result.crossings += 1;

        } else {
            pool.current_tick =
                tick_at_sqrt_price(next_price)?;
        }

        if next_price == sqrt_price_limit_x32 {
            require!(
                remaining == 0,
                AmmError::SlippageExceeded
            );
        }
    }

    require!(
        result.amount_out > 0,
        AmmError::ZeroOutput
    );

    // Initial implementation intentionally rejects
    // swaps that exhaust the last active range.
    require!(
        pool.active_liquidity > 0,
        AmmError::InsufficientLiquidity
    );

    result.sqrt_price_after_x32 =
        pool.sqrt_price_x32;

    result.tick_after = pool.current_tick;

    risk::validate_pool_accounting(pool)?;

    Ok(result)
}

pub fn collect_position_fees(
    pool: &mut Pool,
    book: &TickBook,
    position: &mut Position,
) -> Result<TokenAmounts> {
    settle_position_fees(
        pool,
        book,
        position
    )?;

    let amounts = TokenAmounts {
        amount_a: position.owed_a,
        amount_b: position.owed_b,
    };

    pool.position_fees_a = math::sub_u64(
        pool.position_fees_a,
        amounts.amount_a
    )?;

    pool.position_fees_b = math::sub_u64(
        pool.position_fees_b,
        amounts.amount_b
    )?;

    position.owed_a = 0;
    position.owed_b = 0;

    Ok(amounts)
}

pub fn validate_close_position(
    position: &Position,
) -> Result<()> {
    require!(
        position.liquidity == 0
            && position.owed_a == 0
            && position.owed_b == 0,
        AmmError::PositionNotEmpty
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_tick_equals_one() {
        assert_eq!(
            sqrt_price_at_tick(0).unwrap(),
            Q32 as u64
        );
    }

    #[test]
    fn tick_prices_are_ordered() {
        let low = sqrt_price_at_tick(-100).unwrap();
        let middle = sqrt_price_at_tick(0).unwrap();
        let high = sqrt_price_at_tick(100).unwrap();

        assert!(low < middle);
        assert!(middle < high);
    }

    #[test]
    fn tick_price_roundtrip() {
        for tick in [-1_000, -100, 0, 100, 1_000] {
            let price = sqrt_price_at_tick(tick).unwrap();

            assert_eq!(
                tick_at_sqrt_price(price).unwrap(),
                tick
            );
        }
    }

    #[test]
    fn invalid_tick_spacing() {
        assert!(validate_tick(101).is_err());
        assert!(validate_tick(100).is_ok());
    }

    #[test]
    fn invalid_range() {
        assert!(validate_range(100, -100).is_err());
        assert!(validate_range(0, 0).is_err());
    }

    #[test]
    fn position_below_range_is_single_sided() {
        let current = sqrt_price_at_tick(-200).unwrap();

        let amounts = position_token_amounts(
            current,
            -100,
            100,
            1_000_000,
            true
        ).unwrap();

        assert!(amounts.amount_a > 0);
        assert_eq!(amounts.amount_b, 0);
    }

    #[test]
    fn position_inside_range_is_dual_sided() {
        let current = sqrt_price_at_tick(0).unwrap();

        let amounts = position_token_amounts(
            current,
            -100,
            100,
            1_000_000,
            true
        ).unwrap();

        assert!(amounts.amount_a > 0);
        assert!(amounts.amount_b > 0);
    }

    #[test]
    fn position_above_range_is_single_sided() {
        let current = sqrt_price_at_tick(200).unwrap();

        let amounts = position_token_amounts(
            current,
            -100,
            100,
            1_000_000,
            true
        ).unwrap();

        assert_eq!(amounts.amount_a, 0);
        assert!(amounts.amount_b > 0);
    }

    #[test]
    fn deposit_rounding_is_conservative() {
        let current = sqrt_price_at_tick(0).unwrap();

        let deposit = position_token_amounts(
            current,
            -100,
            100,
            1_234_567,
            true
        ).unwrap();

        let withdrawal = position_token_amounts(
            current,
            -100,
            100,
            1_234_567,
            false
        ).unwrap();

        assert!(
            deposit.amount_a >= withdrawal.amount_a
        );

        assert!(
            deposit.amount_b >= withdrawal.amount_b
        );
    }

    #[test]
    fn swap_price_moves_in_correct_direction() {
        let current = Q32 as u64;

        let lower = next_sqrt_from_amount_a(
            current,
            1_000_000,
            1_000
        ).unwrap();

        let higher = next_sqrt_from_amount_b(
            current,
            1_000_000,
            1_000
        ).unwrap();

        assert!(lower < current);
        assert!(higher > current);
    }
}
