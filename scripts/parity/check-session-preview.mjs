// Differential check against trusted OpenClaw source, not a JS reimplementation.
// No download, package-manager work or service launch. Like the adjacent
// bundle script, this executes code; only use a clean, reviewed checkout.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync, realpathSync } from "node:fs";
import { createRequire } from "node:module";
import { isAbsolute, relative, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";

const [, , trace, root, pin, output, builder] = process.argv;
assert(trace && root && output && [
  "15f856ab7c63f5817ca790b51c387292725127cb",
  "216226e6e0f95893b2c12eade065994e766de7d2",
].includes(pin), "usage: node check-session-preview.mjs TRACE DIR PIN OUTPUT [ESBUILD_JS]");
const repo = realpathSync(root);
const out = realpathSync(output);
const inside = (dir, file) => {
  const tail = relative(dir, file);
  return !tail || (!isAbsolute(tail) && tail !== ".." && !tail.startsWith(".." + sep));
};
assert(!inside(repo, out) && !inside(realpathSync("."), out), "use a separate, disposable output directory");
const git = (...args) => execFileSync("git", ["-C", repo, ...args], { encoding: "utf8" }).trim();
assert.equal(git("rev-parse", "HEAD"), pin);
assert.equal(git("status", "--porcelain"), "", "dirty upstream checkout");
const modules = resolve(out, "node_modules");
const parseVersion = JSON.parse(readFileSync(resolve(modules, "parse5/package.json"), "utf8")).version;
const wanted = JSON.parse(readFileSync(resolve(repo, "package.json"), "utf8")).dependencies.parse5;
assert.equal(parseVersion, wanted, "use the pinned parse5 version");
const local = createRequire(resolve(out, "preview.cjs"));
const { build } = local(builder ? resolve(builder) : "esbuild");
const source = "src/gateway/server-methods/session-html-preview.ts";
const file = resolve(out, pin + "-preview.mjs");
await build({
  bundle: true, format: "esm", platform: "node", outfile: file,
  entryPoints: [resolve(repo, source)], nodePaths: [modules],
  alias: {
    "@openclaw/normalization-core": resolve(repo, "packages/normalization-core/src"),
    parse5: resolve(modules, "parse5"),
  },
});
const { analyzeSessionHtmlPreview } = await import(pathToFileURL(file).href);
const lines = readFileSync(trace, "utf8").split(/\r?\n/u);
function samples(marker) {
  const matches = lines.filter(line => line.includes(marker));
  assert.equal(matches.length, 1, marker);
  const rows = JSON.parse(matches[0].slice(matches[0].indexOf(marker) + marker.length));
  assert.equal(rows.length, 2);
  return rows;
}
const [first, second] = samples("document-preview-inputs:");
const [ready, denied] = samples("document-preview-fixture:");
assert.deepEqual(analyzeSessionHtmlPreview(first.html, first.allowScripts),
  { status: "supported", plan: { resources: [] } });
assert.deepEqual(ready, { status: "ready", html: first.html, omitted: 0 });
assert.equal(analyzeSessionHtmlPreview(second.html, second.allowScripts).status, "no-policy");
// Unsupported input is withheld rather than echoed on the narrower local route.
assert.deepEqual(denied, { status: "unsupported", html: "", omitted: 0 });
console.log("Matched supported/no-policy for two actual document requests:", pin,
  "analyzer blob", git("rev-parse", "HEAD:" + source));
