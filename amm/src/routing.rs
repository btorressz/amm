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
    pub amount_in: u64, // first input mint only
    pub amount_out: u64, // final output mint only
    pub input_mint: Pubkey,
    pub output_mint: Pubkey,
    pub fees_by_mint: [MintFee; MAX_ROUTE_LEGS],
    pub fee_mints_used: u8,
    pub price_impact_bps: u64,
    pub legs: [RouteLegResult; MAX_ROUTE_LEGS],
    pub legs_used: u8,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, Default)]
pub struct MintFee {
    pub mint: Pubkey,
    pub total_fee: u64,
    pub protocol_fee: u64,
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
        require!(!self.legs.is_empty() && self.legs.len() <= MAX_ROUTE_LEGS, AmmError::InvalidRoute);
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

    /// Single-leg cap helper only. Multi-leg simulations require real
    /// curve quotations and intermediate amounts in each leg's mint.
    pub fn simulate_caps(&self, amount_in: u64) -> Result<u64> {
        self.validate()?;
        // Caps are denominated in each leg's input mint. Without curve
        // quotations, a multi-leg cap simulation is dimensionally invalid.
        require!(self.legs.len() == 1, AmmError::InvalidRoute);
        Ok(amount_in.min(self.legs[0].max_amount_in))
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
    route.validate()?;
    require!(leg_results.len() == route.legs.len(), AmmError::InvalidRoute);
    require!(spot_before_x32 > 0 && spot_after_x32 > 0, AmmError::InvalidOraclePrice);
    let mut result = RouteResult {
        amount_in: leg_results[0].amount_in,
        amount_out: leg_results[leg_results.len()-1].amount_out,
        input_mint: route.first_input_mint(),
        output_mint: route.final_output_mint(),
        legs_used: leg_results.len() as u8,
        ..RouteResult::default()
    };
    for (i, (leg, fill)) in route.legs.iter().zip(leg_results).enumerate() {
        require!(fill.amount_in > 0 && fill.amount_out > 0, AmmError::InvalidAmount);
        require!(fill.amount_out >= leg.minimum_amount_out && fill.amount_in <= leg.max_amount_in, AmmError::SlippageExceeded);
        require!(fill.protocol_fee <= fill.total_fee && fill.total_fee <= fill.amount_in, AmmError::InvalidFee);
        if i > 0 {
            require!(leg_results[i-1].amount_out == fill.amount_in, AmmError::InvalidRoute);
        }
        result.legs[i] = *fill;
        let used = result.fee_mints_used as usize;
        let slot = match result.fees_by_mint[..used].iter().position(|f| f.mint == leg.input_mint) {
            Some(j) => j,
            None => {
                require!(used < MAX_ROUTE_LEGS, AmmError::InvalidRoute);
                result.fees_by_mint[used].mint = leg.input_mint;
                result.fee_mints_used += 1;
                used
            }
        };
        let fee = &mut result.fees_by_mint[slot];
        fee.total_fee = crate::math::add_u64(fee.total_fee, fill.total_fee)?;
        fee.protocol_fee = crate::math::add_u64(fee.protocol_fee, fill.protocol_fee)?;
    }
    // Both prices must be denominated in final-output units per original input.
    result.price_impact_bps = crate::math::deviation_bps(spot_after_x32, spot_before_x32)?;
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

#[cfg(test)]
mod accounting_regressions {
    use super::*;
    #[test]
    fn separate_mint_fees_and_contiguous_amounts() {
        let a=Pubkey::new_unique(); let b=Pubkey::new_unique(); let c=Pubkey::new_unique();
        let leg = |input_mint,output_mint| RouteLeg {pool: Pubkey::new_unique(), model: LegModel::ConstantProduct, input_mint, output_mint, max_amount_in: 1000, minimum_amount_out: 1, sqrt_price_limit_x32: 0};
        let route=RouteContext::new(vec![leg(a,b),leg(b,c)]).unwrap();
        let mut fills=[RouteLegResult{amount_in:100,amount_out:200,total_fee:3,protocol_fee:1},RouteLegResult{amount_in:200,amount_out:300,total_fee:6,protocol_fee:2}];
        let r=aggregate_route(&route,&fills,1<<32,1<<32).unwrap();
        assert_eq!((r.amount_in,r.amount_out),(100,300));
        assert_eq!(r.fee_mints_used,2);
        assert_eq!((r.fees_by_mint[0].mint,r.fees_by_mint[0].total_fee),(a,3));
        assert_eq!((r.fees_by_mint[1].mint,r.fees_by_mint[1].total_fee),(b,6));
        assert_eq!(r.legs[1].amount_out,300);
        fills[1].amount_in=199;
        assert!(aggregate_route(&route,&fills,1<<32,1<<32).is_err());
    }
}
