// Compare the Rust handler's data normalizer to the reviewed official
// function without invoking the agent, writing a database, or executing a plugin.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

const [, , log, repo] = process.argv;
assert(log && repo, "usage: node check-card-behavior.mjs TRACE UPSTREAM");
const reviewed = {
  "ae9d98c0c7f056dc4731d176a5c2d6ee8ca17f40": {
    "src/session-cards/progress-card-input.ts": "ef66e0b6e9c5fe1ab099dbb11aab170cb9e73efc50920592e0e12dc0c2ae2b80",
    "src/infra/unicode-visibility.ts": "17d5ef07ff1372716ec08410fe380727d19b6b8e5d520db80fda79cdee83d1d5",
    "packages/gateway-protocol/src/progress-card-limits.ts": "c2e516787471685731227c94b0da8ae2f55d005fc2c3f289dde8a9e4f7e06e71",
    "packages/normalization-core/src/record-coerce.ts": "6435f91a87c98f761538473c9d0f452cbc53425d8f1876fca15b5ec444ebb78b"
  },
  "0f68edcaed4adacaf1ce2df4d887bf603949b664": {
    "src/session-cards/progress-card-input.ts": "7aa50aae503baf1aa9d641437be76f2815ceff2c3cee642442868cd8abc5a5f5",
    "src/infra/unicode-visibility.ts": "aac2934bfe554e3f40010f8eda03710a434e51a321b7d80be3f3d11e66c97246",
    "packages/gateway-protocol/src/progress-card-limits.ts": "c2e516787471685731227c94b0da8ae2f55d005fc2c3f289dde8a9e4f7e06e71",
    "packages/normalization-core/src/record-coerce.ts": "541c179840c2cad4edc5c8103f77cc7f8c6b1ee5ec3e52c7c9fe097b18917f1c"
  }
};
const git = (...args) => execFileSync("git", ["-C", repo, ...args]);
const pin = git("rev-parse", "HEAD").toString().trim();
assert(Object.hasOwn(reviewed, pin), "unreviewed revision");

function source(path) {
  const bytes = git("show", pin + ":" + path);
  assert.equal(createHash("sha256").update(bytes).digest("hex"), reviewed[pin][path]);
  return bytes.toString("utf8");
}
const records = source("packages/normalization-core/src/record-coerce.ts");
const start = records.indexOf("export function asOptionalObjectRecord(");
const end = records.indexOf("\n}", start);
assert(start >= 0 && end > start);
const input = source("src/session-cards/progress-card-input.ts");
const index = input.indexOf("export class ProgressCardInputError ");
assert(index >= 0);
const body = [
  source("packages/gateway-protocol/src/progress-card-limits.ts"),
  source("src/infra/unicode-visibility.ts"),
  records.slice(start, end + 2),
  input.slice(index),
].join("\n");
const module = Buffer.from(stripTypeScriptTypes(body)).toString("base64");
const { normalizeProgressCardInput, ProgressCardInputError } = await import("data:text/javascript;base64," + module);
const marker = "card-inputs:";
const rows = readFileSync(log, "utf8").split(/\r?\n/u).filter(line => line.includes(marker));
assert.equal(rows.length, 1);
const cases = JSON.parse(rows[0].slice(rows[0].indexOf(marker) + marker.length));
assert.equal(cases.length, 20);
for (const [raw, actual] of cases) {
  let expected;
  try {
    expected = { value: normalizeProgressCardInput(raw) };
  } catch (err) {
    assert(err instanceof ProgressCardInputError);
    expected = { error: err.message };
  }
  assert.deepEqual(actual, expected);
}
console.log("Matched", cases.length, "progress input cases at", pin);
