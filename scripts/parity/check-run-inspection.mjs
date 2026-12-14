// Offline, source-bound comparison of local admission views, not a shared audit database.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { runInNewContext } from "node:vm";

const [log, contexts, receipts, esbuild] = process.argv.slice(2);
assert(log && contexts && receipts && esbuild, "expected native log, identity context, receipt projection and esbuild");
function source(path) {
  const raw = readFileSync(path);
  const hash = createHash("sha1").update("blob " + raw.length + "\0").update(raw).digest("hex");
  return { hash, body: raw.toString("utf8") };
}
const identity = source(contexts);
const decisions = source(receipts);
const pins = new Map([
  ["0c4402ad84787dfeaa7398f262581239cf35661d", "9ef1b8341d49bc510ba03c3260fe28a820d831c1"],
  ["0ffcf52ce7ca207102a90f51c1aea71af4385e5a", "bbedfec13142da5ff7af35299b8f6ed7b25833be"],
]);
assert.equal(pins.get(identity.hash), decisions.hash, "only matching, reviewed source pairs are supported");
function section(text, from, until) {
  const start = text.indexOf(from);
  const end = text.indexOf(until);
  assert(start >= 0 && end > start, "unexpected source layout");
  return text.slice(start, end).replace(/^export /gm, "");
}
const comparison=[
  section(identity.body,"function unavailableResult(","function inspectExactExecution("),
  section(decisions.body,"function admissionDecision(","export function presentExecutionDecisionReceiptsInDatabase("),
  "const {context,runId,executionId}=JSON.parse(input);",
  "const receipt=admissionDecision(context);",
  "const display=projectDecisionDisplay({receipt,selectorId:receipt.receiptId,",
  "provenance:{state:'verified',producer:'run-admission'}});",
  "const absent = [{runId}, {executionId}].map(k=>{",
  "const {decisions:privateRows,...out}=missingInspectionResult(k);return out;",
  "});",
  "JSON.stringify({display,absent})",
].join("\n");
const {transformSync}=createRequire(import.meta.url)(resolve(esbuild));
const {code}=transformSync(comparison,{loader:"ts",target:"es2022"});
const raw=readFileSync(log,"utf8");
const matches=[...raw.matchAll(/local-run-inspection:(\[[^\r\n]*\])/gu)];
assert.equal(matches.length,1,"expected the unique run-inspection fixture");
const rows=JSON.parse(matches[0][1]);
assert.equal(rows.length,4);
const [[{runId},byRun],[{executionId},exact],[,absentRun],[,absentExecution]]=rows;
assert.deepEqual(exact,byRun);
assert.equal(byRun.run.status,"known");
assert.equal(byRun.identity.state,"present");
assert.equal(byRun.coverage.state,"unattributed");
assert.equal(byRun.identity.context.runId,runId);
assert.equal(byRun.identity.context.executionId,executionId);
assert.equal(byRun.identity.context.invoker.state,"unknown");
assert.equal(byRun.identity.context.createdAt,131);
assert.deepEqual(byRun.identity.context.applicableGrants,[]);
assert.equal(Object.hasOwn(byRun,"decisions"),false);
const input=JSON.stringify({context:byRun.identity.context,runId,executionId});
const result=JSON.parse(runInNewContext(code,{input},{
  timeout:1500,contextCodeGeneration:{strings:false,wasm:false},
}));
assert.deepEqual(byRun.decisionDisplays,[result.display]);
assert.deepEqual([absentRun,absentExecution],result.absent);
console.log("Matched admission display and two missing-record views at "+identity.hash);
