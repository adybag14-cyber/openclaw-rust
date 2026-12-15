// Test the pinned static metadata matcher, not a live store. This is
// a direct, non-channel row; group rendering, activity and derived-model
// lookup are outside this comparison. Literal and word matching, field
// boundaries, cached metadata and titles-only behavior are upstream code.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const [log,checkout,builder,...inputs]=process.argv.slice(2);
assert(log && checkout,"check-roster-search.mjs TEST_LOG UPSTREAM [ESBUILD]");
const names=[
  "src/shared/search-case.ts",
  "src/shared/session-search-text.ts",
  "src/gateway/session-list-search-fields.ts",
  "src/gateway/session-list-filters.ts",
  "packages/normalization-core/src/string-coerce.ts"
];
const pins=[
  [
    "327f5cbfb1b69d5cccc50bb4f35cb16b7861797d",
    "6f95d8f84b94cdf37067c4af6846c07c74384fec",
    "7f1a95ecde6812921f38be5b4879c514f52841f5",
    "7fbfcb51814e5888100609dc114edbbbb2b5042e",
    "445a9cc4f8daff07f033c3958baf2b798e240e9d"
  ],
  [
    "df01261a4afb059a6096f1af64c9e9c003a7af3d",
    "9e4164eba5a97a0fc6e0de798a19086c735ed4d7",
    "116e7e7fbe5f17c4905d6743fe11c6cb2209964b",
    "d630b433732240bf58d58f78b70b88f83ffc934f",
    "aaa261d9a80ebab38cdc06e52075ff5488ceee38"
  ]
];
assert(inputs.length===0 || inputs.length===names.length);
const files=names.map((name,i)=>readFileSync(inputs[i]??resolve(checkout,name)));
const digest=files.map(file=>createHash("sha1")
  .update("blob "+file.length+"\0").update(file).digest("hex"));
assert(pins.some(pin=>pin.every((id,index)=>id===digest[index])), "unreviewed or mixed search sources");
function section(n,start,end){
  const source=files[n].toString("utf8");
  const left=source.indexOf(start),right=end ? source.indexOf(end,left+start.length):source.length;
  assert(left>=0 && right>left, "unexpected upstream search section");
  return source.slice(left,right);
}
const selected=[
  section(4,"export function normalizeNullableString","export function normalizeBoundedOptionalString"),
  section(0,"export function foldSearchCase"),
  section(1,"export function normalizeSessionSearchLiteral"),
  section(2,"export function addSessionListSearchModelFields"),
  section(3,"const staticSearchFields","const RUN_STATE_SEARCH_TERMS"),
  "const parseGroupKey=()=>undefined;",
  "const sessionDeliveryChannel=()=>undefined;",
  "const sessionDeliveryOrigin=()=>undefined;",
  "const isGroupOrChannelDisplaySession=()=>false;",
  "const resolveGatewaySessionKind=()=>\"direct\";",
  "const resolveGatewaySessionDisplayName=(_,row)=>row.label??row.displayName;",
  "export function matches(opts,key,entry){",
  "  const search=normalizeSessionSearchLiteral(opts.search);",
  section(3,"  const titleSearch = search","  const searchRunState ="),
  section(3,"  const matchesSearch = search", "        const agentId = target.agentId;"),
  "        return false;",
  "      } : undefined;",
  "  return !matchesSearch || matchesSearch(key,entry,{storeKey:key});",
  "}",
].join("\n");
assert(!/\b(?:import|require|fetch|process|globalThis|eval|Function)\b/u.test(selected.replace(/\/\/.*$/gmu,"")));
const {transformSync}=createRequire(import.meta.url)(builder?resolve(builder):"esbuild");
const {code}=transformSync(selected,{loader:"ts",format:"esm"});
const ref=await import("data:text/javascript;base64,"+Buffer.from(code).toString("base64"));
const marker="ROSTER_SEARCH_FIXTURE=";
const captures=readFileSync(log,"utf8").split(/\r?\n/).filter(s=>s.includes(marker));
assert.equal(captures.length,1);
const cases=JSON.parse(captures[0].split(marker)[1]);
assert.equal(cases.length,46);
assert.equal(new Set(cases.map(([query,titles])=>JSON.stringify([query,titles]))).size,46);
const key="agent:main:session:atlas-x";
function row(){
  return {
    label:"Café: Alpha—Beta ΚΥΚΛΟΣ",
    displayName:"Blue_sky 🔵 road-map",
    category:"Moon.log",
    sessionId:"n123-visible",
    modelProvider:"orion",
    model:"geode-v2",
  };
}
let accepted=0;
for (const order of [cases,[...cases].reverse()]){
  const entry=row();
  for(const [search,searchTitlesOnly,seen] of order){
    assert.equal(typeof search,"string");
    assert.equal(typeof searchTitlesOnly,"boolean");
    assert.equal(typeof seen,"boolean");
    const want=ref.matches({search,searchTitlesOnly},key,entry);
    assert.equal(seen,want,"static metadata "+JSON.stringify([search,searchTitlesOnly]));
    if(seen) accepted++;
  }
}
assert.equal(accepted,46);
console.log("Matched 46 roster metadata queries in both cache orders; direct static fields only.");
