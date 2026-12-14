import test from "node:test";
import assert from "node:assert/strict";
import { localNames, compare, retiredNames, classify } from "./audit-gateway-domains.mjs";

test("error-only guidance never inflates working overlap", () => {
  const table = 'const RETIRED_METHOD_GROUPS = [\n  ["gone", ["old.one", "old.two",],],\n] as const;';
  const retired = retiredNames(table);
  const rows = ["old.one","old.two","live","absent","hidden"].map(n=>[n,"test","operator.read","1",n!=="hidden"]);
  const replies = new Set(["old.one"]);
  const got = classify(rows,new Set(["live"]),retired,replies);
  assert.deepEqual(got.excludingRetired,{total:3,matched:1,missing:2,missingAdvertised:1});
  assert.deepEqual(got.missingRetirementReplies,["old.two"]);
  assert.throws(()=>classify(rows,new Set(["old.two"]),retired,replies));
  assert.throws(()=>classify(rows,new Set(),retired,new Set(["live"])));
  assert.throws(()=>classify(rows.slice(1),new Set(),retired,replies));
  assert.throws(()=>retiredNames(table.replace("old.two","old.one")));
  assert.throws(()=>retiredNames(table.replace('"old.two"',"dynamic()")));
});

test("explicit names only; duplicate or computed declarations cannot inflate overlap", () => {
  const declaration = body => "const SUPPORTED_RPC_METHODS: &[&str] = &[\n" + body + "\n];\n";
  const names = localNames(declaration('"a.read",\n"b",\n"adHoc",'));
  assert.deepEqual([...names], ["a.read", "b", "adHoc"]);
  assert.throws(() => localNames(declaration('"b", "b",')));
  assert.throws(() => localNames(declaration('"a.read", env!("NAME"),')));
  assert.throws(() => localNames(declaration("")));
});

test("unadvertised and central declarations are orthogonal; aliases do not count twice", () => {
  const got = compare([
    ["read", "docs", "operator.read", "1", true],
    ["other", "docs", "operator.admin", "1", false],
    ["connect", null, "operator.admin", "1", false],
    ["Case", null, "operator.write", "1", true],
    ["new", "new", "dynamic", "1", true],
  ], new Set(["read", "legacy.read", "connect", "case"]));
  assert.deepEqual(got.core, { total: 5, matched: 2, missing: 3 });
  assert.deepEqual(got.advertised, { total: 3, matched: 1, missing: 2 });
  assert.deepEqual(got.unadvertised, { total: 2, matched: 1, missing: 1 });
  assert.equal(got.byFamily[0].family, "(central)");
  assert.equal(got.byFamily[0].advertised.matched, 0);
  assert.equal(got.familiesWithoutMatches, 1);
  assert.deepEqual(got.rustOnly, ["case", "legacy.read"]);
});
