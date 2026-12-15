// Compare the upstream manual (maxLines) emission predicate and the actual
// publishDeletion callback against local synthetic notices. No store,
// real records, drain, model compaction or provider is invoked here.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const [log,checkout,builder,...inputs]=process.argv.slice(2);
assert(log && checkout,"check-trim-notices.mjs TEST_LOG UPSTREAM [ESBUILD]");
const names=[
  "src/gateway/server-methods/sessions-compact.ts",
  "src/gateway/server-methods/sessions-delete.ts"
];
const pins=[
  [
    "0944817f7dff71499029877d6efa264ff2572420",
    "dd1ba73e93f119204690a9dc037ae53b04d2af6e"
  ],
  [
    "2aad0188de7cc1146c45cd1fb9baf0024a285503",
    "63d8c9e207ae55e19f29cadf00c51043365697a7"
  ]
];
assert(inputs.length===0 || inputs.length===names.length);
const files=names.map((name,i)=>readFileSync(inputs[i]??resolve(checkout,name)));
const digest=files.map(file=>createHash("sha1")
  .update("blob "+file.length+"\0").update(file).digest("hex"));
assert(pins.some(pin=>pin.every((id,index)=>id===digest[index])), "unreviewed or mixed trim sources");

const [trim,remove]=files.map(file=>file.toString("utf8"));
const start=trim.indexOf("const emitCompacted = ");
const end=trim.indexOf("if (maxLines !== undefined)",start);
const decision=trim.lastIndexOf("if (trimResult.compacted) {");
const stop=trim.indexOf("\n            return;",decision);
const begin=remove.indexOf("let published = false;");
const close=remove.indexOf("const deleteCurrent =",begin);
assert(start>0 && end>start && decision>end && stop>decision && begin>0 && close>begin);
const pieces=[trim.slice(start,end),trim.slice(decision,stop),remove.slice(begin,close)];
assert(pieces[0].includes('reason: "compact"'));
assert(pieces[1].includes("emitCompacted(true)"));
assert(pieces[2].includes("const publishDeletion =") && pieces[2].includes("deletion.deleted"));
for(const selected of pieces) {
  const code=selected.replace(/\/\/.*$/gmu,"");
  assert(!/\b(?:import|require|fetch|process|globalThis|eval|Function)\b/u.test(code));
}
const body=[
  "export function actions(key,emitSessionsChanged) {",
  "const target={canonicalKey:key,agentId:'main'},context={};",
  // The dated development handler reads p.purge === true; this fixture uses ordinary deletion.
  "const worktreePreserved=undefined,onDeleted=undefined,purge=false;",
  pieces[0],pieces[2],
  "return {publishDeletion, manual(trimResult){", pieces[1], "}}; }"
].join("\n");
const tools=createRequire(import.meta.url);
const {transformSync}=tools(builder?resolve(builder):"esbuild");
const {code}=transformSync(body,{loader:"ts",format:"esm"});
const {actions}=await import("data:text/javascript;base64,"+Buffer.from(code).toString("base64"));
const lines=readFileSync(log,"utf8").split(/\r?\n/);
function capture(marker){
  const rows=lines.filter(l=>l.includes(marker));
  assert.equal(rows.length,1);
  return JSON.parse(rows[0].slice(rows[0].indexOf(marker)+marker.length));
}
const actual=capture("trim-event-fixture:");
const key="agent:main:session:trim-test";
assert.deepEqual(actual.map(row=>row.slice(0,2)),[
  ["sessions.compact",false],["sessions.compact",true],
  ["sessions.delete",false],["sessions.delete",true],
]);
for(const [method,applied,events] of actual){
  const expected=[];
  const hooks=actions(key,(_,row)=>expected.push([row.sessionKey??null,row.reason,row.compacted??null]));
  if(method==="sessions.compact"){
    hooks.manual({compacted:applied});
  } else {
    const deletion={deleted:applied,deletedSessionId:"fixture",archivedTranscripts:[]};
    assert.deepEqual(hooks.publishDeletion(deletion),{ok:true,key,deleted:applied,archived:[]});
    hooks.publishDeletion(deletion); // idempotent inside the same publication
  }
  assert.deepEqual(events,expected);
}
console.log("Matched four manual-trim and delete notice paths.",digest);
