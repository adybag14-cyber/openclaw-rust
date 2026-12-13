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
for (const [deviceIdentity, scope] of [
  [null, "operator.read"], [identity, "operator.read"], [identity, "operator.write"],
]) {
  const { promise, resolve, reject } = Promise.withResolvers();
  const turn = Promise.withResolvers();
  const feed = Promise.withResolvers();
  const changed = Promise.withResolvers();
  const reacted = Promise.withResolvers();
  const proposed = Promise.withResolvers();
  const client = new GatewayClient({
    onEvent(event) {
      if(event.event==="session.reaction" && event.payload?.action==="added") reacted.resolve(event.payload);
      if(event.event==="session.suggestion" && event.payload?.action==="added") proposed.resolve(event.payload);
      if (event.event === "session.message" && event.payload?.messageId === "sdk-turn:assistant") feed.resolve(event.payload);
      if (event.event === "sessions.changed" && event.payload?.reason === "new") changed.resolve(event.payload);
      if (event.event === "chat" && event.payload?.runId === "sdk-turn") turn.resolve(event.payload);
    },
    url, token:"cp1-token", clientName:"cli", mode:"cli", clientVersion:"rust-interop",
    platform: "linux", scopes:[scope], deviceIdentity,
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
    assert.deepEqual(hello.auth.scopes, [scope]);
    assert(hello.features.methods.includes("health"));
    const gateway=await client.request("gateway.identity.get",{});
    const publicKey=Buffer.from(gateway.publicKey,"base64url");
    assert.equal(publicKey.length,32);
    assert.equal(gateway.deviceId,createHash("sha256").update(publicKey).digest("hex"));
    assert.deepEqual(await client.request("gateway.identity.get",{}),gateway);
    assert.equal(hello.features.methods.includes("chat.toolTitles"),scope==="operator.write");
    if(scope==="operator.write"){
      const titles=await client.request("chat.toolTitles",{sessionKey:"main",items:[{id:"1",name:"text",input:"fixture"}]});
      assert.deepEqual(titles,{titles:{},disabled:true});
    }
    assert.equal(hello.features.methods.includes("presence.query"),!!deviceIdentity);
    assert.equal(hello.features.methods.includes("users.self"),!!deviceIdentity);
    assert.equal(hello.features.methods.includes("skills.library.list"),!!deviceIdentity);
    assert.equal(hello.features.methods.includes("skills.library.save"),!!deviceIdentity && scope==="operator.write");
    if (deviceIdentity) {
      const skill={slug:"sdk-notes",expectedRevision:null,
        content:"---\nname: sdk-notes\ndescription: Only an SDK example\n---\nBody"};
      if(scope==="operator.write"){
        const created=await client.request("skills.library.save",skill);
        assert.equal(created.target,"personal");
        const {skillId,revision}=created.entry;
        const own=await client.request("skills.library.list",{scope:"mine"});
        assert(own.entries.some(entry=>entry.skillId===skillId && entry.canEdit));
        const copy=await client.request("skills.library.read",{skillId,revision});
        assert.equal(copy.content,skill.content);
        const deleted=await client.request("skills.library.mutate",{skillId,expectedRevision:revision,action:"remove"});
        assert.equal(deleted.state,"removed");
      }else{
        await assert.rejects(client.request("skills.library.save",skill),/operator.write/i);
        const list=await client.request("skills.library.list",{});
        assert.deepEqual(list.entries,[]);
      }
      const {profile} = await client.request("users.self",{});
      assert.match(profile.id,/^[a-f0-9]{64}$/u);
      await client.request("presence.activity",{});
      const mine=await client.request("presence.query",{action:"person",person:"me",include:["devices"]});
      assert.equal(mine.totalPeople,1);
      assert.equal(mine.people[0].profileId,profile.id);
      assert.equal(mine.people[0].activity.source,"openclaw-interaction");
      const deviceId=mine.people[0].activity.deviceId;
      const details=await client.request("presence.query",{action:"device",deviceId});
      assert(details.devices[0].connections.some(x=>x.id===hello.server.connId));
      const key="ui.localSdk";
      if (scope==="operator.read") {
        const saved=await client.request("users.prefs.set",{entries:{[key]:true},expectedEntries:{[key]:null}});
        assert.equal(saved.status,"ok");
        const renamed=await client.request("users.setDisplayName",{profileId:profile.id,displayName:"SDK device"});
        assert.equal(renamed.profile.displayName,"SDK device");
      } else {
        assert.equal(profile.displayName,"SDK device");
        const pref=await client.request("users.prefs.get",{keys:[key]});
        assert.equal(pref.entries[key],true);
      }
    } else {
      await assert.rejects(client.request("users.self",{}),/signed/i);
    }
    assert(!hello.features.methods.includes("sessions.get")); // core but hidden
    assert(hello.features.methods.includes("sessions.describe"));
    assert(hello.features.methods.includes("sessions.search"));
    assert(hello.features.methods.includes("sessions.branches.list"));
    assert.equal(hello.features.methods.includes("sessions.send"),scope === "operator.write");
    assert.equal(hello.features.methods.includes("sessions.fork"),scope === "operator.write");
    assert(!hello.features.methods.includes("sessions.rewind"));
    assert(hello.features.methods.includes("tools.effective"));
    const models = await client.request("models.list", { provider:"openai", includeDetails:true });
    const astra = models.models.find(row => row.id === "gpt-6.3-astra");
    assert.equal(astra.thinkingDefault,"medium");
    assert(!("fallbackProviders" in astra));
    const tools = await client.request("tools.effective", { sessionKey:"main" });
    assert.equal(tools.toolAccess.checked,"local-config");
    assert(tools.groups.some(group => group.id === "core"));
    await assert.rejects(client.request("memory.search", {query:""}), /invalid/i);
    const workspace = await client.request("agents.workspace.list",{agentId:"main",offset:0,limit:5});
    assert.equal(workspace.path,"");
    assert(Array.isArray(workspace.entries));
    await assert.rejects(client.request("agents.workspace.get",{agentId:"main",path:"../USER.md"}),/document/i);
    const memory = await client.request("memory.status", {});
    assert.equal(memory.version,2);
    assert.equal(memory.providerId,"rust-local");
    assert.equal(memory.status,"ready");
    const hits=await client.request("memory.search",{version:2,query:"tide clock",sources:["sessions"]});
    assert(Array.isArray(hits.hits));
    assert.equal((await client.request("memory.get",{reference:{providerId:"rust-local",id:"unknown"}})).status,"not_found");
    assert.equal(hello.features.methods.includes("sessions.create"), scope === "operator.write");
    assert.equal((await client.request("health", {})).ok, true);
    const page = await client.request("cron.list", { limit: 1, compact: true });
    assert.equal(page.total, 0);
    const runs = await client.request("cron.runs", { scope:"all", view:"summary", limit:2 });
    assert.deepEqual(runs,{entries:[],total:0,offset:0,limit:2,hasMore:false,nextOffset:null});
    await assert.rejects(client.request("cron.runs", {limit:201}),/invalid/i);
    assert.match(page.snapshotRevision, /^sha256:/u);
    const chat = await client.request("chat.startup", { sessionKey: "main" });
    assert(Array.isArray(chat.messages));
    assert(hello.features.events.includes("session.message"));
    assert(hello.features.methods.includes("sessions.subscribe"));
    const live = await client.request("sessions.subscribe", {rowMode:"sidebar",limit:2,includeMessageBodies:false});
    assert.equal(live.subscribed,true);
    assert(Array.isArray(live.list.sessions));
    await assert.rejects(client.request("sessions.subscribe", {includeMessageBodies:true}),/specific session/i);
    assert.equal(hello.features.methods.includes("session.reactions.list"),!!deviceIdentity);
    assert.equal(hello.features.methods.includes("session.suggestions.add"),!!deviceIdentity && scope==="operator.write");
    if(!deviceIdentity) await assert.rejects(client.request("session.reactions.list",{sessionKey:"main"}),/signed/i);
    const draft = { displayName:"Client SDK session", idempotencyKey:"sdk-retry",category:"SDK" };
    assert(hello.features.methods.includes("sessions.groups.list"));
    assert(!hello.features.methods.includes("sessions.groups.defaults"));
    assert(!hello.features.methods.includes("sessions.groups.update"));
    await assert.rejects(client.request("sessions.groups.defaults",{}), /scope/i);
    assert.deepEqual((await client.request("sessions.groups.list",{})).groups,[]);
    const localCatalog=await client.request("sessions.catalog.route",{routeSegment:"rust-local"});
    assert.equal("continue" in localCatalog.methods,scope==="operator.write");
    assert(hello.features.methods.includes("sessions.companion.ask"));
    assert(hello.features.methods.includes("sessions.companion.state"));
    assert.equal(hello.features.methods.includes("sessions.companion.reset"),scope==="operator.write");
    assert.equal(hello.features.methods.includes("chat.predict"),scope==="operator.write");
    assert.equal(hello.features.methods.includes("sessions.title.prepare"),scope==="operator.write");
    if (scope === "operator.read") {
      await assert.rejects(client.request("sessions.title.prepare",{agentId:"main",message:"no"}),/scope/i);
      await assert.rejects(client.request("chat.predict",{sessionKey:"main",runId:"t"}),/scope/i);
      await assert.rejects(client.request("sessions.companion.reset",{sessionKey:"main"}),/scope/i);
      await assert.rejects(client.request("sessions.catalog.continue",{}),/scope/i);
      await assert.rejects(client.request("cron.scratch.set", { id:"test", content:null }), /scope/i);
      await assert.rejects(client.request("sessions.create", draft), /scope/i);
      await assert.rejects(client.request("sessions.groups.create",{name:"Denied"}), /scope/i);
    } else {
      const created = await client.request("sessions.create", draft);
      assert.equal(created.runStarted,false);
      assert.equal(created.entry.category,"SDK");
      const group=await client.request("sessions.groups.rename",{name:"SDK",to:"SDK2"});
      assert.equal(group.updatedSessions,1);
      const filter={rowMode:"sidebar",group:"SDK2",limit:1,includeLastMessage:true};
      const result=await client.request("sessions.list",filter);
      assert.equal(result.sessions[0].key,created.key);
      assert.equal(result.sessions[0].category,"SDK2");
      const cache=await client.request("sessions.list",{...filter,ifRowsRevision:result.rowsRevision});
      assert.equal(cache.rowsUnchanged,true);
      assert.equal((await client.request("sessions.groups.delete",{name:"SDK2"})).updatedSessions,1);
      const key = created.key;
      const catalogId="rust-local";
      const listing=await client.request("sessions.catalog.list",{catalogId,search:draft.displayName});
      const host=listing.catalogs[0].hosts[0];
      const locator={catalogId,hostId:host.hostId,threadId:host.sessions[0].threadId};
      const resolved=await client.request("sessions.catalog.resolve",locator);
      assert.equal(resolved.sessionId,created.sessionId);
      assert.equal((await client.request("sessions.catalog.continue",locator)).sessionKey,key);
      assert.deepEqual((await client.request("sessions.catalog.read",locator)).items,[]);
      assert.equal((await client.request("sessions.create", draft)).key,key);
      assert.equal((await client.request("sessions.describe",{ key })).session.displayName,draft.displayName);
      assert.deepEqual((await client.request("sessions.get",{ key })).messages,[]);
      assert.deepEqual((await client.request("sessions.search",{ query:"not here", sessionKeys:[key] })).results,[]);
      await assert.rejects(client.request("sessions.create", {cwd:"."}), /invalid|unsupported|unknown/i);
      assert(hello.features.methods.includes("chat.send"));
      const createdEvent=await Promise.race([changed.promise,new Promise((_,fail)=>setTimeout(()=>fail(new Error("missing roster update")),3000).unref())]);
      assert.equal(createdEvent.sessionKey,key);
      assert(!("message" in createdEvent));
      const watch={key,subscriptionId:"SDK"};
      const opened=await client.request("sessions.messages.subscribe",{...watch,initialHistory:{limit:5}});
      assert.equal(opened.initialHistory.ok,true);
      assert.deepEqual(opened.initialHistory.payload.messages,[]);
      await assert.rejects(client.request("sessions.send",{key:"agent:main:session:absent",message:"No"}),/not found/i);
      const params={ sessionKey:key, sessionId:created.sessionId, message:"SDK loopback question", idempotencyKey:"sdk-turn" };
      assert.equal((await client.request("chat.send",params)).status,"started");
      const done=await Promise.race([
        turn.promise, new Promise((_,fail)=>setTimeout(()=>fail(new Error("missing chat event")),5000).unref())
      ]);
      const pushed=await Promise.race([feed.promise,new Promise((_,fail)=>setTimeout(()=>fail(new Error("missing subscriber body")),3000).unref())]);
      assert.equal(pushed.sessionKey,key);
      assert.equal(pushed.message.content,done.message.content);
      const typing={sessionKey:key,sessionId:created.sessionId,typing:true};
      assert.equal((await client.request("session.typing",typing)).broadcast,true);
      assert.equal((await client.request("session.typing",{...typing,typing:false})).broadcast,true);
      const reaction={sessionKey:key,messageId:pushed.messageId,emoji:"👍"};
      assert.equal((await client.request("session.reactions.set",reaction)).reactions[0].count,1);
      const waitFor = promise => Promise.race([promise,new Promise((_,fail)=>setTimeout(()=>fail(new Error("missing session feedback event")),3000).unref())]);
      assert.equal((await waitFor(reacted.promise)).messageId,pushed.messageId);
      const posted=await client.request("session.suggestions.add",{sessionKey:key,text:"a draft"});
      assert.equal((await waitFor(proposed.promise)).suggestion.id,posted.suggestion.id);
      assert.notEqual(posted.suggestion.author.id,identity.deviceId);
      const draftKey={sessionKey:key,id:posted.suggestion.id};
      await assert.rejects(client.request("session.suggestions.resolve",{...draftKey,resolution:"send"}),/dispatch/i);
      assert.equal((await client.request("session.suggestions.resolve",{...draftKey,resolution:"dismiss"})).suggestion.state,"dismissed");
      assert.deepEqual((await client.request("session.suggestions.list",{sessionKey:key})).suggestions,[]);
      assert.equal((await client.request("sessions.messages.unsubscribe",watch)).subscribed,false);
      assert.equal(done.state,"final");
      assert.equal(done.message.content,"SDK loopback response");
      const title = {agentId:"main",message:"Name the session"};
      assert.deepEqual(await client.request("sessions.title.prepare",{...title,incognito:true}),{title:null});
      assert.deepEqual(await client.request("sessions.title.prepare",title),{title:"SDK integration test"});
      assert.deepEqual(await client.request("chat.predict",{sessionKey:key,runId:"sdk-turn"}),{text:"What's next?"});
      const sideSource={sessionKey:key};
      const sideState=()=>client.request("sessions.companion.state",sideSource);
      assert.deepEqual((await sideState()).exchanges,[]);
      const side=await client.request("sessions.companion.ask",{...sideSource,question:"Summarize"});
      assert.equal(side.answer,"A separate view");
      assert.equal((await sideState()).exchanges[0].answer,side.answer);
      assert.deepEqual(await client.request("sessions.companion.reset",sideSource),{ok:true});
      assert.deepEqual((await sideState()).exchanges,[]);
      assert.equal((await client.request("chat.send",params)).status,"ok");
      const recent=await client.request("sessions.get",{key});
      assert.equal(recent.messages.length,2);
      assert.equal(recent.messages[1].content,done.message.content);
      const found=await client.request("sessions.search",{query:"loopback response",sessionKeys:[key]});
      assert.equal(found.results[0].messageId,recent.messages[1].id);
      assert.equal((await client.request("sessions.abort",{key})).status,"no-active-run");
      const cut = {sessionKey:key,entryId:recent.messages[0].id};
      const fork = await client.request("sessions.fork",cut);
      assert.equal(fork.editorText,params.message);
      assert.deepEqual((await client.request("sessions.get",{key:fork.sessionKey})).messages,[]);
      const tree = await client.request("sessions.branches.list",{sessionKey:key});
      assert.equal(tree.branches[0].leafEntryId,recent.messages[1].id);
      await assert.rejects(client.request("sessions.rewind",cut), /scope/i);
      await assert.rejects(client.request("sessions.branches.switch",
        {sessionKey:key,leafEntryId:tree.branches[0].leafEntryId}), /scope/i);
    }
    console.log("GatewayClient v4: cron, chat, sessions, scope checks OK;",scope,"signed=",!!deviceIdentity);
  } finally {
    clearTimeout(timer);
    await client.stopAndWait({ timeoutMs: 2000 });
  }
}
