// Compare exact declarations, not command aliases, case-insensitive dispatch,
// SDK compatibility or implementation completeness. Only read upstream as data.
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { readRegistry } from "./gateway-registry.mjs";

const files = [
  "src/gateway/methods/core-descriptors.ts",
  "src/gateway/methods/core-descriptors.appended.ts",
  "packages/gateway-protocol/src/version.ts",
];
const pins = [
  {
    release: "v2026.12.11",
    revision: "15f856ab7c63f5817ca790b51c387292725127cb",
    blobs: ["295f154845970f883e9beecb7c517386b8fdc5b8", "bd8f9837782007c574d668429bddc69e0ea01a59", "ce4b146c50b11aea62917e936c659efd8406d0cf"],
  },
  {
    release: "main (2026-12-14)",
    revision: "216226e6e0f95893b2c12eade065994e766de7d2",
    blobs: ["f2a494b3c5a028c25c4c0db227d429d9de62890c", "0b695a2990b35b0f5e35d72aebea4fe1e97ba0d5", "6e9297f757b8cb6f0e6869560e3b47189d581eb5"],
  },
];

export function localNames(source) {
  const block = source.match(/^const SUPPORTED_RPC_METHODS: &\[&str\] = &\[([\s\S]+?)^\];/m);
  if (!block) throw new Error("Rust declaration not found");
  const names = JSON.parse("[" + block[1].replace(/,\s*$/u, "") + "]");
  if (!names.length || names.some(n => typeof n !== "string" || !/^[A-Za-z0-9._-]+$/u.test(n))
    || new Set(names).size !== names.length) throw new Error("Invalid Rust registry");
  return new Set(names);
}

export function compare(rows, names) {
  const count = list => {
    const matched = list.filter(([name]) => names.has(name)).length;
    return {total: list.length, matched, missing: list.length - matched};
  };
  const groups = new Map();
  for (const row of rows) {
    const key = row[1] ?? "(central)";
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(row);
  }
  const catalog = new Set(rows.map(([n]) => n));
  const byFamily = [...groups.keys()].sort().map(family => {
    const list = groups.get(family);
    return {family, ...count(list), advertised: count(list.filter(r => r[4]))};
  });
  return {
    core: count(rows), advertised: count(rows.filter(r => r[4])),
    unadvertised: count(rows.filter(r => !r[4])),
    familyCount: byFamily.length, familiesWithoutMatches: byFamily.filter(f => !f.matched).length,
    rustOnly: [...names].filter(n => !catalog.has(n)).sort(),
    byFamily,
    inventory: rows.map(([name, family, scope, since, advertised]) => ({
      name, family, scope, since, advertised, exactName: names.has(name),
    })),
  };
}

function pinned(dir, pin, local) {
  for (const [i, path] of files.entries()) {
    const bytes = readFileSync(resolve(dir, path));
    const hash = createHash("sha1").update("blob " + bytes.length + "\0").update(bytes).digest("hex");
    if (hash !== pin.blobs[i]) throw new Error("Expected " + path + " at " + pin.revision + " in original LF encoding");
  }
  return {release: pin.release, revision: pin.revision, ...compare(readRegistry(dir), local)};
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const roots = process.argv.slice(2);
  if (roots.length !== pins.length) throw new Error("Usage: node audit-gateway-domains.mjs RELEASE_ROOT MAIN_ROOT");
  const source = readFileSync(new URL("../../src/gateway.rs", import.meta.url), "utf8");
  const local = localNames(source);
  const reports = pins.map((pin, i) => pinned(roots[i], pin, local));
  console.log(JSON.stringify({rustNames: local.size, scope: "exact registered names only", reports}, null, 2));
}
