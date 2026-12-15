// Replay the exact pure layout function from the pinned source, without
// loading the gateway, database, widgets, plugins or app surfaces.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const [log, layout, schema, builder] = process.argv.slice(2);
assert(log && layout && schema,
  "check-board-tabs.mjs TEST_LOG board-layout.ts board-schema.ts [ESBUILD]");
const pins = [
  [
    "dfe245aa3fa30cd7f584d2d8eaaeb4ba3f3ec532",
    "2f374d572c135e61309d477da6a436c6adb28999"
  ],
  [
    "a0c5bcae3c2d3d3fd09835812d6392e351c151e8",
    "e671c91387beab56f0e167f56eefffa32af22d98"
  ]
];
const blobs = [layout,schema].map(path=>readFileSync(path));
const ids = blobs.map(bytes=>createHash("sha1")
  .update("blob "+bytes.length+"\0").update(bytes).digest("hex"));
assert(pins.some(pair=>pair.every((id,i)=>id===ids[i])), "unreviewed or mixed board sources");
const [source, definitions] = blobs.map(buffer=>buffer.toString("utf8"));
const {transformSync}=createRequire(import.meta.url)(builder?resolve(builder):"esbuild");
const code=transformSync(source,{loader:"ts",format:"esm"}).code;
const api=await import("data:text/javascript;base64,"+Buffer.from(code).toString("base64"));
const kinds=["tab_create","tab_update","tab_delete","tabs_reorder"];
for(const kind of kinds) assert(definitions.includes('kind: Type.Literal("'+kind+'")'));
const marker="LOCAL_BOARD_TABS=";
const lines=readFileSync(log,"utf8").split(/\r?\n/).filter(line=>line.includes(marker));
assert.equal(lines.length,1);
const rows=JSON.parse(lines[0].split(marker)[1]);
assert.equal(rows.length,15);
const visited=new Set();
let current={tabs:[],widgets:[]}, revision=0, refused=0;
for (const {ops,success,snapshot} of rows) {
  const prior=structuredClone(current);
  let next;
  for (const op of ops) {
    assert(kinds.includes(op.kind));
    visited.add(op.kind);
  }
  try {
    next=api.applyBoardOps(current,ops);
  } catch (error) {
    assert(error instanceof api.BoardValidationError, "unexpected reference failure");
    refused++;
  }
  assert.deepEqual(current,prior, "layout operation mutated earlier state");
  assert.equal(success,!!next);
  if (next) {
    current=next;
    if (ops.length) revision++;
  }
  assert.deepEqual(snapshot,{sessionKey:"agent:main:main",revision,...current});
}
assert.equal(visited.size,4);
assert.equal(refused,6);
assert.equal(revision,8);
console.log("Matched 15 board layout batches, 6 rejected, all four tab operations:",ids.join(", "));
