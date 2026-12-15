// Offline local no-provider projection. The pinned agent admission and
// handler branches run with a single main agent, no storage, a fixed key
// grammar and no provider. This does not import the plugin registry, a
// real database or the upstream config loader. Parameter and result
// schemas are checked separately by check-rpc-contracts.mjs.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const [log,checkout,builder,...inputs]=process.argv.slice(2);
assert(log && checkout,"check-discussion.mjs TEST_LOG UPSTREAM [ESBUILD]");
const names=[
  "src/gateway/server-methods/session-discussion.ts",
  "src/gateway/session-request-agent.ts"
];
const pins=[
  [
    "b590f87b4a2d8007132ebec5f5a13b16c27c04c7",
    "d1e7399b7873e3dfac2814fbc060f9248c4865a8"
  ],
  [
    "b56ee39f727fa41f5cf4aaa852d42820526f245e",
    "b57bc21c9b4b6e45f91f8fc62806698a6fb79db5"
  ]
];
assert(inputs.length===0 || inputs.length===names.length);
const files=names.map((name,i)=>readFileSync(inputs[i]??resolve(checkout,name)));
const digest=files.map(file=>createHash("sha1")
  .update("blob "+file.length+"\0").update(file).digest("hex"));
assert(pins.some(pin=>pin.every((id,index)=>id===digest[index])), "unreviewed or mixed discussion sources");

function selector(name){
  const source=files[1].toString("utf8");
  const start=source.indexOf("function "+name+"(");
  const end=source.indexOf("\n}",start);
  assert(start>=0 && end>start,name);
  return source.slice(start,end+2);
}
const reference=files[0].toString("utf8");
const start=reference.indexOf("function sessionDiscussionHandler(");
const end=reference.indexOf("\n      try {",start);
assert(start>=0 && end>start);
const branch=reference.slice(start,end);
assert(branch.includes("if (!provider)") && !branch.includes("await "));
const selected=[
  selector("admitRequestedAgent"),
  selector("tryResolveSessionCompatibilityOwnerAgentId"),
  selector("resolveRequestedSessionAgentInput"),
  selector("resolveRequestedSessionAgentId"),
  branch,
  'throw new Error("the fixture cannot admit a provider"); }); }',
].join("\n");
assert(!/\b(?:import|require|fetch|process|globalThis|eval|Function)\b/u.test(selected.replace(/\/\/.*$/gmu,"")));
const body=[
  "export function bind(hooks) {",
  "const {ok,invalidSessionRequest,parseAgentSessionKey,classifySessionKeyShape,",
  "normalizeAgentIdStrict,normalizeAgentId,listAgentIds,tryResolveSoleAgentId,",
  "tryResolveLegacyCompatibilityAgentId,readAgentDatabaseAdmissionRefusal,",
  "resolvePersistedSessionStoreOwnerForKey,getSessionDiscussionProvider} = hooks;",
  // No runtime validator is claimed here. Only the reviewed fixture
  // parameters below reach this handler; the SDK checks wire shape.
  "const validateSessionDiscussionInfoParams=null,validateSessionDiscussionOpenParams=null,",
  "validateSessionDiscussionInfoResult=null,validateSessionDiscussionOpenResult=null;",
  "const defineValidatedGatewayHandler=(method,_,run)=>({method,run});",
  selected,
  "return sessionDiscussionHandler;",
  "}",
].join("\n");
const tools=createRequire(import.meta.url);
const {transformSync}=tools(builder?resolve(builder):"esbuild");
const {code}=transformSync(body,{loader:"ts",format:"esm"});
const {bind}=await import("data:text/javascript;base64,"+Buffer.from(code).toString("base64"));
const marker="no-discussion-provider-fixture:";
const captures=readFileSync(log,"utf8").split(/\r?\n/).filter(s=>s.includes(marker));
assert.equal(captures.length,1);
const calls=JSON.parse(captures[0].split(marker)[1]);
assert.equal(calls.length,12);
const fixtures=[
  {sessionKey:"main"},
  {sessionKey:"main",agentId:"main"},
  {sessionKey:"agent:main:main"},
  {sessionKey:"agent:main:session:unopened"},
  {sessionKey:"agent:main:session:unopened",agentId:"MAIN"},
  {sessionKey:"agent:main:webchat:dm:user_123",agentId:"main"},
];
const cfg=Object.freeze({});
let requests=0,admitted=0;
const build=bind({
  ok:value=>({ok:true,value}),
  invalidSessionRequest:error=>({ok:false,error}),
  parseAgentSessionKey:key=>{
    if(key==="main") return undefined;
    const parts=key.split(":");
    assert.equal(parts[0],"agent");
    return {agentId:parts[1],rest:parts.slice(2).join(":")};
  },
  classifySessionKeyShape:()=>"ordinary",
  normalizeAgentIdStrict:id=>({ok:true,value:id.toLowerCase()}),
  normalizeAgentId:id=>id.toLowerCase(),
  listAgentIds:()=>["main"],tryResolveSoleAgentId:()=>"main",
  tryResolveLegacyCompatibilityAgentId:()=>undefined,
  resolvePersistedSessionStoreOwnerForKey:()=>({kind:"missing"}),
  readAgentDatabaseAdmissionRefusal:id=>{ assert.equal(id,"main"); admitted++; },
  getSessionDiscussionProvider:()=>{ assert.equal(admitted,requests+1); requests++; },
});
async function invoke(route,params){
  const output=[];
  await route.run({params,context:{getRuntimeConfig:()=>cfg},respond:(...args)=>output.push(args)});
  assert.equal(output.length,1);
  return output[0];
}
let index=0;
for(const action of ["info","open"]){
  const route=build(action);
  for(const expected of fixtures){
    const [method,params,result]=calls[index++];
    assert.equal(route.method,method);
    assert.deepEqual(params,expected);
    assert.deepEqual(await invoke(route,params),[true,result,undefined]);
    assert.equal(requests,index);
  }
  for(const params of [
    {sessionKey:"main",agentId:"other"},
    {sessionKey:"agent:other:main",agentId:"main"},
  ]){
    const [ok,value,error]=await invoke(route,params);
    assert(!ok && value===undefined && error);
    assert.equal(requests,index);
    assert.equal(admitted,index);
  }
}
console.log("Matched 12 no-provider responses and four pre-provider agent refusals.",digest);
