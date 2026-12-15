// Build only from a trusted local checkout. No downloads and no upstream
// build scripts. The offline registry extractor never requires this tool.
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { existsSync, readFileSync } from "node:fs";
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
const statements = ["frames", "board", "transcripts", "audit", "audit-activity", "audit-run", "commands", "agents-models-skills", "system-info", "progress-card", "storage", "task-suggestions", "themes", "questions", "logs-chat", "cron", "config", "sessions", "sessions-storage", "sessions-goal", "sessions-catalog", "sessions-title", "sessions-row", "sessions-viewer-presence", "snapshot", "agents-workspace", "sessions-reactions", "sessions-suggestions", "session-discussion", "model-catalog", "tools-catalog", "projects", "users"].map(file =>
  "export * from " + JSON.stringify("./" + file + ".ts") + ";");
// Older releases place TypeBox definitions and build-generated checks
// in one source. Import only the original schema expressions. No generated
// validator is faked or executed, no upstream source file is edited.
if (existsSync(resolve(schema,"skill-library-schemas.ts"))) {
  statements.push('export * from "./skill-library-schemas.ts";');
} else {
  const skill = readFileSync(resolve(schema,"skill-library.ts"),"utf8");
  const end = skill.indexOf("export type SkillLibraryFile = ");
  assert(end > 0 && skill.slice(0,end).includes("export const SkillsLibraryUploadParamsSchema"));
  statements.push(skill.slice(0,end));
}
// The release pin also keeps the presence schemas between two ranges
// of generated validation calls. Keep only the original type expressions.
if(existsSync(resolve(schema,"presence-schemas.ts"))){
  statements.push('export * from "./presence-schemas.ts";');
}else{
  const presence=readFileSync(resolve(schema,"presence.ts"),"utf8");
  const start=presence.indexOf("export const PresenceQueryParamsSchema = ");
  const end=presence.indexOf("export type PresenceQueryParams = ");
  assert(start>0 && end>start && presence.slice(start,end).includes("export const PresenceQueryResultSchema"));
  statements.push('import { NonEmptyString } from "./primitives.js";');
  statements.push(presence.slice(start,end));
}
statements.push('export { normalizeThemeDefinition, BUILTIN_THEMES, isThemeId } from "../theme.ts";');
statements.push('export * as TaskRegistry from "../../../../src/gateway/task-suggestion-registry.ts";');
statements.push('export { normalizeUiAppearancePreference } from "./ui-appearance-preferences.ts";');
statements.push('export { normalizeBackgroundPreference } from "./background-preferences.ts";');
statements.push('export {Value} from "typebox/value";');
statements.push('export {calculateUsageCost} from "../../../llm-core/src/usage-cost.ts";');
await build({ ...base, outfile:resolve(output,pin+".mjs"),
  stdin:{ loader:"ts", contents: statements.join("\n"), resolveDir:schema } });
await build({ ...base, outfile:resolve(output,pin+"-client.mjs"),
  entryPoints:[resolve(packages,"gateway-client/src/client.ts")] });
// Exercise the original compatibility-only handlers. Resolve the large
// gateway-protocol barrel to its actual ErrorCodes/errorShape implementation;
// do not substitute a local reducer, strings or mock implementation.
const retired = resolve(repo,"src/gateway/server-methods/skills-retired.ts");
if (existsSync(retired)) {
  assert.equal(git("status","--porcelain","--","src/gateway/server-methods/skills-retired.ts"),
    "", "dirty retired skills source");
  await build({
    ...base, outfile:resolve(output,pin+"-retired.mjs"), entryPoints:[retired],
    plugins:[{
      name:"original-error-exports",
      setup(api) {
        api.onResolve({filter:/packages\/gateway-protocol\/src\/index\.js$/}, args => {
          if (resolve(args.importer) === retired) return { path:resolve(schema,"error-codes.ts") };
        });
      },
    }],
  });
}
// Optional independent reporting oracle; not needed in a packages-only checkout.
const overview = resolve(repo,"src/shared/usage-overview.ts");
if (existsSync(overview)) {
  assert.equal(git("status","--porcelain","--","src/shared","src/infra"), "", "dirty usage inputs");
  await build({ ...base, outfile:resolve(output,pin+"-overview.mjs"),
    entryPoints:[overview] });
}
