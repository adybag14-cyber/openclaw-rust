// This replays just the upstream parameter parser and control panel projection.
// It is not a comparison against a running remote Gateway or a sharing backend.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const [log, controls, text, records, utf16, builder] = process.argv.slice(2);
assert(log && controls && text && records && utf16,
  "check-session-hover.mjs TEST_LOG control-ui.ts text-truncate.ts record-coerce.ts utf16-slice.ts [ESBUILD]");
const pins = [
  ["789288cd2f96e583675dd53f2b599a16c5f6bbb2","eed05d939118810d2930d8d2f82552b10e047464","78eba9cd0e4c75f94e71dfb3fcb7f4cf4eeeef16","8dc757cc3bf6e8e17e853badf17ca0aa82611ad4"],
  ["79e7c76f907c8bdc8b3d0500a0cd8c48bdfa2dcb","d592f99c7387c087b150e152697069f38efa696b","592bf260f335415f0d4f2367c6ed98628cddfe2e","42a701ff312dbd424af815c52de6f0979a316fc8"]
];
const blobs = [controls, text, records, utf16].map(path => readFileSync(path));
const ids = blobs.map(bytes => createHash("sha1")
  .update("blob " + bytes.length + "\0").update(bytes).digest("hex"));
assert(pins.some(row => row.every((hash, i) => hash === ids[i])), "unreviewed or mixed control UI source");
const [ui, truncate, record, utf] = blobs.map(bytes => bytes.toString("utf8"));

function fn(source, name) {
  const at = source.indexOf("function " + name + "(");
  assert(at >= 0, name);
  const stop = source.indexOf("\n}\n", at);
  assert(stop > at, name);
  return source.slice(source.lastIndexOf("\n", at) + 1, stop + 2);
}
const limit = ui.match(/^const SESSION_PREVIEW_TEXT_MAX_CHARS = \d+;$/m)?.[0];
assert(limit);
const source = [
  limit, fn(record, "isRecord"),
  ...["isHighSurrogate", "isLowSurrogate", "sliceUtf16Safe", "truncateUtf16Safe"].map(name => fn(utf, name)),
  fn(truncate, "truncateOptionalText"),
  fn(ui, "parseSessionPreviewKey"), fn(ui, "projectSessionPreview"),
  "export { parseSessionPreviewKey, projectSessionPreview };",
].join("\n");
const { transformSync } = createRequire(import.meta.url)(builder ? resolve(builder) : "esbuild");
const code = transformSync(source, { loader: "ts", format: "esm" }).code;
const api = await import("data:text/javascript;base64," + Buffer.from(code).toString("base64"));
const marker = "local-hover-fixture:";
const matches = readFileSync(log, "utf8").split(/\r?\n/).filter(line => line.includes(marker));
assert.equal(matches.length, 1);
const { keys, rows } = JSON.parse(matches[0].split(marker)[1]);
assert.equal(keys.length, 10);
assert.equal(rows.length, 6);
for (const { input, expected } of keys) {
  assert.equal(api.parseSessionPreviewKey(input), expected);
}
for (const { source, result } of rows) {
  assert.deepEqual(api.projectSessionPreview(source), result);
}
console.log("Matched 10 hover inputs and 6 session projections:", ids.join(", "));
