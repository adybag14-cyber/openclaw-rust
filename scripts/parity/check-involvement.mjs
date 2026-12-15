// Compare the pinned validated handler and viewer-row expression against
// actual local RPC results. The reference database and profile catalogue
// are inert in-memory fixtures; access, persistence and wire tests run separately.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const [log, mutations, view, schema, builder] = process.argv.slice(2);
assert(log && mutations && view && schema,
  "check-involvement.mjs TEST_LOG sessions-mutations.ts session-row-presentation.ts sessions-involvement.ts [ESBUILD]");
const accepted=[
  [
    "1505b91f8f4179f0d36ba3c77d549ecc61748797",
    "89eb468104eb1c0be9f0468d35e9f010df5b752d",
    "8b92210685817a6c710c1819db7ddeb21b0e405d"
  ],
  [
    "0cd1b6e95cfe6ef75d197d65b82097132775562e",
    "a75004cf963af40690fcc0c6780944efc4812ff3",
    "a8fc686bb75113b41a69280a001a8dc6948bf725"
  ]
];
const files=[mutations,view,schema].map(path=>readFileSync(path));
const digest=files.map(bytes=>createHash("sha1")
  .update("blob "+bytes.length+"\0").update(bytes).digest("hex"));
assert(accepted.some(row=>row.every((id,i)=>digest[i]===id)), "unknown or mixed involvement pin");
const [source,projection,definitions]=files.map(x=>x.toString("utf8"));
for(const field of ["key: NonEmptyString", "agentId: Type.Optional(NonEmptyString)",
  "hidden: Type.Boolean()", "expectedSessionId: NonEmptyString"]) assert(definitions.includes(field));

function section(input,start,end){
  const a=input.indexOf(start), b=input.indexOf(end,a);
  assert(a>=0 && b>a);
  return input.slice(a,b);
}
const method="sessions.setInvolvement";
const implementation=section(source,
  '  "sessions.setInvolvement": defineValidatedGatewayHandler(',
  '  "sessions.assignOwner":');
const project=section(projection,
  "viewerFacts.hiddenFromInvolvingMe =", "viewerFacts.sharingRole =");
const program=[
  'const defineValidatedGatewayHandler=(_key,_validate,run)=>run;',
  'const validateSessionsSetInvolvementParams=()=>true;',
  'const isSyntheticGatewayCaller=()=>false;',
  'const resolveCurrentUserProfileDisplay=profileId=>({kind:"resolved",profileId});',
  'const resolveRequestedSessionAgentId=()=>({ok:true,agentId:"main"});',
  'const ErrorCodes={FORBIDDEN:"forbidden",INVALID_REQUEST:"invalid"};',
  'const respondError=respond=>respond(false);',
  'const target={canonicalKey:"agent:main:main",agentId:"main",storeKey:"main",entry:{sessionId:"current"}};',
  'const prepareSessionMutationFacts=()=>({readCurrent:()=>({target}),release(){}});',
  'const authorizeIncognitoSessionTarget=()=>false;',
  'const createSessionListEntryFilter=()=>()=>true;',
  'const projection=new Map();',
  'const updateSessionProfileInvolvementAsync=(_scope,{profileIds,change,assertCurrent})=>{',
  '  assertCurrent();',
  '  if(change.kind!=="visibility" || profileIds.length!==1) throw Error("change");',
  '  projection.set(profileIds[0],{hidden:change.hidden}); return true;',
  '};',
  'const sessionMutationForbiddenError=()=>Error("access changed");',
  'export const handlers={',implementation,'};',
  'export function hidden(profileId){',
  '  const rowContext={},viewerFacts={},value=target,profiles=[];',
  '  const isIncognitoSessionKey=()=>false;',
  '  const projectSessionProfileInvolvements=()=>projection;',
     project,
  '  return viewerFacts.hiddenFromInvolvingMe;',
  '}',
].join("\n");
const {transformSync}=createRequire(import.meta.url)(builder?resolve(builder):"esbuild");
const code=transformSync(program,{loader:"ts",format:"esm"}).code;
const ref=await import("data:text/javascript;base64,"+Buffer.from(code).toString("base64"));
const marker="LOCAL_INVOLVEMENT=";
const captures=readFileSync(log,"utf8").split(/\r?\n/).filter(s=>s.includes(marker));
assert.equal(captures.length,1);
const rows=JSON.parse(captures[0].split(marker)[1]);
assert.equal(rows.length,11);
const ids=["profile-a","profile-b"];
let successes=0;
for(const item of rows){
  const {actor,hidden,fresh,live,result,flags}=item;
  assert(actor===null || actor===0 || actor===1);
  for(const flag of [hidden,fresh,live]) assert.equal(typeof flag,"boolean");
  const client=actor===null?undefined:{
    authenticatedUserProfile:{profileId:ids[actor]},invalidated:!live,
  };
  const answers=[];
  await ref.handlers[method]({
    client,context:{getRuntimeConfig:()=>({})},
    respond:(ok,value)=>answers.push(ok?value:null),
    params:{key:"main",agentId:"main",hidden,expectedSessionId:fresh?"current":"old"}
  });
  assert.deepEqual(answers,[result]);
  assert.deepEqual(flags,ids.map(id=>ref.hidden(id)));
  if(result) successes++;
}
assert.equal(successes,6);
console.log("Matched 11 personal visibility transactions with 22 viewer projections across two profiles");
