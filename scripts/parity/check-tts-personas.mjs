// Compares the projection only. No upstream registry, preferences or provider is loaded.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { runInNewContext } from "node:vm";

const [log, settings, tool] = process.argv.slice(2);
assert(log && settings && tool, "expected the native test log, tts-settings.ts and esbuild");
const bytes = readFileSync(settings);
const digest = createHash("sha1").update("blob " + bytes.length + "\0").update(bytes).digest("hex");
assert(["1d2284ead077a946511df862406a075e992c1846", "cc289f1a820b379c8855203651a04b9b4e9d22d1"]
  .includes(digest), "unexpected upstream settings source");
const source = bytes.toString("utf8");
const functions = [
  "normalizeConfiguredSpeechProviderId", "normalizeTtsPersonaId",
  "normalizeProviderConfigMap", "collectTtsPersonas",
  "resolveTtsPersonaIdFromPrefs", "resolveTtsPersonaFromPrefs",
  "listTtsPersonas", "resolveTtsPersonaList",
].map((name) => {
  const starts = [...source.matchAll(new RegExp("^(?:export )?(?:async )?function " + name + "\\(", "gm"))];
  assert.equal(starts.length, 1, "missing reviewed helper: " + name);
  const from = starts[0].index;
  const through = source.indexOf("\n}", from);
  assert(through > from);
  return source.slice(from, through + 2).replace(/^export /, "");
});

// The fixture has no machine preference layer, blocked IDs or provider calls.
// Keep only public labels. A fake provider marker exercises non-disclosure.
const adapter = [
  "const normalizeOptionalLowercaseString = s => s?.trim().toLowerCase() || undefined;",
  "const normalizeSpeechProviderId = normalizeOptionalLowercaseString;",
  "const asNonArrayRecord = value => value ?? {};",
  "const asProviderConfig = () => ({});",
  "const resolveTtsPrefsPathAsync = async () => undefined;",
  "const readTtsPrefsAsync = async () => ({});",
  "function resolveTtsConfig(raw) {",
  " return { persona: normalizeTtsPersonaId(raw.persona), personas: collectTtsPersonas(raw) };",
  "}",
  ...functions,
  "resolveTtsPersonaList(JSON.parse(rawFixture)).then(value => JSON.stringify(value));",
];
const { transformSync } = createRequire(import.meta.url)(resolve(tool));
const code = transformSync(adapter.join("\n"), { loader: "ts", target: "es2022" }).code;
const matches = [...readFileSync(log, "utf8").matchAll(/tts-persona-example:(\[[^\r\n]*\])/g)];
assert.equal(matches.length, 1, "run the unfiltered native tests with --nocapture");
const fixtures = JSON.parse(matches[0][1]);
assert.equal(fixtures.length, 4);
for (const [raw, native] of fixtures) {
  const expected = await runInNewContext(code, { rawFixture: JSON.stringify(raw) }, {
    timeout: 1200, contextCodeGeneration: { strings: false, wasm: false },
  });
  assert.deepEqual(native, JSON.parse(expected));
  assert(!JSON.stringify(native).includes("PRIVATE_FIXTURE"));
}
console.log("Configured speech persona projections match, 4/4: " + digest);
