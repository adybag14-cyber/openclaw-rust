// Run the exact upstream list/search/display logic against a deterministic,
// flat directory. No real workspace, path service, file content or Git.
// The injected touched-file adapter only returns the name and the kind;
// the comparison does not cover root authorization or stat/read behavior.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const [, , log, listFile, fsFile, caseFile, stringFile, builder] = process.argv;
assert(log && listFile && fsFile && caseFile && stringFile,
  "usage: check-file-browser.mjs TEST_LOG workspace-files.ts workspace-fs.ts search-case.ts string-coerce.ts [ESBUILD]");
const pins = [
  ["37ae4ff076c977a5ace8a8488c6c42c269c401ff", "d822ca0791fd9863ec24c607c005f044989a68ac", "327f5cbfb1b69d5cccc50bb4f35cb16b7861797d", "445a9cc4f8daff07f033c3958baf2b798e240e9d"],
  ["789ff9da415620622495e2427b47784f6560a18e", "e25e437aba56f526a5afa712ad0f1d67f8a4dcb3", "df01261a4afb059a6096f1af64c9e9c003a7af3d", "aaa261d9a80ebab38cdc06e52075ff5488ceee38"],
];
const buffers = [listFile, fsFile, caseFile, stringFile].map(file => readFileSync(file));
const ids = buffers.map(raw =>
  createHash("sha1").update("blob " + raw.length + "\0").update(raw).digest("hex"));
const variant = pins.findIndex(row => row.every((id, i) => id === ids[i]));
assert.notEqual(variant, -1, "unsupported or mixed-pin workspace source");
const [list, fs, fold, strings] = buffers.map(raw => raw.toString("utf8"));
function fn(source, name) {
  const at = source.indexOf("function " + name);
  assert(at >= 0, name);
  const start = source.lastIndexOf("\n", at) + 1;
  const end = source.indexOf("\n}\n", at);
  assert(end > at, "unterminated " + name);
  return source.slice(start, end + 2);
}
const start = list.indexOf("const MAX_BROWSER_ENTRIES");
const stop = list.indexOf("function resolveTouchedFilePath");
assert(start >= 0 && stop > start);
const fixture = [
  'const path = {dirname(name){ if(name !== "") throw new Error("not flat"); return "."; }};',
  'const openWorkspaceRoot = root => ({root});',
  'const normalizeRelativePath = v => v || "", normalizeWorkspaceRelativePath = normalizeRelativePath;',
  'const resolveWorkspacePath = (root, rel) => !rel && root;',
  'const workspaceRelativePath = (root, full) => full.slice(root.length + 1);',
  'const resolveSessionToolPathToCwd = (name, root) => root + "/" + name;',
  'const isPathInside = (root, full) => full.startsWith(root + "/");',
  'const toSessionFileEntry = file => ({path:file.path, kind:file.kind});',
  'const listWorkspacePath = (root, dir) => {',
  '  if (root.root !== "fixture" || dir !== "") throw new Error("not the inert directory");',
  '  return [["USER.md",5],["MEMORY.md",2],["memory.md",1],["AGENTS.md",3]].map(',
  '    ([name,size]) => ({name, size, mtimeMs:1800000000000, isFile:true, isDirectory:false}));',
  '};',
].join("\n");
const source = [
  fixture, list.slice(start, stop),
  fn(strings, "normalizeNullableString"), fn(strings, "normalizeOptionalString"),
  fn(fold, "foldSearchCase"), fn(fs, "toUpdatedAtMs"),
  ...(variant ? ["literalHomeRelativePath", "literalWorkspaceRelativePath"].map(n => fn(fs,n)) : []),
  ...["sortDirents", "sortWorkspaceEntries", "toWorkspaceBrowserEntry"].map(n => fn(fs,n)),
  ...["resolveTouchedFilePath", "buildSessionRelevanceMap", "searchWorkspaceEntries",
    "listSessionWorkspaceFiles"].map(n => fn(list,n)),
].join("\n");
const { transformSync } = createRequire(import.meta.url)(builder ? resolve(builder) : "esbuild");
const js = transformSync(source, {loader:"ts", format:"esm"}).code;
const { listSessionWorkspaceFiles } = await import("data:text/javascript;base64," + Buffer.from(js).toString("base64"));
const label = "file-browser-fixture:";
const lines = readFileSync(log, "utf8").split(/\r?\n/u).filter(s => s.includes(label));
assert.equal(lines.length, 1);
const results = JSON.parse(lines[0].split(label)[1]);
const searches = ["", "  MeMoRY  ", "\ufeffUseR.md\u00a0", "No Such File", "   ", ".mD", "\u03c2", "\u0085USER.md"];
assert.equal(results.length, searches.length);
for (const [i, search] of searches.entries()) {
  const actual = await listSessionWorkspaceFiles({
    root:"fixture", files:[{path:"USER.md",kind:"modified"}], search,
  });
  assert.deepEqual(results[i].browser, actual.browser, "browser " + i);
  assert.deepEqual(results[i].files.map(({path,kind}) => ({path,kind})), actual.files, "touched " + i);
  assert(!("root" in results[i]));
}
console.log("Matched eight flat browser + independent touched-file cases:", ids.join(", "));
