// Compare Rust fixtures with the upstream decay and merge functions.
// Read only the approved scalar helpers; no providers, raw session data,
// runtime tool implementations or dynamic catalog modules are needed.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const [, , log, path, builder] = process.argv;
assert(log && path, "usage: check-tool-usage.mjs LOG UPSTREAM/src/agents/tool-usage.ts [ESBUILD]");
const raw = readFileSync(path);
const id = createHash("sha1").update("blob " + raw.length + "\0").update(raw).digest("hex");
// The development helper drops a comment. Both inspected algorithms
// are identical; pin both the Git blob and the exact executable slice.
const pinned = new Map([
  ["55b05f7c752911934e8d20f8b714fa85136176bd", "2d61f613253d8dbd0d5cf0ddbc6bdea0f859cd55bc7d5fdd2ea6f2b085446b23"],
  ["5435653974d64f8be3d852ae2ff24d293275a9be", "a4cdd8ca6bce91575ba9d381a9c03ab8cf6cf890c604796ca275914726e79dd9"],
]);
assert(pinned.has(id), "unexpected TypeScript usage input");
const source = raw.toString("utf8");
const start = source.indexOf("export const TOOL_USAGE_HALF_LIFE_MS");
const end = source.indexOf("export type ToolUsageExclusion");
assert(start >= 0 && end > start);
const helpers = source.slice(start,end);
assert.equal(createHash("sha256").update(helpers).digest("hex"), pinned.get(id));
assert(helpers.includes("export function mergeToolUsage("));
assert(helpers.includes("export function decayToolUsage("));
const {transformSync} = createRequire(import.meta.url)(builder ? resolve(builder) : "esbuild");
const {code} = transformSync(helpers,{loader:"ts",format:"esm"});
const oracle = await import("data:text/javascript;base64,"+Buffer.from(code).toString("base64"));
const tag="offline-tool-usage-decay:";
const matches=readFileSync(log,"utf8").split(/\r?\n/u).filter(line=>line.includes(tag));
assert.equal(matches.length,1);
const {id:toolId,samples,at,row}=JSON.parse(matches[0].split(tag)[1]);
assert.equal(samples.length,2);
assert.equal(oracle.TOOL_USAGE_RETENTION_MS,90*86400000);
assert.equal(oracle.TOOL_USAGE_HALF_LIFE_MS,14*86400000);
for(const times of [samples,[...samples].reverse()]){
  const merged=times.map(updatedAt=>({toolId,updatedAt,score:1})).reduce(oracle.mergeToolUsage);
  const expected={...merged,score:oracle.decayToolUsage(merged,at)};
  assert.deepEqual(row,expected);
}
console.log("Usage decay, anchor and merge order match upstream:",id);

const gridMarker = "offline-usage-grid:";
const gridLines = readFileSync(log, "utf8").split(/\r?\n/u).filter(line => line.includes(gridMarker));
assert.equal(gridLines.length, 1);
const grid = JSON.parse(gridLines[0].split(gridMarker)[1]);
assert.equal(grid.cases.length, 32);
for (const [i, item] of grid.cases.entries()) {
  assert.equal(item.lane, i);
  assert.equal(item.samples.length, 9);
  assert.equal(item.row.toolId, grid.id);
  for (const order of [item.samples, [...item.samples].reverse()]) {
    const merged = order.map(updatedAt => ({toolId: grid.id, updatedAt, score: 1})).reduce(oracle.mergeToolUsage);
    assert.equal(item.row.updatedAt, merged.updatedAt);
    const expected = oracle.decayToolUsage(merged, grid.at);
    // Rust exp2 and JavaScript Math.pow need not be bit-identical. Bound
    // the absolute difference tightly for these nine-call observations.
    assert(Math.abs(item.row.score - expected) < 1e-13, "score mismatch in lane " + i);
  }
}
console.log("32 split-window scores × 2 merge orders match upstream:", id);
