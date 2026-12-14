import test from "node:test";
import assert from "node:assert/strict";
import { localNames, compare } from "./audit-gateway-domains.mjs";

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
