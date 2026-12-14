// Replay the reviewed, committed TypeScript policy. No dependency install,
// upstream build, mutable worktree imports or package resolution at runtime.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

const [,, log, upstream] = process.argv;
assert(log && upstream, "expected Rust trace and upstream checkout");
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], {
  env: {...process.env, GIT_NO_LAZY_FETCH:"1", GIT_TERMINAL_PROMPT:"0"}
});
const pins = [
  "ae9d98c0c7f056dc4731d176a5c2d6ee8ca17f40",
  "0f68edcaed4adacaf1ce2df4d887bf603949b664"
];
const pin = git("rev-parse", "HEAD").toString().trim();
const index = pins.indexOf(pin);
assert(index >= 0, "unreviewed pin policy revision");
// Git blob IDs within those exact commits, development then stable.
const reviewed = {
  "packages/gateway-protocol/src/schema/ui-navigation-preferences.ts": [
    "42167819b9089d5917f80e05ffa2ef869b7a5784",
    "b1f4ca5d9362d4154f533896414e0105804e7963"
  ],
  "src/config/sessions/session-pin-policy.ts": [
    "4aac7bcd27f318aa42a1eb44b4a1b76f5a68b5f2",
    "d7950ebc0fb74aa4d7f30ff457c6a5c434ae19bc"
  ],
  "packages/normalization-core/src/string-coerce.ts": [
    "aaa261d9a80ebab38cdc06e52075ff5488ceee38",
    "445a9cc4f8daff07f033c3958baf2b798e240e9d"
  ],
  "packages/normalization-core/src/result.ts": [
    "b27c1abfb9de1040330b0fa1d2008fb5b2adb54c",
    "cde91554f29a6bd547009424ad8b7d141b1131a1"
  ],
  "packages/normalization-core/src/agent-id.ts": [
    "f8faa7f2d9f13c21e84702088313ca6d2cfc97c2",
    "2474b54e520fe4e0db384b3bff258c4b44423798"
  ],
  "packages/session-url-contract/src/session-key.ts": [
    "49ead71b90845370c290abdbdbeef20c2a6ece70",
    "6ce9509a8a17c9951597f579cb06a0ef6b56494d"
  ],
  "packages/session-url-contract/src/session-key-normalization.ts": [
    "c427a18c4bd9bd340179e2dd4116514eb1c2814a",
    "c5c6d84e675e0a9f8681cd025bac90036d0f69ce"
  ]
};
const sourceMap = {
  "@openclaw/normalization-core/string-coerce": "packages/normalization-core/src/string-coerce.ts",
  "@openclaw/normalization-core/agent-id": "packages/normalization-core/src/agent-id.ts",
  "./result.js": "packages/normalization-core/src/result.ts",
  "./session-key.js": "packages/session-url-contract/src/session-key.ts",
  // Resolve two named re-exports directly to their defining modules.
  // Neither the application router nor its process initialization is needed.
  "@openclaw/session-url-contract": "packages/session-url-contract/src/session-key.ts",
  "../../routing/session-key.js": "packages/session-url-contract/src/session-key-normalization.ts"
};
const urls = new Map();
function moduleUrl(path) {
  assert(Object.hasOwn(reviewed, path), "unreviewed pin dependency " + path);
  if (urls.has(path)) return urls.get(path);
  const bytes = git("show", pin + ":" + path);
  const id = createHash("sha1").update("blob " + bytes.length + "\0").update(bytes).digest("hex");
  assert.equal(id, reviewed[path][index], path);
  const js = stripTypeScriptTypes(bytes.toString("utf8")).replace(/\bfrom\s+"([^"\n]+)"/gu, (_, spec) => {
    assert(Object.hasOwn(sourceMap, spec), "unreviewed pin import: " + spec);
    return "from " + JSON.stringify(moduleUrl(sourceMap[spec]));
  });
  const url = "data:text/javascript;base64," + Buffer.from(js).toString("base64");
  urls.set(path, url);
  return url;
}
const { DEFAULT_RAIL_SHORTCUTS, personalSessionPinKeys, setPersonalSessionPins } =
  await import(moduleUrl("packages/gateway-protocol/src/schema/ui-navigation-preferences.ts"));
const { personalSessionPinRank } =
  await import(moduleUrl("src/config/sessions/session-pin-policy.ts"));
const trace = readFileSync(log, "utf8");
function fixture(tag) {
  const lines = trace.split(/\r?\n/u).filter(line => line.includes(tag));
  assert.equal(lines.length, 1, tag);
  return JSON.parse(lines[0].slice(lines[0].indexOf(tag) + tag.length));
}
const cases = fixture("pins-oracle:");
assert.equal(cases.length, 60);
for (const [raw, keys, pin, actual, order, projections] of cases) {
  const edited = setPersonalSessionPins(raw ?? DEFAULT_RAIL_SHORTCUTS, keys, pin);
  const sorted = [...personalSessionPinKeys(edited)];
  assert.deepEqual(actual, edited);
  assert.deepEqual(order, sorted);
  const ranks = new Map(sorted.map((key, index) => [key, sorted.length-index]));
  assert.deepEqual(projections, ["a","b","c","d"].map(key => {
    const rank = personalSessionPinRank(ranks, key, {}, 0);
    return [rank, {pinned:rank > 0}];
  }));
}
const [rail, checks] = fixture("pin-ranks:");
const ranks = new Map(rail.map((key, index) => [key, rail.length-index]));
assert.equal(checks.length, 21);
for (const [key, row, now, expected] of checks) {
  assert.equal(personalSessionPinRank(ranks, key, row, now), expected);
}
console.log("Gateway pin behavior:", cases.length, "rail edits, 240 projections,", checks.length, "effective ranks OK");
