// Evaluate the two pinned page-range and wire-cursor implementations
// against the exact Rust test fixture. The seven plain fixture messages
// carry one ID each; no database, channel or provider is consulted.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const [log,checkout,builder,...inputs]=process.argv.slice(2);
assert(log && checkout,"check-history-windows.mjs TEST_LOG UPSTREAM [ESBUILD]");
const names=[
  "src/gateway/chat-history-page-cursor.ts",
  "src/gateway/session-history-tail.ts",
  "src/sessions/transcript-anchor-page.ts",
  "packages/normalization-core/src/record-coerce.ts"
];
const pins=[
  [
    "e80d4093037fcc1f5d0656a54ebfcb4750205ebf",
    "e0a2472bcfe789cecce49d369eed33a3f6c4959c",
    "2fcbf18a5d376ad97ff34e9a5c72aaffd5977cd6",
    "78eba9cd0e4c75f94e71dfb3fcb7f4cf4eeeef16"
  ],
  [
    "d001fbfb4075306f7959b8cfaab75c21b2c378c0",
    "7a864339f2b87099914ff2b81ad935bf34d5b7f2",
    "5b67cbb53ce7c80e691ec2ee0fa906602714e47e",
    "592bf260f335415f0d4f2367c6ed98628cddfe2e"
  ]
];
assert(inputs.length===0 || inputs.length===names.length);
const files=names.map((name,i)=>readFileSync(inputs[i]??resolve(checkout,name)));
const digest=files.map(file=>createHash("sha1")
  .update("blob "+file.length+"\0").update(file).digest("hex"));
assert(pins.some(pin=>pin.every((id,index)=>id===digest[index])), "unreviewed or mixed history sources");
function section(n,start,end){
  const source=files[n].toString("utf8");
  const left=source.indexOf(start),right=end ? source.indexOf(end,left+start.length):source.length;
  assert(left>=0 && right>left, "unexpected upstream history section");
  return source.slice(left,right);
}
const selected=[
  section(0,"const PREFIX =","const cursorSchema ="),
  // Closed synthetic ID hook only. Do not interpret this differential
  // as coverage of the real Zod input schema.
  `const cursorSchema={safeParse(value){
    if(value?.sessionId!==sessionId || value?.source!==source ||
        !data.includes(value.messageId) || !['older','newer'].includes(value.direction) ||
        Object.keys(value).length!==4) throw Error("unexpected fixture cursor");
    return {success:true,data:value};
  }};`,
  section(0,"function encodeChatHistoryPageCursor"),
  section(1,"export function readChatHistoryMessageId","export function readChatHistoryMessageSeq"),
  section(2,"export function resolveTranscriptPageEnd","export function boundHistoryAnchorPageRange"),
  section(3,"export function isRecord","export function isStringArray"),
  section(3,"export function asOptionalRecord","export function asNonArrayRecord"),
].join("\n");
assert(!/\b(?:import|require|fetch|process|globalThis|eval|Function)\b/u.test(selected.replace(/\/\/.*$/gmu,"")));
const tools=createRequire(import.meta.url);
const {transformSync}=tools(builder?resolve(builder):"esbuild");
const body="export function compare(sessionId,source,data){\n"+selected.replace(/^export /gmu,"")+
  "\nreturn {decodeChatHistoryPageCursor,resolveChatHistorySelectorError,"+
  "resolveChatHistoryPageCursors,resolveHistoryAnchorPageRange,resolveTranscriptPageEnd};\n}";
const {code}=transformSync(body,{loader:"ts",format:"esm"});
const marker="HISTORY_WINDOW_FIXTURE=";
const captures=readFileSync(log,"utf8").split(/\r?\n/).filter(s=>s.includes(marker));
assert.equal(captures.length,1);
const {source,cases,failures}=JSON.parse(captures[0].split(marker)[1]);
assert.match(source,/^local:rs1:7:[\w-]{43}$/u);
assert.equal(cases.length,100);
assert.equal(failures.length,5);
const data=Array.from({length:7},(_,i)=>"at-"+i);
const sessionId="fixture-local-1", coverage=new Set();
const ref=(await import("data:text/javascript;base64,"+Buffer.from(code).toString("base64"))).compare(sessionId,source,data);
for(const [params,ids,older,newer,more,next,count] of cases){
  const page=ref.decodeChatHistoryPageCursor(params.cursor);
  assert.equal(ref.resolveChatHistorySelectorError(params,page),undefined);
  const direction=page?.direction, anchor=page?.messageId??params.messageId;
  if(params.cursor) {
    assert.equal(page?.sessionId,sessionId);
    assert.equal(page?.source,source);
    assert(["older","newer"].includes(direction));
  }
  let start,end;
  const {limit,offset}=params;
  if(anchor){
    const pos=data.indexOf(anchor);
    assert(pos>=0);
    // One display message per sequence. The gateway excludes the anchor
    // on a directional read; setup context does not enter the response.
    const b=ref.resolveHistoryAnchorPageRange(data.length,pos,{
      maxMessages:limit+(direction?1:0),direction,excludeAnchor:Boolean(direction)
    });
    start=b.readStart+Number(b.hasOverreadContext);
    end=b.endExclusive;
    assert.deepEqual([more,next,count],[null,null,null]);
  }else{
    end=ref.resolveTranscriptPageEnd(data.length,{offset});
    start=Math.max(0,end-limit);
    assert.deepEqual([more,next,count],[start>0,start?data.length-start:null,data.length]);
  }
  const key=JSON.stringify([limit,direction,anchor,offset]);
  assert(!coverage.has(key));
  coverage.add(key);
  const expected=data.slice(start,end);
  assert.deepEqual(ids,expected,key);
  // Supply only the ID metadata used by readChatHistoryMessageId.
  const rows=expected.map(id=>({__openclaw:{id}}));
  const cursors=ref.resolveChatHistoryPageCursors({
    sessionId,source,hasOlder:start>0,hasNewer:end<data.length,
  },rows,rows);
  assert.deepEqual([older,newer],[cursors.olderCursor??null,cursors.newerCursor??null],key);
}
for(const [params,error] of failures){
  const cursor=ref.decodeChatHistoryPageCursor(params.cursor);
  assert.equal(ref.resolveChatHistorySelectorError(params,cursor),error);
}
console.log("Matched 100 history windows and five selector conflicts against pinned range and cursor functions (synthetic IDs, not Zod).");
