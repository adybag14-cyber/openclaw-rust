// Pinned metadata projection only. Do not import storage backends,
// encryption providers, runtime plugins, real configuration or secrets.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
const [, , log, path, builder] = process.argv;
assert(log && path, "usage: check-storage-catalog.mjs LOG UPSTREAM/src/storage/locations.ts [ESBUILD]");
const raw = readFileSync(path);
const id = createHash("sha1").update("blob " + raw.length + "\0").update(raw).digest("hex");
assert(["452b6165e34d2030a8095bad198db5bd10da517d","c9e8217f193b33209e35e77d769530bd4b6ebaba"].includes(id),
  "unexpected upstream storage input");
const source = raw.toString("utf8");
const start = source.indexOf("export function listStorageLocations(");
assert(start > 0);
const projection = source.slice(start);
assert.equal(createHash("sha256").update(projection).digest("hex"),"168a4246e83b6d4c3cc51d8c58bf7b59435c73dac256e56040672283dbd7972f");
const { transformSync } = createRequire(import.meta.url)(builder ? resolve(builder) : "esbuild");
const code = transformSync("const filesystemStorageProvider = {};\n"+projection,{loader:"ts",format:"esm"}).code;
const oracle = await import("data:text/javascript;base64," + Buffer.from(code).toString("base64"));
const label = "storage-metadata-example:";
const matches = readFileSync(log,"utf8").split(/\r?\n/u).filter(line => line.includes(label));
assert.equal(matches.length,1);
const { response } = JSON.parse(matches[0].split(label)[1]);
const cfg = { storage: { locations: {
  "z-private": { provider: "filesystem", settings: {}, encryption: "none" },
  "a-demo": { provider: "offline-fixture", settings: {}, encryption: {passphrase: {redacted:"fixture"}} },
} } };
assert.deepEqual(response, {locations: oracle.listStorageLocations(cfg)});
assert.deepEqual(oracle.listStorageLocations({}), []);
console.log("Pinned location order and encryption policy matched (no targets or probes):", id);
