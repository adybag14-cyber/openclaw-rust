// No gateway imports, database adapter, or workers. Evaluate only the
// reviewed reset logic and its update callbacks over a one-row fixture.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const [log,file,builder]=process.argv.slice(2);
assert(log && file,"check-card-revisions.mjs TEST_LOG progress-card-store.ts [ESBUILD]");
const bytes=readFileSync(file);
const id=createHash("sha1").update("blob "+bytes.length+"\0").update(bytes).digest("hex");
assert([
  "f144fd22e1f02b1e628e3625068c2964dba82339",
  "4c1ee1d6e9a369f44bb90f07078ef2063ee5079b",
].includes(id),"unreviewed source");
const source=bytes.toString("utf8");
function slice(from,to){
  const a=source.indexOf(from), b=source.indexOf(to,a+1);
  assert(a>0 && b>a && a===source.lastIndexOf(from));
  return source.slice(a,b);
}
const projection=[
  "const tableExists=(db,name)=>db.table(name), getNodeSqliteKysely=db=>db;",
  "const withSqliteDatabaseWriteScope=(_,__,fn)=>fn();",
  "const executeSqliteQueryTakeFirstSync=(db,query)=>db.execute(query);",
  slice("function clearProgressCardInTransaction(", "function rowToProgressCard("),
  slice("export function clearSessionProgressCardForReset(", "export function writeSessionProgressCard("),
].join("\n");
const {transformSync}=createRequire(import.meta.url)(builder?resolve(builder):"esbuild");
const code=transformSync(projection,{loader:"ts",format:"esm"}).code;
const api=await import("data:text/javascript;base64,"+Buffer.from(code).toString("base64"));

function simulate(revision,present){
  // For zero, exercise both absent table and present table with no row.
  const key="agent:main:session:probe", table="session_progress_cards";
  for(const hasTable of revision===0 ? [false,true] : [true]){
    const row=revision===0 ? null : {
      revision, markdown:present?"text":null, steps_json:null,
    };
    const db={
      isTransaction:true,
      table(name){ assert.equal(name,table); return hasTable; },
      updateTable(name){
        assert.equal(name,table);
        assert(hasTable);
        return {
          set(fn){
            this.patch=fn((column,op,amount)=>{
              assert.deepEqual([column,op,amount],["revision","+",1]);
              return revision+amount;
            });
            return this;
          },
          where(column,op,target){
            assert(!this.bound,"unexpected extra filter on reset");
            assert.deepEqual([column,op,target],["session_key","=",key]);
            this.bound=true;
            return this;
          },
          returning(fields){ assert.deepEqual(fields,["revision","created_at"]); return this; },
        };
      },
      execute(query){
        assert(query.bound && query.patch);
        if(!row) return undefined;
        Object.assign(row,query.patch);
        return {revision:row.revision,created_at:17};
      },
    };
    const cleared=api.clearSessionProgressCardForReset(db,key);
    assert.equal(cleared,!!row);
    if(row){
      assert.equal(row.markdown,null);
      assert.equal(row.steps_json,null);
      return row.revision;
    }
  }
  return 0;
}

const marker="card-reset-rows:";
const lines=readFileSync(log,"utf8").split(/\r?\n/).filter(s=>s.includes(marker));
assert.equal(lines.length,1);
const rows=JSON.parse(lines[0].split(marker)[1]);
const cases=new Set([0,1,2,3,50,9_999_999,Number.MAX_SAFE_INTEGER-1].flatMap(
  revision=>revision ? [revision+":false",revision+":true"] : ["0:false"]));
for(const [revision,present,after] of rows){
  assert(Number.isSafeInteger(revision) && typeof present==="boolean");
  assert(cases.delete(revision+":"+present));
  assert.equal(after,simulate(revision,present));
}
assert.equal(cases.size,0);
console.log("Matched 13 progress-card reset transitions (query projection, not SQL execution):",id);
