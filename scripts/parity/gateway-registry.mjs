// Read OpenClaw's declarative gateway tables as data. Never import a target
// checkout: running its modules just to count RPCs would execute arbitrary code.
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { execFileSync } from "node:child_process";

const token = /"(?:[^"\\]|\\.)*"|\/\/[^\r\n]*|\/\*[\s\S]*?\*\/|\s+|\.\.\.|[\w$]+|[^\s]/gy;
function tokens(text) {
  const result = [];
  for (const hit of text.matchAll(token)) {
    if (!/^(?:\s|\/\/|\/\*)/.test(hit[0])) result.push(hit[0]);
  }
  return result;
}

function literal(value) {
  if (!value?.startsWith('"')) throw new Error("Expected a literal registry field, got " + value);
  return JSON.parse(value);
}

export function parseTable(text, appended = false) {
  const key = "CORE_GATEWAY_METHOD_SPECS" + (appended ? "_APPENDED" : "");
  const stream = tokens(text);
  let i = stream.findIndex((v, j) => v === key && stream[j - 1] === "const");
  if (i < 0) throw new Error("Upstream registry not found: " + key);
  i++;
  function take(expected) {
    if (stream[i++] !== expected) throw new Error("Unrecognized " + key + " syntax near " + stream.slice(i - 2, i + 4).join(" "));
  }
  take("=");
  take("[");
  const rows = [];
  let append = false;
  while (stream[i] !== "]") {
    if (stream[i] === "...") {
      if (append || appended) throw new Error("Unexpected nested registry");
      take("...");
      take("CORE_GATEWAY_METHOD_SPECS_APPENDED");
      append = true;
    } else {
      take("[");
      const name = literal(stream[i++]);
      take(",");
      const family = stream[i] === "null" ? (i++, null) : literal(stream[i++]);
      take(",");
      const scope = literal(stream[i++]);
      take(",");
      const since = literal(stream[i++]);
      if (!/^[A-Za-z0-9_.-]+$/.test(name) || !/^(operator\.[a-z.]+|node|dynamic)$/.test(scope)) {
        throw new Error("Invalid gateway method or scope: " + name);
      }
      // Parse balanced policy objects: share keys may themselves hold arrays.
      let advertised = true;
      if (stream[i] === ",") {
        i++;
        const stack = [];
        const pairs = { "[": "]", "(": ")", "{": "}" };
        while (stack.length || stream[i] !== "]") {
          const word = stream[i++];
          if (word === undefined) throw new Error("Incomplete policy: " + name);
          if (Object.hasOwn(pairs, word)) stack.push(pairs[word]);
          else if (["]", ")", "}"].includes(word) && stack.pop() !== word) {
            throw new Error("Unbalanced policy: " + name);
          }
          if (["UNADVERTISED", "UNADVERTISED_OBSERVATION"].includes(word) ||
              (word === "advertise" && stream[i] === ":" && stream[i + 1] === "false")) {
            advertised = false;
          }
        }
      }
      take("]");
      rows.push([name, family, scope, since, advertised]);
    }
    if (stream[i] !== "]") take(",");
  }
  take("]");
  if (!rows.length) throw new Error("Empty upstream registry: " + key);
  return { rows, append };
}

export function readRegistry(repo) {
  const read = (path) => readFileSync(resolve(repo, path), "utf8");
  const methods = "src/gateway/methods/";
  const { rows, append } = parseTable(read(methods + "core-descriptors.ts"));
  if (append) rows.push(...parseTable(read(methods + "core-descriptors.appended.ts"), true).rows);
  const unique = new Set();
  for (const [name] of rows) {
    if (unique.has(name)) throw new Error("Duplicate gateway method: " + name);
    unique.add(name);
  }
  return rows;
}

export function snapshot(repo) {
  const revision = execFileSync("git", ["-C", repo, "rev-parse", "HEAD"], { encoding: "utf8" }).trim();
  const version = readFileSync(resolve(repo, "packages/gateway-protocol/src/version.ts"), "utf8");
  const protocol = Number(version.match(/export const PROTOCOL_VERSION\s*=\s*(\d+)\b/)?.[1]);
  if (!Number.isSafeInteger(protocol) || !/^[0-9a-f]{40}$/.test(revision)) throw new Error("Unpinned gateway input");
  const rows = readRegistry(repo);
  return '{\n  "revision": ' + JSON.stringify(revision) + ',\n  "protocol": ' + protocol + ',\n  "methods": [\n' +
    rows.map(row => "    " + JSON.stringify(row)).join(",\n") + "\n  ]\n}\n";
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [repo, mode, dest] = process.argv.slice(2);
  if (mode === "snapshot" && dest) writeFileSync(dest, snapshot(repo));
  else if (mode === "base" || mode === "handlers") {
    const rows = readRegistry(repo);
    // Handler surface means all declared core routes, including centrally
    // registered handlers whose family is null. Not a scan of test fixtures.
    process.stdout.write(JSON.stringify(rows.filter(r => mode === "handlers" || r[4]).map(r => r[0])));
  } else throw new Error("usage: node gateway-registry.mjs <upstream> base|handlers|snapshot [dest]");
}
