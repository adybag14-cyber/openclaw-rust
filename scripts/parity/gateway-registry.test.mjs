import test from "node:test";
import assert from "node:assert/strict";
import { parseTable } from "./gateway-registry.mjs";

const table = body => "export const CORE_GATEWAY_METHOD_SPECS = [\n" + body + "\n] as const;";

test("advertised and unadvertised inline and multiline core methods", () => {
  const input = table([
    '["status", "health", "operator.read", "<=2026.7"],',
    '["agent", null, /* metadata, not a method */ "dynamic", "2026.9", { startup: true }],',
    '["hidden", "usage", "operator.read", "2026.8", { ...UNADVERTISED, foo: [1, 2] }],',
    '["other", "chat", "operator.sessions.read", "2026.8", UNADVERTISED_OBSERVATION],',
    '[\n "deprecated",\n "cron",\n // note\n "operator.write", "2026.12",',
    ' { description: "commas, [brackets] and // comments", advertise: false },\n],',
    '...CORE_GATEWAY_METHOD_SPECS_APPENDED,'
  ].join("\n"));
  const { rows, append } = parseTable(input);
  assert.equal(append, true);
  assert.deepEqual(rows.map(r => r[4]), [true, true, false, false, false]);
  assert.deepEqual(rows[1], ["agent", null, "dynamic", "2026.9", true]);
});

test("unexpected registry syntax cannot silently produce an empty or partial audit", () => {
  for (const body of [
    "", '["x","health", "bogus", "2026.9"]',
    '["health", "health", "operator.read", "2026.9"], ...OTHER_TABLE',
    '["bad", "bad", "operator.write", "2026.12", { broken: [1,2 }],',
    '[getName(), "health", "operator.read", "2026.9"]',
  ]) assert.throws(() => parseTable(table(body)));
});
