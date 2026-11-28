// Playground globals: pg, web3, BN, Buffer. No external package required.
// Standard SPL Token instruction encodings; not Token-2022.
const TOKEN = new web3.PublicKey("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
const TEMPLATE_ID = "CS6xWEypTWhEMSS14uq2zC5pWMbAu1bMAuDsNww8oTP6";
const SYSTEM = web3.SystemProgram.programId;
const OWNER = pg.wallet.publicKey;
const PROGRAM = pg.program as any;
const Q32 = new BN("4294967296");
type Model = "constantProduct" | "stableSwap" | "adaptive" | "concentratedLiquidity";
const deadline = () => new BN(Math.floor(Date.now()/1000) + 600);
const integer = (n: number) => new BN(n);
const le64 = (n: any) => n.toArrayLike(Buffer, "le", 8);
const le32 = (n: number) => { const b=Buffer.alloc(4); b.writeInt32LE(n,0); return b; };
const pda = (...seeds: Buffer[]) => web3.PublicKey.findProgramAddressSync(seeds,PROGRAM.programId)[0];

async function requireDevelopmentDeployment() {
  if (!/devnet|testnet|localhost|127\.0\.0\.1/i.test(pg.connection.rpcEndpoint)) {
    throw new Error("Use a development or local RPC endpoint; refusing transaction submission.");
  }
  if (PROGRAM.programId.toBase58() === TEMPLATE_ID || PROGRAM.programId.equals(SYSTEM)) {
    throw new Error("Replace declare_id! with your actual Playground deployment ID, rebuild and deploy to devnet.");
  }
  const account = await pg.connection.getAccountInfo(PROGRAM.programId);
  if (!account?.executable) throw new Error("Deploy the rebuilt program to the selected development cluster first.");
}
function tokenIx(data: Buffer, keys: any[]) {
  return new web3.TransactionInstruction({programId:TOKEN,keys,data});
}
const meta = (pubkey: any, isWritable: boolean, isSigner=false) => ({pubkey,isWritable,isSigner});
async function sendToken(ixs: any[], signers: any[] = []) {
  const tx = new web3.Transaction().add(...ixs);
  return await PROGRAM.provider.sendAndConfirm(tx,signers);
}
async function makeMint() {
  const kp = web3.Keypair.generate();
  const rent = await pg.connection.getMinimumBalanceForRentExemption(82);
  const create = web3.SystemProgram.createAccount({fromPubkey:OWNER,newAccountPubkey:kp.publicKey,lamports:rent,space:82,programId:TOKEN});
  // InitializeMint2: tag 20, decimals, authority, no freeze authority.
  const init = tokenIx(Buffer.concat([Buffer.from([20,6]),OWNER.toBuffer(),Buffer.from([0])]),[meta(kp.publicKey,true)]);
  await sendToken([create,init],[kp]);
  return kp.publicKey;
}
async function makeTokenAccount(mint: any) {
  const kp=web3.Keypair.generate();
  const rent=await pg.connection.getMinimumBalanceForRentExemption(165);
  const create=web3.SystemProgram.createAccount({fromPubkey:OWNER,newAccountPubkey:kp.publicKey,lamports:rent,space:165,programId:TOKEN});
  // InitializeAccount3: tag 18 and owner in instruction data.
  const init=tokenIx(Buffer.concat([Buffer.from([18]),OWNER.toBuffer()]),[meta(kp.publicKey,true),meta(mint,false)]);
  await sendToken([create,init],[kp]);
  return kp.publicKey;
}
async function mintTo(mint:any, destination:any, amount:any) {
  return sendToken([tokenIx(Buffer.concat([Buffer.from([7]),le64(amount)]),
    [meta(mint,true),meta(destination,true),meta(OWNER,false,true)])]);
}
async function burnExternal(mint:any, source:any, amount:any) {
  return sendToken([tokenIx(Buffer.concat([Buffer.from([8]),le64(amount)]),
    [meta(source,true),meta(mint,true),meta(OWNER,false,true)])]);
}
async function tokenBalance(address:any) {
  return new BN((await pg.connection.getTokenAccountBalance(address)).value.amount);
}
function config(model:Model) {
  const adaptive=model==="adaptive", stable=model==="stableSwap";
  return {poolType:{[model]:{}},baseFeeBps:stable?4:30,maxFeeBps:adaptive?150:stable?4:30,
    protocolFeeShareBps:2000,amplification:integer(stable?100:0),initialTick:0,
    volatilityWeightBps:adaptive?2500:0,inventoryWeightBps:adaptive?1000:0,
    oracleEnabled:false,oracleFeedA:Array(32).fill(0),oracleFeedB:Array(32).fill(0),
    maxOracleAge:integer(0),maxConfidenceBps:0,maxPriceDeviationBps:0,depegLimitBps:0};
}
function builder(method:any, accounts:any) {
  return typeof method.accountsStrict==="function" ? method.accountsStrict(accounts) : method.accounts(accounts);
}
async function invoke(method:any,accounts:any) {
  return builder(method,accounts).preInstructions([web3.ComputeBudgetProgram.setComputeUnitLimit({units:1_000_000})]).rpc();
}
async function createPool(model:Model) {
  const mintA=await makeMint(),mintB=await makeMint();
  const userA=await makeTokenAccount(mintA),userB=await makeTokenAccount(mintB);
  await mintTo(mintA,userA,integer(20_000_000));
  await mintTo(mintB,userB,integer(20_000_000));
  const nonce=new BN(web3.Keypair.generate().publicKey.toBuffer().subarray(0,8),"le");
  const pool=pda(Buffer.from("pool"),OWNER.toBuffer(),le64(nonce));
  const vaultA=pda(Buffer.from("vault-a"),pool.toBuffer());
  const vaultB=pda(Buffer.from("vault-b"),pool.toBuffer());
  const lpMint=pda(Buffer.from("lp"),pool.toBuffer());
  const ticks=pda(Buffer.from("ticks"),pool.toBuffer());
  const tx=await invoke(PROGRAM.methods.initializePool(nonce,config(model)),{
    creator:OWNER,mintA,mintB,pool,vaultA,vaultB,lpMint,ticks,tokenProgram:TOKEN,
    systemProgram:SYSTEM,rent:web3.SYSVAR_RENT_PUBKEY});
  const userLp=await makeTokenAccount(lpMint);
  const market={user:OWNER,pool,mintA,mintB,vaultA,vaultB,userA,userB,ticks,tokenProgram:TOKEN};
  const fungible={market,lpMint,userLp};
  return {pool,lpMint,userLp,market,fungible,tx};
}
type Fixture=Awaited<ReturnType<typeof createPool>>;
const fetchPool=(f:Fixture)=>PROGRAM.account.pool.fetch(f.pool);
async function deposit(f:Fixture) {
  return invoke(PROGRAM.methods.addLiquidity(integer(1_000_000),integer(1_000_000),integer(1),deadline()),f.fungible);
}
async function trade(f:Fixture, aToB=true, minOut=1, limit=new BN(0), expiry=deadline()) {
  return invoke(PROGRAM.methods.swap(integer(10_000),integer(minOut),aToB,150,limit,expiry),f.market);
}
async function withdraw(f:Fixture, shares:any) {
  return invoke(PROGRAM.methods.removeLiquidity(shares,integer(0),integer(0),deadline()),f.fungible);
}
async function sync(f:Fixture) {
  return invoke(PROGRAM.methods.syncLpSupply(),{pool:f.pool,lpMint:f.lpMint});
}
async function openRange(f:Fixture) {
  const lower=-1000,upper=1000;
  const position=pda(Buffer.from("position"),f.pool.toBuffer(),OWNER.toBuffer(),le32(lower),le32(upper));
  await invoke(PROGRAM.methods.openPosition(lower,upper),{owner:OWNER,pool:f.pool,position,systemProgram:SYSTEM});
  const accounts={market:f.market,position};
  await invoke(PROGRAM.methods.increaseLiquidity(integer(10_000_000),integer(2_000_000),integer(2_000_000),deadline()),accounts);
  return {position,accounts};
}
async function closeRange(f:Fixture,r:Awaited<ReturnType<typeof openRange>>) {
  await invoke(PROGRAM.methods.decreaseLiquidity(integer(10_000_000),integer(0),integer(0),deadline()),r.accounts);
  await invoke(PROGRAM.methods.collectPositionFees(),r.accounts);
  await invoke(PROGRAM.methods.closePosition(),{owner:OWNER,position:r.position});
}

async function expectProgramError(action:()=>Promise<any>,name:string) {
  let failure:any;
  try { await action(); } catch(e) { failure=e; }
  assert(failure!==undefined,"Expected "+name+" rejection");
  const details=String(failure)+" "+JSON.stringify(failure?.logs??[])+" "+String(failure?.error?.errorCode?.code??"");
  // Require the expected program error, not an unrelated RPC/deployment failure.
  assert(details.includes(name),"Unexpected failure: "+details);
}
async function assertVaultAccounting(f:Fixture) {
  const p=await fetchPool(f);
  const a=p.reserveA.add(p.protocolFeesA).add(p.positionFeesA);
  const b=p.reserveB.add(p.protocolFeesB).add(p.positionFeesB);
  assert((await tokenBalance(f.market.vaultA)).eq(a),"vault A accounting");
  assert((await tokenBalance(f.market.vaultB)).eq(b),"vault B accounting");
}
describe("AMM audit regressions (devnet / local only)",()=>{
  before(async()=>{await requireDevelopmentDeployment();});
  for (const model of ["constantProduct","stableSwap","adaptive"] as Model[]) {
    it(model+": deposits, both swap directions, slippage rollback, paused withdrawal",async()=>{
      const f=await createPool(model);
      await deposit(f);
      let p=await fetchPool(f);
      assert(p.lpSupply.gt(new BN(0)));
      assert((await tokenBalance(f.userLp)).eq(p.lpSupply));
      await assertVaultAccounting(f);
      const beforeB=await tokenBalance(f.market.userB);
      await trade(f,true);
      assert((await tokenBalance(f.market.userB)).gt(beforeB));
      const beforeA=await tokenBalance(f.market.userA);
      await trade(f,false);
      assert((await tokenBalance(f.market.userA)).gt(beforeA));
      p=await fetchPool(f);
      const a=p.reserveA.toString(), b=p.reserveB.toString(), swaps=p.totalSwaps.toString();
      await expectProgramError(()=>trade(f,true,20_000_000),"SlippageExceeded");
      await expectProgramError(()=>trade(f,true,1,new BN(0),new BN(0)),"DeadlineExceeded");
      const after=await fetchPool(f);
      assert(after.reserveA.toString()===a && after.reserveB.toString()===b && after.totalSwaps.toString()===swaps);
      await invoke(PROGRAM.methods.setPoolPaused(true),{authority:OWNER,pool:f.pool});
      await expectProgramError(()=>trade(f),"PoolPaused");
      await withdraw(f,await tokenBalance(f.userLp));
      const done=await fetchPool(f);
      assert(done.lpSupply.isZero() && done.reserveA.isZero() && done.reserveB.isZero());
      await assertVaultAccounting(f);
    });
  }
  it("CLMM: position funding, swap, fee collection and close",async()=>{
    const f=await createPool("concentratedLiquidity");
    const r=await openRange(f);
    const funded=await fetchPool(f);
    assert(funded.activeLiquidity.eq(integer(10_000_000)));
    const before=await tokenBalance(f.market.userB);
    await trade(f,true,1,Q32.muln(9).divn(10));
    assert((await tokenBalance(f.market.userB)).gt(before));
    await assertVaultAccounting(f);
    await closeRange(f,r);
    const p=await fetchPool(f);
    assert(p.activeLiquidity.isZero());
    assert((await pg.connection.getAccountInfo(r.position))===null);
    await assertVaultAccounting(f);
  });
  it("external partial LP burn: remaining shares withdraw all principal",async()=>{
    const f=await createPool("constantProduct");
    await deposit(f);
    const initial=await tokenBalance(f.userLp);
    await burnExternal(f.lpMint,f.userLp,initial.divn(2));
    const remaining=await tokenBalance(f.userLp);
    await withdraw(f,remaining); // reconciles on entry, without explicit sync
    const p=await fetchPool(f);
    assert(p.lpSupply.isZero() && p.reserveA.isZero() && p.reserveB.isZero());
    await assertVaultAccounting(f);
  });
  it("external full LP burn: permissionless sync pauses orphaned reserves",async()=>{
    const f=await createPool("constantProduct");
    await deposit(f);
    await burnExternal(f.lpMint,f.userLp,await tokenBalance(f.userLp));
    await sync(f);
    const p=await fetchPool(f);
    assert(p.paused && p.lpSupply.isZero());
    assert(p.reserveA.eq(integer(1_000_000)) && p.reserveB.eq(integer(1_000_000)));
    await expectProgramError(()=>deposit(f),"PoolPaused");
    await expectProgramError(()=>invoke(PROGRAM.methods.setPoolPaused(false),{authority:OWNER,pool:f.pool}),"InvariantViolation");
    await assertVaultAccounting(f);
  });
});
