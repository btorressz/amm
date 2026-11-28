//! tick_array.rs — scalable concentrated-liquidity infrastructure.
//!
//! Complements the bounded in-pool tick book with a versioned,
//! PDA-addressed tick-array account: fixed ticks-per-array, a bitmap
//! of initialized ticks for O(1)-ish discovery, forward and backward
//! traversal, fee growth outside per tick, and bounded traversal
//! limits. Array indexing handles negative tick indices correctly.

use anchor_lang::prelude::*;

use crate::errors::AmmError;

pub const TICK_ARRAY_VERSION: u8 = 1;
pub const TICKS_PER_ARRAY: usize = 60;
/// Hard bound on ticks crossed per swap across arrays.
pub const MAX_ARRAY_TRAVERSAL: u16 = 64;

pub const fn ticks_per_array() -> i32 {
    TICKS_PER_ARRAY as i32
}

/// Index of the tick array holding `tick`, correct for negatives.
/// `spacing` must be positive.
pub fn array_start_index(tick: i32, spacing: i32) -> i32 {
    let span = ticks_per_array() * spacing;

    // Floor division; Rust's `/` truncates toward zero, so
    // adjust negative ticks downward to the containing array.
    let mut start = (tick / span) * span;
    if tick < 0 && tick % span != 0 {
        start = start.checked_sub(span).unwrap_or(start);
    }
    start
}

/// Offset of `tick` inside its array, or None if out of range
/// or not aligned to the spacing grid.
pub fn offset_in_array(
    tick: i32,
    array_start: i32,
    spacing: i32,
) -> Option<usize> {
    if spacing <= 0 {
        return None;
    }

    let delta = tick.checked_sub(array_start)?;
    if delta < 0 || delta >= ticks_per_array() * spacing {
        return None;
    }

    if delta % spacing != 0 {
        return None;
    }

    Some((delta / spacing) as usize)
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, Default)]
pub struct ArrayTick {
    pub initialized: bool,

    pub liquidity_gross: u64,
    pub liquidity_net: i64,

    pub fee_growth_outside_a_x32: u128,
    pub fee_growth_outside_b_x32: u128,
}

impl ArrayTick {
    pub fn is_empty(&self) -> bool {
        !self.initialized
            || (self.liquidity_gross == 0 && self.liquidity_net == 0)
    }

    pub fn reset(&mut self) {
        *self = ArrayTick::default();
    }
}

/// One tick array: a fixed window of `TICKS_PER_ARRAY` ticks.
#[account]
pub struct TickArray {
    pub version: u8,
    pub pool: Pubkey,
    pub start_tick: i32,
    pub spacing: i32,

    pub ticks: [ArrayTick; TICKS_PER_ARRAY],
}

impl TickArray {
    pub const SPACE: usize = 8
        + 1
        + 32
        + 4
        + 4
        + (TICKS_PER_ARRAY * (1 + 8 + 8 + 16 + 16))
        + 64;

    pub fn validate(
        &self,
        pool: Pubkey,
        expected_start: i32,
        spacing: i32,
    ) -> Result<()> {
        require!(
            self.version == TICK_ARRAY_VERSION,
            AmmError::UnsupportedAccountVersion
        );

        require_keys_eq!(
            self.pool,
            pool,
            AmmError::InvalidTickArray
        );

        require!(
            self.start_tick == expected_start
                && self.spacing == spacing,
            AmmError::InvalidTickArray
        );

        Ok(())
    }

    pub fn bitmap(&self) -> [bool; TICKS_PER_ARRAY] {
        let mut map = [false; TICKS_PER_ARRAY];

        for (i, tick) in self.ticks.iter().enumerate() {
            map[i] = tick.initialized;
        }

        map
    }

    pub fn tick_at(
        &self,
        tick: i32,
    ) -> Result<Option<usize>> {
        let offset = offset_in_array(
            tick,
            self.start_tick,
            self.spacing
        )
        .ok_or_else(|| error!(AmmError::InvalidTickArray))?;

        if self.ticks[offset].initialized {
            Ok(Some(offset))
        } else {
            Ok(None)
        }
    }

    /// First initialized tick at or after `from_tick` (inclusive).
    /// Returns None when the array holds no such tick.
    pub fn next_initialized_forward(
        &self,
        from_tick: i32,
    ) -> Result<Option<(i32, usize)>> {
        let first = offset_in_array(
            from_tick.max(self.start_tick),
            self.start_tick,
            self.spacing
        )
        .ok_or_else(|| error!(AmmError::InvalidTickArray))?;

        for offset in first..TICKS_PER_ARRAY {
            if self.ticks[offset].initialized {
                let index = self.start_tick
                    + (offset as i32) * self.spacing;

                return Ok(Some((index, offset)));
            }
        }

        Ok(None)
    }

    /// First initialized tick at or before `from_tick` (inclusive).
    pub fn next_initialized_backward(
        &self,
        from_tick: i32,
    ) -> Result<Option<(i32, usize)>> {
        let last = offset_in_array(
            from_tick.min(
                self.start_tick + (TICKS_PER_ARRAY as i32 - 1) * self.spacing
            ),
            self.start_tick,
            self.spacing
        )
        .ok_or_else(|| error!(AmmError::InvalidTickArray))?;

        for offset in (0..=last).rev() {
            if self.ticks[offset].initialized {
                let index = self.start_tick
                    + (offset as i32) * self.spacing;

                return Ok(Some((index, offset)));
            }
        }

        Ok(None)
    }

    /// Apply a liquidity delta to a tick inside this array,
    /// initializing or freeing the slot as needed.
    pub fn update_liquidity(
        &mut self,
        tick: i32,
        liquidity_delta: i64,
        is_upper: bool,
        global_growth_a_x32: u128,
        global_growth_b_x32: u128,
        current_tick: i32,
    ) -> Result<()> {
        let offset = offset_in_array(
            tick,
            self.start_tick,
            self.spacing
        )
        .ok_or_else(|| error!(AmmError::InvalidTickArray))?;

        let slot = &mut self.ticks[offset];

        if !slot.initialized {
            require!(
                liquidity_delta > 0,
                AmmError::TickNotInitialized
            );

            slot.initialized = true;

            let below_or_at = tick <= current_tick;

            slot.fee_growth_outside_a_x32 =
                if below_or_at { global_growth_a_x32 } else { 0 };

            slot.fee_growth_outside_b_x32 =
                if below_or_at { global_growth_b_x32 } else { 0 };
        }

        slot.liquidity_gross = crate::math::apply_signed_liquidity(
            slot.liquidity_gross,
            liquidity_delta
        )?;

        let net_delta = if is_upper {
            liquidity_delta
                .checked_neg()
                .ok_or_else(|| error!(AmmError::MathOverflow))?
        } else {
            liquidity_delta
        };

        slot.liquidity_net = slot
            .liquidity_net
            .checked_add(net_delta)
            .ok_or_else(|| error!(AmmError::MathOverflow))?;

        require!(
            slot.liquidity_net.unsigned_abs()
                <= slot.liquidity_gross,
            AmmError::InvariantViolation
        );

        if slot.liquidity_gross == 0 {
            require!(
                slot.liquidity_net == 0,
                AmmError::InvariantViolation
            );

            slot.reset();
        }

        Ok(())
    }

    /// Flip fee-growth-outside on crossing, per the standard
    /// concentrated-liquidity invariant.
    pub fn cross_tick(
        &mut self,
        offset: usize,
        global_growth_a_x32: u128,
        global_growth_b_x32: u128,
    ) -> Result<()> {
        require!(
            offset < TICKS_PER_ARRAY
                && self.ticks[offset].initialized,
            AmmError::TickNotInitialized
        );

        let slot = &mut self.ticks[offset];

        slot.fee_growth_outside_a_x32 = crate::math::sub(
            global_growth_a_x32,
            slot.fee_growth_outside_a_x32
        )?;

        slot.fee_growth_outside_b_x32 = crate::math::sub(
            global_growth_b_x32,
            slot.fee_growth_outside_b_x32
        )?;

        Ok(())
    }
}

/// Bounded cross-array walker: resolves which array a tick lives in
/// and enforces the global traversal limit.
pub struct TraversalGuard {
    pub crossings: u16,
}

impl TraversalGuard {
    pub fn new() -> Self {
        Self { crossings: 0 }
    }

    pub fn record_crossing(&mut self) -> Result<()> {
        self.crossings = self
            .crossings
            .checked_add(1)
            .ok_or_else(|| error!(AmmError::MathOverflow))?;

        require!(
            self.crossings <= MAX_ARRAY_TRAVERSAL,
            AmmError::CrossingLimit
        );

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_array_start_is_floored() {
        // span = 60 * 10 = 600
        assert_eq!(array_start_index(0, 10), 0);
        assert_eq!(array_start_index(599, 10), 0);
        assert_eq!(array_start_index(600, 10), 600);
        assert_eq!(array_start_index(-1, 10), -600);
        assert_eq!(array_start_index(-600, 10), -600);
        assert_eq!(array_start_index(-601, 10), -1200);
    }

    #[test]
    fn offsets_respect_spacing() {
        assert_eq!(offset_in_array(30, 0, 10), Some(3));
        assert_eq!(offset_in_array(35, 0, 10), None);
        assert_eq!(offset_in_array(-590, -600, 10), Some(1));
        assert_eq!(offset_in_array(600, 0, 10), None);
    }

    #[test]
    fn traversal_is_bounded() {
        let mut guard = TraversalGuard::new();

        for _ in 0..MAX_ARRAY_TRAVERSAL {
            assert!(guard.record_crossing().is_ok());
        }

        assert!(guard.record_crossing().is_err());
    }
}
