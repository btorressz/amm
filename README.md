# AMM — Anchor Rust development prototype

Four legacy AMM models (CPMM, bounded CLMM, StableSwap and adaptive CPMM), plus ten experimental quantitative modules. The new modules are declared in the crate, but routing, scalable tick arrays, market-making settlement, agents, governance and analytics are **not yet wired into live instructions**. Do not use with real funds.

## Playground setup

1. Import the Rust files from `amm/src/` and the scripts from `amm/client/` and `amm/tests/`.
2. Replace the development-only `declare_id!` value in `lib.rs` with the real public key shown by your Playground workspace. The template ID has no included signing key; do not attempt deployment to it. Rebuild to regenerate the IDL; deploy to devnet/localnet with your own existing program keypair.
3. Run the client (read-only by default). Set RUN_DEMO=true to create mock SPL tokens and execute the selected model on a development endpoint.
4. Run anchor.test.ts on a funded development wallet. Tests create separate mock mints and pools; development SOL rent/transaction fees are required and not all rent is reclaimed.

## Audit remediation A-001–A-012

- Declare the ten modules; native/Anchor build and IDL generation still require execution in Playground.
- Correct Q64.64 multiplication, division/ratio, square root and conversion overflow. Multiplication/division/sqrt round down; Q64-to-Q32 conversion rounds nearest, ties up. No account layout changes.
- Reject stale/future/uninitialized market-making config slots; scale fractional spread into actual price units. Quotation helper remains experimental and has no settlement path.
- Route aggregation uses original input and final output only; fees grouped by input mint, contiguous fills enforced. No atomic router instruction added.
- Replace System Program ID with a non-System development template; actual deployment address must be supplied by workspace owner.
- Reconcile actual SPL LP mint supply before deposits/withdrawals and check exact supply after CPI. Permissionless sync_lp_supply persists reconciliation. Partial external burns benefit remaining holders pro rata. All-share external burns leave orphaned reserves locked and pause the pool on sync; no new depositor/admin receives them. Existing swap and quote instructions lack the LP mint, so they cannot detect external burns until synchronization; sync before relying on legacy LP quotes. This intentionally avoids changing existing swap accounts. A future version should make synchronization mandatory in every fungible swap and quote.
- PoolConfig::SPACE is the 102-byte serialized payload (no discriminator); test-only fixture replaces invalid Pool::default calls.
- Client and tests now use actual AMM instruction names and PDA seeds.

## Validation status

Rust regression definitions and TypeScript integration tests are provided. The repository has no Cargo/Anchor manifest or CI build configuration; the actual Anchor/SBF compilation, native Rust tests, TypeScript Playground runtime and devnet tests must be performed by the maintainer. No build, test or deployment success is claimed by this PR.
