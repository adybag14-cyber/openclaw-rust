// Run the exact reviewed TypeScript heartbeat with a deterministic virtual
// clock. Drive it with the same inbound Pongs and deadlines recorded by
// the real Rust writer over a bounded mock sink. No network access.
import assert from "node:assert/strict";
import {execFileSync} from "node:child_process";
import {createHash} from "node:crypto";
import {EventEmitter} from "node:events";
import {readFileSync} from "node:fs";
import {stripTypeScriptTypes} from "node:module";

const [, , log, repo]=process.argv;
assert(log && repo, "usage: node check-heartbeat.mjs TRACE UPSTREAM");
const git=(...args)=>execFileSync("git",["-C",repo,...args]);
const stable="0f68edcaed4adacaf1ce2df4d887bf603949b664";
const pin=git("rev-parse","HEAD").toString().trim();
const digests=new Map([
  [stable,"41b4c545f33a01a63fd98fc1d8f79a0a5fcf0c3459cac5f2d43cf3b413df504a"],
  ["ae9d98c0c7f056dc4731d176a5c2d6ee8ca17f40","a747f59b54649aa68e1c1539cee9911fe6cd6498a1c65603b8554ed1cd7a3148"],
]);
assert(digests.has(pin),"unreviewed upstream revision");
const bytes=git("show",pin+":src/gateway/websocket-keepalive.ts");
assert.equal(createHash("sha256").update(bytes).digest("hex"),digests.get(pin));
const hook=[
  "let clock;",
  "export const bind=source=>{clock=source;};",
  "const setInterval=(fn,ms)=>clock.schedule(fn,ms,true);",
  "const setTimeout=(fn,ms)=>clock.schedule(fn,ms,false);",
  "const clearInterval=id=>clock.jobs.delete(id);",
  "const clearTimeout=clearInterval;",
  "const performance={now:()=>clock.now};",
].join("\n");
const source=hook+"\n"+stripTypeScriptTypes(bytes.toString("utf8"));
const {bind,startWebSocketKeepalive}=await import("data:text/javascript;base64,"+Buffer.from(source).toString("base64"));

class Clock {
  jobs=new Map();
  id=0;
  now=0;
  schedule(fn,ms,repeats){
    const id=++this.id;
    this.jobs.set(id,{due:this.now+ms,fn,period:repeats?ms:0});
    return id;
  }
  advance(target){
    assert(target>=this.now);
    for(;;){
      const next=Array.from(this.jobs.entries()).sort(([,a],[,b])=>a.due-b.due)[0];
      if(!next || next[1].due>target) break;
      const [id,item]=next;
      this.now=item.due;
      if(item.period) item.due+=item.period;
      else this.jobs.delete(id);
      item.fn();
    }
    this.now=target;
  }
}
const tag="heartbeat-oracle:";
const rows=readFileSync(log,"utf8").split(/\r?\n/u).filter(line=>line.includes(tag));
assert.equal(rows.length,1);
const inputs=JSON.parse(rows[0].slice(rows[0].indexOf(tag)+tag.length));
assert.deepEqual(inputs.map(([id])=>id),["cli","openclaw-control-ui","openclaw-browser-copilot"]);
let samples=0;
for(const [id,steps] of inputs){
  const controlUiOperator=id==="openclaw-control-ui";
  if(controlUiOperator&&pin===stable)continue; // Extended grace is a main-only policy.
  const clock=new Clock();
  bind(clock);
  const frames=[];
  const sock=Object.assign(new EventEmitter(),{
    readyState:1,bufferedAmount:0,
    ping(data,mask,cb){frames.push(Array.from(data??[]));cb?.();},
  });
  let missed=false;
  const stop=startWebSocketKeepalive(sock,()=>{missed=true;},undefined,{controlUiOperator});
  for(const [at,actual,closed,pong] of steps){
    clock.advance(at);
    assert.deepEqual(actual,frames.splice(0),id+" ping payload and time "+at);
    assert.equal(closed,missed,id+" missed pong "+at);
    if(pong!==null)sock.emit("pong",Buffer.from(pong));
    samples++;
  }
  assert(missed);
  stop();
  assert.equal(clock.jobs.size,0);
  assert.equal(sock.listenerCount("pong"),0);
}
assert.equal(samples,pin===stable?7:15);
console.log("Matched",samples,"heartbeat checkpoints at",pin);
