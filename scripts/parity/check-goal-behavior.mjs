// Compare a no-token-usage local session to the main TS transition policy.
// Separately check the stricter operation validity window from stable.
// Read signed-off source blobs by SHA, never the mutable working tree.
import assert from "node:assert/strict";
import {execFileSync} from "node:child_process";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {stripTypeScriptTypes} from "node:module";

const [, , log, repo]=process.argv;
assert(log && repo, "usage: node check-goal-behavior.mjs TRACE UPSTREAM");
const git=(...args)=>execFileSync("git",["-C",repo,...args]);
const pin=git("rev-parse","HEAD").toString().trim();
const reviewed={
  "ae9d98c0c7f056dc4731d176a5c2d6ee8ca17f40": {
    "packages/normalization-core/src/number-coercion.ts": "6b3633ac1bd48a9b3a0984ae9565ca9160d649632c5b941d74052781317973b1",
    "src/config/sessions/types.ts": "613b5bf4f61b2863ce2188225f3de3e5022ff71731cd2fc9d676aa22aa1896ba",
    "src/config/sessions/goals-operations.types.ts": "ce889e496b0edd2f2b103c2e604241b0021f894925ef809e5e5a2aea07bf4050",
    "src/config/sessions/goals-transitions.ts": "9fdde37b4d8d29f50a23d99d911002e07729af6bc479ea3d33eec7bdedc0b807",
    "src/config/sessions/goals-operation-policy.ts": "8a3368b8a7b72ee5692fe48ab8e2e296ccd5d9989245fd0decd9ac0156e8ec5b"
  },
  "0f68edcaed4adacaf1ce2df4d887bf603949b664": {
    "packages/normalization-core/src/number-coercion.ts": "8c40eca65a8fd1dc3aa40d90c22bff35c3710fcb03d2bc8227864a264d20ddc4",
    "src/config/sessions/types.ts": "9e675f550c14ea3139903e400c055f0834361a773f0e57703a7c7687c0037f4d",
    "src/config/sessions/goals-operations.types.ts": "b098f9d6b4859c868665e68f8f12b692094cb8eef61e5fa911d446023fca3880",
    "src/config/sessions/goals-transitions.ts": "dbd4b66ecb5045d7e4d1bf247701171a2d92c2f44ede95eee37c8f5f72d68efd",
    "src/config/sessions/goals-operation-policy.ts": "90b03b97907ee4a6e9eb0d60aa1a3aab3f3d23e047b01f4544930df8069eeb6e"
  }
};
assert(Object.hasOwn(reviewed,pin),"unreviewed upstream revision");
function source(name){
  const hash=reviewed[pin][name];
  assert(hash);
  const bytes=git("show",pin+":"+name);
  assert.equal(createHash("sha256").update(bytes).digest("hex"),hash);
  return bytes.toString("utf8");
}
function block(text,start){
  const begin=text.indexOf(start);
  const end=text.indexOf("\n}",begin+1);
  assert(begin>=0 && end>begin);
  return text.slice(begin,end+2)+"\n";
}
const session=name=>source("src/config/sessions/"+name+".ts");
const policy=session("goals-operation-policy");
const error=block(session("goals-operations.types"),"export class SessionGoalOperationError");
const load=async text=>{
  const js=stripTypeScriptTypes(text);
  return import("data:text/javascript;base64,"+Buffer.from(js).toString("base64"));
};
function records(tag){
  const lines=readFileSync(log,"utf8").split(/\r?\n/u).filter(line=>line.includes(tag));
  assert.equal(lines.length,1);
  return JSON.parse(lines[0].slice(lines[0].indexOf(tag)+tag.length));
}
if(pin==="0f68edcaed4adacaf1ce2df4d887bf603949b664"){
  const stable=policy.slice(policy.indexOf("export const OPERATION_VALIDITY_MS"),policy.indexOf("export function operationFingerprint"));
  const {assertSessionGoalOperationTime}=await load(error+stable);
  const cases=records("goal-validity:");
  assert.equal(cases.length,7);
  for(const [issuedAtMs,now,actual] of cases){
    let result=null;
    try{assertSessionGoalOperationTime({issuedAtMs},now);}
    catch(e){assert.equal(e.name,"SessionGoalOperationError");result=e.code;}
    assert.equal(actual,result);
  }
  console.log("Matched",cases.length,"operation timestamp boundaries at",pin);
}else{
  const numbers=source("packages/normalization-core/src/number-coercion.ts");
  const types=session("types");
  const version=types.match(/^export const SESSION_TOTAL_TOKENS_VERSION = .*;$/mu);
  assert(version);
  const transitions=session("goals-transitions");
  const text=[
    'import crypto, {createHash} from "node:crypto";',
    block(numbers,"export function asFiniteNumber("),
    block(numbers,"export function asNonNegativeFiniteNumber("),
    version[0],
    block(types,"export function resolveSessionTotalTokens("),
    block(types,"export function resolveFreshSessionTotalTokens("),
    error,
    transitions.slice(transitions.indexOf("export class SessionGoalTransitionError")),
    policy.slice(policy.indexOf("export function deriveSessionGoalStartId(")),
  ].join("\n");
  const {deriveSessionGoalStartId,applySessionGoalOperation,createSessionGoalOperationResult}=await load(text);
  const cases=records("goal-transitions:");
  assert.equal(cases.length,32);
  for(const [sessionId,current,operation,now,actual] of cases){
    if(operation.action==="start") assert.equal(deriveSessionGoalStartId(sessionId,operation.operationId),operation.goalId);
    let result;
    try{
      const {goal,changed}=applySessionGoalOperation(current?{goal:current}:{},operation,now);
      result={changed,result:createSessionGoalOperationResult(sessionId,operation,goal)};
    }catch(e){
      assert.equal(e.name,"SessionGoalOperationError");
      result={error:e.code,message:e.message};
    }
    assert.deepEqual(actual,result);
  }
  console.log("Matched",cases.length,"Goal transition outcomes at",pin);
}
