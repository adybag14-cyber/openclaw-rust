// Real v4 SDK responses vs original retired handlers, not vs a string snapshot.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { readRegistry } from "./gateway-registry.mjs";

const [, , trace, dir, bundle] = process.argv;
assert(trace && dir && bundle, "usage: node check-retired-skills.mjs SDK_TRACE UPSTREAM PIN-retired.mjs");
const git = (...args) => execFileSync("git", ["-C", dir, ...args], { encoding:"utf8" }).trim();
const pin = git("rev-parse","HEAD");
assert(["15f856ab7c63f5817ca790b51c387292725127cb","216226e6e0f95893b2c12eade065994e766de7d2"].includes(pin));
assert.equal(git("status","--porcelain"), "");
assert(bundle.endsWith(pin+"-retired.mjs"));
const { skillsRetiredHandlers } = await import(pathToFileURL(resolve(bundle)).href);
const policy = new Map(readRegistry(dir).map(row => [row[0],row]));
const names = Object.keys(skillsRetiredHandlers).sort();
assert.equal(names.length,17);
const expected = new Map();
for (const method of names) {
  const [, , required, , advertised] = policy.get(method);
  assert(advertised && ["operator.admin","operator.read"].includes(required),method);
  const results = [];
  await skillsRetiredHandlers[method]({ params:{}, respond:(...args)=>results.push(args) });
  assert.equal(results.length,1);
  const [[ok,payload,error]] = results;
  assert.equal(ok,false);
  assert.equal(payload,undefined);
  assert.equal(error.code,"INVALID_REQUEST");
  expected.set(method,error);
}
const marker = "retired-skills-fixture:";
const frames = readFileSync(trace,"utf8").split(/\r?\n/u).filter(line=>line.includes(marker))
  .map(line=>JSON.parse(line.slice(line.indexOf(marker)+marker.length))).filter(row=>row.pin===pin);
assert.equal(frames.length,4);
let checks = 0;
for (const [scope,signed] of [
  ["operator.read",false], ["operator.read",true],
  ["operator.write",true], ["operator.admin",true],
]) {
  const match = frames.filter(row=>row.scope===scope && row.signed===signed);
  assert.equal(match.length,1);
  const want = names.filter(m=>scope==="operator.admin" || policy.get(m)[2]==="operator.read");
  const replies = match[0].replies;
  assert.deepEqual(replies.map(r=>r.method).sort(),want);
  for (const {method,...error} of replies) {
    assert.deepEqual(error,expected.get(method),method);
    checks++;
  }
}
assert.equal(checks,32);
console.log("Verified "+checks+" migration replies across 17 retired methods, 4 SDK identities: "+pin);
