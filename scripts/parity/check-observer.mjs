// Replay the reviewed visibility handler and its direct/roster audience,
// not an observer model or the persistent digest manager.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const [log, handler, audience, schema, builder] = process.argv.slice(2);
assert(log && handler && audience && schema,
  "check-observer.mjs TEST_LOG session-observer-rpc.ts session-observer-audience.ts sessions.ts [ESBUILD]");
const pins = [
  ["318360fcd76251856c11628edc1a579852ac96ec","d6e0d553d425393bc3d549a8d1dc0d94925e1f09","f13b279d83e7a9c9b9324b723a6af6562b7b6593"],
  ["318360fcd76251856c11628edc1a579852ac96ec","d9682d3ed9fe8087cf82658df69cb534d5d7e85b","0795b846b0ad4a8daab02a0616a7217bcd1a7c3d"]
];
const blobs = [handler, audience, schema].map(path=>readFileSync(path));
const ids = blobs.map(bytes=>createHash("sha1")
  .update("blob " + bytes.length + "\0").update(bytes).digest("hex"));
assert(pins.some(row=>row.every((digest,i)=>digest===ids[i])), "unreviewed or mixed observer sources");
const [handlers, observers, schemas] = blobs.map(buffer=>buffer.toString("utf8"));
function section(text, start, end) {
  const a = text.indexOf(start), b = text.indexOf(end,a);
  assert(a >= 0 && b > a);
  return text.slice(a,b);
}
// Only the active local result arm is executed. A separate Rust test
// exercises denial and validation; this does not replace schema checking.
const source = [
  "const validateSessionsObserverVisibilityParams = ({visible}) => typeof visible === 'boolean';",
  "const defineValidatedGatewayHandler = (name,validate,run) => (args) => { if(!validate(args.params)) throw Error(name); return run(args); };",
  "const resolveSessionSubscriptionKeys = (sessionKey) => [sessionKey];",
  section(observers,"export function createSessionObserverAudience(","export function createSessionObserverAudienceLifecycle("),
  handlers.slice(handlers.indexOf("export const sessionObserverHandlers:")),
].join("\n");
const {transformSync}=createRequire(import.meta.url)(builder?resolve(builder):"esbuild");
const code=transformSync(source,{loader:"ts",format:"esm"}).code;
const api=await import("data:text/javascript;base64,"+Buffer.from(code).toString("base64"));
const approved = section(schemas,"export const SESSION_OBSERVER_HEALTH_VALUES","export const SessionObserverHealthSchema");
assert(approved.includes('"done"'));
const lines=readFileSync(log,"utf8").split(/\r?\n/).filter(line=>line.includes("LOCAL_OBSERVER_AUDIENCE="));
assert.equal(lines.length,1);
const rows=JSON.parse(lines[0].split("LOCAL_OBSERVER_AUDIENCE=")[1]);
assert.equal(rows.length,8);
const key="agent:main:main", connId="slot", visited=new Set();
for (const {direct,broad,shown,status} of rows) {
  for (const value of [direct,broad,shown]) assert.equal(typeof value,"boolean");
  visited.add([direct,broad,shown].join(":"));
  const seen=[];
  const context={
    isConnectionActive:id=>id===connId,
    sessionObserver:{setConnectionVisibility:(id,visible)=>seen.push([id,visible])},
  };
  const replies=[];
  await api.sessionObserverHandlers["sessions.observer.visibility"]({
    params:{visible:shown},client:{connId},context,respond:(ok,reply)=>replies.push([ok,reply])
  });
  assert.deepEqual(seen,[[connId,shown]]);
  assert.deepEqual(replies,[[true,{ok:true}]]);
  const watcher=api.createSessionObserverAudience({
    subscribers:{get:id=>id===key && direct?[connId]:[]},
    sessionEventSubscribers:{getAll:()=>broad?[connId]:[]},
    isVisible:id=>id===seen[0][0] && seen[0][1],
    getConfig:()=>{throw Error("expected a canonical session") },
  });
  const observed=watcher.classify(key,"main")!=="none" && watcher.recipients(key,"main").has(connId);
  assert.equal(status!==null,observed);
  if(!observed) continue;
  assert(Number.isSafeInteger(status.revision) && status.revision>0);
  assert(Number.isSafeInteger(status.updatedAt) && status.updatedAt>=0);
  assert.equal(status.sessionKey,key);
  assert.equal(status.agentId,"main");
  assert.equal(status.health,"done");
  assert(status.headline.length>0 && status.headline.length<=120);
  assert.deepEqual(Object.keys(status).sort(),["agentId","headline","health","revision","sessionKey","updatedAt"]);
}
assert.equal(visited.size,8);
console.log("Matched eight signed single-connection visibility/audience cases; no model or persistence");
