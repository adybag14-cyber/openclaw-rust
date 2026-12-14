// Differential admission check for synthetic loopback hello-ok frames. These
// are one-way constraints, not a claim that every permitted method is offered.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { readRegistry } from "./gateway-registry.mjs";

const [, , trace, root, pin] = process.argv;
assert(trace && root && [
  "15f856ab7c63f5817ca790b51c387292725127cb",
  "216226e6e0f95893b2c12eade065994e766de7d2",
].includes(pin), "usage: node check-operator-admission.mjs SDK_TRACE DIR PIN (Node >=24)");
const git = (...args) => execFileSync("git", ["-C", root, ...args], { encoding: "utf8" }).trim();
assert.equal(git("rev-parse", "HEAD"), pin);
assert.equal(git("status", "--porcelain"), "", "expected a clean upstream checkout");
const registry = readRegistry(root);
const core = new Map(registry.map(row => [row[0], row]));
const source = resolve(root, "src/shared/operator-scope-compat.ts");
const { operatorScopeSatisfied } = await import(pathToFileURL(source).href);
const marker = "operator-catalog-fixture:";
const frames = readFileSync(trace, "utf8").split(/\r?\n/u)
  .filter(line => line.includes(marker))
  .map(line => JSON.parse(line.slice(line.indexOf(marker) + marker.length)))
  .filter(row => row.pin === pin);
const routes = ["users.background.get", "commands.list", "cron.history", "sessions.files.preview", "skills.categories",
  "skills.search", "skills.detail", "skills.files.get", "skills.skillCard"];
assert.equal(frames.length, 4, "need exactly one SDK run per pin");
for (const [scope, signed] of [
  ["operator.read", false], ["operator.read", true],
  ["operator.write", true], ["operator.admin", true],
]) {
  const matches = frames.filter(row => row.scope === scope && row.signed === signed);
  assert.equal(matches.length, 1, scope + " signed=" + signed);
  const { methods } = matches[0];
  assert(Array.isArray(methods) && methods.length > 0);
  assert.equal(new Set(methods).size, methods.length);
  for (const name of routes) {
    const signedOnly = name.startsWith("skills.") || name === "users.background.get";
    assert.equal(methods.includes(name), signed || !signedOnly, name);
  }
  let fixed = 0, dynamic = 0, local = 0;
  for (const name of methods) {
    const row = core.get(name);
    if (!row) { local++; continue; }
    const [, , required, , advertised] = row;
    assert(advertised && name !== "connect", "hidden: " + name);
    assert.notEqual(required, "node", "operator advertised a node method");
    if (required === "dynamic") {
      dynamic++;
      continue;
    }
    assert(operatorScopeSatisfied(required, [scope]), "unexpected scope: " + name);
    fixed++;
  }
  assert(fixed > 0);
  assert.equal(local, 0, "unrecognized method on the v4 surface");
  console.log(JSON.stringify({ pin, scope, signed, advertised: methods.length,
    checkedFixedScopes: fixed, excludedDynamic: dynamic, excludedRustOnly: local }));
}
