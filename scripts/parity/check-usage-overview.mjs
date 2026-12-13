// Differential test: run the two unmodified upstream usage reducers over
// the same rows with independent activity dates and quarter-hour samples.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
const [, , trace, ...contracts] = process.argv;
assert(trace && contracts.length, "check-usage-overview.mjs TRACE OVERVIEW_BUNDLE...");
const key = "report-fixture:";
const found = readFileSync(trace, "utf8").split(/\r?\n/u).filter(s => s.includes(key));
assert.equal(found.length, 1);
const [timeline, cases] = JSON.parse(found[0].slice(found[0].indexOf(key) + key.length));
assert.equal(cases.length, 18);
const rows = structuredClone(cases[0][1].sessions);
assert.equal(rows.length, 3);
for (const row of rows) {
  const [date, quarterIndex, totalTokens] = timeline[row.key];
  const u = row.usage;
  assert.equal(u.totalTokens, totalTokens);
  const day = { ...u, date, tokens:totalTokens, cost:u.totalCost };
  u.dailyBreakdown = [day];
  u.dailyModelUsage = [{date,model:row.model,provider:row.modelProvider,tokens:totalTokens,cost:u.totalCost,count:1}];
  u.dailyMessageCounts = [{ date, ...u.messageCounts }];
  u.activityDates = [date];
  u.utcQuarterHourTokenUsage = [{date, quarterIndex, totalTokens}];
  u.utcQuarterHourMessageCounts = [{date, quarterIndex, total:1, errors:0}];
}
const keys = page => page.map(r => r.key);
function view(o) {
  const { tableTotals:{cost,...counts}, selectedRows, ...rest } = o;
  return JSON.parse(JSON.stringify({ ...rest, tableTotals:counts, selectedRows:keys(selectedRows) }));
}
for (const path of contracts) {
  const { buildUsageOverview } = await import(pathToFileURL(path));
  for (const [options, actual] of cases) {
    const expected = buildUsageOverview({rows, options, dayBucket:{mode:"utc"}, compact:options.limit === undefined});
    const context = JSON.stringify(options);
    assert.deepEqual(keys(actual.sessions), keys(expected.sessions), context);
    assert.deepEqual(view(actual.overview), view(expected.overview), context);
    assert.equal(actual.totals.totalTokens, expected.totals.totalTokens, context);
    assert(Math.abs(actual.totals.totalCost - expected.totals.totalCost) < 1e-12, context);
    assert(Math.abs(actual.overview.tableTotals.cost - expected.overview.tableTotals.cost) < 1e-12, context);
    for (const name of ["sessionCount","messages","tools"]) {
      assert.deepEqual(actual.aggregates[name],expected.aggregates[name],context);
    }
    for (const name of ["daily","costDaily","modelDaily","byModel","byProvider","byAgent","byChannel"]) {
      const got = actual.aggregates[name];
      const want = expected.aggregates[name];
      assert.equal(got.length,want.length,name+" "+context);
      for (const [i,row] of want.entries()) {
        const compare=(value,ref) => {
          for (const [key,field] of Object.entries(ref)) {
            if (typeof field === "number") {
              assert(Math.abs(value[key]-field)<1e-12, name+" "+key+" "+context);
            } else if (typeof field === "object") compare(value[key],field);
            else assert.equal(value[key],field,name+" "+key+" "+context);
          }
        };
        compare(got[i],row);
      }
    }
  }
  console.log("Matched", cases.length, "usage overview selections against", path);
}
