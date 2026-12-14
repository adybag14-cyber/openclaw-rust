// Run the two pinned inventory functions against synthetic, in-memory tables.
// The tiny expression adapter supports only these select operations. It is
// NOT the upstream DB engine, a persistence test, or a cold-storage service.
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {createRequire} from "node:module";
import {resolve} from "node:path";
import {DatabaseSync} from "node:sqlite";
import {runInNewContext} from "node:vm";

const [log,inventoryFile,maintenanceFile,esbuild] = process.argv.slice(2);
assert(log && inventoryFile && maintenanceFile && esbuild,
  "expected a native log, inventory and maintenance sources, and esbuild");
function pinned(file,hashes) {
  const body=readFileSync(file);
  const sha=createHash("sha1").update("blob "+body.length+"\0").update(body).digest("hex");
  assert(hashes.includes(sha),"unreviewed source: "+sha);
  return {sha, text:body.toString("utf8")};
}
function section(source,name,until) {
  const begin=source.indexOf("function "+name+"(");
  const end=source.indexOf("export function "+until+"(");
  assert(begin>=0&&end>begin,"unexpected pinned source layout");
  return source.slice(begin,end);
}
const inv=pinned(inventoryFile,["33ba71c50e9f55941e6a18bb5286e2457f3e12f2"]);
const task=pinned(maintenanceFile,["6b94c7b5e53cb407e9c374bba9e58944b17113b3","95f2beafd687c933d25099e89e45df51560af977"]);
const source=section(inv.text,"readSessionColdStorageInventory","readSessionColdMetadataInDatabase")+
  section(task.text,"idleStatus","startSessionColdStorageMaintenance")+
  "\n JSON.stringify({counts:readSessionColdStorageInventory({db:fixture,path:'memory'}),idle:idleStatus()});";
const compiler=createRequire(import.meta.url)(resolve(esbuild));
const js=compiler.transformSync(source,{loader:"ts",target:"es2022"}).code;

function column(name) {
  assert(/^[a-z_]+(?:\.[a-z_]+)?$/.test(name));
  return '"'+name.replace(".","\".\"")+'"';
}
function table(name) {
  return name.split(" as ").map(column).join(" AS ");
}
function expression(sql) {
  return {
    sql,
    as:alias=>sql+" AS "+column(alias),
    filterWhere(key,op,value) {
      assert.equal(op,"="); assert.equal(value,"sqlite");
      return expression(sql+" FILTER (WHERE "+column(key)+"='sqlite')");
    }
  };
}
const eb={
  fn:{
    countAll:()=>expression("count(*)"),
    sum:key=>expression("sum("+column(key)+")")
  },
  cast(value,type) {
    assert.equal(type,"bigint");
    return expression("CAST("+value.sql+" AS INTEGER)");
  },
  exists:query=>"EXISTS ("+query.sql()+")",
  selectFrom(name) {
    const from=[table(name)],where=[];
    let fields;
    return {
      leftJoin(other,a,b) {
        from.push(" LEFT JOIN "+table(other)+" ON "+column(a)+"="+column(b));return this;
      },
      select(value) {
        const projected=typeof value==="function"?value(eb):column(value);
        fields=Array.isArray(projected)?projected.join(", "):projected;
        return this;
      },
      where(key,op,value) {
        if(typeof key==="function") where.push(key(eb));
        else {
          assert.equal(op,"is");assert.equal(value,null);
          where.push(column(key)+" IS NULL");
        }
        return this;
      },
      whereRef(a,op,b) {
        assert.equal(op,"=");
        where.push(column(a)+"="+column(b));return this;
      },
      sql(){
        assert(fields);
        return "SELECT "+fields+" FROM "+from.join("")+(where.length?" WHERE "+where.join(" AND "):"");
      }
    };
  }
};
function project(windows,cold=[]) {
  const db=new DatabaseSync(":memory:");
  try {
    db.exec("CREATE TABLE session_windows(session_id TEXT PRIMARY KEY);"+
      "CREATE TABLE transcript_events(seq INTEGER PRIMARY KEY,session_id TEXT);"+
      "CREATE TABLE session_transcript_cold_archives(session_id TEXT PRIMARY KEY,archive_bytes INTEGER,storage TEXT);");
    for (const [id,count] of windows.entries()) {
      db.prepare("INSERT INTO session_windows VALUES(?)").run(String(id));
      for(let i=0;i<count;i++)db.prepare("INSERT INTO transcript_events(session_id) VALUES(?)").run(String(id));
    }
    for (const [id,bytes,storage] of cold) {
      db.prepare("INSERT INTO session_transcript_cold_archives VALUES(?,?,?)").run(String(id),bytes,storage);
    }
    db.exec("PRAGMA query_only=ON;BEGIN");
    return JSON.parse(runInNewContext(js,{
      fixture:{},
      getNodeSqliteKysely:()=>eb,
      runSqliteReadSnapshotSync:(_,read)=>read(),
      executeSqliteQueryTakeFirstSync:(_,query)=>db.prepare(query.sql()).get(),
    },{timeout:1000,contextCodeGeneration:{strings:false,wasm:false}}));
  } finally {
    db.close();
  }
}
const lines=readFileSync(log,"utf8").split(/\r?\n/);
function one(marker){
  const rows=lines.filter(s=>s.includes(marker));
  assert.equal(rows.length,1,marker);
  return JSON.parse(rows[0].split(marker)[1]);
}
const [empty,live]=one("session-census-memory:");
const [installed,after,reopenedEmpty]=one("session-census-fixture:");
assert.deepEqual(empty,reopenedEmpty);
for (const [result,windows] of [[empty,[]],[live,[2,1,0]],[installed,[]],[after,[1]]]) {
  const {counts,idle}=project(windows);
  assert.equal(result.agents.length,1);
  const [{hotTranscripts,coldTranscripts,embeddedArchiveBytes}]=result.agents;
  assert.deepEqual({hotTranscripts,coldTranscripts,embeddedArchiveBytes},counts);
  assert.deepEqual(result.maintenance,idle);
}
assert.deepEqual(project([2,1,1,0],[[1,17,"sqlite"],[2,29,"external"]]).counts,
  {hotTranscripts:1,coldTranscripts:2,embeddedArchiveBytes:17});
console.log("4/4 local window inventories + idle owner and isolated cold SQL control agree:",inv.sha,task.sha);
