// Compare ordinary answer validation with the actual upstream QuestionManager.
// Verify the reviewed Git blob before extracting its self-contained reducer.
// No server, channels, secret stores or monorepo bootstrap are needed.
import assert from "node:assert/strict";
import {execFileSync} from "node:child_process";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {stripTypeScriptTypes} from "node:module";

const [, , log, repo]=process.argv;
assert(log && repo, "usage: node check-question-behavior.mjs TRACE UPSTREAM");
const git=(...args)=>execFileSync("git",["-C",repo,...args]);
const pin=git("rev-parse","HEAD").toString().trim();
const hashes=new Map([
  ["ae9d98c0c7f056dc4731d176a5c2d6ee8ca17f40","1d4a7b050e3f4d94d1f3e19c9ea6f66f7211e05862da08b4ab6ac786679a286a"],
  ["0f68edcaed4adacaf1ce2df4d887bf603949b664","b7499c24f37f57171ed5838478f6958a91dcc07cead7ef721d18b1accd7f9abe"],
]);
assert(hashes.has(pin),"unreviewed upstream revision");
const bytes=git("show",pin+":src/gateway/question-manager.ts");
assert.equal(createHash("sha256").update(bytes).digest("hex"),hashes.get(pin));
const ts=bytes.toString("utf8");
function section(first,after) {
  const begin=ts.indexOf(first);
  const end=ts.indexOf(after,begin+1);
  assert(begin >= 0 && end > begin);
  return ts.slice(begin,end);
}
const functions=section("function canonicalizeQuestionAnswer(","export class QuestionManager");
const validate=section("  private validateAnswers(","  private invalidAnswer(");
const js=stripTypeScriptTypes(functions + "\nexport class Oracle {\n" + validate +
  "\n invalidAnswer(){ return new Error('invalid answer'); }\n}\n");
const {Oracle}=await import("data:text/javascript;base64," + Buffer.from(js).toString("base64"));
const oracle=new Oracle();
const tag="answer-oracle:";
const rows=readFileSync(log,"utf8").split(/\r?\n/u).filter(line=>line.includes(tag));
assert.equal(rows.length,1);
const cases=JSON.parse(rows[0].slice(rows[0].indexOf(tag)+tag.length));
assert.equal(cases.length,14);
for(const [questions,input,actual] of cases) {
  if(actual===null) assert.throws(()=>oracle.validateAnswers(questions,input),/invalid answer/);
  else assert.deepEqual(oracle.validateAnswers(questions,input),actual);
}
console.log("Matched",cases.length,"ordinary answer outcomes at",pin);
