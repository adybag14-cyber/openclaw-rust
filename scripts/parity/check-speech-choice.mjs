// Compare the reviewed selection handler and preference precedence only.
// The preference destination is an in-memory record, never a real file.
// No provider is initialized and this does not test audio output.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const [log, server, settings, strings, builder] = process.argv.slice(2);
assert(log && server && settings && strings,
  "check-speech-choice.mjs TEST_LOG tts.ts tts-settings.ts string-coerce.ts [ESBUILD]");
const pins = [
  ["a3e5ebe7c57a2d2cc06ea37ac51a73b9f54a7d71","1d2284ead077a946511df862406a075e992c1846","445a9cc4f8daff07f033c3958baf2b798e240e9d"],
  ["bf538b111e37c156142499b1bc4df0696e748d31","cc289f1a820b379c8855203651a04b9b4e9d22d1","aaa261d9a80ebab38cdc06e52075ff5488ceee38"]
];
const blobs = [server, settings, strings].map(path => readFileSync(path));
const ids = blobs.map(bytes => createHash("sha1")
  .update("blob " + bytes.length + "\0").update(bytes).digest("hex"));
assert(pins.some(row => row.every((hash, i) => hash === ids[i])), "unreviewed or mixed voice source");
const [handlers, prefs, coerce] = blobs.map(bytes => bytes.toString("utf8"));
function fn(source, name) {
  const at = source.indexOf("function " + name + "(");
  assert(at >= 0, name);
  const stop = source.indexOf("\n}\n", at);
  assert(stop > at, name);
  return source.slice(source.lastIndexOf("\n", at) + 1, stop + 2);
}
const selected = handlers.split('  "tts.setPersona": ');
assert.equal(selected.length, 2);
const end = selected[1].indexOf('\n  },\n  "tts.providers": ');
assert(end > 0);
const setPersona = selected[1].slice(0, end + 4);
const source = [
  ...["normalizeNullableString", "normalizeOptionalString", "normalizeOptionalLowercaseString"].map(name => fn(coerce, name)),
  ...["normalizeTtsPersonaId", "listTtsPersonas", "resolveTtsPersonaIdFromPrefs", "resolveTtsPersonaFromPrefs"].map(name => fn(prefs, name)),
  "const resolveTtsConfig = value => value;",
  "const resolveTtsPrefsPathAsync = async () => 'memory';",
  "const respondUnavailableOnThrow = async (_respond, run) => run();",
  "const ErrorCodes = {INVALID_REQUEST: 'bad-persona'};",
  "const respondError = (respond, code) => { if (code !== 'bad-persona') throw Error('error class'); respond(false); };",
  "const writes = [];",
  "const updateTtsPrefsAsync = async (dest, update) => { if (dest !== 'memory') throw Error('destination'); writes.push(update); };",
  "const choose = " + setPersona + ";",
  "export { choose, writes };",
].join("\n");
const { transformSync } = createRequire(import.meta.url)(builder ? resolve(builder) : "esbuild");
const code = transformSync(source, { loader: "ts", format: "esm" }).code;
const api = await import("data:text/javascript;base64," + Buffer.from(code).toString("base64"));
const rows = readFileSync(log, "utf8").split(/\r?\n/)
  .filter(line => line.includes("LOCAL_SPEECH_CHOICES="));
assert.equal(rows.length, 1);
const cases = JSON.parse(rows[0].split("LOCAL_SPEECH_CHOICES=")[1]);
assert.equal(cases.length, 13);
const config = {persona: "narrator", personas: {
  narrator: {id: "narrator", label: "Default label"},
  "guest-2": {id: "guest-2", label: "Reader"},
}};
const context = {getRuntimeConfig: () => config};
const preferences = {};
assert.equal(api.resolveTtsPersonaFromPrefs(config, preferences)?.id, "narrator");
for (const { params, reply, active } of cases) {
  const responses = [];
  api.writes.length = 0;
  await api.choose({ params, context, respond: (ok, body) => responses.push(ok ? body : null) });
  assert.deepEqual(responses, [reply]);
  assert.deepEqual(api.writes, reply === null ? [] : [reply]);
  if (api.writes.length) preferences.tts = api.writes[0];
  assert.equal(api.resolveTtsPersonaFromPrefs(config, preferences)?.id ?? null, active);
}
console.log("Matched 13 selections, invalid replies, writes and resulting preferences:", ids.join(", "));
