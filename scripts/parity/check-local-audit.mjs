// Differential for the two upstream projection functions, not a DB reader.
// Read only pinned TypeScript helpers; no startup, channels or event feeds.
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import assert from "node:assert/strict";

const [, , log, sourcePath, builder] = process.argv;
assert(log && sourcePath, "usage: check-local-audit.mjs LOG UPSTREAM/src/gateway/server-methods/audit.ts [ESBUILD]");
const files = new Map([
  ["8ea2c5651eadb8af8cdde19a1c37adc510e3d92f", "fd5bfa541eac75f5d35cd9c3e95d57ab8c0fdc25a7b2a25a0401094eba539732"],
  ["9053069a9aa920c7d1587b1642a151f6d0321749", "fd5bfa541eac75f5d35cd9c3e95d57ab8c0fdc25a7b2a25a0401094eba539732"],
]);
const raw = readFileSync(sourcePath);
const blob = createHash("sha1").update("blob " + raw.length + "\0").update(raw).digest("hex");
assert(files.has(blob), "audit input must use a pinned LF checkout");
const text = raw.toString("utf8");
const start = text.indexOf("function mapLegacyAuditEvent(");
const end = text.indexOf("function invalidRangeOrCursor(");
assert(start > 0 && end > start);
const source = text.slice(start, end);
assert.equal(createHash("sha256").update(source).digest("hex"), files.get(blob));
const { transformSync } = createRequire(import.meta.url)(builder ? resolve(builder) : "esbuild");
const {code} = transformSync(source + "\nexport {mapLegacyAuditEvent,mapAuditActivityEvent};", {loader:"ts",format:"esm"});
const {mapLegacyAuditEvent, mapAuditActivityEvent} = await import("data:text/javascript;base64," + Buffer.from(code).toString("base64"));
const marker = "local-audit-projections:";
const lines = readFileSync(log, "utf8").split(/\r?\n/u).filter(line => line.includes(marker));
assert.equal(lines.length, 1);
const { legacy, activity } = JSON.parse(lines[0].split(marker)[1]);
assert.equal(legacy.events.length, 8);
assert.equal(activity.events.length, 8);
const pairs = new Map();
const seen = new Set();
for (let i=0; i<8; i++) {
  const sequence = 8 - i;
  const pair = Math.floor((sequence-1) / 2);
  const finished = sequence % 2 === 0;
  const runId = legacy.events[i].runId;
  assert.match(runId, /^local-[a-f0-9]{64}$/u);
  if (finished) {
    assert(!seen.has(runId));
    seen.add(runId);
    pairs.set(pair,runId);
  } else {
    assert.equal(runId,pairs.get(pair));
  }
  const status = finished ? ["succeeded","failed","cancelled","timed_out"][pair] : "started";
  const record = {
    schemaVersion: 1,
    eventId: runId+":"+sequence,
    sequence, sourceSequence:sequence, occurredAt:499+sequence,
    kind:"agent_run", action:finished ? "agent.run.finished" : "agent.run.started",
    status, actorType:"agent", actorId:"main", agentId:"main",
    runId, redaction:"metadata_only",
    ...(finished && pair > 0 ? {errorCode:"run_"+status} : {}),
  };
  assert.deepEqual(mapLegacyAuditEvent(record),legacy.events[i]);
  assert.deepEqual(mapAuditActivityEvent(record),activity.events[i]);
}
console.log("Matched 8 lifecycle events in both upstream projections:",blob);
