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
  "src/gateway/server-methods/skills-retired.ts",
];
const pins = [
  {
    release: "v2026.12.11",
    revision: "15f856ab7c63f5817ca790b51c387292725127cb",
    blobs: ["295f154845970f883e9beecb7c517386b8fdc5b8", "bd8f9837782007c574d668429bddc69e0ea01a59", "ce4b146c50b11aea62917e936c659efd8406d0cf", "40aa6cbea51660e3c91e11f72f6bcfdafea4c4fc"],
  },
  {
    release: "main (2026-12-14)",
    revision: "216226e6e0f95893b2c12eade065994e766de7d2",
    blobs: ["f2a494b3c5a028c25c4c0db227d429d9de62890c", "0b695a2990b35b0f5e35d72aebea4fe1e97ba0d5", "6e9297f757b8cb6f0e6869560e3b47189d581eb5", "2f90517bc060ad2463a8c2000c8cda59c867a488"],
  },
];

export function localNames(source) {
  return literalNames(source.match(/^const SUPPORTED_RPC_METHODS: &\[&str\] = &\[([\s\S]+?)^\];/m));
}

function literalNames(block) {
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

export function retiredNames(source) {
  const table = source.match(/^const RETIRED_METHOD_GROUPS = (\[[\s\S]+?^\]) as const;/m);
  if (!table) throw new Error("Retired declaration table not found");
  // Only literal arrays in the two reviewed, pinned source files. No eval.
  const groups = JSON.parse(table[1].replace(/,\s*\]/gu,"]"));
  const names = new Set();
  for (const group of groups) {
    if (!Array.isArray(group) || group.length !== 2 || typeof group[0] !== "string"
        || !Array.isArray(group[1]) || !group[1].length) throw new Error("Invalid retired group");
    for (const name of group[1]) {
      if (typeof name !== "string" || !name || names.has(name)) throw new Error("Invalid retirement");
      names.add(name);
    }
  }
  if (!names.size) throw new Error("Empty retired table");
  return names;
}

// This excludes just the verified retirement group, not every possible
// deprecated, nonfunctional, reserved or dynamically supplied operation.
export function classify(rows,names,retired,replies) {
  const catalog = new Set(rows.map(([name])=>name));
  for (const name of retired) {
    if (!catalog.has(name) || names.has(name)) throw new Error("Retired method misclassified: "+name);
  }
  for (const name of replies) {
    if (!retired.has(name)) throw new Error("Unexpected retirement reply: "+name);
  }
  const rest = rows.filter(([name])=>!retired.has(name));
  const missing = rest.filter(([name])=>!names.has(name));
  return {
    retired:[...retired].sort(), retiredReplies:[...replies].sort(),
    missingRetirementReplies:[...retired].filter(name=>!replies.has(name)).sort(),
    excludingRetired: {total:rest.length,matched:rest.length-missing.length,
      missing:missing.length,missingAdvertised:missing.filter(row=>row[4]).length},
  };
}

function pinned(dir, pin, local, replies) {
  for (const [i, path] of files.entries()) {
    const bytes = readFileSync(resolve(dir, path));
    const hash = createHash("sha1").update("blob " + bytes.length + "\0").update(bytes).digest("hex");
    if (hash !== pin.blobs[i]) throw new Error("Expected " + path + " at " + pin.revision + " in original LF encoding");
  }
  const rows = readRegistry(dir);
  const retired = retiredNames(readFileSync(resolve(dir,files[3]),"utf8"));
  return {release:pin.release,revision:pin.revision,...compare(rows,local),
    ...classify(rows,local,retired,replies)};
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const roots = process.argv.slice(2);
  if (roots.length !== pins.length) throw new Error("Usage: node audit-gateway-domains.mjs RELEASE_ROOT MAIN_ROOT");
  const source = readFileSync(new URL("../../src/gateway.rs", import.meta.url), "utf8");
  const local = localNames(source);
  const catalog = readFileSync(new URL("../../src/gateway_catalog.rs", import.meta.url), "utf8");
  const replies = literalNames(catalog.match(/^pub\(crate\) const RETIRED: &\[&str\] = &\[([\s\S]+?)^\];/m));
  const reports = pins.map((pin, i) => pinned(roots[i], pin, local, replies));
  console.log(JSON.stringify({rustNames: local.size, scope: "exact registered names only", reports}, null, 2));
}
