// Validate an actual Rust test trace with the pin's TypeBox schema bundle.
// No network or package installation; the schema module must be a trusted local build.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
const [, , log, ...inputs] = process.argv;
assert(log && inputs.length, "usage: node check-gateway-wire.mjs LOG SCHEMA.mjs ...");
const lines = readFileSync(log, "utf8").split(/\r?\n/u).filter(l => /(?:^|\s)wire-fixture:/u.test(l));
assert.equal(lines.length, 1, "expected one live Rust wire trace from --nocapture");
const [line] = lines;
const frames = JSON.parse(line.slice(line.indexOf("wire-fixture:")+"wire-fixture:".length));
assert(frames.some(f => f.payload?.type === "hello-ok"));
assert(frames.some(f => f.type === "req" && f.params?.minProtocol === 4));
assert(frames.some(f => f.error && !f.ok));
for (const input of inputs) {
  const { Value, GatewayFrameSchema, HelloOkSchema, ConnectParamsSchema } =
    await import(pathToFileURL(input).href);
  for (const [index, frame] of frames.entries()) {
    assert(Value.Check(GatewayFrameSchema, frame), "invalid gateway envelope at " + index);
    if (frame.payload?.type === "hello-ok")
      assert(Value.Check(HelloOkSchema, frame.payload), "invalid hello-ok");
    if (frame.method === "connect" && frame.params?.minProtocol)
      assert(Value.Check(ConnectParamsSchema, frame.params), "invalid connect request");
  }
  console.log("Validated", frames.length, "wire frames, connect and hello-ok against", input);
}
