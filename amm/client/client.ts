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

// Read-only by default. Enable DEMO only with a funded development wallet.
// The 10 experimental modules have no public Anchor handlers yet.
const INSPECT_POOL = "";
const RUN_DEMO = false;
const DEMO_MODEL: Model = "constantProduct";
checkIdl();
console.log("Wallet:",OWNER.toBase58(),"Program:",PROGRAM.programId.toBase58());
console.log("RPC:",pg.connection.rpcEndpoint);
console.log("SOL balance:",(await pg.connection.getBalance(OWNER))/web3.LAMPORTS_PER_SOL);
console.log("20 expected AMM methods available in IDL");
if (INSPECT_POOL.length>0) {
  const address=new web3.PublicKey(INSPECT_POOL);
  const p=await PROGRAM.account.pool.fetch(address);
  console.log("Pool config:",p.config,"Paused:",p.paused);
  console.log("Reserves (raw):",p.reserveA.toString(),p.reserveB.toString());
  console.log("LP supply:",p.lpSupply.toString(),"Actual mint supply:",(await mintSupply(p.lpMint)).toString());
  console.log("Protocol fees:",p.protocolFeesA.toString(),p.protocolFeesB.toString());
  console.log("Position fees:",p.positionFeesA.toString(),p.positionFeesB.toString());
  console.log("Swaps:",p.totalSwaps.toString(),"Volatility bps:",p.observation.volatilityBps.toString());
  console.log("TWAP Q32:",p.observation.twapX32.toString(),"Oracle Q32:",p.oracle.priceX32.toString());
  console.log("Spot Q32:",(await spotPrice(address)).toString());
  if (!p.paused && !p.reserveA.isZero() && !p.reserveB.isZero() && !("concentratedLiquidity" in p.config.poolType)) {
    console.log("Indicative A->B quote for 10000 raw units:",(await quoteSwap(address,SWAP_IN,true)).toString());
    console.log("Execution fee bps:",(await executionFee(address,true)).toString());
    console.log("Legacy quotes do not reconcile external LP burns; inspect supply above.");
  }
}
if (RUN_DEMO) {
  await requireDevelopmentDeployment();
  const model=DEMO_MODEL as Model;
  const f=await createPool(model);
  console.log("Pool:",f.pool.toBase58(),"Initialize tx:",f.tx);
  if (model==="concentratedLiquidity") {
    const r=await openRange(f);
    console.log("Position:",r.position.toBase58(),"Spot Q32:",(await spotPrice(f.pool)).toString());
    console.log("CLMM A->B:",await trade(f,true,ONE,Q32.muln(9).divn(10)));
    console.log("CLMM B->A:",await trade(f,false,ONE,Q32.muln(11).divn(10)));
    await closeRange(f,r);
  } else {
    await sync(f);
    const shares=await quoteDeposit(f.pool,DEPOSIT,DEPOSIT);
    console.log("Initial LP quote:",shares.toString(),"Deposit:",await deposit(f,shares));
    if (model==="adaptive") {
      console.log("Adaptive policy update:",await updateAdaptive(f.pool,2500,1000));
    }
    for (const direction of [true,false]) {
      const out=await quoteSwap(f.pool,SWAP_IN,direction);
      const fee=await executionFee(f.pool,direction);
      console.log("Indicative quote:",out.toString(),"Fee bps:",fee.toString());
      const minimum=out.muln(99).divn(100);
      console.log("Swap:",await trade(f,direction,minimum.gt(ZERO)?minimum:ONE,ZERO,deadline(),SWAP_IN,150));
    }
    console.log("Pause:",await setPaused(f.pool,true));
    console.log("Withdrawal while paused:",await withdraw(f,await tokenBalance(f.userLp)));
    console.log("Resume:",await setPaused(f.pool,false));
  }
  console.log("Protocol fee collection:",await collectAccruedProtocol(f)??"no accrued fees");
  const a=await vaultAccounting(f);
  console.log("Final reserves:",a.pool.reserveA.toString(),a.pool.reserveB.toString());
  console.log("Vault surplus:",a.surplusA.toString(),a.surplusB.toString());
  console.log("Demo completed. CLMM rounding dust and account rent may remain.");
}
// Explicit utilities above also support admin fee/authority changes and verified
// Pyth update accounts. Never fabricate a successful Pyth update or call helper
// modules as if they were public instructions.
