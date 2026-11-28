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
const asBn = (n: any) => new BN(n.toString(), 10);
const BPS = new BN(10_000);
const SWAP_IN = integer(10_000);
const DEPOSIT = integer(1_000_000);
const RANGE_LIQUIDITY = integer(10_000_000);
const ZERO = integer(0);
const ONE = integer(1);
const EXPECTED_METHODS = [
  "initializePool","addLiquidity","removeLiquidity","swap","openPosition",
  "increaseLiquidity","decreaseLiquidity","collectPositionFees","closePosition",
  "updateOracle","quoteSwap","quoteAddLiquidity","getSpotPrice","getExecutionFee",
  "collectProtocolFees","syncLpSupply","setPoolPaused","updateFeeConfig",
  "updateAdaptiveConfig","transferAuthority",
] as const;

function checkIdl() {
  const missing = EXPECTED_METHODS.filter(name => typeof PROGRAM.methods[name] !== "function");
  if (missing.length) throw new Error("IDL is out of date. Rebuild the current Rust program. Missing: "+missing.join(", "));
}
function ensure(condition: boolean, message: string) {
  if (!condition) throw new Error(message);
}
const le64 = (n: any) => n.toArrayLike(Buffer, "le", 8);
const le32 = (n: number) => { const b=Buffer.alloc(4); b.writeInt32LE(n,0); return b; };
const pda = (...seeds: Buffer[]) => web3.PublicKey.findProgramAddressSync(seeds,PROGRAM.programId)[0];

async function requireDevelopmentDeployment() {
  checkIdl();
  // Check endpoint and genesis, not merely the presence of a word in a URL.
  const host = new URL(pg.connection.rpcEndpoint).hostname.toLowerCase();
  const local = ["localhost","127.0.0.1","[::1]"].includes(host);
  const genesis = await pg.connection.getGenesisHash();
  const publicTest = genesis.startsWith("EtWTRABZaYq6iMfeYKouRu166VU2xqa1") ||
    genesis.startsWith("4uhcVJyU9pJkvQyS88uRDiswHXSCkY3z");
  if (genesis.startsWith("5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp") || (!local && !publicTest)) {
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
async function makeMint(decimals = 6) {
  const kp = web3.Keypair.generate();
  const rent = await pg.connection.getMinimumBalanceForRentExemption(82);
  const create = web3.SystemProgram.createAccount({fromPubkey:OWNER,newAccountPubkey:kp.publicKey,lamports:rent,space:82,programId:TOKEN});
  // InitializeMint2: tag 20, decimals, authority, no freeze authority.
  const init = tokenIx(Buffer.concat([Buffer.from([20,decimals]),OWNER.toBuffer(),Buffer.from([0])]),[meta(kp.publicKey,true)]);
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
async function invoke(method:any,accounts:any,signers:any[] = []) {
  let tx=builder(method,accounts).preInstructions([web3.ComputeBudgetProgram.setComputeUnitLimit({units:1_000_000})]);
  if (signers.length) tx=tx.signers(signers);
  return tx.rpc();
}
// Read return data through simulation; no signature or state change is required.
// Some Playground Anchor versions expose view(), others expose simulate().
async function readValue(method:any,pool:any,bytes:number) {
  const read=builder(method,{pool});
  if (typeof read.view==="function") return asBn(await read.view());
  const sim=await read.simulate();
  const logs:string[]=sim.raw ?? sim.logs ?? [];
  const prefix="Program return: "+PROGRAM.programId.toBase58()+" ";
  const entry=logs.filter(line=>line.startsWith(prefix)).pop();
  if (!entry) throw new Error("Missing AMM return data; rebuild IDL or inspect simulation logs");
  const raw=Buffer.from(entry.slice(prefix.length),"base64");
  ensure(raw.length===bytes,"Unexpected AMM return data length");
  return new BN(raw,"le");
}
const spotPrice=(pool:any)=>readValue(PROGRAM.methods.getSpotPrice(),pool,16);
const executionFee=(pool:any,aToB:boolean)=>readValue(PROGRAM.methods.getExecutionFee(aToB),pool,2);
const quoteSwap=(pool:any,amount:any,aToB:boolean)=>readValue(PROGRAM.methods.quoteSwap(asBn(amount),aToB),pool,8);
const quoteDeposit=(pool:any,a:any,b:any)=>readValue(PROGRAM.methods.quoteAddLiquidity(asBn(a),asBn(b)),pool,8);
const admin=(pool:any,authority=OWNER)=>({pool,authority});
const setPaused=(pool:any,paused:boolean)=>invoke(PROGRAM.methods.setPoolPaused(paused),admin(pool));
const updateFees=(pool:any,base:number,max:number,share:number)=>invoke(PROGRAM.methods.updateFeeConfig(base,max,share),admin(pool));
const updateAdaptive=(pool:any,volatility:number,inventory:number)=>invoke(PROGRAM.methods.updateAdaptiveConfig(volatility,inventory),admin(pool));
const transferAuthority=(pool:any,newAuthority:any,authority=OWNER,signers:any[]=[])=>invoke(PROGRAM.methods.transferAuthority(newAuthority),admin(pool,authority),signers);
const updateOracle=(pool:any,priceUpdateA:any,priceUpdateB:any)=>invoke(PROGRAM.methods.updateOracle(),{caller:OWNER,pool,priceUpdateA,priceUpdateB});
const collectProtocol=(f:Fixture,a:any,b:any)=>invoke(PROGRAM.methods.collectProtocolFees(asBn(a),asBn(b)),f.market);
async function createPool(model:Model,options:{config?:Record<string,any>,decimalsB?:number,sameMint?:boolean}={}) {
  const mintA=await makeMint(),mintB=options.sameMint?mintA:await makeMint(options.decimalsB??6);
  const userA=await makeTokenAccount(mintA),userB=await makeTokenAccount(mintB);
  await mintTo(mintA,userA,integer(20_000_000));
  await mintTo(mintB,userB,integer(20_000_000));
  const nonce=new BN(web3.Keypair.generate().publicKey.toBuffer().subarray(0,8),"le");
  const pool=pda(Buffer.from("pool"),OWNER.toBuffer(),le64(nonce));
  const vaultA=pda(Buffer.from("vault-a"),pool.toBuffer());
  const vaultB=pda(Buffer.from("vault-b"),pool.toBuffer());
  const lpMint=pda(Buffer.from("lp"),pool.toBuffer());
  const ticks=pda(Buffer.from("ticks"),pool.toBuffer());
  const tx=await invoke(PROGRAM.methods.initializePool(nonce,{...config(model),...options.config}),{
    creator:OWNER,mintA,mintB,pool,vaultA,vaultB,lpMint,ticks,tokenProgram:TOKEN,
    systemProgram:SYSTEM,rent:web3.SYSVAR_RENT_PUBKEY});
  const userLp=await makeTokenAccount(lpMint);
  const market={user:OWNER,pool,mintA,mintB,vaultA,vaultB,userA,userB,ticks,tokenProgram:TOKEN};
  const fungible={market,lpMint,userLp};
  return {pool,lpMint,userLp,market,fungible,tx};
}
type Fixture=Awaited<ReturnType<typeof createPool>>;
const fetchPool=(f:Fixture)=>PROGRAM.account.pool.fetch(f.pool);
async function deposit(f:Fixture,minimum:any=ONE,maximumA:any=DEPOSIT,maximumB:any=DEPOSIT) {
  return invoke(PROGRAM.methods.addLiquidity(asBn(maximumA),asBn(maximumB),asBn(minimum),deadline()),f.fungible);
}
async function trade(f:Fixture,aToB=true,minOut:any=ONE,limit=ZERO,expiry=deadline(),amount:any=SWAP_IN,maxFee=150) {
  return invoke(PROGRAM.methods.swap(asBn(amount),asBn(minOut),aToB,maxFee,limit,expiry),f.market);
}
async function transferTokens(source:any,destination:any,amount:any) {
  return sendToken([tokenIx(Buffer.concat([Buffer.from([3]),le64(asBn(amount))]),
    [meta(source,true),meta(destination,true),meta(OWNER,false,true)])]);
}
async function mintSupply(mint:any) {
  return asBn((await pg.connection.getTokenSupply(mint)).value.amount);
}
async function withdraw(f:Fixture, shares:any) {
  return invoke(PROGRAM.methods.removeLiquidity(shares,integer(0),integer(0),deadline()),f.fungible);
}
async function sync(f:Fixture) {
  return invoke(PROGRAM.methods.syncLpSupply(),{pool:f.pool,lpMint:f.lpMint});
}
async function openRange(f:Fixture,lower=-1000,upper=1000,amount=RANGE_LIQUIDITY) {
  const position=pda(Buffer.from("position"),f.pool.toBuffer(),OWNER.toBuffer(),le32(lower),le32(upper));
  await invoke(PROGRAM.methods.openPosition(lower,upper),{owner:OWNER,pool:f.pool,position,systemProgram:SYSTEM});
  const accounts={market:f.market,position};
  await invoke(PROGRAM.methods.increaseLiquidity(amount,integer(2_000_000),integer(2_000_000),deadline()),accounts);
  return {position,accounts,amount};
}
async function closeRange(f:Fixture,r:Awaited<ReturnType<typeof openRange>>) {
  await invoke(PROGRAM.methods.decreaseLiquidity(r.amount,ZERO,ZERO,deadline()),r.accounts);
  await invoke(PROGRAM.methods.collectPositionFees(),r.accounts);
  await invoke(PROGRAM.methods.closePosition(),{owner:OWNER,position:r.position});
}


// Compute accounting from raw token units. Donations are surplus, not LP principal.
async function vaultAccounting(f:Fixture) {
  const pool=await fetchPool(f);
  const accountedA=pool.reserveA.add(pool.protocolFeesA).add(pool.positionFeesA);
  const accountedB=pool.reserveB.add(pool.protocolFeesB).add(pool.positionFeesB);
  const actualA=await tokenBalance(f.market.vaultA),actualB=await tokenBalance(f.market.vaultB);
  ensure(actualA.gte(accountedA)&&actualB.gte(accountedB),"Vault deficit");
  return {pool,accountedA,accountedB,actualA,actualB,surplusA:actualA.sub(accountedA),surplusB:actualB.sub(accountedB)};
}
function feeBreakdown(amount:any,feeBps:any,protocolBps:number) {
  const total=asBn(amount).mul(asBn(feeBps)).add(BPS.subn(1)).div(BPS);
  const protocol=total.muln(protocolBps).div(BPS);
  return {total,protocol,lp:total.sub(protocol)};
}
async function collectAccruedProtocol(f:Fixture) {
  const p=await fetchPool(f);
  if (!p.protocolFeesA.isZero() || !p.protocolFeesB.isZero()) {
    return collectProtocol(f,p.protocolFeesA,p.protocolFeesB);
  }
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
describe("AMM audit regressions (devnet / local only)",function(this:any){
  if (typeof this?.timeout==="function") this.timeout(240_000);
  before(async()=>{await requireDevelopmentDeployment();});
  it("IDL exposes the 20 current Anchor methods",()=>{checkIdl();});
  for (const model of ["constantProduct","stableSwap","adaptive"] as Model[]) {
    it(model+": deposits, both swap directions, slippage rollback, paused withdrawal",async()=>{
      const f=await createPool(model);
      const initialQuote=await quoteDeposit(f.pool,DEPOSIT,DEPOSIT);
      assert(initialQuote.eq(DEPOSIT));
      await deposit(f,initialQuote);
      let p=await fetchPool(f);
      assert((await spotPrice(f.pool)).eq(Q32));
      assert((await mintSupply(f.lpMint)).eq(p.lpSupply));
      assert(p.lpSupply.gt(new BN(0)));
      assert((await tokenBalance(f.userLp)).eq(p.lpSupply));
      await assertVaultAccounting(f);
      for (const direction of [true,false]) {
        const input=direction?f.market.userA:f.market.userB;
        const output=direction?f.market.userB:f.market.userA;
        const beforeIn=await tokenBalance(input),beforeOut=await tokenBalance(output);
        const before=await fetchPool(f);
        const quote=await quoteSwap(f.pool,SWAP_IN,direction);
        const fee=await executionFee(f.pool,direction);
        assert(fee.gte(integer(before.config.baseFeeBps))&&fee.lte(integer(before.config.maxFeeBps)));
        const expected=feeBreakdown(SWAP_IN,fee,before.config.protocolFeeShareBps);
        await trade(f,direction,quote);
        const after=await fetchPool(f);
        assert(beforeIn.sub(await tokenBalance(input)).eq(SWAP_IN),"gross input");
        assert((await tokenBalance(output)).sub(beforeOut).eq(quote),"quote/settlement parity");
        const accrued=direction?after.protocolFeesA.sub(before.protocolFeesA):after.protocolFeesB.sub(before.protocolFeesB);
        assert(accrued.eq(expected.protocol),"protocol fee accounting");
        if(model!=="stableSwap") assert(after.reserveA.mul(after.reserveB).gte(before.reserveA.mul(before.reserveB)),"CPMM invariant");
        await assertVaultAccounting(f);
      }
      await expectProgramError(()=>trade(f,true,ONE,ZERO,deadline(),ZERO),"InvalidAmount");
      await expectProgramError(()=>trade(f,true,ONE,ZERO,deadline(),SWAP_IN,0),"InvalidFee");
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
      const feesA=done.protocolFeesA,feesB=done.protocolFeesB;
      const userA=await tokenBalance(f.market.userA),userB=await tokenBalance(f.market.userB);
      await collectProtocol(f,feesA,feesB);
      const settled=await fetchPool(f);
      assert(settled.protocolFeesA.isZero()&&settled.protocolFeesB.isZero());
      assert((await tokenBalance(f.market.userA)).sub(userA).eq(feesA));
      assert((await tokenBalance(f.market.userB)).sub(userB).eq(feesB));
      await assertVaultAccounting(f);
    });
  }
  it("CLMM: position funding, swap, fee collection and close",async()=>{
    const f=await createPool("concentratedLiquidity");
    const r=await openRange(f);
    const funded=await fetchPool(f);
    assert(funded.activeLiquidity.eq(integer(10_000_000)));
    await expectProgramError(()=>quoteSwap(f.pool,SWAP_IN,true),"UnsupportedPoolType");
    await expectProgramError(()=>quoteDeposit(f.pool,DEPOSIT,DEPOSIT),"UnsupportedPoolType");
    await expectProgramError(()=>trade(f,true,ONE,Q32),"InvalidSqrtPrice");
    await expectProgramError(()=>invoke(PROGRAM.methods.closePosition(),{owner:OWNER,position:r.position}),"PositionNotEmpty");
    const before=await tokenBalance(f.market.userB);
    await trade(f,true,1,Q32.muln(9).divn(10));
    assert((await tokenBalance(f.market.userB)).gt(before));
    await assertVaultAccounting(f);
    const beforeA=await tokenBalance(f.market.userA);
    await trade(f,false,ONE,Q32.muln(11).divn(10));
    assert((await tokenBalance(f.market.userA)).gt(beforeA));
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

  it("CLMM: overlapping ranges cross a negative initialized tick",async()=>{
    const f=await createPool("concentratedLiquidity");
    const wide=await openRange(f,-1000,1000);
    const narrow=await openRange(f,-100,1000);
    const before=await fetchPool(f);
    assert(before.activeLiquidity.eq(RANGE_LIQUIDITY.muln(2)));
    await trade(f,true,ONE,Q32.muln(9).divn(10),deadline(),integer(150_000));
    const crossed=await fetchPool(f);
    assert(crossed.currentTick < -100,"expected crossing below narrow lower tick");
    assert(crossed.activeLiquidity.eq(RANGE_LIQUIDITY),"only wide range remains active");
    await assertVaultAccounting(f);
    await closeRange(f,narrow);
    await closeRange(f,wide);
    assert((await fetchPool(f)).activeLiquidity.isZero());
    await assertVaultAccounting(f);
  });
  it("admin controls: fee bounds, authority transfer, signer checks and protocol claims",async()=>{
    const f=await createPool("adaptive");
    await deposit(f);
    await updateFees(f.pool,40,200,3000);
    await updateAdaptive(f.pool,3500,1500);
    const p=await fetchPool(f);
    assert(p.config.baseFeeBps===40&&p.config.maxFeeBps===200&&p.config.protocolFeeShareBps===3000);
    assert(p.config.volatilityWeightBps===3500&&p.config.inventoryWeightBps===1500);
    await expectProgramError(()=>updateFees(f.pool,201,200,3000),"InvalidFee");
    await expectProgramError(()=>updateAdaptive(f.pool,10001,1500),"InvalidAdaptiveParameters");
    await expectProgramError(()=>transferAuthority(f.pool,SYSTEM),"InvalidConfiguration");
    const next=web3.Keypair.generate();
    // Only development SOL; fund the alternate signer to avoid missing-account RPC behavior.
    await sendToken([web3.SystemProgram.transfer({fromPubkey:OWNER,toPubkey:next.publicKey,lamports:1_000_000})]);
    await transferAuthority(f.pool,next.publicKey);
    assert((await fetchPool(f)).authority.equals(next.publicKey));
    await expectProgramError(()=>setPaused(f.pool,true),"ConstraintHasOne");
    await expectProgramError(()=>collectProtocol(f,ZERO,ZERO),"Unauthorized");
    await invoke(PROGRAM.methods.setPoolPaused(true),admin(f.pool,next.publicKey),[next]);
    assert((await fetchPool(f)).paused);
    await transferAuthority(f.pool,OWNER,next.publicKey,[next]);
    await setPaused(f.pool,false);
    await trade(f,true);
    const q=await fetchPool(f);
    await expectProgramError(()=>collectProtocol(f,q.protocolFeesA.addn(1),ZERO),"InvalidAmount");
    await collectAccruedProtocol(f);
    await assertVaultAccounting(f);
    await withdraw(f,await tokenBalance(f.userLp));
  });
  it("mint and configuration validation",async()=>{
    await expectProgramError(()=>createPool("constantProduct",{sameMint:true}),"InvalidMint");
    await expectProgramError(()=>createPool("constantProduct",{decimalsB:8}),"InvalidDecimals");
    await expectProgramError(()=>createPool("stableSwap",{config:{amplification:ZERO}}),"InvalidAmplification");
    await expectProgramError(()=>createPool("concentratedLiquidity",{config:{initialTick:1}}),"InvalidTick");
  });
  it("oracle-enabled pool rejects uninitialized prices and non-Pyth accounts",async()=>{
    const f=await createPool("constantProduct",{config:{
      oracleEnabled:true,oracleFeedA:Array(32).fill(1),oracleFeedB:Array(32).fill(2),
      maxOracleAge:integer(30),maxConfidenceBps:100,maxPriceDeviationBps:1000
    }});
    await deposit(f);
    await expectProgramError(()=>quoteSwap(f.pool,SWAP_IN,true),"InvalidOraclePrice");
    await expectProgramError(()=>trade(f),"InvalidOraclePrice");
    await expectProgramError(()=>updateOracle(f.pool,f.market.mintA,f.market.mintB),"InvalidOracle");
    assert((await fetchPool(f)).oracle.priceX32.isZero());
    await withdraw(f,await tokenBalance(f.userLp));
    await assertVaultAccounting(f);
  });
  it("donations stay surplus; invalid token substitution is rejected",async()=>{
    const f=await createPool("constantProduct");
    await deposit(f);
    await expectProgramError(()=>updateAdaptive(f.pool,1,1),"UnsupportedPoolType");
    const wrong=await makeTokenAccount(f.market.mintB);
    await expectProgramError(()=>invoke(PROGRAM.methods.swap(SWAP_IN,ONE,true,150,ZERO,deadline()),{...f.market,userA:wrong}),"InvalidMint");
    await transferTokens(f.market.userA,f.market.vaultA,integer(1234));
    let a=await vaultAccounting(f);
    assert(a.surplusA.eq(integer(1234))&&a.surplusB.isZero());
    assert(a.pool.reserveA.eq(DEPOSIT));
    await trade(f);
    await withdraw(f,await tokenBalance(f.userLp));
    await collectAccruedProtocol(f);
    a=await vaultAccounting(f);
    assert(a.accountedA.isZero()&&a.accountedB.isZero());
    assert(a.actualA.eq(integer(1234))&&a.actualB.isZero(),"donation not reassigned");
  });
  it("external partial LP burn: new deposit priced using actual supply",async()=>{
    const f=await createPool("constantProduct");
    await deposit(f);
    await burnExternal(f.lpMint,f.userLp,integer(500_000));
    // Read-only legacy quote sees tracked supply until synchronized.
    assert((await quoteDeposit(f.pool,DEPOSIT,DEPOSIT)).eq(DEPOSIT));
    await sync(f);
    assert((await quoteDeposit(f.pool,DEPOSIT,DEPOSIT)).eq(integer(500_000)));
    await deposit(f,integer(500_000));
    const p=await fetchPool(f);
    assert(p.lpSupply.eq(DEPOSIT)&&p.reserveA.eq(DEPOSIT.muln(2))&&p.reserveB.eq(DEPOSIT.muln(2)));
    assert((await mintSupply(f.lpMint)).eq(p.lpSupply));
    await withdraw(f,await tokenBalance(f.userLp));
    await assertVaultAccounting(f);
  });
});
