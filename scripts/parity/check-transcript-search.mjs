// Offline, source-bound comparison of display windows. This is not an FTS backend.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { runInNewContext } from "node:vm";

const [log, policy, slices, esbuild] = process.argv.slice(2);
assert(log && policy && slices && esbuild, "expected native log, search policy, UTF-16 helpers and esbuild");
function source(path) {
  const raw = readFileSync(path);
  const hash = createHash("sha1").update("blob " + raw.length + "\0").update(raw).digest("hex");
  return { hash, body: raw.toString("utf8") };
}
const search = source(policy);
const unicode = source(slices);
const pins = new Map([
  ["d51b19cfeba585db5001c2c02e32ef88c2c7feb8", "8dc757cc3bf6e8e17e853badf17ca0aa82611ad4"],
  ["7a7286c197a4238fb081cb8c252adaf083b9e8d4", "42a701ff312dbd424af815c52de6f0979a316fc8"],
]);
assert.equal(pins.get(search.hash), unicode.hash, "only matching, reviewed source pairs are supported");
function section(text, from, until) {
  const start = text.indexOf(from);
  const end = text.indexOf(until);
  assert(start >= 0 && end > start, "unexpected source layout");
  return text.slice(start, end).replace(/^export /gm, "");
}
const comparison = [
  section(unicode.body, "function isHighSurrogate", "export function truncateWithMarker"),
  section(search.body, "export const SESSION_SEARCH_SNIPPET_TOKENS", "type OrderedSearchHit"),
  "JSON.stringify(JSON.parse(fixtures).map(([text,start,end]) =>",
  "boundSessionTranscriptSearchSnippet(text, {ranges:[{start,end}]}).snippet))",
].join("\n");
const {transformSync} = createRequire(import.meta.url)(resolve(esbuild));
const compiled = transformSync(comparison,{loader:"ts",target:"es2022"}).code;
const cases = [...readFileSync(log,"utf8").matchAll(/session-search-snippet-case:(\[[^\r\n]*\])/g)];
assert.equal(cases.length,1, "a complete native test receipt with --nocapture is required");
const rows = JSON.parse(cases[0][1]);
assert.equal(rows.length,7);
const projected = runInNewContext(compiled, {fixtures:JSON.stringify(rows)}, {
  timeout:1500, contextCodeGeneration:{strings:false,wasm:false},
});
assert.deepEqual(rows.map(r=>r[3]),JSON.parse(projected));
console.log("Seven source-preserving UTF-16 snippets match pinned upstream: "+search.hash);

const lineCases = [...readFileSync(log,"utf8").matchAll(/session-search-line-case:(\[[^\r\n]*\])/g)];
assert.equal(lineCases.length,1);
const annotated=JSON.parse(lineCases[0][1]);
assert.equal(annotated.length,5);
const withLines=comparison.replace("[text,start,end]","[text,ranges]")
  .replace("{ranges:[{start,end}]}).snippet","{ranges},0)");
const lineCheck=transformSync(withLines,{loader:"ts",target:"es2022"}).code;
const annotatedUpstream=runInNewContext(lineCheck,{fixtures:JSON.stringify(annotated)},{
  timeout:1500,contextCodeGeneration:{strings:false,wasm:false},
});
assert.deepEqual(annotated.map(row=>row[2]),JSON.parse(annotatedUpstream));
console.log("Five negotiated match-line windows match pinned upstream: "+search.hash);
