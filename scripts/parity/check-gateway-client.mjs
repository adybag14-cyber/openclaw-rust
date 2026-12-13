// Runs the upstream client against *only* the ephemeral loopback test server.
// Use the ignored Rust test to launch this harness. No real device credentials.
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { pathToFileURL } from "node:url";

const [,, input, url] = process.argv;
assert.match(url, /^ws:\/\/127\.0\.0\.1:\d+$/u);
const { GatewayClient } = await import(pathToFileURL(input).href);
const { publicKey, privateKey } = generateKeyPairSync("ed25519");
const pub = Buffer.from(publicKey.export({ format: "jwk" }).x, "base64url");
const identity = {
  deviceId: createHash("sha256").update(pub).digest("hex"),
  publicKeyPem: publicKey.export({type:"spki",format:"pem"}),
  privateKeyPem: privateKey.export({type:"pkcs8",format:"pem"}),
};
for (const deviceIdentity of [null, identity]) {
  const { promise, resolve, reject } = Promise.withResolvers();
  const client = new GatewayClient({
    url, token:"cp1-token", clientName:"cli", mode:"cli", clientVersion:"rust-interop",
    platform: "linux", scopes:["operator.read"], deviceIdentity,
    hostDeps: {
      signDevicePayload: (key, payload) => sign(null, Buffer.from(payload), key).toString("base64url"),
      publicKeyRawBase64UrlFromPem: () => pub.toString("base64url"),
    },
    onHelloOk: resolve,
    onConnectError: reject,
    requestTimeoutMs: 5000,
  });
  const timer = setTimeout(() => reject(new Error("timed out waiting for upstream client")), 8000);
  try {
    client.start();
    const hello = await promise;
    assert.equal(hello.protocol, 4);
    assert.equal(hello.auth.method, "token");
    assert.deepEqual(hello.auth.scopes, ["operator.read"]);
    assert(hello.features.methods.includes("health"));
    assert(!hello.features.methods.includes("cron.scratch.set"));
    assert.equal((await client.request("health", {})).ok, true);
    const page = await client.request("cron.list", { limit: 1, compact: true });
    assert.equal(page.total, 0);
    assert.match(page.snapshotRevision, /^sha256:/u);
    const chat = await client.request("chat.startup", { sessionKey: "main" });
    assert(Array.isArray(chat.messages));
    await assert.rejects(client.request("cron.scratch.set", { id:"test", content:null }), /scope/i);
    console.log("GatewayClient v4: health, cron.list, chat.startup, scope denial OK; signed=",!!deviceIdentity);
  } finally {
    clearTimeout(timer);
    await client.stopAndWait({ timeoutMs: 2000 });
  }
}
