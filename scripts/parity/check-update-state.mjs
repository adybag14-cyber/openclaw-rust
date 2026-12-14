// Compare the narrow, unmanaged *handler* path, not the successful updater
// schema. No package detection, Git probe, startup, signal or I/O is supplied.
import assert from "node:assert/strict";
import fs from "node:fs";
import vm from "node:vm";

import { createHash } from "node:crypto";

const [logPath, handlerPath, installPath, channelPath, statusPath] = process.argv.slice(2);
assert(logPath && statusPath,
  "usage: check-update-state.mjs LOG update-run.ts update-runner-install-surface.ts update-channels.ts update-status.ts");
const pins = [
  [
    "50564095eac736e98657a85a0c69d8531b795917",
    "a5b678215a7051f493c61213e2e046e701493c73",
    "327b8d59ed8208caf8cec2f28532afc17ff436d9",
    "846cf954474f6a43db48865af8c730ff9d71438f"
  ],
  [
    "6bce84e81e9f4b112b5254c4665704ca11906a29",
    "851e01e71f501e55561b669c20af6e2cd8855a00",
    "908b759a97e98b42629c7dcf1645a8f916c080b1",
    "296dd250352ffdb50f618a7386183fdcd0998335"
  ]
];
const ids = [handlerPath, installPath, channelPath, statusPath].map(path => {
  const blob = fs.readFileSync(path);
  return createHash("sha1").update("blob " + blob.length + "\0").update(blob).digest("hex");
});
assert(pins.some(row=>row.every((id,i)=>id===ids[i])), "unreviewed or mixed update sources");
const read = p => fs.readFileSync(p, "utf8").replace(/\r\n/g, "\n");
function one(text, pattern, what) {
  const found = [...text.matchAll(pattern)];
  assert.equal(found.length, 1, what + " source changed");
  return found[0][1];
}
const samples = JSON.parse(one(read(logPath), /LOCAL_UPDATE_CASES=([^\n]+)/g, "local fixture"));
const physicalReason = one(read(installPath),
  /export function resolveUnmanagedUpdateInstallReason\(\) \{\n(  return isContainerEnvironment\(\) \? "container-image-install" : "unmanaged-package-install";)\n\}/g, "reason");
const reply = one(read(handlerPath),
  /    const reason = resolveUnmanagedUpdateInstallReason\(\);\n    respond\(true, (\{\n      runId: null,\n      ok: false,\n      code: reason,\n      message: "[^"\\\n]+",\n      result: \{ status: "skipped", reason \},\n    \})\);/g, "unmanaged response");
const choices = one(read(channelPath),
  /^const UPDATE_CHANNELS = (\[(?:"[a-z-]+"(?:, )?)+\]) as const;$/gm, "channels");
const projection = one(read(channelPath),
  /export function normalizeUpdateChannel[^\n]*\{\n(  const normalized = normalizeOptionalLowercaseString\(value\);\n  return UPDATE_CHANNELS.find\(\(channel\) => channel === normalized\) \?\? null;)\n\}/g, "channel projection");
const statusReply = one(read(statusPath),
  /const result: UpdateStatusResult = (\{\n        sentinel,\n        \.\.\.\(activeRun [^\n]+\n        \.\.\.\(lastRun [^\n]+\n        updateAvailable: getUpdateAvailable\(\),\n        \.\.\.\(effectiveChannel [^\n]+\n        \.\.\.\(schedule [^\n]+\n      \});/g, "status");
function evaluate(source, inputs = {}) {
  const scope = vm.createContext(Object.assign(Object.create(null), inputs),
    { codeGeneration: { strings: false, wasm: false } });
  const raw = vm.runInContext("JSON.stringify((() => {" + source + "})())", scope, { timeout: 1500 });
  return JSON.parse(raw);
}
const refusal=evaluate(
  "function isContainerEnvironment(){return false;}const reason=(()=>{" +
  physicalReason + "})(); return " + reply + ";");
assert.deepEqual(samples.refusal, refusal);
const status = effectiveChannel => evaluate(
  "const sentinel=null,activeRun=undefined,lastRun=undefined,schedule=undefined;" +
  "function getUpdateAvailable(){return null;}return " + statusReply + ";", {effectiveChannel});
assert.deepEqual(samples.empty, status(undefined));
assert.equal(samples.cases.length, 4);
for (const {channel, result} of samples.cases) {
  const normalized = evaluate("const UPDATE_CHANNELS=" + choices +
    "; function normalizeOptionalLowercaseString(s){return s.trim().toLowerCase();}" +
    projection, {value:channel});
  assert.deepEqual(result, status(normalized));
}
console.log("Local unmanaged refusal and 5 no-schedule handler projections agree:",ids.join(", "));
