use anchor_lang::prelude::*;

#[error_code]
pub enum AmmError {
    #[msg("Arithmetic overflow or underflow")]
    MathOverflow,

    #[msg("Division by zero")]
    DivisionByZero,

    #[msg("Invalid amount")]
    InvalidAmount,

    #[msg("Amount exceeds protocol limits")]
    AmountTooLarge,

    #[msg("Invalid pool type")]
    InvalidPoolType,

    #[msg("Instruction is unsupported by this pool type")]
    UnsupportedPoolType,

    #[msg("Invalid pool configuration")]
    InvalidConfiguration,

    #[msg("Pool is paused")]
    PoolPaused,

    #[msg("Unauthorized operation")]
    Unauthorized,

    #[msg("Invalid token mint")]
    InvalidMint,

    #[msg("Token mint decimals must match")]
    InvalidDecimals,

    #[msg("Invalid vault")]
    InvalidVault,

    #[msg("Vault balance is below accounted liabilities")]
    VaultDeficit,

    #[msg("Invalid token account")]
    InvalidTokenAccount,

    #[msg("Insufficient liquidity")]
    InsufficientLiquidity,

    #[msg("Insufficient LP shares")]
    InsufficientShares,

    #[msg("Slippage tolerance exceeded")]
    SlippageExceeded,

    #[msg("Swap output is zero")]
    ZeroOutput,

    #[msg("Invalid fee configuration")]
    InvalidFee,

    #[msg("AMM invariant violation")]
    InvariantViolation,

    #[msg("Invalid amplification factor")]
    InvalidAmplification,

    #[msg("StableSwap calculation did not converge")]
    NonConvergence,

    #[msg("Invalid tick")]
    InvalidTick,

    #[msg("Invalid tick range")]
    InvalidTickRange,

    #[msg("Tick book is full")]
    TickBookFull,

    #[msg("Tick is not initialized")]
    TickNotInitialized,

    #[msg("Invalid square root price")]
    InvalidSqrtPrice,

    #[msg("Invalid liquidity position")]
    InvalidPosition,

    #[msg("Position is not empty")]
    PositionNotEmpty,

    #[msg("Position liquidity limit exceeded")]
    LiquidityLimit,

    #[msg("Maximum tick crossings exceeded")]
    CrossingLimit,

    #[msg("Invalid oracle account")]
    InvalidOracle,

    #[msg("Oracle account is not fully verified")]
    OracleUnverified,

    #[msg("Oracle feed ID does not match")]
    InvalidFeed,

    #[msg("Oracle price is stale")]
    StaleOracle,

    #[msg("Oracle confidence interval is too wide")]
    OracleConfidence,

    #[msg("Invalid oracle price")]
    InvalidOraclePrice,

    #[msg("Oracle update is older than the stored update")]
    OracleReplay,

    #[msg("Price deviation exceeds the configured limit")]
    PriceDeviation,

    #[msg("Stablecoin depeg protection triggered")]
    DepegDetected,

    #[msg("Transaction deadline has expired")]
    DeadlineExceeded,

    #[msg("Invalid timestamp")]
    InvalidTimestamp,

    #[msg("Invalid adaptive fee parameters")]
    InvalidAdaptiveParameters,

    #[msg("Pool is not empty")]
    PoolNotEmpty,

    // =========================================================
    // NEW ERRORS (appended only; existing codes unchanged)
    // =========================================================

    #[msg("Invalid execution parameters")]
    InvalidExecutionParameters,

    #[msg("Transaction has expired by slot")]
    SlotExpired,

    #[msg("Invalid swap route")]
    InvalidRoute,

    #[msg("Route contains a duplicate pool")]
    DuplicateRoutePool,

    #[msg("Invalid tick array account")]
    InvalidTickArray,

    #[msg("Unsupported account version")]
    UnsupportedAccountVersion,

    #[msg("Price impact exceeds the configured limit")]
    ExcessivePriceImpact,

    #[msg("Market-making quote is stale")]
    StaleQuote,

    #[msg("Invalid inventory configuration")]
    InvalidInventoryConfiguration,

    #[msg("Governance action not authorized")]
    GovernanceViolation,

    #[msg("Timelock has not elapsed")]
    TimelockViolation,

    #[msg("Insufficient observations for statistics")]
    InsufficientObservations,

    #[msg("Invalid analytics state")]
    InvalidAnalyticsState,

    #[msg("Arithmetic precision failure")]
    PrecisionFailure,

    #[msg("Risk authorization rejected the operation")]
    RiskRejection,

    #[msg("Invalid bid and ask spread")]
    InvalidSpread,

    #[msg("Market-making model is not enabled")]
    MarketMakingDisabled,

    #[msg("Inventory exposure exceeds the configured limit")]
    InventoryExposureExceeded,
}
