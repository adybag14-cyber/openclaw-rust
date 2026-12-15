// Compare the fresh-session path of the actual branch handler and the
// lifecycle payload constructed after a successful local cut. Dependencies
// are inert; no ownership, actor, database or conformance claim beyond
// these response and notification projections.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const [log,checkout,builder,...inputs]=process.argv.slice(2);
assert(log && checkout,"check-branch-notices.mjs TEST_LOG UPSTREAM [ESBUILD]");
const names=[
  "src/gateway/server-methods/sessions-branches-list.ts",
  "src/gateway/server-methods/sessions-rewind.ts"
];
const pins=[
  [
    "9f30998b2c695b239b241d3f589f1fcb84db680f",
    "47036bd3a7e4673f9edbd160943ad7ebc73cd6a7"
  ],
  [
    "8e4dfe602e15cfde97049a050e065d8056454c62",
    "6d99c7cdf57482e651ff5a14bc02a9eade39906d"
  ]
];
assert(inputs.length===0 || inputs.length===names.length);
const files=names.map((name,i)=>readFileSync(inputs[i]??resolve(checkout,name)));
const digest=files.map(file=>createHash("sha1")
  .update("blob "+file.length+"\0").update(file).digest("hex"));
assert(pins.some(pin=>pin.every((id,index)=>id===digest[index])), "unreviewed or mixed branch sources");

const list=files[0].toString("utf8");
const surgery=files[1].toString("utf8");
const start=list.indexOf("export async function listSessionBranchesForGateway(");
const end=list.indexOf("\n}",start);
const a=surgery.lastIndexOf("const payload = {");
const z=surgery.indexOf("\n        };",a);
assert(start>=0 && end>start && a>=0 && z>a);
const gateway=list.slice(start+"export ".length,end+2);
const projection=surgery.slice(a,z)+"\n};";
assert(gateway.includes("!current.entry?.sessionId || upstreamLink"));
assert(projection.includes('"branch-switch"') && projection.includes("committedResult.key"));
for(const selected of [gateway,projection]) {
  assert(!/\b(?:import|require|fetch|process|globalThis|eval|Function)\b/u.test(selected.replace(/\/\/.*$/gmu,"")));
}
const body=[
  "export function bind(hooks) {",
  "const resolveRequestedGlobalAgentId=()=>({ok:true,agentId:'main'});",
  "const retainSessionScopedRead=async()=>undefined;",
  "const withSessionActorStorage=async()=>false;",
  "const withGatewaySessionEntryReadOnly=hooks.read;",
  gateway,
  "function notice(action,current,committedResult){",
  "const requestedAgentId='main';",
  projection,
  "return payload;}",
  "return {menu:listSessionBranchesForGateway,notice};}",
].join("\n");
const tools=createRequire(import.meta.url);
const {transformSync}=tools(builder?resolve(builder):"esbuild");
const {code}=transformSync(body,{loader:"ts",format:"esm"});
const {bind}=await import("data:text/javascript;base64,"+Buffer.from(code).toString("base64"));
const lines=readFileSync(log,"utf8").split(/\r?\n/);
function capture(marker){
  const rows=lines.filter(l=>l.includes(marker));
  assert.equal(rows.length,1);
  return JSON.parse(rows[0].slice(rows[0].indexOf(marker)+marker.length));
}
const menus=capture("branch-menu-fixture:");
const changes=capture("branch-event-fixture:");
let probes=0;
const key="agent:main:session:fresh-chat";
const {menu,notice}=bind({
  read:async (query,run)=>{
    assert.equal(query.key,key);
    assert.equal(query.agentId,"main");
    assert.equal(query.excludeInternalEffects,true);
    return run({canonicalKey:key,agentId:"main",entry:undefined},()=>{probes++});
  },
});
assert.equal(menus.length,2);
for(const [i,[params,actual]] of menus.entries()){
  assert.deepEqual(params,i?{sessionKey:key,agentId:"main"}:{sessionKey:key});
  const writes=[];
  await menu({params,respond:(...args)=>writes.push(args),context:{getRuntimeConfig:()=>({})}});
  assert.deepEqual(writes,[[true,actual,undefined]]);
}
assert.equal(probes,2);
assert.equal(changes.length,3);
const source={canonicalKey:"agent:main:main"};
const child={key:"agent:main:session:forked-chat",entry:{sessionId:"test-session"}};
for(const [i,[method,target,reason]] of changes.entries()){
  const [expected,action]=[
    ["sessions.fork","fork"],
    ["sessions.rewind","rewind"],
    ["sessions.branches.switch","switch"],
  ][i];
  assert.equal(method,expected);
  const event=notice(action,source,child);
  assert.deepEqual([target,reason],[event.sessionKey,event.reason]);
}
console.log("Matched two fresh branch reads and three lifecycle payload projections.",digest);
