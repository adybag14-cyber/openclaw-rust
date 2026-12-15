// Compare public projections only. The store callbacks below serve three
// hand-authored inert rows, not Kysely, live capture, a provider or files.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
const [log,checkout,builder,...overrides] = process.argv.slice(2);
assert(log && checkout, "check-transcript-archive.mjs TEST_LOG UPSTREAM [ESBUILD]");
const reviewed = {
  "src/transcripts/store-read.ts": [
    "695035323bc2c4091e48084449dd0526d8b207b6",
    "a512f8cb175a08defdc36acbe4b4bcf9d0b317e8"
  ],
  "src/transcripts/read.ts": [
    "deb45ebeab92e243734ca91d423a314f7fb7d237",
    "e6f17f6ff298252040fa8b19097dd7b99d250807"
  ],
  "src/transcripts/read-live.ts": [
    "5b4a0d508353f9bae1305fe2c1f4236ba8d1781b",
    "f561f2b0a61961ed752738cfad984eccd1ecd861"
  ],
  "src/transcripts/speaker-labels.ts": [
    "c727aa6786744199eea39850af1b59717daaaadf",
    "f26cbdc29ff0e692aa7797ea88867b65f475796f"
  ],
  "src/media-understanding/transcription-text.ts": [
    "dab43b64e0a188cc8562f910c9ce819cc8266750",
    "7d7b140076ce907e11049f82e25ddc9850c60269"
  ],
  "src/shared/transcript-speech-order.ts": [
    "ede7e838bddfc33ceb2d3b0512ecbea9a0ddab70",
    "05e7d254040efc9186c264a4eec49ef12e5f178a"
  ],
  "src/transcripts/store-artifacts.ts": [
    "90b9bcf1a94fb3c703022b7a5e01dce72dc211d9",
    "c943b146ad265d871826a96e23a789b5950a8568"
  ],
  "src/transcripts/library.ts": [
    "527db27c130f888526001164b68f6e9f48b35454",
    "c055eac10d00af1f75aaca6f582668b27d11baca"
  ],
  "packages/gateway-protocol/src/schema/transcripts.ts": [
    "198371bf353eefb4d9498f514c28c78425472d7a",
    "5dbfedffe96f30f148f94efb94a5a8301a634884"
  ],
  "src/transcripts/store-speakers.ts": [
    "b62c2cbde5edce575eec503caf74ed13b1b63208",
    "afe1b7d2d6136e73cff9e3b06ea12f17ad6de765"
  ],
  "packages/terminal-core/src/safe-text.ts": ["daa49a860bb970f6662dc8e834d07bd8efe3f327","ba16b5322291755598763a2d99cf4072c0f8bca5"]
};
reviewed["src/transcripts/status.ts"]=["bbc1399c23106fd3bdfa52d794611196e9406fe8","6cb77c1099b9c1d3997fb69f995310dbbdff36d2"];
const files = Object.keys(reviewed);
assert(overrides.length===0||overrides.length===files.length);
const blobs=files.map((file,i)=>readFileSync(overrides[i]??resolve(checkout,file)));
const ids = blobs.map(bytes=>createHash("sha1")
  .update("blob "+bytes.length+"\0").update(bytes).digest("hex"));
const pin = [0,1].find(i=>files.every((file,j)=>reviewed[file][i]===ids[j]));
assert.notEqual(pin,undefined,"unreviewed or mixed transcript sources");
const sources = blobs.map(buffer=>buffer.toString("utf8"));
function section(index,begin,end) {
  const src=sources[index];
  const a=src.indexOf(begin), b=end?src.indexOf(end,a+1):src.length;
  assert(a>=0 && b>a && a===src.lastIndexOf(begin), "missing or ambiguous source section "+begin);
  return src.slice(a,b);
}
assert(sources[0].includes('purpose === "legacy" ? eb.val(null) : eb.ref("utterance_id")'));
// Select only cursor and page checks, public projections, speech and
// selector formatting plus the public library interface. Never load
// the database, transcript store, capture loop or artifact file writers.
const parts = [
  section(8,"export const TRANSCRIPTS_PAGE_DEFAULT", "const Selector ="),
  section(0,"export class TranscriptLibraryError","export type TranscriptReadPurpose"),
  section(6,"export const TRANSCRIPT_PATH_SEGMENT_MAX_BYTES","export const TRANSCRIPT_EXPORT_FILE_NAMES"),
  section(6,"export function safeTranscriptPathSegment","export function legacyTranscriptSessionSelector"),
  section(10,"export function sanitizeTerminalText","export function terminalText"),
  section(4,"export function isTranscriptArtifactText"),
  section(5,"export function createTranscriptSpeechOrder"),
  section(3,"export function createTranscriptSpeakerLabels"),
  section(9,"export function transcriptParticipants"),
  section(1,"export function projectTranscriptSource"),
  section(2,"export function presentTranscriptSession"),
  section(7,"function normalizeDate"),
  // Run the exact latest-row predicate/order over the fixture's public
  // rows. No SQL adapter, worker, session storage or database is loaded.
  section(0,"export function readLatestTranscriptEntry","export type TranscriptReadPage"),
  "export async function statusProjection(store){",
  "const config={enabled:false,autoStart:[]}, allProviders=[], configuredSources=[], active=[], captures=[];",
  section(11,"  const latest = await store.readLatestEntry();"),
];
const selected = parts.join("\n");
assert(!/\b(?:import|require|fetch|process|globalThis|eval|Function)\b/u.test(selected.replace(/\/\/.*$/gmu,"")));

const {transformSync}=createRequire(import.meta.url)(builder?resolve(builder):"esbuild");
const environment=[
  'import {createHash} from "node:crypto";',
  'const readTranscriptCaptureSnapshot=()=>[];',
  'const executeSqliteQueryTakeFirstSync=(_,q)=>q.first();',
  'const readQuery=(_,q)=>q, transcriptReadEntryFromRow=r=>r;',
  'const meetingTranscriptDb=d=>d;',
  'const isTranscriptSessionActive=session=>!session.stoppedAt;',
  'const sanitizeTranscriptSourceLocator=source=>source;',
  'const stripAnsi=v=>{if(/[\\x1b\\x9b]/u.test(v)) throw Error("invalid control");return v;};',
  'const parseDateStringTimestampMs=v=>{ const n=Date.parse(v); if(new Date(n).toISOString()!==v)throw Error("non-canonical fixture");return n; };',
  'const truncateUtf16Safe=(v,n)=>{if(v.length>n)throw Error("needs boundary fixture");return v;};',
  'const unsupported=()=>{throw Error("unsupported projection")};',
  'const normalizeExportText=unsupported,renderTranscriptsMarkdown=unsupported,sha256Hex=unsupported;',
].join("\n");
const js=transformSync(environment+"\n"+selected,{loader:"ts",format:"esm"}).code;
const api=await import("data:text/javascript;base64,"+Buffer.from(js).toString("base64"));
const traces=readFileSync(log,"utf8").split(/\r?\n/u);
function capture(marker) {
  const lines=traces.filter(line=>line.includes(marker));
  assert.equal(lines.length,1,marker);
  return JSON.parse(lines[0].split(marker)[1]);
}
const publicResult=value=>JSON.parse(JSON.stringify(value));
const {doc}=capture("OFFLINE_TRANSCRIPT_REFERENCE=");
assert.deepEqual(doc.sessions.map(row=>row.sessionId),["beta","prior","alpha"]);
const [beta,prior,alpha]=doc.sessions;
const selector="2026-03-20/alpha";
assert.equal(alpha.utterances.length,8);
const entry = row=>{
  const {providerId,accountId,agentId,utterances,...rest}=row;
  const source={providerId,accountId,kind:"posthoc-transcript"};
  const session={...rest,metadata:{agentId},source};
  // Observation keys are local to this fixture; no recorded IDs or names.
  const participants=api.transcriptParticipants(JSON.stringify(row===alpha
    ? [{speaker_key:10,speaker_label:"Sam"},{speaker_key:12,speaker_label:"Sam"},
      {speaker_key:26,speaker_label:"Sam (2)"}]
    : []));
  return {session,selector:api.transcriptSessionSelector(session),updatedAt:row.stoppedAt,
    lastUtteranceAt:utterances.at(-1)?.endedAt??utterances.at(-1)?.startedAt??null,utteranceCount:utterances.length,
    participants,hasSummary:false};
};
const item=entry(alpha);
assert.equal(item.selector,selector);
const list=capture("archive-list-fixture:");
const get=capture("archive-get-fixture:");
const exported=capture("archive-export-fixture:");
assert.deepEqual([list.length,get.length,exported.length],[6,5,2]);

// The store supplies expected pages directly. This checks the public result,
// opaque cursors and artifact semantics, not a SQL engine or its collation.
const listCases=[
  [{limit:1},[alpha],true],
  [{limit:2,cursor:list[0].nextCursor},[beta,prior],false],
  [{query:"vIoLET"},[alpha],false],
  [{startedBefore:alpha.startedAt},[prior],false],
  [{startedAfter:alpha.startedAt,accountId:"lab-2",providerId:"fictional",agentId:"main"},[beta],false],
  [{agentId:"unrelated"},[],false],
];
for(const [i,[params,sessions,hasMore]] of listCases.entries()){
  const store={
    listReadEntries({projection,after}){
      assert.equal(projection,"public");
      assert.deepEqual(after,i===1?{sessionId:"alpha",startedAt:alpha.startedAt}:undefined);
      return {entries:sessions.map(row=>api.projectTranscriptSession(entry(row))),hasMore};
    }
  };
  assert.deepEqual(list[i],publicResult(await api.listTranscriptLibrary(store,params)));
}
const rows=alpha.utterances;
const readCases=[
  [{includeUtterances:true,limit:2},rows.slice(0,2),true,"page"],
  [{includeUtterances:true,limit:25,cursor:get[0].nextCursor},rows.slice(2),false,"page"],
  [{includeUtterances:true},rows.map(({id,...r})=>r),false,"legacy"],
  [{},undefined,false,"legacy"],
  [{includeUtterances:true,query:"Pencil"},[rows[2],rows[6]],false,"page"],
];
for(const [i,[options,utterances,hasMore,purpose]] of readCases.entries()){
  const store={
    readLibraryEntry(params){
      assert.equal(params.selector,selector);
      const scope=api.cursorScope(["get",item.selector,params.query]);
      assert.deepEqual(api.decodeCursor(params.cursor,scope),i===1?[12]:undefined);
      return {entry:item,page:utterances?{utterances,hasMore}:undefined,notes:{},purpose,scope};
    }
  };
  const expected=await api.getTranscriptLibrary(store,{selector,...options});
  assert.deepEqual(get[i],publicResult(expected));
}
for(const [i,format] of ["markdown","jsonl"].entries()){
  const store={
    streamExport(key,withNotes,emit){
      assert.equal(key,selector);
      assert.equal(withNotes,format==="markdown");
      // Split a timed run across two chunks.
      emit(rows.slice(0,3)); emit(rows.slice(3,6)); emit(rows.slice(6));
      return {entry:item};
    }
  };
  assert.deepEqual(exported[i],await api.exportTranscriptLibrary(store,{selector,format}));
}
console.log("Matched 6 list, 5 get and 2 export projections in inert transcript store:",ids[7]);

// Compare the exact pinned final response projection. It receives empty
// lifecycle inputs rather than an upstream provider/plugin registry. This
// exercises neither real database collation nor provider discovery.
function fixtureQuery(rows) {
  const conditions=[];
  const ordering=[];
  return {
    selectFrom(table) {
      assert.equal(table,"meeting_transcript_sessions");
      return this;
    },
    where(column,op,value){
      assert.deepEqual([column,op,value],["next_utterance_seq",">",0]);
      conditions.push(x=>x.utterances.length>value);
      return this;
    },
    orderBy(column,direction){
      const key=new Map([
        ["updated_at_ms","stoppedAt"],
        ["meeting_transcript_sessions.started_at","startedAt"],
        ["meeting_transcript_sessions.session_id","sessionId"],
      ]).get(column);
      assert(key && ["asc","desc"].includes(direction));
      ordering.push([key,direction]);
      return this;
    },
    limit(value){ assert.equal(value,1); return this; },
    first(){
      assert.equal(conditions.length,1);
      assert.equal(ordering.length,3);
      const chosen=rows.filter(x=>conditions.every(fn=>fn(x))).sort((a,b)=>{
        for(const [key,direction] of ordering){
          if(a[key]===b[key]) continue;
          // Only the canonical timestamps and ASCII IDs in these fixtures.
          return (a[key]<b[key] ? -1:1)*(direction==="asc" ? 1:-1);
        }
        return 0;
      })[0];
      return chosen && entry(chosen);
    },
  };
}
const empty={...beta,stoppedAt:"2026-03-22T10:30:00.000Z"};
const first={...prior,stoppedAt:"2026-03-21T10:30:00.000Z",
  utterances:[{sequence:1,text:"private note"}]};
const equal={...first,stoppedAt:alpha.stoppedAt};
const same={...equal,startedAt:alpha.startedAt,sessionId:"gamma"};
const small={...same,sessionId:"ahead"};
const cases=[
  [],[empty],[alpha],[empty,alpha],[empty,first,alpha],
  [equal,empty,alpha],[same,alpha],[alpha,same,small],
];
const status=capture("archive-status-fixture:");
assert.equal(status.length,cases.length);
for(const [i,rows] of cases.entries()){
  const database=fixtureQuery(rows);
  const expected=await api.statusProjection({
    readLatestEntry:()=>api.readLatestTranscriptEntry(database),
  });
  assert.deepEqual(status[i],publicResult(expected),"closed status case "+i);
}
console.log("Matched eight inert transcript status projections; no database or providers:",ids[11]);