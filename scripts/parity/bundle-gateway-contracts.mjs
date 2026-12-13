// Build only from a trusted local checkout. No downloads and no upstream
// build scripts. The offline registry extractor never requires this tool.
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import assert from "node:assert/strict";

const [, , repo, pin, output, builder] = process.argv;
assert(repo && /^[a-f0-9]{40}$/u.test(pin) && output,
  "usage: node bundle-gateway-contracts.mjs DIR SHA OUTPUT [ESBUILD_JS]");
const git = (...args) => execFileSync("git", ["-C", repo, ...args], { encoding:"utf8" }).trim();
assert.equal(git("rev-parse","HEAD"), pin);
assert.equal(git("status","--porcelain","--","packages"), "", "dirty protocol input");
const modules = resolve(output, "node_modules");
const local = createRequire(resolve(output, "build.cjs"));
const { build } = local(builder ? resolve(builder) : "esbuild");
const packages = resolve(repo,"packages");
const aliases = Object.fromEntries(
  ["gateway-protocol","normalization-core","net-policy","retry","text-security"]
    .map(key => ["@openclaw/" + key, resolve(packages, key, "src")]));
const base = { bundle:true, platform:"node", format:"esm", nodePaths:[modules], alias:aliases };
const schema = resolve(packages,"gateway-protocol/src/schema");
const statements = ["frames", "logs-chat", "cron", "config", "sessions", "sessions-row", "agents-workspace", "sessions-reactions", "sessions-suggestions", "model-catalog", "tools-catalog", "projects", "users"].map(file =>
  "export * from " + JSON.stringify("./" + file + ".ts") + ";");
statements.push('export {Value} from "typebox/value";');
statements.push('export {calculateUsageCost} from "../../../llm-core/src/usage-cost.ts";');
await build({ ...base, outfile:resolve(output,pin+".mjs"),
  stdin:{ contents: statements.join("\n"), resolveDir:schema } });
await build({ ...base, outfile:resolve(output,pin+"-client.mjs"),
  entryPoints:[resolve(packages,"gateway-client/src/client.ts")] });
