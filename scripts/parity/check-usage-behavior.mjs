// Compare Rust fixture output with two pure functions from the reviewed
// upstream revision. No packages, build scripts or account access required.
// Both Git blob digests must match before any TypeScript is interpreted.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

const [, , trace, repo] = process.argv;
assert(trace && repo, "usage: node check-usage-behavior.mjs TRACE UPSTREAM");
const pin = "ae9d98c0c7f056dc4731d176a5c2d6ee8ca17f40";
function source(path, digest) {
  const bytes = execFileSync("git", ["-C", repo, "show", pin + ":" + path]);
  assert.equal(createHash("sha256").update(bytes).digest("hex"), digest, path);
  return bytes.toString("utf8");
}
const attribution = source("src/gateway/server-methods/usage-row-attribution.ts",
  "d57025bc3e17d039b75bd974252be8ec1a26b60817ebc75cbbb8d29a644ed875");
const details = source("src/infra/session-cost-usage-details.ts",
  "463da68562e743c6ac7b469f66fe89b898dbc09c1620215bb2170d120ea2a4d0");
// The surrounding transcript helpers depend on the full monorepo; take
// only the exact, independent TypeScript reducer (including its body).
const start = details.indexOf("export async function foldSessionUsageTimeSeries(");
const end = details.indexOf("export function renderSessionLogPreview(");
assert(start >= 0 && end > start);
const js = stripTypeScriptTypes(attribution + "\n" + details.slice(start, end));
const { withUsageRowAttribution, foldSessionUsageTimeSeries } =
  await import("data:text/javascript;base64," + Buffer.from(js).toString("base64"));
const lines = readFileSync(trace, "utf8").split(/\r?\n/u);
function fixture(tag) {
  const found = lines.filter(line => line.includes(tag));
  assert.equal(found.length, 1, tag);
  return JSON.parse(found[0].slice(found[0].indexOf(tag) + tag.length));
}
const rows = fixture("attribution-fixture:");
assert.equal(rows.length, 10);
for (const [row, result] of rows) assert.deepEqual(withUsageRowAttribution(row), result);
const [points, series] = fixture("fold-fixture:");
assert.equal(points.length, 6);
assert.deepEqual(series.map(([limit]) => limit), [1, 2, 3, 4, 5, 6, 200]);
const samples = points.map(({ cumulativeTokens, cumulativeCost, ...sample }) => sample);
for (const [limit, result] of series) {
  const expected = await foldSessionUsageTimeSeries("fixture", samples, samples.length, limit);
  assert.equal(expected.points.length, result.length);
  for (const [i, actual] of result.entries()) {
    const { cost, cumulativeCost, ...rest } = expected.points[i];
    const { cost: value, cumulativeCost: running, ...observed } = actual;
    assert.deepEqual(observed, rest);
    assert(Math.abs(cost - value) < 1e-12 && Math.abs(cumulativeCost - running) < 1e-12);
  }
}
console.log("Matched", rows.length, "attributions and", series.length, "folds at", pin);
