//! routing.rs — multi-pool, cross-model atomic swap routes.
//!
//! The Anchor program independently validates a client-supplied route:
//! mint continuity between legs, pool identity uniqueness, bounded
//! route length, per-leg fee aggregation and route-level price
//! impact. Settlement stays atomic: any failing leg reverts the
//! whole transaction. No user-supplied program is ever invoked.

use anchor_lang::prelude::*;

use crate::errors::AmmError;

pub const MAX_ROUTE_LEGS: usize = 4;

#[derive(
    AnchorSerialize,
    AnchorDeserialize,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
)]
pub enum LegModel {
    ConstantProduct,
    StableSwap,
    ConcentratedLiquidity,
    Adaptive,
    MarketMaking,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug)]
pub struct RouteLeg {
    pub pool: Pubkey,
    pub model: LegModel,
    pub input_mint: Pubkey,
    pub output_mint: Pubkey,
    /// Cap the leg may consume; settlement uses the actual
    /// computed amount bounded by this value.
    pub max_amount_in: u64,
    pub minimum_amount_out: u64,
    /// Concentrated-liquidity legs only; zero otherwise.
    pub sqrt_price_limit_x32: u64,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, Default)]
pub struct RouteLegResult {
    pub amount_in: u64,
    pub amount_out: u64,
    pub total_fee: u64,
    pub protocol_fee: u64,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, Default)]
pub struct RouteResult {
    pub amount_in: u64,
    pub amount_out: u64,
    pub total_fee: u64,
    pub protocol_fee: u64,
    pub price_impact_bps: u64,
    pub legs: [RouteLegResult; MAX_ROUTE_LEGS],
    pub legs_used: u8,
}

/// Static route validation independent of pool state.
pub struct RouteContext {
    pub legs: Vec<RouteLeg>,
}

impl RouteContext {
    pub fn new(legs: Vec<RouteLeg>) -> Result<Self> {
        require!(
            !legs.is_empty() && legs.len() <= MAX_ROUTE_LEGS,
            AmmError::InvalidRoute
        );

        Ok(Self { legs })
    }

    /// Input of leg i+1 must equal output of leg i: the route is
    /// a single continuous token path.
    pub fn validate_mint_continuity(&self) -> Result<()> {
        for window in self.legs.windows(2) {
            require_keys_eq!(
                window[0].output_mint,
                window[1].input_mint,
                AmmError::InvalidRoute
            );
        }

        Ok(())
    }

    /// A pool may appear at most once: replaying the same pool
    /// inside one route would double-count its price impact.
    pub fn validate_no_duplicate_pools(&self) -> Result<()> {
        for i in 0..self.legs.len() {
            for j in (i + 1)..self.legs.len() {
                require_keys_neq!(
                    self.legs[i].pool,
                    self.legs[j].pool,
                    AmmError::DuplicateRoutePool
                );
            }
        }

        Ok(())
    }

    /// Input and output mints of every leg must differ.
    pub fn validate_no_self_swaps(&self) -> Result<()> {
        for leg in &self.legs {
            require_keys_neq!(
                leg.input_mint,
                leg.output_mint,
                AmmError::InvalidRoute
            );
        }

        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        self.validate_mint_continuity()?;
        self.validate_no_duplicate_pools()?;
        self.validate_no_self_swaps()?;

        for leg in &self.legs {
            require!(
                leg.max_amount_in > 0,
                AmmError::InvalidRoute
            );

            if leg.model == LegModel::ConcentratedLiquidity {
                require!(
                    leg.sqrt_price_limit_x32 > 0,
                    AmmError::InvalidRoute
                );
            }
        }

        Ok(())
    }

    pub fn first_input_mint(&self) -> Pubkey {
        self.legs[0].input_mint
    }

    pub fn final_output_mint(&self) -> Pubkey {
        self.legs[self.legs.len() - 1].output_mint
    }

    /// Deterministic simulation bookkeeping: propagate an amount
    /// through the legs applying each leg's caps, without touching
    /// pool state. Actual execution replaces each step with the
    /// curve quotation.
    pub fn simulate_caps(&self, amount_in: u64) -> Result<u64> {
        let mut amount = amount_in;

        for leg in &self.legs {
            amount = amount.min(leg.max_amount_in);
        }

        Ok(amount)
    }
}

/// Aggregate per-leg results, enforcing each leg's slippage bound
/// and computing route-level fee totals and price impact.
pub fn aggregate_route(
    route: &RouteContext,
    leg_results: &[RouteLegResult],
    spot_before_x32: u128,
    spot_after_x32: u128,
) -> Result<RouteResult> {
    require!(
        leg_results.len() == route.legs.len(),
        AmmError::InvalidRoute
    );

    let mut result = RouteResult {
        legs_used: leg_results.len() as u8,
        ..RouteResult::default()
    };

    for (leg, leg_result) in route.legs.iter().zip(leg_results) {
        require!(
            leg_result.amount_out >= leg.minimum_amount_out,
            AmmError::SlippageExceeded
        );

        require!(
            leg_result.amount_in <= leg.max_amount_in,
            AmmError::SlippageExceeded
        );

        result.amount_in = crate::math::add_u64(
            result.amount_in,
            leg_result.amount_in
        )?;

        result.amount_out = crate::math::add_u64(
            result.amount_out,
            leg_result.amount_out
        )?;

        result.total_fee = crate::math::add_u64(
            result.total_fee,
            leg_result.total_fee
        )?;

        result.protocol_fee = crate::math::add_u64(
            result.protocol_fee,
            leg_result.protocol_fee
        )?;
    }

    if spot_before_x32 > 0 {
        result.price_impact_bps = crate::math::deviation_bps(
            spot_after_x32,
            spot_before_x32
        )?;
    }

    Ok(result)
}

/// Route-level risk gate: reject routes whose aggregate impact
/// breaches a configured bound.
pub fn enforce_route_impact(
    result: &RouteResult,
    maximum_impact_bps: u64,
) -> Result<()> {
    require!(
        result.price_impact_bps <= maximum_impact_bps,
        AmmError::ExcessivePriceImpact
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::prelude::Pubkey;

    fn leg(input: Pubkey, output: Pubkey) -> RouteLeg {
        RouteLeg {
            pool: Pubkey::new_unique(),
            model: LegModel::ConstantProduct,
            input_mint: input,
            output_mint: output,
            max_amount_in: 1_000,
            minimum_amount_out: 0,
            sqrt_price_limit_x32: 0,
        }
    }

    #[test]
    fn continuity_is_enforced() {
        let (a, b, c) = (
            Pubkey::new_unique(),
            Pubkey::new_unique(),
            Pubkey::new_unique(),
        );

        let good = RouteContext::new(vec![
            leg(a, b),
            leg(b, c),
        ]).unwrap();

        assert!(good.validate().is_ok());

        let bad = RouteContext::new(vec![
            leg(a, b),
            leg(a, c),
        ]).unwrap();

        assert!(bad.validate().is_err());
    }

    #[test]
    fn duplicate_pools_rejected() {
        let (a, b) = (
            Pubkey::new_unique(),
            Pubkey::new_unique(),
        );

        let mut duplicate = leg(a, b);
        duplicate.pool = Pubkey::new_unique();

        let mut route = vec![leg(a, b), duplicate];

        route[1].pool = route[0].pool;

        let context = RouteContext::new(route).unwrap();

        assert!(context.validate().is_err());
    }

    #[test]
    fn route_length_is_bounded() {
        let mints: Vec<Pubkey> = (0..MAX_ROUTE_LEGS + 2)
            .map(|_| Pubkey::new_unique())
            .collect();

        let legs: Vec<RouteLeg> = mints
            .windows(2)
            .map(|w| leg(w[0], w[1]))
            .collect();

        assert!(RouteContext::new(legs).is_err());
    }
}
