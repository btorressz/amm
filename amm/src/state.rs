
use anchor_lang::prelude::*;
use crate::errors::AmmError;

pub const BPS: u128 = 10_000;
pub const Q32: u128 = 1u128 << 32;

pub const MAX_RESERVE: u64 = 1_000_000_000_000;
pub const MAX_LIQUIDITY: u64 = 1_000_000_000_000;
pub const MIN_INITIAL_SHARES: u64 = 1_000;

pub const MAX_TICKS: usize = 24;
pub const MIN_TICK: i32 = -12_000;
pub const MAX_TICK: i32 = 12_000;
pub const TICK_SPACING: i32 = 100;

pub const MAX_FEE_BPS: u16 = 1_000;
pub const MAX_AMPLIFICATION: u64 = 10_000;

#[derive(
    AnchorSerialize,
    AnchorDeserialize,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq
)]
pub enum PoolType {
    ConstantProduct,
    ConcentratedLiquidity,
    StableSwap,
    Adaptive,
}

impl PoolType {
    pub fn is_concentrated(self) -> bool {
        matches!(self, Self::ConcentratedLiquidity)
    }

    pub fn is_stable(self) -> bool {
        matches!(self, Self::StableSwap)
    }

    pub fn is_adaptive(self) -> bool {
        matches!(self, Self::Adaptive)
    }
}

#[derive(
    AnchorSerialize,
    AnchorDeserialize,
    Clone,
    Copy,
    Debug
)]
pub struct PoolConfig {
    pub pool_type: PoolType,

    pub base_fee_bps: u16,
    pub max_fee_bps: u16,
    pub protocol_fee_share_bps: u16,

    pub amplification: u64,
    pub initial_tick: i32,

    pub volatility_weight_bps: u16,
    pub inventory_weight_bps: u16,

    pub oracle_enabled: bool,
    pub oracle_feed_a: [u8; 32],
    pub oracle_feed_b: [u8; 32],

    pub max_oracle_age: u64,
    pub max_confidence_bps: u16,
    pub max_price_deviation_bps: u16,

    pub depeg_limit_bps: u16,
}

impl PoolConfig {
    // Borsh payload only: one enum tag, fixed fields, no account discriminator.
    pub const SPACE: usize = 1 + 3 * 2 + 8 + 4 + 2 * 2 + 1 + 2 * 32 + 8 + 3 * 2;

    pub fn validate(&self) -> Result<()> {
        require!(
            self.base_fee_bps <= self.max_fee_bps,
            AmmError::InvalidFee
        );

        require!(
            self.max_fee_bps <= MAX_FEE_BPS,
            AmmError::InvalidFee
        );

        require!(
            self.protocol_fee_share_bps <= 10_000,
            AmmError::InvalidFee
        );

        require!(
            self.volatility_weight_bps <= 10_000
                && self.inventory_weight_bps <= 10_000,
            AmmError::InvalidAdaptiveParameters
        );

        if self.pool_type.is_stable() {
            require!(
                self.amplification >= 1
                    && self.amplification <= MAX_AMPLIFICATION,
                AmmError::InvalidAmplification
            );
        }

        if self.pool_type.is_concentrated() {
            require!(
                self.initial_tick >= MIN_TICK
                    && self.initial_tick < MAX_TICK
                    && self.initial_tick % TICK_SPACING == 0,
                AmmError::InvalidTick
            );
        }

        if self.oracle_enabled {
            require!(
                self.oracle_feed_a != [0u8; 32]
                    && self.oracle_feed_b != [0u8; 32]
                    && self.oracle_feed_a != self.oracle_feed_b,
                AmmError::InvalidFeed
            );

            require!(
                self.max_oracle_age > 0
                    && self.max_oracle_age <= 300,
                AmmError::InvalidConfiguration
            );

            require!(
                self.max_confidence_bps > 0
                    && self.max_confidence_bps <= 1_000,
                AmmError::InvalidConfiguration
            );

            require!(
                self.max_price_deviation_bps > 0
                    && self.max_price_deviation_bps <= 10_000,
                AmmError::InvalidConfiguration
            );
        }

        require!(
            self.depeg_limit_bps <= 10_000,
            AmmError::InvalidConfiguration
        );

        require!(
            self.depeg_limit_bps == 0
                || (self.oracle_enabled && self.pool_type.is_stable()),
            AmmError::InvalidConfiguration
        );

        Ok(())
    }
}

#[derive(
    AnchorSerialize,
    AnchorDeserialize,
    Clone,
    Copy,
    Debug,
    Default
)]
pub struct Observation {
    pub last_timestamp: i64,
    pub last_price_x32: u128,

    pub cumulative_price: u128,
    pub checkpoint_cumulative: u128,
    pub checkpoint_timestamp: i64,

    pub twap_x32: u128,
    pub twap_timestamp: i64,

    pub volatility_bps: u64,
    pub observation_count: u64,
}

#[derive(
    AnchorSerialize,
    AnchorDeserialize,
    Clone,
    Copy,
    Debug,
    Default
)]
pub struct OracleSnapshot {
    pub price_x32: u128,
    pub publish_time_a: i64,
    pub publish_time_b: i64,
    pub confidence_bps: u64,
}

#[account]
pub struct Pool {
    pub authority: Pubkey,
    pub creator: Pubkey,

    pub mint_a: Pubkey,
    pub mint_b: Pubkey,

    pub vault_a: Pubkey,
    pub vault_b: Pubkey,

    pub lp_mint: Pubkey,
    pub ticks: Pubkey,

    pub nonce: u64,
    pub bump: u8,
    pub decimals: u8,
    pub paused: bool,

    pub config: PoolConfig,

    pub reserve_a: u64,
    pub reserve_b: u64,

    pub lp_supply: u64,

    pub protocol_fees_a: u64,
    pub protocol_fees_b: u64,

    pub position_fees_a: u64,
    pub position_fees_b: u64,

    pub sqrt_price_x32: u64,
    pub current_tick: i32,
    pub active_liquidity: u64,

    pub fee_growth_a_x32: u128,
    pub fee_growth_b_x32: u128,

    pub observation: Observation,
    pub oracle: OracleSnapshot,

    pub volume_a: u128,
    pub volume_b: u128,
    pub total_swaps: u64,

    pub created_at: i64,
    pub updated_at: i64,
}

impl Pool {
    pub const SPACE: usize = 1024;

    #[cfg(test)]
    pub fn test_fixture() -> Self {
        Self {
            authority: Pubkey::new_unique(), creator: Pubkey::new_unique(),
            mint_a: Pubkey::new_unique(), mint_b: Pubkey::new_unique(),
            vault_a: Pubkey::new_unique(), vault_b: Pubkey::new_unique(),
            lp_mint: Pubkey::new_unique(), ticks: Pubkey::new_unique(),
            nonce: 0, bump: 0, decimals: 6, paused: false,
            config: PoolConfig {
                pool_type: PoolType::ConstantProduct, base_fee_bps: 30,
                max_fee_bps: 30, protocol_fee_share_bps: 2000,
                amplification: 0, initial_tick: 0,
                volatility_weight_bps: 0, inventory_weight_bps: 0,
                oracle_enabled: true, oracle_feed_a: [1; 32], oracle_feed_b: [2; 32],
                max_oracle_age: 30, max_confidence_bps: 100,
                max_price_deviation_bps: 1000, depeg_limit_bps: 0,
            },
            reserve_a: 1_000_000, reserve_b: 1_000_000, lp_supply: 1_000_000,
            protocol_fees_a: 0, protocol_fees_b: 0, position_fees_a: 0, position_fees_b: 0,
            sqrt_price_x32: 0, current_tick: 0, active_liquidity: 0,
            fee_growth_a_x32: 0, fee_growth_b_x32: 0,
            observation: Observation::default(),
            oracle: OracleSnapshot { price_x32: Q32, publish_time_a: 100, publish_time_b: 100, confidence_bps: 10 },
            volume_a: 0, volume_b: 0, total_swaps: 0, created_at: 100, updated_at: 100,
        }
    }

    pub fn is_concentrated(&self) -> bool {
        self.config.pool_type.is_concentrated()
    }

    pub fn accounted_a(&self) -> Result<u64> {
        self.reserve_a
            .checked_add(self.protocol_fees_a)
            .and_then(|v| v.checked_add(self.position_fees_a))
            .ok_or_else(|| error!(AmmError::MathOverflow))
    }

    pub fn accounted_b(&self) -> Result<u64> {
        self.reserve_b
            .checked_add(self.protocol_fees_b)
            .and_then(|v| v.checked_add(self.position_fees_b))
            .ok_or_else(|| error!(AmmError::MathOverflow))
    }

    pub fn record_volume(
        &mut self,
        a_to_b: bool,
        amount_in: u64,
        amount_out: u64,
    ) -> Result<()> {
        let (a, b) = if a_to_b {
            (amount_in, amount_out)
        } else {
            (amount_out, amount_in)
        };

        self.volume_a = self.volume_a
            .checked_add(a as u128)
            .ok_or_else(|| error!(AmmError::MathOverflow))?;

        self.volume_b = self.volume_b
            .checked_add(b as u128)
            .ok_or_else(|| error!(AmmError::MathOverflow))?;

        self.total_swaps = self.total_swaps
            .checked_add(1)
            .ok_or_else(|| error!(AmmError::MathOverflow))?;

        Ok(())
    }
}

#[derive(
    AnchorSerialize,
    AnchorDeserialize,
    Clone,
    Copy,
    Debug,
    Default
)]
pub struct Tick {
    pub initialized: bool,
    pub index: i32,

    pub liquidity_gross: u64,
    pub liquidity_net: i64,

    pub fee_growth_outside_a_x32: u128,
    pub fee_growth_outside_b_x32: u128,
}

#[account]
pub struct TickBook {
    pub pool: Pubkey,
    pub entries: [Tick; MAX_TICKS],
}

impl TickBook {
    pub const SPACE: usize = 2048;

    pub fn find(&self, index: i32) -> Option<usize> {
        self.entries.iter().position(|tick| {
            tick.initialized && tick.index == index
        })
    }

    pub fn empty_slot(&self) -> Option<usize> {
        self.entries.iter().position(|tick| {
            !tick.initialized
        })
    }

    pub fn next_tick(
        &self,
        current_tick: i32,
        a_to_b: bool,
    ) -> Option<usize> {
        let mut selected: Option<usize> = None;

        for (i, tick) in self.entries.iter().enumerate() {
            if !tick.initialized {
                continue;
            }

            let eligible = if a_to_b {
                tick.index <= current_tick
            } else {
                tick.index > current_tick
            };

            if !eligible {
                continue;
            }

            match selected {
                None => selected = Some(i),

                Some(previous) => {
                    let previous_index =
                        self.entries[previous].index;

                    let better = if a_to_b {
                        tick.index > previous_index
                    } else {
                        tick.index < previous_index
                    };

                    if better {
                        selected = Some(i);
                    }
                }
            }
        }

        selected
    }
}

#[account]
pub struct Position {
    pub pool: Pubkey,
    pub owner: Pubkey,

    pub lower_tick: i32,
    pub upper_tick: i32,

    pub liquidity: u64,

    pub fee_checkpoint_a_x32: u128,
    pub fee_checkpoint_b_x32: u128,

    pub owed_a: u64,
    pub owed_b: u64,

    pub bump: u8,
}

impl Position {
    pub const SPACE: usize = 256;
}

#[event]
pub struct PoolCreated {
    pub pool: Pubkey,
    pub creator: Pubkey,
    pub pool_type: PoolType,
    pub mint_a: Pubkey,
    pub mint_b: Pubkey,
}

#[event]
pub struct SwapExecuted {
    pub pool: Pubkey,
    pub trader: Pubkey,

    pub a_to_b: bool,
    pub amount_in: u64,
    pub amount_out: u64,

    pub trading_fee: u64,
    pub protocol_fee: u64,
    pub fee_bps: u16,

    pub price_x32: u128,
    pub timestamp: i64,
}

#[event]
pub struct LiquidityChanged {
    pub pool: Pubkey,
    pub owner: Pubkey,

    pub added: bool,
    pub amount_a: u64,
    pub amount_b: u64,
    pub liquidity: u64,
}

#[event]
pub struct OracleUpdated {
    pub pool: Pubkey,
    pub price_x32: u128,
    pub publish_time: i64,
}

#[event]
pub struct PoolPauseChanged {
    pub pool: Pubkey,
    pub paused: bool,
}

#[event]
pub struct FeesCollected {
    pub pool: Pubkey,
    pub recipient: Pubkey,
    pub amount_a: u64,
    pub amount_b: u64,
    pub protocol: bool,
}

#[cfg(test)]
mod sizing_tests {
    use super::*;
    #[test]
    fn config_space_is_borsh_payload() {
        let config = Pool::test_fixture().config;
        let mut bytes = Vec::new();
        config.serialize(&mut bytes).unwrap();
        assert_eq!(bytes.len(), PoolConfig::SPACE);
        assert_eq!(PoolConfig::SPACE, 102);
    }
}
