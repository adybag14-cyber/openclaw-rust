// Runs the upstream client against *only* the ephemeral loopback test server.
// Use the ignored Rust test to launch this harness. No real device credentials.
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { pathToFileURL } from "node:url";
import { readFileSync } from "node:fs";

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
let billedSession;
let localAdmission;
for (const [deviceIdentity, scope] of [
  [null, "operator.read"], [identity, "operator.read"], [identity, "operator.write"],
  [identity,"operator.admin"],
]) {
  const { promise, resolve, reject } = Promise.withResolvers();
  const turn = Promise.withResolvers();
  const observed = Promise.withResolvers();
  const feed = Promise.withResolvers();
  const watching = Promise.withResolvers();
  const changed = Promise.withResolvers();
  const forkNotice = Promise.withResolvers();
  const reacted = Promise.withResolvers();
  const taskNotice = Promise.withResolvers();
  const followUp = Promise.withResolvers();
  const goalStart = Promise.withResolvers();
  const goalResume = Promise.withResolvers();
  const boardUpdated = Promise.withResolvers();
  const cardUpdated = Promise.withResolvers();
  const cardCleared = Promise.withResolvers();
  const paletteEdit = Promise.withResolvers();
  const proposed = Promise.withResolvers();
  const client = new GatewayClient({
    onEvent(event) {
      if(event.event==="session.observer") observed.resolve(event.payload);
      if(event.event==="chat" && event.payload?.runId?.startsWith("task-suggestion:")) followUp.resolve(event.payload);
      if(event.event==="chat" && event.payload?.runId==="sdk-goal") goalStart.resolve(event.payload);
      if(event.event==="chat" && event.payload?.runId==="sdk-resume") goalResume.resolve(event.payload);
      if(event.event==="task.suggestion" && event.payload?.action==="created") taskNotice.resolve(event.payload);
      if (event.event === "board.changed") boardUpdated.resolve(event.payload);
      if (event.event === "progressCard.changed") {
        (event.payload.revision === null ? cardCleared : cardUpdated).resolve(event.payload);
      }
      if(event.event==="users.prefs.changed" && event.payload?.keys?.includes("ui.themeDefinition.sdk-night")) paletteEdit.resolve(event.payload);
      if (event.event === "presence" && event.payload?.presence?.some(row=>row.watchedSessions?.includes("agent:main:main"))) {
        watching.resolve(event);
      }
      if(event.event==="session.reaction" && event.payload?.action==="added") reacted.resolve(event.payload);
      if(event.event==="session.suggestion" && event.payload?.action==="added") proposed.resolve(event.payload);
      if (event.event === "session.message" && event.payload?.messageId === "sdk-turn:assistant") feed.resolve(event.payload);
      if (event.event === "sessions.changed" && event.payload?.reason === "new") changed.resolve(event.payload);
      if (event.event === "sessions.changed" && event.payload?.reason === "fork") forkNotice.resolve(event.payload);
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
    // Emit just the method names, never credentials, keys or the full hello.
    const snapshotPin = /([a-f0-9]{40})-client\.mjs$/u.exec(input)?.[1];
    if(snapshotPin) console.log("operator-catalog-fixture:"+JSON.stringify({
      pin:snapshotPin,scope,signed:!!deviceIdentity,methods:hello.features.methods,
    }));
    // Retired names are upstream compatibility replies, not actions. Exercise
    // the real server through the same operator used for the whole test.
    const old = hello.features.methods.filter(m => /^skills\.(?:proposals|curator)\./u.test(m));
    const replies = [];
    assert.equal(old.length,scope === "operator.admin" ? 17 : 5);
    if (scope !== "operator.admin") {
      await assert.rejects(client.request("skills.curator.pin",{}),/scope/i);
    }
    for (const method of old) {
      await assert.rejects(client.request(method,{}), error => {
        assert.equal(error.code,"INVALID_REQUEST");
        assert.match(error.message,/retired.+skills\.workshop/u);
        assert.equal(error.details,undefined);
        assert.equal(error.retryable,false);
        replies.push({method,code:error.code,message:error.message});
        return true;
      });
    }
    if(snapshotPin) console.log("retired-skills-fixture:"+JSON.stringify({
      pin:snapshotPin,scope,signed:!!deviceIdentity,replies,
    }));
    // Read and simulation only here. A Rust temporary-store test covers
    // applying an import and resetting the derived index without altering chat.
    // No globally readable audit feed. A signed client may read the
    // metadata projections of its own local connection only.
    const inspectRoute = "audit.run.inspect";
    assert.equal(hello.features.methods.includes(inspectRoute), !!deviceIdentity);
    const selector = { runId: "local-" + "0".repeat(64) };
    if (deviceIdentity) {
      const empty = await client.request(inspectRoute, selector);
      assert.equal(empty.run.status, "unknown");
      assert.deepEqual(empty.decisionDisplays, []);
      assert.deepEqual(empty.coverage.missingEvidence, ["run.record", "identity.context"]);
      assert(!Object.hasOwn(empty.run, "executionId"));
      for (const malformed of [{}, {...selector,includeText:true}, {...selector,decisionLimit:0}]) {
        await assert.rejects(client.request(inspectRoute, malformed));
      }
      if (scope === "operator.admin") {
        assert(localAdmission);
        const prior = await client.request(inspectRoute, { runId: localAdmission.runId });
        assert.equal(prior.run.status, "unknown");
        assert.deepEqual(prior.decisionDisplays, []);
        const byExecution = await client.request(inspectRoute, { executionId: localAdmission.executionId });
        assert.equal(byExecution.run.status, "unknown");
        assert(!Object.hasOwn(byExecution.run, "runId"));
        console.log("GatewayClient v4: private admission hidden across same-device reconnect OK");
      }
    } else {
      await assert.rejects(client.request(inspectRoute, selector));
    }
    for (const route of ["audit.list","audit.activity.list"]) {
      assert.equal(hello.features.methods.includes(route),!!deviceIdentity);
      if (deviceIdentity) {
        assert.deepEqual(await client.request(route,{kind:"agent_run",limit:1}),{events:[]});
        await assert.rejects(client.request(route,{agentId:"other"}));
        await assert.rejects(client.request(route,{includeText:true}));
        await assert.rejects(client.request(route,{cursor:"0"}));
      } else {
        await assert.rejects(client.request(route,{}));
      }
    }
    console.log("GatewayClient v4: local audit admission and private boundaries OK");
    const usageAdmin=!!deviceIdentity&&scope==="operator.admin";
    assert.equal(hello.features.methods.includes("update.status"),usageAdmin);
    if(usageAdmin){
      const blank={sentinel:null,updateAvailable:null};
      assert.deepEqual(await client.request("update.status",{}),blank);
      assert.deepEqual(await client.request("update.status",{refreshCheckout:false}),blank);
      await assert.rejects(client.request("update.status",{refreshCheckout:true}));
      await assert.rejects(client.request("update.status",{unknown:true}));
      console.log("GatewayClient v4: signed administrator local cached update status OK");
    }else{
      await assert.rejects(client.request("update.status",{}));
    }
    // The ordinary gateway must not expose even a blank archive.
    for (const op of ["transcripts.list","transcripts.get","transcripts.export","transcripts.status"]) {
      assert(!hello.features.methods.includes(op));
    }
    await assert.rejects(client.request("transcripts.list",{}));
    await assert.rejects(client.request("transcripts.status",{}));
    const storageRoute="sessions.storage.status";
    assert(!hello.features.methods.includes("sessions.storage.run"));
    assert.equal(hello.features.methods.includes(storageRoute),usageAdmin);
    if (usageAdmin) {
      await assert.rejects(client.request(storageRoute,{agentId:"main"}));
      const counts=await client.request(storageRoute,{});
      assert.deepEqual(counts.maintenance,{running:false,lastStartedAt:null,lastCompletedAt:null,
        lastError:null,archivedTranscripts:0,externalizedTranscripts:0});
      assert.equal(counts.agents.length,1);
      const {hotTranscripts}=counts.agents[0];
      assert(Number.isSafeInteger(hotTranscripts)&&hotTranscripts>0);
      assert.deepEqual(counts.agents[0],{agentId:"main",storePath:"memory://session-registry",
        hotTranscripts,coldTranscripts:0,databaseBytes:0,walBytes:0,archiveBytes:0,embeddedArchiveBytes:0});
      assert.deepEqual(await client.request(storageRoute,{}),counts);
      console.log("GatewayClient v4: signed administrator session storage census OK");
    } else {
      await assert.rejects(client.request(storageRoute,{}));
      if(deviceIdentity) console.log("GatewayClient v4: denied session storage census",scope);
    }
    for(const method of ["toolUsage.status","toolUsage.import","toolUsage.reset"]){
      assert.equal(hello.features.methods.includes(method),usageAdmin);
    }
    if(usageAdmin){
      await assert.rejects(client.request("toolUsage.import",{dryRun:true,sinceDays:0}));
      await assert.rejects(client.request("toolUsage.status",{agentId:"unknown"}));
      const prior=await client.request("toolUsage.status",{limit:1});
      const simulation=await client.request("toolUsage.import",{dryRun:true,sinceDays:1});
      assert.equal(simulation.applied,false);
      assert.equal(simulation.lastImportAt,prior.lastImportAt);
      const after=await client.request("toolUsage.status",{});
      assert.equal(after.lastImportAt,prior.lastImportAt);
      assert.equal(after.rowCount,prior.rowCount);
      assert.equal(after.enabled,false);
      assert.equal(after.halfLifeDays,14);
      assert.equal(after.retentionDays,90);
      console.log("GatewayClient v4: signed administrator offline usage simulation OK");
    }else{
      await assert.rejects(client.request("toolUsage.status",{}));
      await assert.rejects(client.request("toolUsage.import",{dryRun:true}));
    }
    const hover="controlUi.sessionPreview";
    assert.equal(hello.features.methods.includes(hover),!!deviceIdentity);
    if (deviceIdentity) {
      for (const params of [{},{sessionKey:" "},{sessionKey:"main",secret:"x"}]) {
        await assert.rejects(client.request(hover,params));
      }
      for (const key of ["agent:another:main","agent:main:cron:missing","unrecognized"]) {
        assert.deepEqual(await client.request(hover,{sessionKey:key}),{status:"unavailable"});
      }
      console.log("GatewayClient v4: signed direct-session hover boundary OK");
    } else {
      await assert.rejects(client.request(hover,{sessionKey:"main"}));
    }
    const choosePersona = "tts.setPersona";
    const writableSpeech = !!deviceIdentity && ["operator.write", "operator.admin"].includes(scope);
    assert.equal(hello.features.methods.includes(choosePersona), writableSpeech);
    if (writableSpeech) {
      await assert.rejects(client.request(choosePersona, { persona: "missing" }));
      await assert.rejects(client.request(choosePersona, { persona: "off", extra: 1 }));
      assert.deepEqual(await client.request(choosePersona, { persona: "  OFF  " }), { persona: null });
      console.log("GatewayClient v4: signed writer local voice preference clear OK");
    } else {
      await assert.rejects(client.request(choosePersona, { persona: null }));
    }
    const observe = "sessions.observer.visibility";
    assert.equal(hello.features.methods.includes(observe), !!deviceIdentity);
    assert.equal(hello.features.events.includes("session.observer"), !!deviceIdentity);
    if (deviceIdentity) {
      for (const p of [{},{visible:"true"},{visible:0},{visible:null},{visible:true,key:"main"}]) {
        await assert.rejects(client.request(observe,p));
      }
      assert.deepEqual(await client.request(observe,{visible:false}),{ok:true});
    } else {
      await assert.rejects(client.request(observe,{visible:true}));
    }
    const allowBoard = !!deviceIdentity && ["operator.admin","operator.write"].includes(scope);
    assert.equal(hello.features.methods.includes("board.get"), !!deviceIdentity);
    assert.equal(hello.features.methods.includes("board.update"), allowBoard);
    assert.equal(hello.features.events.includes("board.changed"), !!deviceIdentity);
    assert(!hello.features.methods.includes("board.widget.put"));
    if (!allowBoard) await assert.rejects(client.request("board.update",{sessionKey:"main",ops:[]}));
    if (!deviceIdentity) await assert.rejects(client.request("board.get",{sessionKey:"main"}));
    const personas = "tts.personas";
    assert.equal(hello.features.methods.includes(personas), !!deviceIdentity);
    if (deviceIdentity) {
      assert.deepEqual(await client.request(personas, {}), {active:null, personas:[]});
      await assert.rejects(client.request(personas, {provider:"invalid"}));
      console.log("GatewayClient v4: read-only speech persona catalog OK");
    } else {
      await assert.rejects(client.request(personas, {}));
    }
    // Exercise every signed identity before the administrator's early exit.
    if (deviceIdentity) {
      assert(hello.features.methods.includes("users.setAvatar"));
      const { profile } = await client.request("users.self", {});
      const icon = {
        profileId: profile.id,
        avatarBase64: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=",
        mime: "image/png",
      };
      if (scope !== "operator.read") {
        assert.equal(profile.avatarMime, icon.mime);
        assert.equal(profile.hasAvatar, true);
      }
      const applied = await client.request("users.setAvatar", icon);
      assert.equal(applied.avatarRevision, "431ced6916a2a21a156e38701afe55bbd7f88969fbbfc56d7fe099d47f265460-png");
      assert.equal(applied.profile.id, profile.id);
      assert.equal(applied.profile.avatarMime, icon.mime);
      assert.equal(applied.profile.hasAvatar, true);
      assert(!JSON.stringify(applied).includes(icon.avatarBase64));
      assert.deepEqual(await client.request("users.setAvatar", icon), applied);
      await assert.rejects(client.request("users.setAvatar", { ...icon, avatarBase64: "invalid" }));
      const other = profile.id === "0".repeat(64) ? "1".repeat(64) : "0".repeat(64);
      await assert.rejects(client.request("users.setAvatar", { ...icon, profileId: other }));
      assert.equal((await client.request("users.self", {})).profile.avatarMime, icon.mime);
      console.log("GatewayClient v4: own-profile PNG revision, identity and replay OK", scope);
    }
    const storageInventory = "storage.locations.list";
    assert.equal(hello.features.methods.includes(storageInventory),!!deviceIdentity);
    if(deviceIdentity) {
      // The loopback client fixture starts with the empty in-memory store.
      assert.deepEqual(await client.request(storageInventory,{}),{locations:[]});
      await assert.rejects(client.request(storageInventory,{probe:true}));
      assert(!hello.features.methods.includes("storage.locations.probe"));
      console.log("GatewayClient v4: signed metadata-only storage inventory OK");
    } else {
      await assert.rejects(client.request(storageInventory,{}));
    }
    assert(hello.features.methods.includes("commands.list"));
    const textCatalog=await client.request("commands.list",{scope:"text",includeArgs:true});
    assert.deepEqual(textCatalog.commands.map(c=>c.name),["stop"]);
    const [stopCommand]=textCatalog.commands;
    assert.equal(stopCommand.scope,"text");
    assert.deepEqual(stopCommand.textAliases,["/stop"]);
    assert.deepEqual(await client.request("commands.list",{scope:"native"}),{commands:[]});
    await assert.rejects(client.request("commands.list",{projectId:"no-project"}));
    await assert.rejects(client.request("commands.list",{agentId:"another"}));
    const stopText={sessionKey:"main",message:stopCommand.textAliases[0],idempotencyKey:"local-stop-discovery"};
    if (scope==="operator.read") {
      await assert.rejects(client.request("chat.send",stopText),/scope/i);
    }
    if (scope==="operator.write") {
      assert.deepEqual(await client.request("chat.send",stopText),{ok:true,aborted:false,runIds:[]});
      console.log("GatewayClient v4: command catalog and idle /stop without provider dispatch OK");
    }
    assert(hello.features.methods.includes("health"));
    if (["win32","linux"].includes(process.platform)) {
      assert(hello.features.methods.includes("system.info"));
      const stats = await client.request("system.info",{});
      for (const name of ["machineName","hostname","release","nodeVersion"]) {
        assert.equal(stats[name],"");
      }
      for (const name of ["lanAddress","port","diskPath","disks","processInstanceId","cpuModel"]) {
        assert(!Object.hasOwn(stats,name));
      }
      assert(stats.pid>0 && stats.cpuCount>0 && stats.uptimeMs>=0);
      assert(stats.memoryTotalBytes>0 && stats.memoryFreeBytes>=0 && stats.memoryFreeBytes<=stats.memoryTotalBytes);
      await assert.rejects(client.request("system.info",{details:true}),/invalid/i);
    }
    for (const method of ["sessions.usage","sessions.usage.timeseries","sessions.usage.logs"]) {
      assert(!hello.features.methods.includes(method));
      if (scope !== "operator.admin") await assert.rejects(client.request(method,{key:"main"}),/scope/i);
    }
    if(scope==="operator.read"){
      assert(!hello.features.methods.includes("progressCard.put"));
      assert.equal(hello.features.methods.includes("progressCard.get"), !!deviceIdentity);
      await assert.rejects(client.request("progressCard.put",{sessionKey:"main",markdown:"blocked"}), /scope/i);
      assert(!hello.features.methods.includes("sessions.goal.update"));
      assert(!hello.features.methods.includes("sessions.goal.clear"));
      await assert.rejects(client.request("sessions.goal.clear",{sessionKey:"main"}),/scope/i);
    }
    if (scope === "operator.admin") {
      const {key,sessionId}=billedSession;
      assert.deepEqual(await client.request("commands.list",{sessionKey:key,scope:"both"}),textCatalog);
      assert(hello.features.methods.includes("sessions.files.preview"));
      const csp="default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'none'; "+
        "font-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";
      const html='<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="'+
        csp+'"></head><body><p>SDK document</p></body></html>';
      const file={sessionKey:key,path:"USER.md"};
      await client.request("agents.files.set",{agentId:"main",name:file.path,content:html});
      const loaded=await client.request("sessions.files.get",file);
      assert.equal(loaded.file.content,html);
      const preview=payload=>client.request("sessions.files.preview",{...file,html:payload,allowScripts:false});
      assert.deepEqual(await preview(html),{status:"ready",omitted:0,html});
      const documentEdit={...file,content:"Plain text",expectedHash:loaded.file.hash,expectedSource:loaded.source};
      await client.request("sessions.files.set",documentEdit);
      const browse = search => client.request("sessions.files.list", {sessionKey:key,search});
      const matches = await browse(" UsER.mD ");
      assert.equal(matches.browser.search,"UsER.mD");
      assert.deepEqual(matches.browser.entries.map(e=>[e.path,e.sessionKind]),[["USER.md","modified"]]);
      assert(!Object.hasOwn(matches.browser,"truncated"));
      const noMatch = await browse("missing.txt");
      assert.deepEqual(noMatch.browser.entries,[]);
      assert.deepEqual(noMatch.files,matches.files);
      assert(noMatch.files.some(f=>f.path==="USER.md" && f.kind==="modified"));
      assert(noMatch.files.every(f=>!("content" in f)));
      console.log("GatewayClient v4: separate session activity and file browser search OK");
      await assert.rejects(preview(html));
      await assert.rejects(client.request("sessions.files.set",documentEdit));
      assert.deepEqual(await preview(documentEdit.content),{status:"unsupported",omitted:0,html:""});
      console.log("GatewayClient v4: authored preview, source compare-and-swap and stale read denial OK");
      const usage=await client.request("sessions.usage",{key,agentId:"main",range:"all"});
      assert.equal(usage.sessions[0].sessionId,sessionId);
      assert.equal(usage.sessions[0].scope,"instance");
      // This is a local mock chat, not a measured direct provider response.
      assert.equal(usage.totals.totalTokens,0);
      const report=await client.request("sessions.usage",{
        agentId:"main",range:"all",projection:"overview",selectedSessions:[key],
        query:"key:"+key,limit:1,
      });
      assert.equal(report.overview.limit,50);
      assert.equal(report.overview.selectedSessionCount,1);
      assert.equal(report.overview.selectedUsageComplete,true);
      assert.deepEqual(report.overview.selectedRows.map(row=>row.sessionId),[sessionId]);
      assert.equal(report.aggregates.messages.total,2);
      assert.equal(report.aggregates.messages.user,1);
      assert.equal(report.aggregates.messages.assistant,1);
      assert.equal(report.overview.hourlyMessages.reduce((a,b)=>a+b,0),2);
      assert.equal(report.overview.hasTimelineData,false);
      assert.equal(report.coverage.errorCountsAvailable,false);
      await assert.rejects(client.request("sessions.usage",{key,agentScope:"all"}),/unsupported/i);
      const series=await client.request("sessions.usage.timeseries",{key,agentId:"main"});
      assert.equal(series.sessionId,sessionId);
      assert.deepEqual(series.points,[]);
      await assert.rejects(client.request("sessions.usage.timeseries",{key,agentId:"other"}),/not found/i);
      assert(!JSON.stringify([usage,report,series]).includes("SDK loopback response"));
      const previews=await client.request("sessions.usage.logs",{key,agentId:"main"});
      assert.deepEqual(previews.logs.map(({timestamp,...turn}) => {
        assert(Number.isSafeInteger(timestamp));
        return turn;
      }),[{role:"user",content:"SDK loopback question"},{role:"assistant",content:"SDK loopback response"}]);
      const tail=await client.request("sessions.usage.logs",{key,limit:1});
      assert.deepEqual(tail.logs,[previews.logs.at(-1)]);
      await assert.rejects(client.request("sessions.usage.logs",{key,agentId:"other"}),/not found/i);
      assert(hello.features.methods.includes("taskSuggestions.accept"));
      const fill=await client.request("taskSuggestions.create",{
        title:"Follow up",prompt:"Follow up once",tldr:"loopback",
        cwd:process.platform==="win32"?"C:\\sandbox":"/sandbox",sessionKey:key,
      });
      const pick={taskId:fill.taskId,mode:"session"};
      await assert.rejects(client.request("taskSuggestions.accept",{taskId:fill.taskId}));
      const replies=await Promise.all([client.request("taskSuggestions.accept",pick),client.request("taskSuggestions.accept",pick)]);
      for(const reply of replies) assert.deepEqual(reply,{taskId:fill.taskId,key});
      const answer=await Promise.race([followUp.promise,new Promise((_,fail)=>setTimeout(()=>fail(new Error("task reply missing")),3000).unref())]);
      assert.equal(answer.state,"final");
      assert.equal(answer.runId,"task-suggestion:"+fill.taskId);
      assert.equal(answer.message.content,"Accepted task outcome");
      const after=await client.request("sessions.usage.logs",{key,agentId:"main"});
      assert.deepEqual(after.logs.map(turn=>turn.content),["SDK loopback question","SDK loopback response","Follow up once","Accepted task outcome"]);
      console.log("GatewayClient v4: admin usage, one admitted turn for two task accepts OK");
      for(const method of ["sessions.goal.update","sessions.goal.clear"]){
        assert(hello.features.methods.includes(method));
      }
      const describeGoal=async()=> (await client.request("sessions.describe",{key})).session;
      const binding={sessionKey:key,sessionId:(await describeGoal()).sessionId};
      const initial={...binding,message:"Check a specific condition",idempotencyKey:"sdk-goal",intent:{
        kind:"session-goal-start",version:1,issuedAtMs:Date.now()
      }};
      const start=await client.request("chat.send",initial);
      assert.equal(start.status,"started");
      const waitGoal=promise=>Promise.race([promise,new Promise((_,fail)=>setTimeout(()=>fail(new Error("goal reply missing")),3000).unref())]);
      assert.equal((await waitGoal(goalStart.promise)).message.content,"Initial goal answer");
      const goal=(await describeGoal()).goal;
      assert.equal(goal.id,createHash("sha256").update("openclaw.session-goal-start\0"+binding.sessionId+"\0sdk-goal").digest("hex").slice(0,32).replace(/^(.{8})(.{4})(.{4})(.{4})(.{12})$/u,"$1-$2-$3-$4-$5"));
      assert.equal(goal.objective,initial.message);
      assert.equal(goal.status,"active");
      const mutation=(operationId)=>({...binding,goalId:goal.id,operationId,issuedAtMs:Date.now()});
      const pause={...mutation("sdk-pause"),action:"pause"};
      const edit={...mutation("sdk-edit"),action:"edit",objective:"Inspect one case"};
      const update=request=>client.request("sessions.goal.update",request);
      assert.equal((await update(pause)).goal.status,"paused");
      assert.equal((await update(edit)).goal.objective,edit.objective);
      await assert.rejects(update({...edit,objective:"conflict"}));
      const resume={...mutation("sdk-resume"),action:"resume",note:"Only this case"};
      const launched=await Promise.all([update(resume),update(resume)]);
      assert.equal(launched.filter(result=>result.replayed===true).length,1);
      for(const item of launched) assert.equal(item.runId,"sdk-resume");
      assert.equal((await waitGoal(goalResume.promise)).message.content,"Resumed once");
      const complete=await update({...mutation("sdk-complete"),action:"complete"});
      assert.equal(complete.goal.status,"complete");
      const clear=mutation("sdk-clear");
      assert.equal((await client.request("sessions.goal.clear",clear)).status,"cleared");
      assert.equal((await client.request("sessions.goal.clear",clear)).replayed,true);
      assert.equal((await describeGoal()).goal,undefined);
      await assert.rejects(client.request("chat.send",initial));
      console.log("GatewayClient v4: goal start, pause, edit, exactly one concurrent resume, complete, clear and stale replay denial OK");
      assert(hello.features.methods.includes("progressCard.get"));
      assert(hello.features.methods.includes("progressCard.put"));
      assert(!hello.features.methods.includes("progressCard.refresh"));
      assert(hello.features.events.includes("progressCard.changed"));
      const cardScope = { sessionKey: key };
      const writeTabs = ops => client.request("board.update", { ...cardScope, ops });
      const empty = await client.request("board.get",cardScope);
      assert.deepEqual(empty,{sessionKey:key,revision:0,tabs:[],widgets:[]});
      const firstTab = {kind:"tab_create",tabId:"details",title:"Details"};
      const secondTab = {kind:"tab_create",tabId:"map",title:"Map",chatDock:"left"};
      const fresh = await writeTabs([firstTab, secondTab, {kind:"tabs_reorder", tabIds:["map","details"]}]);
      assert.deepEqual(fresh,{sessionKey:key,revision:1,widgets:[],tabs:[
        {tabId:"map",title:"Map",chatDock:"left",position:0},
        {tabId:"details",title:"Details",chatDock:"right",position:1}
      ]});
      assert.deepEqual(await waitGoal(boardUpdated.promise),{sessionKey:key,revision:1});
      await assert.rejects(writeTabs([{kind:"tab_delete",tabId:"map"}, firstTab]));
      await assert.rejects(writeTabs([{kind:"widget_move",name:"x",tabId:"map"}]));
      assert.deepEqual(await writeTabs([]),fresh);
      assert.deepEqual(await client.request("board.get",cardScope),fresh);
      console.log("GatewayClient v4: signed tab edits, revision notice and atomic rollback OK");
      const writeCard = input => client.request("progressCard.put",{...cardScope,...input});
      const plan = [{ step: "Verify the receipt", status: "in_progress" }];
      const {card} = await writeCard({markdown:"Follow\u200b-up",plan});
      assert.equal(card.markdown,"Follow-up");
      assert.deepEqual(card.steps,plan);
      assert.deepEqual(await waitGoal(cardUpdated.promise), {sessionKey:key,revision:card.revision});
      assert.deepEqual((await client.request("progressCard.get",cardScope)).card, card);
      const changedCard = (await writeCard({markdown:"Final check"})).card;
      assert.equal(changedCard.revision,card.revision+1);
      assert(!Object.hasOwn(changedCard,"steps"));
      assert.deepEqual((await writeCard({expectedRevision:card.revision})).card,changedCard);
      assert.equal((await writeCard({expectedRevision:changedCard.revision})).card,null);
      assert.deepEqual(await waitGoal(cardCleared.promise),{sessionKey:key,revision:null});
      console.log("GatewayClient v4: progress replacement, private revision event and conditional clear OK");
      // Reset only a dedicated synthetic key in this ephemeral test server.
      const resetKey="agent:main:session:card-round-trip";
      const resetCard=async()=>{
        const result=await client.request("sessions.reset",{key:resetKey});
        assert.equal(result.key,resetKey);
        assert.equal(result.reset,true);
      };
      const replaceCard=async(input)=>(
        await client.request("progressCard.put",{sessionKey:resetKey,...input})
      ).card;
      await resetCard();
      const initialCard=await replaceCard({markdown:"First"});
      assert.equal(initialCard.revision,1);
      assert.equal(await replaceCard({expectedRevision:1}),null);
      await resetCard();
      await resetCard();
      assert.deepEqual(await client.request("progressCard.get",{sessionKey:resetKey}),{card:null});
      const replacement=await replaceCard({markdown:"Replacement"});
      assert.equal(replacement.revision,5);
      for(const expectedRevision of [1,2,3,4]){
        assert.deepEqual(await replaceCard({expectedRevision}),replacement);
      }
      assert.deepEqual(await client.request("progressCard.get",{sessionKey:resetKey}),{card:replacement});
      assert.equal(await replaceCard({expectedRevision:5}),null);
      console.log("GatewayClient v4: reset of cleared card, stale guards and replacement revision OK");
      continue;
    }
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
    assert.equal(hello.features.methods.includes("sessions.viewers.set"),!!deviceIdentity);
    const viewers = sessionKeys=>client.request("sessions.viewers.set",{sessionKeys});
    if (!deviceIdentity) {
      await assert.rejects(viewers(["main"]),/signed/i);
    } else {
      const before = await viewers(["session:sample","main","agent:main:main"]);
      assert.deepEqual(before.sessionKeys,["agent:main:main","agent:main:session:sample"]);
      const notice = await Promise.race([watching.promise,
        new Promise((_,fail)=>setTimeout(()=>fail(new Error("missing personal viewer snapshot")),2500).unref())]);
      assert.deepEqual(notice.payload.presence[0].watchedSessions,before.sessionKeys);
      assert(notice.stateVersion.presence > 0);
      await assert.rejects(viewers(["agent:other:main"]),/invalid/i);
      const rows=await client.request("system-presence",{});
      assert.deepEqual(rows.find(row=>row.watchedSessions).watchedSessions,before.sessionKeys);
      assert.deepEqual((await viewers([])).sessionKeys,[]);
      assert(!(await client.request("system-presence",{})).some(row=>row.watchedSessions));
    }
    assert.equal(hello.features.methods.includes("users.self"),!!deviceIdentity);
    assert.equal(hello.features.methods.includes("skills.library.list"),!!deviceIdentity);
    for(const name of ["skills.search","skills.categories","skills.detail","skills.skillCard","skills.files.get"]){
      assert.equal(hello.features.methods.includes(name),!!deviceIdentity,name);
    }
    if(!deviceIdentity) await assert.rejects(client.request("skills.search",{}),/signed/i);
    assert.equal(hello.features.methods.includes("skills.library.save"),!!deviceIdentity && scope==="operator.write");
    const upload = args => client.request("skills.library.upload",args);
    assert.equal(hello.features.methods.includes("skills.library.upload"),!!deviceIdentity && scope==="operator.write");
    if (scope !== "operator.write") {
      await assert.rejects(upload({action:"begin"}),/operator.write/i);
    } else {
      const zip = Buffer.from(readFileSync(new URL("../../tests/parity/field-notes.zip.base64",import.meta.url),"utf8").trim(),"base64");
      const sha256 = createHash("sha256").update(zip).digest("hex");
      const {uploadId,maxChunkBytes,offset} = await upload({action:"begin",slug:"field-notes",sizeBytes:zip.length,sha256});
      assert.equal(offset,0);
      assert.equal(maxChunkBytes,262144);
      const chunk=(offset,buf)=>upload({action:"chunk",uploadId,offset,data:buf.toString("base64")});
      assert.equal((await chunk(0,zip.subarray(0,77))).offset,77);
      await assert.rejects(chunk(0,zip),/offset/i);
      await assert.rejects(upload({action:"commit",uploadId}),/incomplete/i);
      assert.equal((await chunk(77,zip.subarray(77))).offset,zip.length);
      const receipt = await upload({action:"commit",uploadId});
      assert.equal(receipt.state,"published");
      assert.equal(receipt.target,"personal");
      assert.equal(receipt.entry.shared,false);
      const replay = await upload({action:"commit",uploadId});
      assert.equal(replay.state,"unchanged");
      assert.deepEqual(replay.entry,receipt.entry);
      const {skillId,revision}=receipt.entry;
      const imported = await client.request("skills.library.read",{skillId,revision});
      assert.equal(imported.files[0].path,"references/guide.txt");
      assert.equal(imported.files[0].content,"A small reference.\n");
      assert.equal(imported.files[0].executable,false);
      await client.request("skills.library.mutate",{skillId,action:"remove",expectedRevision:revision});
    }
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
        const personal=await client.request("skills.categories",{});
        assert.deepEqual(personal.categories.map(c=>c.slug),["personal"]);
        const results=await client.request("skills.search",{category:"personal",query:"sdk"});
        assert.equal(results.results.length,1);
        assert.equal(results.results[0].official,false);
        const ref="personal:"+skillId+"@"+revision;
        assert.equal(results.results[0].installRef,ref);
        const described=await client.request("skills.detail",{slug:ref,version:revision});
        assert.equal(described.skill.slug,skill.slug);
        assert.equal(described.security.status,"unavailable");
        assert.equal(described.card.status,"unavailable");
        const path=ref+"/SKILL.md";
        const reviewed=await client.request("skills.files.get",{path});
        assert.deepEqual(reviewed,{name:skill.slug,path,content:skill.content});
        const deleted=await client.request("skills.library.mutate",{skillId,expectedRevision:revision,action:"remove"});
        assert.equal(deleted.state,"removed");
        await assert.rejects(client.request("skills.files.get",{path}));
        assert.deepEqual((await client.request("skills.search",{})).results,[]);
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
      assert(hello.features.events.includes("users.prefs.changed"));
      assert(hello.features.methods.includes("users.background.get"));
      const art = {source:{kind:"theme"},presentation:"full-bleed",
        showOnNewSession:true,showInSessions:false,visibility:0.75};
      const changeArt = {entries:{"ui.background":art},expectedEntries:{"ui.background":null}};
      const currentArt = () => client.request("users.background.get",{});
      assert.deepEqual(await currentArt(),{status:"ok",asset:null,preference:scope==="operator.admin"?art:null});
      await assert.rejects(client.request("users.background.get",{profileId:profile.id}));
      if(scope==="operator.read"){
        await assert.rejects(client.request("users.prefs.set",changeArt),/operator.write/i);
      } else if (scope==="operator.write"){
        assert.equal((await client.request("users.prefs.set",changeArt)).status,"ok");
        assert.equal((await client.request("users.prefs.set",changeArt)).status,"conflict");
        await assert.rejects(client.request("users.prefs.set",{entries:{"ui.background":{
          ...art,source:{kind:"custom",assetId:"unknown"},
        }}}));
        assert.deepEqual(await currentArt(),{status:"ok",asset:null,preference:art});
        console.log("GatewayClient v4: theme background read, CAS, and unavailable asset rejection OK");
      }
      const listing=await client.request("themes.list",{});
      assert(listing.themes.some(t=>t.id==="knot" && t.source==="builtin"));
      assert.equal(listing.current.id,"claw");
      if(scope==="operator.write"){
        const palette=Object.fromEntries(["background","foreground","card","card-foreground","popover","popover-foreground",
          "primary","primary-foreground","secondary","secondary-foreground","muted","muted-foreground","accent",
          "accent-foreground","destructive","destructive-foreground","border","input","ring"].map(k=>[k,"#405060"]));
        const sample={id:"sdk-night",apply:true,mode:"dark",definition:{name:"SDK",description:"A test only",dark:palette}};
        const imported=await client.request("themes.import",sample);
        assert.equal(imported.current.id,"user/sdk-night");
        const event=await Promise.race([paletteEdit.promise,new Promise((_,fail)=>setTimeout(()=>fail(new Error("no private palette notice")),1500).unref())]);
        assert.equal(event.profileId,profile.id);
        assert.deepEqual(event.keys,["ui.theme","ui.themeDefinition.sdk-night","ui.themeMode"]);
        assert.deepEqual((await client.request("themes.get",{id:"user/sdk-night"})).definition,sample.definition);
        await assert.rejects(client.request("themes.set",{mode:"light"}));
        const applied=await client.request("themes.set",{id:null,mode:null,appearance:{accent:"#B8AB03"}});
        assert.equal(applied.current.id,"claw");
        assert.equal((await client.request("users.prefs.get",{keys:["ui.accent"]})).entries["ui.accent"],"#b8ab03");
      }else{
        await assert.rejects(client.request("themes.set",{id:"knot"}),/operator.write/i);
        await assert.rejects(client.request("users.prefs.set",{entries:{"ui.theme":"knot"}}),/operator.write/i);
      }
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
      assert(!hello.features.events.includes("task.suggestion"));
      await assert.rejects(client.request("taskSuggestions.list",{}));
      assert(!hello.features.events.includes("users.prefs.changed"));
      assert(!hello.features.methods.includes("users.setAvatar"));
      await assert.rejects(client.request("users.setAvatar",{}));
      assert(!hello.features.methods.includes("users.background.get"));
      await assert.rejects(client.request("users.background.get",{}));
      await assert.rejects(client.request("themes.list",{}));
      await assert.rejects(client.request("users.self",{}),/signed/i);
    }
    assert(!hello.features.methods.includes("sessions.get")); // core but hidden
    assert(hello.features.methods.includes("sessions.describe"));
    assert(hello.features.methods.includes("sessions.search"));
    assert(hello.features.methods.includes("sessions.branches.list"));
    const unopened = {sessionKey:"agent:main:session:unopened-menu"};
    assert.deepEqual(await client.request("sessions.branches.list",unopened),{branches:[]});
    await assert.rejects(client.request("sessions.branches.list",{...unopened,agentId:"other"}));
    await assert.rejects(client.request("sessions.branches.list",{...unopened,entryId:"not-for-list"}));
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
    assert(hello.features.methods.includes("cron.history"));
    await assert.rejects(client.request("cron.history",{id:"missing",runId:"not-bound"}),/unavailable/i);
    await assert.rejects(client.request("cron.history",{id:"missing",runId:"not-bound",sessionKey:"main"}));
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
    {
      const info="session.discussion.info",open="session.discussion.open";
      const target={sessionKey:"agent:main:session:not-created",agentId:"main"};
      const canOpen=!!deviceIdentity && scope==="operator.write";
      assert.equal(hello.features.methods.includes(info),!!deviceIdentity);
      assert.equal(hello.features.methods.includes(open),canOpen);
      if(!deviceIdentity) {
        await assert.rejects(client.request(info,target),/signed/i);
      } else {
        assert.deepEqual(await client.request(info,target),{state:"none"});
        await assert.rejects(client.request(info,{...target,agentId:"other"}));
        await assert.rejects(client.request(info,{...target,actor:"owner"}));
      }
      if(!canOpen) {
        await assert.rejects(client.request(open,target));
      } else {
        assert.deepEqual(await client.request(open,target),{state:"none"});
        await assert.rejects(client.request(open,{...target,agentId:null}));
        await assert.rejects(client.request(open,{sessionKey:"agent:other:main"}));
        assert.deepEqual(await client.request(info,target),{state:"none"});
        console.log("GatewayClient v4: signed unavailable discussion target without provider OK");
      }
    }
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
      assert(!hello.features.methods.includes("sessions.catalog.archive"));
      await assert.rejects(client.request("sessions.catalog.archive",{}),/scope/i);
      await assert.rejects(client.request("cron.scratch.set", { id:"test", content:null }), /scope/i);
      await assert.rejects(client.request("sessions.create", draft), /scope/i);
      await assert.rejects(client.request("sessions.groups.create",{name:"Denied"}), /scope/i);
    } else {
      const created = await client.request("sessions.create", draft);
      assert.equal(created.runStarted,false);
      billedSession=created;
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
      const archivedRequest={...locator,confirmNoOtherRunner:true};
      assert.equal(hello.features.methods.includes("sessions.catalog.archive"),true);
      await assert.rejects(client.request("sessions.catalog.archive",locator), /missing|invalid/i);
      const current=await client.request("sessions.catalog.archive",archivedRequest);
      assert.deepEqual(current,{ok:true});
      const hidden=await client.request("sessions.list",{rowMode:"sidebar",search:draft.displayName});
      assert(!hidden.sessions.some(row=>row.key===key));
      const bin=await client.request("sessions.list",{rowMode:"sidebar",archived:true,search:draft.displayName});
      assert(bin.sessions.some(row=>row.key===key&&row.archiveReason==="manual"));
      assert.deepEqual(await client.request(hover,{sessionKey:key}),{status:"unavailable"});
      assert.equal((await client.request("sessions.catalog.continue",locator)).sessionKey,key);
      const resolved=await client.request("sessions.catalog.resolve",locator);
      assert.equal(resolved.sessionId,created.sessionId);
      assert.equal((await client.request("sessions.catalog.continue",locator)).sessionKey,key);
      assert.deepEqual((await client.request("sessions.catalog.read",locator)).items,[]);

      assert(hello.features.events.includes("task.suggestion"));
      const advice={title:" Next ",prompt:" Continue this draft ",tldr:" Draft only ",
        cwd:process.platform==="win32"?"C:\\sandbox":"/sandbox",sessionKey:key};
      const proposedTask=await client.request("taskSuggestions.create",advice);
      assert.equal(proposedTask.suggestion.title,"Next");
      assert.equal(proposedTask.suggestion.prompt,"Continue this draft");
      const createdTask=await Promise.race([taskNotice.promise,new Promise((_,fail)=>setTimeout(()=>fail(new Error("task event missing")),1500).unref())]);
      assert.equal(createdTask.suggestion.id,proposedTask.taskId);
      assert.deepEqual((await client.request("taskSuggestions.list",{sessionKey:key})).suggestions,[proposedTask.suggestion]);
      await assert.rejects(client.request("taskSuggestions.accept",{taskId:proposedTask.taskId,mode:"session"}),/scope|admin/i);
      const taskRef={taskId:proposedTask.taskId};
      assert.deepEqual(await client.request("taskSuggestions.dismiss",taskRef),{...taskRef,dismissed:true});
      assert.deepEqual(await client.request("taskSuggestions.dismiss",taskRef),{...taskRef,dismissed:false});
      assert.deepEqual((await client.request("taskSuggestions.list",{})).suggestions,[]);
      assert.equal((await client.request("sessions.create", draft)).key,key);
      assert.equal((await client.request("sessions.describe",{ key })).session.displayName,draft.displayName);
      assert.deepEqual((await client.request("sessions.get",{ key })).messages,[]);
      assert.deepEqual((await client.request("sessions.search",{ query:"not here", sessionKeys:[key] })).results,[]);
      await assert.rejects(client.request("sessions.create", {cwd:"."}), /invalid|unsupported|unknown/i);
      assert(hello.features.methods.includes("chat.send"));
      const createdEvent=await Promise.race([changed.promise,new Promise((_,fail)=>setTimeout(()=>fail(new Error("missing roster update")),3000).unref())]);
      assert.equal(createdEvent.sessionKey,key);
      assert(!("message" in createdEvent));
      assert.deepEqual(await client.request(observe,{visible:true}),{ok:true});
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
      const terminalObservation = await Promise.race([
        observed.promise, new Promise((_,fail)=>setTimeout(()=>fail(new Error("missing local observer receipt")),3000).unref())
      ]);
      assert.equal(terminalObservation.sessionKey,key);
      assert.equal(terminalObservation.health,"done");
      assert.equal(terminalObservation.agentId,"main");
      assert(Number.isSafeInteger(terminalObservation.revision) && terminalObservation.revision>0);
      assert.equal(terminalObservation.headline,"Local reply ready.");
      assert.deepEqual(Object.keys(terminalObservation).sort(),["agentId","headline","health","revision","sessionKey","updatedAt"]);
      assert.deepEqual(await client.request(observe,{visible:false}),{ok:true});
      console.log("GatewayClient v4: signed local observer after committed reply OK");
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
      {
        const tail=await client.request("chat.startup",{sessionKey:key,limit:1});
        assert.equal(tail.messages[0].content,"SDK loopback response");
        assert.match(tail.olderCursor,/^history-page:/u);
        assert.equal(tail.hasMore,true);
        assert.equal(tail.nextOffset,1);
        const before=await client.request("chat.history",{sessionKey:key,cursor:tail.olderCursor,limit:1});
        assert.equal(before.messages[0].content,"SDK loopback question");
        assert(!("olderCursor" in before));
        assert(!("deltaCursor" in before));
        const after=await client.request("chat.history",{sessionKey:key,cursor:before.newerCursor,limit:1});
        assert.deepEqual(after.messages,tail.messages);
        const rejected=await client.request("chat.startup",{
          sessionKey:"agent:main:session:other",cursor:tail.olderCursor
        });
        assert.deepEqual(rejected,{messages:[],windowReset:true});
        await assert.rejects(client.request("chat.history",{
          sessionKey:key,cursor:tail.olderCursor,offset:0
        }));
        const unchanged=await client.request("chat.history",{sessionKey:key,cursor:tail.deltaCursor});
        assert.equal(unchanged.kind,"delta");
        assert.deepEqual(unchanged.messages,[]);
        console.log("GatewayClient v4: signed history anchor walk and session-local reset OK");
      }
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
      // Query the real accepted and completed turn above. A list of method
      // names or an empty response would not prove that dispatch records it.
      const historyScope = {sessionKey:key, kind:"agent_run"};
      const completedPage = await client.request("audit.activity.list", {...historyScope,limit:1});
      assert.equal(completedPage.events.length,1);
      const completion = completedPage.events[0];
      assert.equal(completion.schemaVersion,1);
      assert.equal(completion.status,"succeeded");
      assert.equal(completion.redaction,"metadata_only");
      assert.equal(completion.eventType,"agent_run");
      assert.match(completion.runId,/^local-[a-f0-9]{64}$/u);
      assert.equal(completedPage.nextCursor,String(completion.sequence));
      const acceptedPage = await client.request("audit.activity.list", {
        ...historyScope,limit:1,cursor:completedPage.nextCursor,
      });
      assert.equal(acceptedPage.events.length,1);
      const accepted = acceptedPage.events[0];
      assert.equal(accepted.status,"started");
      assert.equal(accepted.runId,completion.runId);
      assert(accepted.sequence<completion.sequence);
      assert(!("nextCursor" in acceptedPage));
      const pair = await client.request("audit.list",{...historyScope,runId:completion.runId});
      assert.deepEqual(pair.events.map(x=>x.eventId),[completion.eventId,accepted.eventId]);
      assert(!pair.events.some(x=>"schemaVersion" in x));
      const admission=await client.request("audit.run.inspect",{runId:completion.runId,decisionLimit:1});
      assert.equal(admission.run.status,"known");
      localAdmission = admission.run;
      assert.equal(admission.run.runId,completion.runId);
      assert.match(admission.run.executionId,/^local-execution-[a-f0-9]{64}$/u);
      assert.equal(admission.identity.context.createdAt,accepted.occurredAt);
      assert.equal(admission.coverage.state,"unattributed");
      assert.equal(admission.identity.context.invoker.state,"unknown");
      assert.equal(admission.decisionDisplays.length,1);
      assert.equal(admission.decisionDisplays[0].decision.outcome,"not-applicable");
      assert.equal(admission.decisionDisplays[0].provenance.producer,"run-admission");
      assert.equal(admission.decisionDisplays[0].enforcement.policyCount,0);
      assert.deepEqual(await client.request("audit.run.inspect",{executionId:admission.run.executionId}),admission);
      await assert.rejects(client.request("audit.run.inspect",{runId:params.idempotencyKey}));
      await assert.rejects(client.request("audit.run.inspect",{runId:completion.runId,executionId:admission.run.executionId}));
      const otherRef="local-"+"0".repeat(64);
      assert.notEqual(otherRef,completion.runId);
      const absent=await client.request("audit.run.inspect",{runId:otherRef});
      assert.equal(absent.run.status,"unknown");
      assert.deepEqual(absent.decisionDisplays,[]);
      assert(!Object.hasOwn(absent.run,"executionId"));
      console.log("GatewayClient v4: actual local admission inspect by both selectors, no authorization claim OK");
      const raw = JSON.stringify([pair,completedPage,acceptedPage,admission]);
      for (const secret of [key,created.sessionId,params.idempotencyKey,params.message,done.message.content]) {
        assert(!raw.includes(secret));
      }
      assert.deepEqual((await client.request("audit.list",{...historyScope,runId:params.idempotencyKey})).events,[]);
      console.log("GatewayClient v4: actual accepted/finished metadata, cursor, idempotency and redaction OK");
      const recent=await client.request("sessions.get",{key});
      assert.equal(recent.messages.length,2);
      assert.equal(recent.messages[1].content,done.message.content);
      const compact=await client.request(hover,{sessionKey:" "+key+" "});
      assert.equal(compact.status,"ok");
      assert.equal(compact.sessionKey,key);
      assert.equal(compact.agentId,"main");
      assert.equal(compact.title,draft.displayName);
      assert.equal(compact.lastMessagePreview,done.message.content);
      assert(!("sessionId" in compact || "history" in compact || "goal" in compact));
      console.log("GatewayClient v4: actual two-turn hover projection OK");
      const found=await client.request("sessions.search",{query:"loopback response",sessionKeys:[key]});
      assert.equal(found.results[0].messageId,recent.messages[1].id);
      assert.equal((await client.request("sessions.abort",{key})).status,"no-active-run");
      const cut = {sessionKey:key,entryId:recent.messages[0].id};
      const fork = await client.request("sessions.fork",cut);
      assert.equal(fork.editorText,params.message);
      const forked=await Promise.race([
        forkNotice.promise,
        new Promise((_,fail)=>setTimeout(()=>fail(new Error("missing targeted fork update")),3000).unref()),
      ]);
      assert.notEqual(fork.sessionKey,key);
      assert.equal(forked.sessionKey,fork.sessionKey);
      assert.equal(forked.historyReset,undefined);
      assert.equal(forked.editorText,undefined);
      console.log("GatewayClient v4: empty uncreated branch menu and targeted fork notice OK");
      assert.deepEqual((await client.request("sessions.get",{key:fork.sessionKey})).messages,[]);
      const tree = await client.request("sessions.branches.list",{sessionKey:key});
      assert.equal(tree.branches[0].leafEntryId,recent.messages[1].id);
      // Only this new empty synthetic child is disposable. The writer alone
      // cannot trim it. Use a separate signed administrator for lifecycle RPCs.
      const child = {key:fork.sessionKey};
      assert.notEqual(fork.sessionKey,key);
      const short = {...child,maxLines:1};
      await assert.rejects(client.request("sessions.compact",short), /scope/i);
      await assert.rejects(client.request("sessions.delete",child), /scope/i);
      const lifecycle = await questionPeer(["operator.admin"],identity,pub);
      try {
        const {peer,railNotices}=lifecycle;
        await peer.request("sessions.subscribe",{rowMode:"sidebar",limit:5});
        const empty=await peer.request("sessions.compact",short);
        assert.equal(empty.compacted,false);
        assert.equal(empty.kept,0);
        assert.equal(empty.reason,"No chat history to compact.");
        const remove=await peer.request("sessions.delete",child);
        assert.equal(remove.deleted,true);
        assert.equal((await peer.request("sessions.delete",child)).deleted,false);
        await assert.rejects(peer.request("sessions.compact",short), /not found/i);
        // Observe the exact keyed deletion then roster refresh. A queue
        // fence in the native fixture also proves that no-op calls are silent.
        const events=()=>railNotices.filter(e=>e.event==="sessions.changed" && ["compact","delete"].includes(e.payload?.reason));
        for(let n=0;n<100&&events().length<2;n++) await new Promise(resolve=>setTimeout(resolve,20));
        assert.deepEqual(events().map(({payload:p})=>[p.reason,p.sessionKey,p.historyReset]),
          [["delete",child.key,true],["delete",undefined,undefined]]);
        assert(!events().some(e=>"archived" in e.payload));
        console.log("GatewayClient v4: empty trim silent, single child delete and roster refresh OK");
      } finally {
        await lifecycle.peer.stopAndWait({timeoutMs:2000});
      }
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

// The same real socket can resolve a question while waitAnswer is pending.
// A second operator with a different key must not see it, even as an admin.
async function questionPeer(scopes, device, pubKey, caps=[], target=url) {
  const ready = Promise.withResolvers();
  const notices = [];
  const railNotices = [];
  const peer = new GatewayClient({
    url:target, token:"cp1-token", clientName:"cli", mode:"cli", clientVersion:"rust-interop",
    platform:"linux", scopes, deviceIdentity:device, caps,
    onHelloOk:ready.resolve, onConnectError:ready.reject, requestTimeoutMs:5000,
    onEvent:e=>{
      if (e.event.startsWith("question.")) notices.push(e);
      if (e.event==="sessions.changed" ||
          (e.event==="users.prefs.changed" && e.payload.keys.includes("ui.railShortcuts"))) railNotices.push(e);
    },
    hostDeps:{
      signDevicePayload:(key,payload)=>sign(null,Buffer.from(payload),key).toString("base64url"),
      publicKeyRawBase64UrlFromPem:()=>pubKey.toString("base64url"),
    },
  });
  const timer = setTimeout(()=>ready.reject(new Error("question client timeout")),8000);
  try {
    peer.start();
    return {peer, hello:await ready.promise,notices,railNotices};
  } catch (error) {
    await peer.stopAndWait({timeoutMs:2000});
    throw error;
  } finally { clearTimeout(timer); }
}
// A second, independent server holds one immutable synthetic archive.
// Exercise the real isolated startup, not a fixture inside the general gateway.
{
  const endpoint=process.argv[4];
  assert.match(endpoint,/^ws:\/\/127\.0\.0\.1:\d+$/u);
  assert.notEqual(endpoint,url);
  for (const [scope,device] of [
    ["operator.read",identity],["operator.write",identity],
    ["operator.admin",null],["operator.admin",identity],
  ]) {
    const {peer:client,hello}=await questionPeer([scope],device,pub,[],endpoint);
    try {
      const usageAdmin=scope==="operator.admin" && !!device;
      assert.deepEqual([...hello.features.methods].sort(),usageAdmin?
        ["transcripts.export","transcripts.get","transcripts.list","transcripts.status"]:[]);
      for(const unrelated of ["sessions.list","health","status"]){
        await assert.rejects(client.request(unrelated,{}));
      }
      const selector="2026-03-20/preview";
      const list="transcripts.list", get="transcripts.get", save="transcripts.export";
      const page={selector,includeUtterances:true,limit:1};
      const text={selector,format:"markdown"};
      for(const [name,params] of [[list,{}],[get,page],[save,text],["transcripts.status",{}]]){
        assert.equal(hello.features.methods.includes(name),usageAdmin);
        if(!usageAdmin) await assert.rejects(client.request(name,params));
      }
      if(usageAdmin){
        const rows=await client.request(list,{query:"vIOlet"});
        assert.equal(rows.sessions.length,1);
        assert.equal(rows.sessions[0].selector,selector);
        assert.equal(rows.sessions[0].active,false);
        assert.equal(rows.sessions[0].activeSubscription,false);
        assert.equal(rows.sessions[0].hasSummary,false);
        const status=await client.request("transcripts.status",{});
        assert.deepEqual(status,{
          active:[],configuredSources:[],enabled:false,providers:[],
          omitted:{providers:0,configuredSources:0,active:0},
          latestTranscript:rows.sessions[0],
        });
        assert(!("utterances" in status.latestTranscript));
        assert(!JSON.stringify(status).includes("Violet is ready."));
        await assert.rejects(client.request("transcripts.status",{selector}));
        console.log("GatewayClient v4: inert latest closed transcript and disabled capture");
        const first=await client.request(get,page);
        assert.deepEqual(first.utterances,[]);
        assert(first.nextCursor);
        const second=await client.request(get,{...page,cursor:first.nextCursor});
        assert.equal(second.utterances[0].text,"Violet is ready.");
        assert.equal(second.nextCursor,null);
        const note=await client.request(save,text);
        const bytes=Buffer.from(note.data,"base64");
        assert.equal(bytes.length,note.sizeBytes);
        assert(bytes.toString().includes("- Violet is ready.\n"));
        const records=await client.request(save,{selector,format:"jsonl"});
        assert.deepEqual(JSON.parse(Buffer.from(records.data,"base64").toString()),{sequence:2,text:"Violet is ready."});
        await assert.rejects(client.request(list,{path:"unused"}));
        await assert.rejects(client.request(get,{...page,cursor:first.nextCursor,query:"other"}));
        await assert.rejects(client.request(save,{...text,format:"pdf"}));
        console.log("GatewayClient v4: signed administrator offline archive admitted, list/get/export OK");
      }
    } finally {
      await client.stopAndWait({ timeoutMs:2000 });
    }
  }
}
const second = generateKeyPairSync("ed25519");
const secondKey = Buffer.from(second.publicKey.export({format:"jwk"}).x,"base64url");
const outsider = {
  deviceId:createHash("sha256").update(secondKey).digest("hex"),
  publicKeyPem:second.publicKey.export({type:"spki",format:"pem"}),
  privateKeyPem:second.privateKey.export({type:"pkcs8",format:"pem"}),
};
const peers=[];
try {
  for(const [scope,key,raw] of [
    ["operator.questions",identity,pub], ["operator.admin",outsider,secondKey],
    ["operator.questions",null,pub], ["operator.write",identity,pub],
  ]) peers.push(await questionPeer([scope],key,raw));
  const [a,b,...denied]=peers;
  for(const p of denied) {
    assert(!p.hello.features.methods.includes("question.list"));
    assert(!p.hello.features.events.includes("question.requested"));
    await assert.rejects(p.peer.request("question.list",{}));
  }
  for (const method of ["request","get","list","waitAnswer","resolve"]) {
    assert(a.hello.features.methods.includes("question."+method));
  }
  const q = await a.peer.request("question.request",{
    questions:[{questionId:"color",question:"Choose a color",header:"Color",
      options:[{label:"Green",value:"#0f0"},{label:"Red",value:"#f00"}]}]
  });
  const ref={id:q.id};
  assert.deepEqual((await b.peer.request("question.list",{})).questions,[]);
  await assert.rejects(b.peer.request("question.get",ref));
  assert.equal((await a.peer.request("question.get",ref)).question.status,"pending");
  assert.equal((await a.peer.request("question.list",{})).questions[0].id,q.id);
  assert.equal((await a.peer.request("question.waitAnswer",{...ref,timeoutMs:10})).status,"pending");
  const response=a.peer.request("question.waitAnswer",{...ref,includeResolutionId:true});
  const resolution=a.peer.request("question.resolve",{...ref,answers:{answers:{color:[" Green "]}},resolutionId:"sdk-1"});
  const [wait,answered]=await Promise.all([response,resolution]);
  assert.deepEqual(answered,{status:"answered",answers:{answers:{color:["#0f0"]}}});
  assert.deepEqual(wait,{...answered,resolutionId:"sdk-1"});
  assert.deepEqual(await a.peer.request("question.waitAnswer",ref),answered);
  await assert.rejects(a.peer.request("question.resolve",{...ref,cancel:true}));
  assert.deepEqual((await a.peer.request("question.list",{})).questions,[]);
  assert.deepEqual(a.notices.map(e=>e.event),["question.requested","question.resolved"]);
  assert(!("resolutionId" in a.notices[1].payload));
  assert(peers.slice(1).every(p=>p.notices.length===0));
  console.log("GatewayClient v4: private questions, concurrent wait/resolve, and isolation OK");
} finally {
  await Promise.all(peers.map(p=>p.peer.stopAndWait({timeoutMs:2000})));
}

// Run separate connections to prove this is a negotiated behavior,
// including what an administrator with another identity can observe.
const pinPeers=[];
try {
  for (const [device,raw,caps,scope] of [
    [identity,pub,["personal-session-pins"],"operator.admin"],
    [identity,pub,["personal-session-pins","session-search-match-lines"],"operator.read"],
    [outsider,secondKey,["personal-session-pins"],"operator.admin"],
    [identity,pub,[],"operator.admin"],
    [null,pub,["personal-session-pins"],"operator.admin"],
  ]) {
    pinPeers.push(await questionPeer([scope],device,raw,caps));
  }
  const [owner,reader,foreign,legacy,anonymous]=pinPeers;
  const {key,sessionId}=billedSession;
  const list={rowMode:"sidebar",pinned:true};
  const byPin=async p=>(await p.peer.request("sessions.list",list)).sessions.map(row=>row.key);
  const patch={key,expectedSessionId:sessionId,pinned:true};
  await assert.rejects(anonymous.peer.request("sessions.patch",patch),/signed profile/i);
  await assert.rejects(anonymous.peer.request("sessions.list",list),/signed profile/i);
  await assert.rejects(reader.peer.request("sessions.patch",patch),/scope/i);
  await assert.rejects(reader.peer.request("users.prefs.set",{entries:{"ui.railShortcuts":[]}}),/operator.write/i);
  await assert.rejects(owner.peer.request("sessions.patch",{...patch,category:"Shared"}),/separate/i);
  await assert.rejects(owner.peer.request("sessions.patch",{...patch,expectedSessionId:"stale"}));
  const before=await owner.peer.request("sessions.list",{rowMode:"sidebar"});
  assert(!before.sessions.some(row=>row.pinned===true));
  const other=await foreign.peer.request("sessions.list",{rowMode:"sidebar"});
  await foreign.peer.request("sessions.subscribe",{rowMode:"sidebar"});
  const pinned=await owner.peer.request("sessions.patch",patch);
  assert.equal(pinned.entry.pinned,true);
  assert.equal(pinned.entry.sessionId,sessionId);
  assert(!Object.hasOwn(pinned.entry,"pinnedAt"));
  assert.deepEqual(await byPin(reader),[key]);
  const queryRoster=p=>p.peer.request("sessions.search",{
    query:"LOOPBACK response",scope:{pinned:true},
  });
  for(const searchTitlesOnly of [true,false]) {
    const page=await reader.peer.request("sessions.list",{
      ...list, searchTitlesOnly,search:"SDK loopback question",includeDerivedTitles:true
    });
    assert.equal(page.totalCount,0);
    assert.deepEqual(page.sessions,[]);
    const byId=await reader.peer.request("sessions.list",{
      ...list,search:sessionId,searchTitlesOnly
    });
    assert.deepEqual(byId.sessions.map(item=>item.key),searchTitlesOnly?[]:[key]);
  }
  const ownText=await reader.peer.request("sessions.search",{
    query:"sdk loopback question",scope:{pinned:true}
  });
  assert.deepEqual(ownText.sessions.map(item=>item.key),[key]);
  assert(ownText.results.length>0);
  assert.deepEqual((await reader.peer.request("sessions.search",{
    query:"sdk loopback question",scope:{pinned:true,search:"SDK loopback question"}
  })).results,[]);
  console.log("GatewayClient v4: roster metadata excludes first turn, explicit search retained");
  const privatePage=await queryRoster(reader);
  assert.deepEqual(privatePage.sessions.map(row=>row.key),[key]);
  assert.equal(privatePage.sessions[0].sessionId,sessionId);
  assert.equal(privatePage.sessions[0].pinned,true);
  assert(!Object.hasOwn(privatePage.sessions[0],"pinnedAt"));
  assert(privatePage.results.length>0);
  assert(privatePage.results.every(result=>result.sessionKey===key));
  assert(privatePage.results.every(result=>result.matchLines?.includes(0)));
  const noCapability=await queryRoster(owner);
  assert.deepEqual(noCapability.results.map(r=>r.messageId),privatePage.results.map(r=>r.messageId));
  assert(noCapability.results.every(r=>!Object.hasOwn(r,"matchLines")));
  const noScope=await reader.peer.request("sessions.search",{query:"loopback response",sessionKeys:[key]});
  assert(noScope.results.length>0 && noScope.results.every(r=>!Object.hasOwn(r,"matchLines")));
  console.log("GatewayClient v4: scoped negotiated source lines and unnegotiated omission OK");
  for (const viewer of [legacy,foreign]) {
    const page=await queryRoster(viewer);
    assert.deepEqual(page.sessions,[]);
    assert.deepEqual(page.results,[]);
  }
  await assert.rejects(queryRoster(anonymous),/signed profile/i);
  const described=(await reader.peer.request("sessions.describe",{key})).session;
  assert.equal(described.pinned,true);
  assert(!Object.hasOwn(described,"pinnedAt"));
  assert.equal((await reader.peer.request("sessions.subscribe",list)).list.sessions[0].key,key);
  {
    // operator.read can only affect the requesting profile, not access.
    const method="sessions.setInvolvement";
    const input={key,agentId:"main",expectedSessionId:sessionId,hidden:true};
    const visibility=async p=>(await p.peer.request("sessions.describe",{key})).session.hiddenFromInvolvingMe;
    const changed=p=>p.railNotices.filter(e=>e.event==="sessions.changed" && e.payload.reason==="involvement");
    const apply=params=>reader.peer.request(method,params);
    assert(reader.hello.features.methods.includes(method));
    assert(!anonymous.hello.features.methods.includes(method));
    await assert.rejects(anonymous.peer.request(method,input));
    await assert.rejects(apply({...input,profileId:"other"}));
    await assert.rejects(apply({...input,expectedSessionId:"stale"}));
    await assert.rejects(apply({...input,hidden:"true"}));
    assert.equal(await visibility(reader),false);
    const start=await reader.peer.request("sessions.list",list);
    for(let i=0;i<2;i++) assert.deepEqual(await apply(input),{ok:true,key,hiddenFromInvolvingMe:true});
    assert.equal(await visibility(owner),true);
    assert.equal(await visibility(foreign),false);
    assert.equal(await visibility(legacy),true);
    assert.equal(await visibility(anonymous),undefined);
    const after=await reader.peer.request("sessions.list",{...list,ifRowsRevision:start.rowsRevision});
    assert.notEqual(after.rowsRevision,start.rowsRevision);
    assert.equal(after.sessions[0].hiddenFromInvolvingMe,true);
    assert.equal(after.sessions[0].pinned,true);
    const scoped=await queryRoster(reader);
    assert.equal(scoped.sessions[0].hiddenFromInvolvingMe,true);
    assert.deepEqual(scoped.results.map(r=>r.messageId),privatePage.results.map(r=>r.messageId));
    assert.equal((await reader.peer.request("sessions.subscribe",list)).list.sessions[0].hiddenFromInvolvingMe,true);
    assert.deepEqual(await apply({...input,hidden:false}),{ok:true,key,hiddenFromInvolvingMe:false});
    for (let n=0; n<100 && changed(reader).length<2; n++) {
      await new Promise(resolve=>setTimeout(resolve,10));
    }
    assert.deepEqual(changed(reader).map(e=>e.payload.sessionKey),[key,key]);
    assert.deepEqual(changed(foreign),[]);
    assert.equal(await visibility(owner),false);
    console.log("GatewayClient v4: signed private involvement, revision, scoped reads and isolated refresh OK");
  }
  const fresh=await owner.peer.request("sessions.list",{rowMode:"sidebar",ifRowsRevision:before.rowsRevision});
  assert.notEqual(fresh.rowsRevision,before.rowsRevision);
  assert.equal(fresh.sessions[0].key,key);
  assert.equal((await foreign.peer.request("sessions.list",{rowMode:"sidebar",ifRowsRevision:other.rowsRevision})).rowsUnchanged,true);
  assert.deepEqual(await byPin(foreign),[]);
  assert.deepEqual(await byPin(legacy),[]);
  const prefs=(await owner.peer.request("users.prefs.get",{keys:["ui.railShortcuts"]})).entries;
  assert.deepEqual(prefs["ui.railShortcuts"],["route:cron","route:plugins","route:usage","session:"+key]);
  const edits=await owner.peer.request("sessions.patchMany",{
    targets:[{key,expectedSessionId:sessionId},{key:"agent:main:session:unavailable"}],patch:{pinned:false},
  });
  assert.deepEqual(edits.outcomes.map(item=>item.ok),[true,false]);
  assert.deepEqual(await byPin(reader),[]);
  assert.deepEqual(foreign.railNotices,[]);
  for (let i=0; i<100 && owner.railNotices.length<2; i++) {
    await new Promise(resolve=>setTimeout(resolve,10));
  }
  assert.deepEqual(owner.railNotices.map(e=>e.event),["users.prefs.changed","users.prefs.changed"]);
  // A create retry projects an existing row. A shared pin from a legacy
  // socket must not override the requesting profile on that route either.
  await legacy.peer.request("sessions.patch",patch);
  const draft={ displayName:"Client SDK session", idempotencyKey:"sdk-retry",category:"SDK" };
  const existing=(await legacy.peer.request("sessions.create",draft)).entry;
  assert.equal(existing.sessionId,sessionId);
  assert.equal(existing.pinned,true);
  assert(Number.isSafeInteger(existing.pinnedAt));
  for (const client of [owner,foreign,anonymous]) {
    const adopted=(await client.peer.request("sessions.create",draft)).entry;
    assert.equal(adopted.sessionId,sessionId);
    assert.equal(adopted.pinned,client===anonymous?undefined:false);
    assert(!Object.hasOwn(adopted,"pinnedAt"));
  }
  assert.deepEqual(await byPin(legacy),[key]);
  const sharedPage=await queryRoster(legacy);
  assert.deepEqual(sharedPage.sessions.map(row=>row.key),[key]);
  assert.equal(sharedPage.sessions[0].sessionId,sessionId);
  assert(sharedPage.results.length>0);
  const privateAfterLegacy=await queryRoster(owner);
  assert.deepEqual(privateAfterLegacy.sessions,[]);
  assert.deepEqual(privateAfterLegacy.results,[]);
  console.log("GatewayClient v4: matched transcript rows honor negotiated personal, hidden and shared pin scopes OK");
  assert.deepEqual(await byPin(owner),[]);
  console.log("GatewayClient v4: negotiated personal pins, same-device view, stale/edit guards and private notices OK");
} finally {
  await Promise.all(pinPeers.map(p=>p.peer.stopAndWait({timeoutMs:2000})));
}
