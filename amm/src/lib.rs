
use anchor_lang::prelude::*;

use anchor_spl::token::{
    Mint,
    Token,
    TokenAccount,
};

pub mod state;
pub mod math;
pub mod constant_product;
pub mod concentrated_liquidity;
pub mod stable_swap;
pub mod adaptive;
pub mod liquidity;
pub mod fees;
pub mod oracle;
pub mod risk;
pub mod errors;
pub mod tick_array;
pub mod routing;
pub mod execution;
pub mod market_making;
pub mod inventory;
pub mod volatility;
pub mod adverse_selection;
pub mod agents;
pub mod governance;
pub mod analytics;

pub use state::*;
pub use errors::*;

// Development-only template ID. Replace with the actual Playground program
// public key before deployment (and regenerate the IDL). No keypair is included.
declare_id!("CS6xWEypTWhEMSS14uq2zC5pWMbAu1bMAuDsNww8oTP6");

#[program]
pub mod amm {
    use super::*;

    // =====================================================
    // POOL INITIALIZATION
    // =====================================================

    pub fn initialize_pool(
        ctx: Context<InitializePool>,
        nonce: u64,
        config: PoolConfig,
    ) -> Result<()> {
        config.validate()?;

        require_keys_neq!(
            ctx.accounts.mint_a.key(),
            ctx.accounts.mint_b.key(),
            AmmError::InvalidMint
        );

        require!(
            ctx.accounts.mint_a.decimals
                == ctx.accounts.mint_b.decimals,
            AmmError::InvalidDecimals
        );

        require!(
            ctx.accounts.mint_a.decimals <= 9,
            AmmError::InvalidDecimals
        );

        let clock = Clock::get()?;
        let now = clock.unix_timestamp;

        require!(
            now > 0,
            AmmError::InvalidTimestamp
        );

        let pool = &mut ctx.accounts.pool;

        pool.authority =
            ctx.accounts.creator.key();

        pool.creator =
            ctx.accounts.creator.key();

        pool.mint_a =
            ctx.accounts.mint_a.key();

        pool.mint_b =
            ctx.accounts.mint_b.key();

        pool.vault_a =
            ctx.accounts.vault_a.key();

        pool.vault_b =
            ctx.accounts.vault_b.key();

        pool.lp_mint =
            ctx.accounts.lp_mint.key();

        pool.ticks =
            ctx.accounts.ticks.key();

        pool.nonce = nonce;
        pool.bump = ctx.bumps.pool;
        pool.decimals = ctx.accounts.mint_a.decimals;
        pool.paused = false;

        pool.config = config;

        pool.reserve_a = 0;
        pool.reserve_b = 0;

        pool.lp_supply = 0;

        pool.protocol_fees_a = 0;
        pool.protocol_fees_b = 0;

        pool.position_fees_a = 0;
        pool.position_fees_b = 0;

        pool.active_liquidity = 0;

        pool.fee_growth_a_x32 = 0;
        pool.fee_growth_b_x32 = 0;

        pool.observation = Observation::default();
        pool.oracle = OracleSnapshot::default();

        pool.volume_a = 0;
        pool.volume_b = 0;
        pool.total_swaps = 0;

        pool.created_at = now;
        pool.updated_at = now;

        if config.pool_type.is_concentrated() {
            pool.current_tick = config.initial_tick;

            pool.sqrt_price_x32 =
                concentrated_liquidity::sqrt_price_at_tick(
                    config.initial_tick
                )?;
        } else {
            pool.current_tick = 0;
            pool.sqrt_price_x32 = 0;
        }

        ctx.accounts.ticks.pool = pool.key();

        ctx.accounts.ticks.entries =
            [Tick::default(); MAX_TICKS];

        risk::validate_pool_accounting(pool)?;

        emit!(PoolCreated {
            pool: pool.key(),
            creator: pool.creator,
            pool_type: config.pool_type,
            mint_a: pool.mint_a,
            mint_b: pool.mint_b,
        });

        msg!("AMM pool initialized");
        msg!("Pool: {}", pool.key());

        Ok(())
    }

    // =====================================================
    // FUNGIBLE LIQUIDITY
    // CPMM, StableSwap and Adaptive AMM
    // =====================================================

    pub fn add_liquidity(
        ctx: Context<FungibleLiquidity>,
        maximum_a: u64,
        maximum_b: u64,
        minimum_shares: u64,
        deadline: i64,
    ) -> Result<()> {
        let now = Clock::get()?.unix_timestamp;

        risk::validate_deadline(
            deadline,
            now
        )?;

        let market = &mut ctx.accounts.market;

        market.validate()?;

        liquidity::reconcile_lp_supply(
            &mut market.pool,
            ctx.accounts.lp_mint.supply
        )?;

        let quote = liquidity::add_liquidity(
            &mut market.pool,
            maximum_a,
            maximum_b,
            minimum_shares
        )?;

        market.deposit_pair(
            quote.amount_a,
            quote.amount_b
        )?;

        let nonce =
            market.pool.nonce.to_le_bytes();

        let bump = [market.pool.bump];

        let signer: &[&[u8]] = &[
            b"pool",
            market.pool.creator.as_ref(),
            &nonce,
            &bump,
        ];

        let signer_seeds = &[signer];

        liquidity::mint_lp_tokens(
            market.token_program.key(),
            ctx.accounts.lp_mint.to_account_info(),
            ctx.accounts.user_lp.to_account_info(),
            market.pool.to_account_info(),
            signer_seeds,
            quote.shares
        )?;

        market.record_observation(now)?;

        market.finish()?;

        ctx.accounts.lp_mint.reload()?;

        require_eq!(market.pool.lp_supply, ctx.accounts.lp_mint.supply, AmmError::InvariantViolation);

        emit!(LiquidityChanged {
            pool: market.pool.key(),
            owner: market.user.key(),

            added: true,

            amount_a: quote.amount_a,
            amount_b: quote.amount_b,
            liquidity: quote.shares,
        });

        Ok(())
    }

    pub fn remove_liquidity(
        ctx: Context<FungibleLiquidity>,
        shares: u64,
        minimum_a: u64,
        minimum_b: u64,
        deadline: i64,
    ) -> Result<()> {
        let now = Clock::get()?.unix_timestamp;

        risk::validate_deadline(
            deadline,
            now
        )?;

        let market = &mut ctx.accounts.market;

        market.validate()?;

        liquidity::reconcile_lp_supply(
            &mut market.pool,
            ctx.accounts.lp_mint.supply
        )?;

        require!(
            ctx.accounts.user_lp.amount >= shares,
            AmmError::InsufficientShares
        );

        // Withdrawals remain available when paused.
        let quote = liquidity::remove_liquidity(
            &mut market.pool,
            shares,
            minimum_a,
            minimum_b
        )?;

        liquidity::burn_lp_tokens(
            market.token_program.key(),
            ctx.accounts.lp_mint.to_account_info(),
            ctx.accounts.user_lp.to_account_info(),
            market.user.to_account_info(),
            shares
        )?;

        market.withdraw_pair(
            quote.amount_a,
            quote.amount_b
        )?;

        market.record_observation(now)?;

        market.finish()?;

        ctx.accounts.lp_mint.reload()?;

        require_eq!(market.pool.lp_supply, ctx.accounts.lp_mint.supply, AmmError::InvariantViolation);

        emit!(LiquidityChanged {
            pool: market.pool.key(),
            owner: market.user.key(),

            added: false,

            amount_a: quote.amount_a,
            amount_b: quote.amount_b,
            liquidity: shares,
        });

        Ok(())
    }

    // =====================================================
    // UNIVERSAL SWAP EXECUTION
    // All four AMM models
    // =====================================================

    pub fn swap(
        ctx: Context<Market>,
        amount_in: u64,
        minimum_amount_out: u64,
        a_to_b: bool,
        maximum_fee_bps: u16,
        sqrt_price_limit_x32: u64,
        deadline: i64,
    ) -> Result<()> {
        let now = Clock::get()?.unix_timestamp;

        let market = ctx.accounts;

        market.validate()?;

        risk::validate_swap(
            &market.pool,
            amount_in,
            deadline,
            now
        )?;

        let price_before =
            liquidity::pool_spot_price(
                &market.pool
            )?;

        let fee_bps = adaptive::execution_fee(
            &market.pool,
            a_to_b
        )?;

        require!(
            fee_bps <= maximum_fee_bps,
            AmmError::InvalidFee
        );

        let result = liquidity::execute_swap(
            &mut market.pool,
            &mut market.ticks,
            amount_in,
            a_to_b,
            fee_bps,
            sqrt_price_limit_x32
        )?;

        risk::minimum_output(
            result.amount_out,
            minimum_amount_out
        )?;

        let price_after =
            liquidity::pool_spot_price(
                &market.pool
            )?;

        risk::validate_price_transition(
            &market.pool,
            price_before,
            price_after,
            now
        )?;

        // All calculations and risk validation
        // occur before the token movements.

        if a_to_b {
            market.deposit_pair(
                amount_in,
                0
            )?;

            market.withdraw_pair(
                0,
                result.amount_out
            )?;

        } else {
            market.deposit_pair(
                0,
                amount_in
            )?;

            market.withdraw_pair(
                result.amount_out,
                0
            )?;
        }

        market.pool.record_volume(
            a_to_b,
            amount_in,
            result.amount_out
        )?;

        market.record_observation(now)?;

        market.finish()?;

        emit!(SwapExecuted {
            pool: market.pool.key(),
            trader: market.user.key(),

            a_to_b,
            amount_in,

            amount_out: result.amount_out,

            trading_fee: result.total_fee,
            protocol_fee: result.protocol_fee,

            fee_bps,

            price_x32: price_after,
            timestamp: now,
        });

        msg!(
            "Swap completed: {} input, {} output",
            amount_in,
            result.amount_out
        );

        Ok(())
    }

    // =====================================================
    // CONCENTRATED LIQUIDITY POSITIONS
    // =====================================================

    pub fn open_position(
        ctx: Context<OpenPosition>,
        lower_tick: i32,
        upper_tick: i32,
    ) -> Result<()> {
        let pool = &ctx.accounts.pool;

        risk::ensure_active(pool)?;

        require!(
            pool.is_concentrated(),
            AmmError::UnsupportedPoolType
        );

        concentrated_liquidity::validate_range(
            lower_tick,
            upper_tick
        )?;

        let position = &mut ctx.accounts.position;

        position.pool = pool.key();
        position.owner = ctx.accounts.owner.key();

        position.lower_tick = lower_tick;
        position.upper_tick = upper_tick;

        position.liquidity = 0;

        position.fee_checkpoint_a_x32 = 0;
        position.fee_checkpoint_b_x32 = 0;

        position.owed_a = 0;
        position.owed_b = 0;

        position.bump = ctx.bumps.position;

        msg!(
            "Position opened: {} to {}",
            lower_tick,
            upper_tick
        );

        Ok(())
    }

    pub fn increase_liquidity(
        ctx: Context<PositionAction>,
        liquidity_amount: u64,
        maximum_a: u64,
        maximum_b: u64,
        deadline: i64,
    ) -> Result<()> {
        let now = Clock::get()?.unix_timestamp;

        risk::validate_deadline(
            deadline,
            now
        )?;

        risk::validate_amount(
            liquidity_amount
        )?;

        let market = &mut ctx.accounts.market;

        market.validate()?;
        risk::ensure_active(&market.pool)?;

        let delta = math::to_i64(
            liquidity_amount
        )?;

        let amounts =
            concentrated_liquidity::modify_position(
                &mut market.pool,
                &mut market.ticks,
                &mut ctx.accounts.position,
                delta
            )?;

        risk::maximum_input(
            amounts.amount_a,
            maximum_a
        )?;

        risk::maximum_input(
            amounts.amount_b,
            maximum_b
        )?;

        market.deposit_pair(
            amounts.amount_a,
            amounts.amount_b
        )?;

        market.record_observation(now)?;
        market.finish()?;

        emit!(LiquidityChanged {
            pool: market.pool.key(),
            owner: market.user.key(),

            added: true,

            amount_a: amounts.amount_a,
            amount_b: amounts.amount_b,

            liquidity: liquidity_amount,
        });

        Ok(())
    }

    pub fn decrease_liquidity(
        ctx: Context<PositionAction>,
        liquidity_amount: u64,
        minimum_a: u64,
        minimum_b: u64,
        deadline: i64,
    ) -> Result<()> {
        let now = Clock::get()?.unix_timestamp;

        risk::validate_deadline(
            deadline,
            now
        )?;

        risk::validate_amount(
            liquidity_amount
        )?;

        let market = &mut ctx.accounts.market;

        market.validate()?;

        require!(
            ctx.accounts.position.liquidity
                >= liquidity_amount,
            AmmError::InsufficientLiquidity
        );

        let delta = math::to_i64(
            liquidity_amount
        )?;

        let negative_delta = delta
            .checked_neg()
            .ok_or_else(|| {
                error!(AmmError::MathOverflow)
            })?;

        // Users can remove positions even
        // if the pool has been paused.
        let amounts =
            concentrated_liquidity::modify_position(
                &mut market.pool,
                &mut market.ticks,
                &mut ctx.accounts.position,
                negative_delta
            )?;

        require!(
            amounts.amount_a >= minimum_a
                && amounts.amount_b >= minimum_b,
            AmmError::SlippageExceeded
        );

        market.withdraw_pair(
            amounts.amount_a,
            amounts.amount_b
        )?;

        market.record_observation(now)?;
        market.finish()?;

        emit!(LiquidityChanged {
            pool: market.pool.key(),
            owner: market.user.key(),

            added: false,

            amount_a: amounts.amount_a,
            amount_b: amounts.amount_b,

            liquidity: liquidity_amount,
        });

        Ok(())
    }

    pub fn collect_position_fees(
        ctx: Context<PositionAction>,
    ) -> Result<()> {
        let market = &mut ctx.accounts.market;

        market.validate()?;

        require!(
            market.pool.is_concentrated(),
            AmmError::UnsupportedPoolType
        );

        let amounts =
            concentrated_liquidity::collect_position_fees(
                &mut market.pool,
                &market.ticks,
                &mut ctx.accounts.position
            )?;

        market.withdraw_pair(
            amounts.amount_a,
            amounts.amount_b
        )?;

        market.finish()?;

        emit!(FeesCollected {
            pool: market.pool.key(),
            recipient: market.user.key(),

            amount_a: amounts.amount_a,
            amount_b: amounts.amount_b,

            protocol: false,
        });

        Ok(())
    }

    pub fn close_position(
        ctx: Context<ClosePosition>,
    ) -> Result<()> {
        concentrated_liquidity::validate_close_position(
            &ctx.accounts.position
        )?;

        msg!("Liquidity position closed");

        // The Anchor close constraint returns
        // the account rent to the position owner.

        Ok(())
    }

    // =====================================================
    // ORACLE AND MARKET OBSERVATIONS
    // =====================================================

    pub fn update_oracle(
        ctx: Context<UpdateOracle>,
    ) -> Result<()> {
        let now = Clock::get()?.unix_timestamp;

        let pool = &mut ctx.accounts.pool;

        let config = pool.config;

        oracle::update_snapshot(
            &mut pool.oracle,
            &config,
            &ctx.accounts.price_update_a.to_account_info(),
            &ctx.accounts.price_update_b.to_account_info(),
            now
        )?;

        pool.updated_at = now;

        let publish_time =
            pool.oracle.publish_time_a.min(
                pool.oracle.publish_time_b
            );

        emit!(OracleUpdated {
            pool: pool.key(),
            price_x32: pool.oracle.price_x32,
            publish_time,
        });

        Ok(())
    }

    // =====================================================
    // QUOTATIONS
    // Read-only return data
    // =====================================================

    pub fn quote_swap(
        ctx: Context<ReadPool>,
        amount_in: u64,
        a_to_b: bool,
    ) -> Result<u64> {
        let pool = &ctx.accounts.pool;

        let now = Clock::get()?.unix_timestamp;

        risk::ensure_active(pool)?;

        risk::validate_oracle(
            pool,
            now
        )?;

        risk::validate_depeg(pool)?;

        require!(
            !pool.is_concentrated(),
            AmmError::UnsupportedPoolType
        );

        let fee_bps =
            adaptive::execution_fee(
                pool,
                a_to_b
            )?;

        let quote =
            liquidity::quote_fungible_swap(
                pool,
                amount_in,
                a_to_b,
                fee_bps
            )?;

        // This is an indicative curve quotation.
        // The execution instruction additionally
        // validates post-swap price and vault solvency.

        Ok(quote.amount_out)
    }

    pub fn quote_add_liquidity(
        ctx: Context<ReadPool>,
        maximum_a: u64,
        maximum_b: u64,
    ) -> Result<u64> {
        let quote =
            liquidity::quote_add_liquidity(
                &ctx.accounts.pool,
                maximum_a,
                maximum_b
            )?;

        Ok(quote.shares)
    }

    pub fn get_spot_price(
        ctx: Context<ReadPool>,
    ) -> Result<u128> {
        liquidity::pool_spot_price(
            &ctx.accounts.pool
        )
    }

    pub fn get_execution_fee(
        ctx: Context<ReadPool>,
        a_to_b: bool,
    ) -> Result<u16> {
        let now = Clock::get()?.unix_timestamp;

        risk::validate_oracle(
            &ctx.accounts.pool,
            now
        )?;

        adaptive::execution_fee(
            &ctx.accounts.pool,
            a_to_b
        )
    }

    // =====================================================
    // PROTOCOL FEES
    // =====================================================

    pub fn collect_protocol_fees(
        ctx: Context<Market>,
        amount_a: u64,
        amount_b: u64,
    ) -> Result<()> {
        let market = ctx.accounts;

        market.validate()?;

        require_keys_eq!(
            market.user.key(),
            market.pool.authority,
            AmmError::Unauthorized
        );

        liquidity::collect_protocol_fees(
            &mut market.pool,
            amount_a,
            amount_b
        )?;

        market.withdraw_pair(
            amount_a,
            amount_b
        )?;

        market.finish()?;

        emit!(FeesCollected {
            pool: market.pool.key(),
            recipient: market.user.key(),

            amount_a,
            amount_b,

            protocol: true,
        });

        Ok(())
    }

    // =====================================================
    // ADMINISTRATIVE INSTRUCTIONS
    // =====================================================

    /// Permissionless reconciliation of external LP burns. A fully burned
    /// funded pool is paused with its residual reserves preserved.
    pub fn sync_lp_supply(ctx: Context<SyncLpSupply>) -> Result<()> {
        liquidity::reconcile_lp_supply(&mut ctx.accounts.pool, ctx.accounts.lp_mint.supply)?;
        Ok(())
    }

    pub fn set_pool_paused(
        ctx: Context<AdminPool>,
        paused: bool,
    ) -> Result<()> {
        let pool = &mut ctx.accounts.pool;

        if !paused && !pool.is_concentrated() && pool.lp_supply == 0 {
            require!(pool.reserve_a == 0 && pool.reserve_b == 0, AmmError::InvariantViolation);
        }
        pool.paused = paused;

        pool.updated_at =
            Clock::get()?.unix_timestamp;

        emit!(PoolPauseChanged {
            pool: pool.key(),
            paused,
        });

        Ok(())
    }

    pub fn update_fee_config(
        ctx: Context<AdminPool>,
        base_fee_bps: u16,
        max_fee_bps: u16,
        protocol_fee_share_bps: u16,
    ) -> Result<()> {
        let pool = &mut ctx.accounts.pool;

        let mut config = pool.config;

        config.base_fee_bps = base_fee_bps;
        config.max_fee_bps = max_fee_bps;

        config.protocol_fee_share_bps =
            protocol_fee_share_bps;

        config.validate()?;

        pool.config = config;

        pool.updated_at =
            Clock::get()?.unix_timestamp;

        Ok(())
    }

    pub fn update_adaptive_config(
        ctx: Context<AdminPool>,
        volatility_weight_bps: u16,
        inventory_weight_bps: u16,
    ) -> Result<()> {
        let pool = &mut ctx.accounts.pool;

        require!(
            pool.config.pool_type.is_adaptive(),
            AmmError::UnsupportedPoolType
        );

        let mut config = pool.config;

        config.volatility_weight_bps =
            volatility_weight_bps;

        config.inventory_weight_bps =
            inventory_weight_bps;

        config.validate()?;

        pool.config = config;

        pool.updated_at =
            Clock::get()?.unix_timestamp;

        Ok(())
    }

    pub fn transfer_authority(
        ctx: Context<AdminPool>,
        new_authority: Pubkey,
    ) -> Result<()> {
        require_keys_neq!(
            new_authority,
            Pubkey::default(),
            AmmError::InvalidConfiguration
        );

        let pool = &mut ctx.accounts.pool;

        pool.authority = new_authority;

        pool.updated_at =
            Clock::get()?.unix_timestamp;

        // Creator remains unchanged because it is
        // part of the immutable pool PDA seeds.

        Ok(())
    }
}

// =========================================================
// ANCHOR ACCOUNT CONTEXTS
// =========================================================

#[derive(Accounts)]
#[instruction(nonce: u64)]
pub struct InitializePool<'info> {
    #[account(mut)]
    pub creator: Signer<'info>,

    pub mint_a: Account<'info, Mint>,

    pub mint_b: Account<'info, Mint>,

    #[account(
        init,
        payer = creator,
        space = Pool::SPACE,
        seeds = [
            b"pool",
            creator.key().as_ref(),
            &nonce.to_le_bytes()
        ],
        bump
    )]
    pub pool: Box<Account<'info, Pool>>,

    #[account(
        init,
        payer = creator,
        seeds = [
            b"vault-a",
            pool.key().as_ref()
        ],
        bump,
        token::mint = mint_a,
        token::authority = pool
    )]
    pub vault_a: Box<Account<'info, TokenAccount>>,

    #[account(
        init,
        payer = creator,
        seeds = [
            b"vault-b",
            pool.key().as_ref()
        ],
        bump,
        token::mint = mint_b,
        token::authority = pool
    )]
    pub vault_b: Box<Account<'info, TokenAccount>>,

    #[account(
        init,
        payer = creator,
        seeds = [
            b"lp",
            pool.key().as_ref()
        ],
        bump,
        mint::decimals = 6,
        mint::authority = pool
    )]
    pub lp_mint: Box<Account<'info, Mint>>,

    #[account(
        init,
        payer = creator,
        space = TickBook::SPACE,
        seeds = [
            b"ticks",
            pool.key().as_ref()
        ],
        bump
    )]
    pub ticks: Box<Account<'info, TickBook>>,

    pub token_program: Program<'info, Token>,

    pub system_program: Program<'info, System>,

    pub rent: Sysvar<'info, Rent>,
}

// =========================================================
// SHARED MARKET ACCOUNTS
// =========================================================

#[derive(Accounts)]
pub struct Market<'info> {
    pub user: Signer<'info>,

    #[account(
        mut,
        seeds = [
            b"pool",
            pool.creator.as_ref(),
            &pool.nonce.to_le_bytes()
        ],
        bump = pool.bump,
        has_one = vault_a,
        has_one = vault_b,
        has_one = ticks,
        has_one = mint_a,
        has_one = mint_b
    )]
    pub pool: Box<Account<'info, Pool>>,

    #[account(
        constraint =
            mint_a.decimals == pool.decimals
            @ AmmError::InvalidDecimals
    )]
    pub mint_a: Account<'info, Mint>,

    #[account(
        constraint =
            mint_b.decimals == pool.decimals
            @ AmmError::InvalidDecimals
    )]
    pub mint_b: Account<'info, Mint>,

    #[account(
        mut,
        seeds = [
            b"vault-a",
            pool.key().as_ref()
        ],
        bump,
        constraint =
            vault_a.mint == pool.mint_a
            @ AmmError::InvalidMint,
        constraint =
            vault_a.owner == pool.key()
            @ AmmError::InvalidVault
    )]
    pub vault_a: Box<Account<'info, TokenAccount>>,

    #[account(
        mut,
        seeds = [
            b"vault-b",
            pool.key().as_ref()
        ],
        bump,
        constraint =
            vault_b.mint == pool.mint_b
            @ AmmError::InvalidMint,
        constraint =
            vault_b.owner == pool.key()
            @ AmmError::InvalidVault
    )]
    pub vault_b: Box<Account<'info, TokenAccount>>,

    #[account(
        mut,
        constraint =
            user_a.mint == pool.mint_a
            @ AmmError::InvalidMint,
        constraint =
            user_a.owner == user.key()
            @ AmmError::InvalidTokenAccount
    )]
    pub user_a: Box<Account<'info, TokenAccount>>,

    #[account(
        mut,
        constraint =
            user_b.mint == pool.mint_b
            @ AmmError::InvalidMint,
        constraint =
            user_b.owner == user.key()
            @ AmmError::InvalidTokenAccount
    )]
    pub user_b: Box<Account<'info, TokenAccount>>,

    #[account(
        mut,
        seeds = [
            b"ticks",
            pool.key().as_ref()
        ],
        bump,
        constraint =
            ticks.pool == pool.key()
            @ AmmError::InvalidVault
    )]
    pub ticks: Box<Account<'info, TickBook>>,

    pub token_program: Program<'info, Token>,
}

// =========================================================
// FUNGIBLE LP ACCOUNTS
// =========================================================

#[derive(Accounts)]
pub struct FungibleLiquidity<'info> {
    pub market: Market<'info>,

    #[account(
        mut,
        address = market.pool.lp_mint
            @ AmmError::InvalidMint,
        seeds = [
            b"lp",
            market.pool.key().as_ref()
        ],
        bump
    )]
    pub lp_mint: Box<Account<'info, Mint>>,

    #[account(
        mut,
        constraint =
            user_lp.mint == lp_mint.key()
            @ AmmError::InvalidMint,
        constraint =
            user_lp.owner == market.user.key()
            @ AmmError::InvalidTokenAccount
    )]
    pub user_lp: Box<Account<'info, TokenAccount>>,
}

// =========================================================
// CONCENTRATED POSITION ACCOUNTS
// =========================================================

#[derive(Accounts)]
#[instruction(lower_tick: i32, upper_tick: i32)]
pub struct OpenPosition<'info> {
    #[account(mut)]
    pub owner: Signer<'info>,

    #[account(
        seeds = [
            b"pool",
            pool.creator.as_ref(),
            &pool.nonce.to_le_bytes()
        ],
        bump = pool.bump
    )]
    pub pool: Box<Account<'info, Pool>>,

    #[account(
        init,
        payer = owner,
        space = Position::SPACE,
        seeds = [
            b"position",
            pool.key().as_ref(),
            owner.key().as_ref(),
            &lower_tick.to_le_bytes(),
            &upper_tick.to_le_bytes()
        ],
        bump
    )]
    pub position: Box<Account<'info, Position>>,

    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct PositionAction<'info> {
    pub market: Market<'info>,

    #[account(
        mut,
        seeds = [
            b"position",
            market.pool.key().as_ref(),
            market.user.key().as_ref(),
            &position.lower_tick.to_le_bytes(),
            &position.upper_tick.to_le_bytes()
        ],
        bump = position.bump,
        constraint =
            position.pool == market.pool.key()
            @ AmmError::InvalidPosition,
        constraint =
            position.owner == market.user.key()
            @ AmmError::Unauthorized
    )]
    pub position: Box<Account<'info, Position>>,
}

#[derive(Accounts)]
pub struct ClosePosition<'info> {
    #[account(mut)]
    pub owner: Signer<'info>,

    #[account(
        mut,
        close = owner,
        has_one = owner,
        seeds = [
            b"position",
            position.pool.as_ref(),
            owner.key().as_ref(),
            &position.lower_tick.to_le_bytes(),
            &position.upper_tick.to_le_bytes()
        ],
        bump = position.bump
    )]
    pub position: Box<Account<'info, Position>>,
}

// =========================================================
// ORACLE ACCOUNTS
// =========================================================

#[derive(Accounts)]
pub struct UpdateOracle<'info> {
    pub caller: Signer<'info>,

    #[account(
        mut,
        seeds = [
            b"pool",
            pool.creator.as_ref(),
            &pool.nonce.to_le_bytes()
        ],
        bump = pool.bump
    )]
    pub pool: Box<Account<'info, Pool>>,

    /// CHECK:
    /// Validated inside oracle::verify_price
    /// for owner, discriminator, verification level,
    /// configured feed ID, confidence and timestamp.
    pub price_update_a: UncheckedAccount<'info>,

    /// CHECK:
    /// Validated by the same Pyth verification logic.
    pub price_update_b: UncheckedAccount<'info>,
}

// =========================================================
// READ-ONLY POOL ACCOUNT
// =========================================================

#[derive(Accounts)]
pub struct ReadPool<'info> {
    #[account(
        seeds = [
            b"pool",
            pool.creator.as_ref(),
            &pool.nonce.to_le_bytes()
        ],
        bump = pool.bump
    )]
    pub pool: Box<Account<'info, Pool>>,
}

// =========================================================
// ADMINISTRATIVE ACCOUNTS
// =========================================================

#[derive(Accounts)]
pub struct SyncLpSupply<'info> {
    #[account(mut, seeds = [b"pool", pool.creator.as_ref(), &pool.nonce.to_le_bytes()], bump = pool.bump, has_one = lp_mint)]
    pub pool: Box<Account<'info, Pool>>,
    #[account(seeds = [b"lp", pool.key().as_ref()], bump)]
    pub lp_mint: Account<'info, Mint>,
}

#[derive(Accounts)]
pub struct AdminPool<'info> {
    pub authority: Signer<'info>,

    #[account(
        mut,
        has_one = authority,
        seeds = [
            b"pool",
            pool.creator.as_ref(),
            &pool.nonce.to_le_bytes()
        ],
        bump = pool.bump
    )]
    pub pool: Box<Account<'info, Pool>>,
}

// =========================================================
// SHARED MARKET ACCOUNT IMPLEMENTATION
// =========================================================

impl<'info> Market<'info> {
    pub fn validate(&self) -> Result<()> {
        require_keys_neq!(
            self.pool.mint_a,
            self.pool.mint_b,
            AmmError::InvalidMint
        );

        require_keys_neq!(
            self.vault_a.key(),
            self.vault_b.key(),
            AmmError::InvalidVault
        );

        require_keys_neq!(
            self.user_a.key(),
            self.vault_a.key(),
            AmmError::InvalidTokenAccount
        );

        require_keys_neq!(
            self.user_b.key(),
            self.vault_b.key(),
            AmmError::InvalidTokenAccount
        );

        require_keys_eq!(
            self.ticks.pool,
            self.pool.key(),
            AmmError::InvalidVault
        );

        risk::validate_vaults(
            &self.pool,
            self.vault_a.amount,
            self.vault_b.amount
        )?;

        risk::validate_pool_accounting(
            &self.pool
        )?;

        Ok(())
    }

    pub fn deposit_pair(
        &self,
        amount_a: u64,
        amount_b: u64,
    ) -> Result<()> {
        let token_program =
            self.token_program.key();

        if amount_a > 0 {
            liquidity::transfer_tokens(
                token_program,
                self.user_a.to_account_info(),
                self.vault_a.to_account_info(),
                self.mint_a.to_account_info(),
                self.user.to_account_info(),
                self.pool.decimals,
                amount_a
            )?;
        }

        if amount_b > 0 {
            liquidity::transfer_tokens(
                token_program,
                self.user_b.to_account_info(),
                self.vault_b.to_account_info(),
                self.mint_b.to_account_info(),
                self.user.to_account_info(),
                self.pool.decimals,
                amount_b
            )?;
        }

        Ok(())
    }

    pub fn withdraw_pair(
        &self,
        amount_a: u64,
        amount_b: u64,
    ) -> Result<()> {
        let nonce = self.pool.nonce.to_le_bytes();

        let bump = [self.pool.bump];

        let signer: &[&[u8]] = &[
            b"pool",
            self.pool.creator.as_ref(),
            &nonce,
            &bump,
        ];

        let signer_seeds = &[signer];

        let token_program =
            self.token_program.key();

        if amount_a > 0 {
            liquidity::transfer_from_vault(
                token_program,
                self.vault_a.to_account_info(),
                self.user_a.to_account_info(),
                self.mint_a.to_account_info(),
                self.pool.to_account_info(),
                signer_seeds,
                self.pool.decimals,
                amount_a
            )?;
        }

        if amount_b > 0 {
            liquidity::transfer_from_vault(
                token_program,
                self.vault_b.to_account_info(),
                self.user_b.to_account_info(),
                self.mint_b.to_account_info(),
                self.pool.to_account_info(),
                signer_seeds,
                self.pool.decimals,
                amount_b
            )?;
        }

        Ok(())
    }

    pub fn record_observation(
        &mut self,
        now: i64,
    ) -> Result<()> {
        let price =
            liquidity::pool_spot_price(
                &self.pool
            )?;

        oracle::record_observation(
            &mut self.pool.observation,
            price,
            now
        )?;

        self.pool.updated_at = now;

        Ok(())
    }

    pub fn finish(&mut self) -> Result<()> {
        // Reload actual SPL token balances after
        // all token program CPIs have completed.

        self.vault_a.reload()?;
        self.vault_b.reload()?;

        risk::validate_vaults(
            &self.pool,
            self.vault_a.amount,
            self.vault_b.amount
        )?;

        risk::validate_pool_accounting(
            &self.pool
        )?;

        Ok(())
    }
}
