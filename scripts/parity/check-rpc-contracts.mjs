// Compare Rust's actual synthetic dispatcher replies to exported upstream
// TypeBox result schemas, not a local copy of those schemas.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { pathToFileURL } from "node:url";
const [, , log, ...inputs] = process.argv;
assert(log && inputs.length, "usage: node check-rpc-contracts.mjs LOG SCHEMA.mjs ...");
const lines = readFileSync(log,"utf8").split(/\r?\n/u);
const groups = {
  "personal-skill-proof:": ["SkillsCategories","SkillsSearch","SkillsSearch","SkillsSearch","SkillsSearch","SkillsDetail","SkillsFileGet","SkillsSkillCard"],
  "system-info-fixture:": ["SystemInfo"],
  "pin-results:": ["SessionsPatchMany","SessionRowSchema","SessionRowSchema"],
  "card-results:": [
    "ProgressCardPut", "ProgressCardChangedEventSchema", "ProgressCardGet",
    "ProgressCardPut", "ProgressCardChangedEventSchema", "ProgressCardPut",
    "ProgressCardPut", "ProgressCardChangedEventSchema", "ProgressCardPut", "ProgressCardPut",
  ],
  "theme-prefs-fixture:": ["UsersPrefsChangedEventSchema","UsersPrefsGet"],
  "goal-outputs:": Array(8).fill("SessionsGoalMutation"),
  "task-queue-fixture:": ["TaskSuggestionsCreate","TaskSuggestionEventSchema","TaskSuggestionsCreate",
    "TaskSuggestionsList","TaskSuggestionsList","TaskSuggestionsDismiss","TaskSuggestionsDismiss","TaskSuggestionEventSchema",
    "TaskSuggestionsDismiss","TaskSuggestionsList","TaskSuggestionEventSchema"],
  "task-accept-fixture:": ["TaskSuggestionsCreate","TaskSuggestionsAccept","TaskSuggestionsAccept","TaskSuggestionEventSchema","TaskSuggestionsDismiss"],
  "questions-fixture:": ["QuestionRequest","QuestionRequestedEventSchema","QuestionList","QuestionResolve","QuestionResolvedEventSchema","QuestionWaitAnswer","QuestionGet"],
  "question-time-fixture:": ["QuestionWaitAnswer","QuestionResolvedEventSchema","QuestionResolve"],
  "viewer-fixture:": ["SessionsViewerPresenceSet","EventFrameSchema","PresenceEntrySchema","SessionsViewerPresenceSet","SessionsViewerPresenceSet"],
  "archive-fixture:": ["SessionsCatalogArchive","SessionRowSchema","SessionsCatalogList","SessionsCatalogContinue"],
  "companion-fixture:": ["SessionsCompanionState","SessionsCompanionAsk","SessionsCompanionState","SessionsCompanionReset"],
  "composer-fixture:": ["SessionsTitlePrepare","ChatPredict","SessionsTitlePrepare","ChatPredict"],
  "sort-fixture:": Array(3).fill("SessionRowSchema"),
  "local-catalog-fixture:": ["SessionsCatalogRoute","SessionsCatalogRoute","SessionsCatalogList","SessionsCatalogList","SessionsCatalogList","SessionsCatalogRead","SessionsCatalogRead","SessionsCatalogResolve","SessionsCatalogContinue","SessionsCatalogResolve"],
  "online-fixture:": ["PresenceQuery","PresenceQuery","PresenceQuery","PresenceQuery","ChatToolTitles"],
  "group-fixture:": ["SessionsGroupsMutation","SessionsCreate","SessionsGroupsMutation","SessionsGroupsMutation","SessionsGroupsList","SessionRowSchema","SessionsGroupsMutation"],
  "group-settings-fixture:": ["SessionsGroupsUpdate","SessionsGroupsDefaults"],
  "branch-fixture:": ["SessionsFork","SessionsRewind","SessionsBranchesList","SessionsBranchesSwitch"],
  "local-final-fixture:": ["ChatEventSchema"],
  "chat-events-fixture:": ["ChatEventSchema", "ChatEventSchema"],
  "direct-fixture:": ["ModelsList","SessionsCreate"],
  "discovery-fixture:": ["ModelsList", "ModelsList", "ToolsCatalog", "ToolsEffective"],
  "session-fixture:": ["SessionsCreate", "SessionRowSchema", "SessionsSearch", "SessionsSearch"],
  "session-search-roster-case:": ["SessionsSearch", "SessionsSearch", "SessionsSearch"],
  "session-search-cap-case:": ["SessionsSearch", "SessionsSearch", "SessionsSearch"],
  "chat-fixture:": ["ChatMessageGet","ChatMessageGet","ChatHistoryCursor","ChatHistoryCursor","ChatHistoryCursor"],
  "typing-fixture:": ["SessionTyping","SessionTypingEventSchema","SessionTyping","SessionTypingEventSchema"],
  "reaction-fixture:": ["SessionReactionsSet","SessionReactionsList","SessionReactionsSet","SessionReactionEventSchema"],
  "proposal-fixture:": ["SessionSuggestionsAdd","SessionSuggestionsList","SessionSuggestionsResolve","SessionSuggestionEventSchema"],
  "workspace-fixture:": ["AgentsWorkspaceList","AgentsWorkspaceList","AgentsWorkspaceGet"],
  "runs-fixture:": Array(4).fill("CronRunLogEntrySchema"),
  "background-local-fixture:": ["UsersBackground","UsersPrefsSet","UsersBackground","UsersBackground","UsersPrefsSet","UsersBackground"],
  "local-command-fixture:": Array(3).fill("CommandsList"),
  "document-preview-fixture:": ["SessionsFilesPreview","SessionsFilesPreview"],
  "cron-history-fixture:": Array(3).fill("CronHistory"),
  "cron-fixture:": ["CronScratchSet","CronScratchGet","CronScratchSet","CronScratchSet","CronScratchGet"],
  "file-browser-fixture:": Array(8).fill("SessionsFilesList"),
  "local-update-status-fixture:": Array(5).fill("UpdateStatus"),
  "personal-rows-contract:": Array(2).fill("SessionRowSchema"),
  "board-tabs-contract:": Array(9).fill("BoardSnapshotSchema"),
  "no-discussion-result-samples:": [
    ...Array(6).fill("SessionDiscussionInfo"),
    ...Array(6).fill("SessionDiscussionOpen"),
  ],
  "archive-list-fixture:": Array(6).fill("TranscriptsList"),
  "archive-get-fixture:": Array(5).fill("TranscriptsGet"),
  "archive-export-fixture:": Array(2).fill("TranscriptsExport"),
  "archive-status-fixture:": Array(8).fill("TranscriptsStatus"),
  "observer-visible-contract:": ["SessionsObserverVisibility"],
  "observer-digest-contract:": Array(3).fill("SessionObserverDigestSchema"),
  "documents-fixture:": ["SessionsFilesList","SessionsFilesGet","SessionsFilesStat","SessionsFilesSet","SessionsFilesList"],
  "batch-fixture:": ["SessionsPatchMany","SessionRowSchema","SessionsPatchMany","SessionRowSchema"],
  "users-fixture:": ["UsersSelf","UsersSetDisplayName","UsersList","UsersPrefsSet","UsersPrefsSet","UsersPrefsGet","UsersPersonalFileGet","UsersPersonalFileSet","UsersPersonalFileGet"],
  "projects-fixture:": ["ProjectsRegister","ProjectsRegister","ProjectsRename","ProjectsList","ProjectsRemove"],
  "session-census-fixture:": ["SessionsStorageStatus","SessionsStorageStatus","SessionsStorageStatus"],
  "local-avatar-fixture:": ["UsersSetAvatar","UsersSelf","UsersList"],
  "config-fixture:": ["ConfigSchemaResponseSchema","ConfigSchemaLookup","ConfigSchemaLookup"],
};
for (const input of inputs) {
  const contracts = await import(pathToFileURL(input).href);
  let count = 0;
  for (const [key, names] of Object.entries(groups)) {
    const matches = lines.filter(line => line.includes(key));
    assert.equal(matches.length,1,"expected a single " + key);
    const values = JSON.parse(matches[0].slice(matches[0].indexOf(key)+key.length));
    assert.equal(values.length,names.length);
    for (const [index,name] of names.entries()) {
      const schema = contracts[name.endsWith("Schema") ? name : name+"ResultSchema"];
      assert(schema,"missing upstream result schema: "+name);
      assert(contracts.Value.Check(schema,values[index]), name+"["+index+"] failed");
      count++;
    }
  }
  console.log("Validated",count,"RPC result samples against",input);

  // Theme responses are TS-only on these pins. Validate the actual request
  // schemas and compare the returned content to independent upstream code.
  const one=marker=>{
    const found=lines.filter(line=>line.includes(marker));
    assert.equal(found.length,1,marker);
    return JSON.parse(found[0].split(marker)[1]);
  };
  const discussions=one("no-discussion-provider-fixture:");
  assert.equal(discussions.length,12);
  for(const [method,params] of discussions) {
    const name=new Map([
      ["session.discussion.info","SessionDiscussionInfoParamsSchema"],
      ["session.discussion.open","SessionDiscussionOpenParamsSchema"],
    ]).get(method);
    assert(name && contracts[name]);
    const accepts=value=>contracts.Value.Check(contracts[name],value);
    assert(accepts(params));
    assert(!accepts({...params,agentId:null}));
    assert(!accepts({...params,sessionKey:""}));
    assert(!accepts({...params,actor:"owner"}));
  }
  const backgroundInputs=one("background-local-inputs:");
  assert.equal(backgroundInputs.length,2);
  const backgrounds=one("background-local-fixture:");
  assert(contracts.Value.Check(contracts.UsersBackgroundGetParamsSchema,{}));
  for(const [index,request] of backgroundInputs.entries()) {
    assert(contracts.Value.Check(contracts.BackgroundPreferenceSchema,request));
    assert.deepEqual(contracts.normalizeBackgroundPreference(request),backgrounds[index+2].preference);
  }
  console.log("Validated two asset-free preferences with original background normalizer");
  const [avatar,latest]=one("local-avatar-fixture:");
  assert(contracts.Value.Check(contracts.UsersSetAvatarParamsSchema,{profileId:avatar.profile.id,mime:"image/png",avatarBase64:"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}));
  assert.equal(avatar.avatarRevision,"431ced6916a2a21a156e38701afe55bbd7f88969fbbfc56d7fe099d47f265460-png");
  assert.deepEqual(avatar.profile,latest.profile);
  assert(contracts.Value.Check(contracts.SessionsStorageParamsSchema,{}));
  for (const input of [{run:true},{storePath:"local"},{agentId:"main"},null,[]]){
    assert(!contracts.Value.Check(contracts.SessionsStorageParamsSchema,input));
  }
  const storage=one("storage-metadata-example:");
  assert(contracts.Value.Check(contracts.StorageLocationsListParamsSchema,{}));
  assert(!contracts.Value.Check(contracts.StorageLocationsListParamsSchema,{probe:true}));
  assert(contracts.Value.Check(contracts.StorageLocationsListResultSchema,storage.response));
  assert.equal(storage.response.locations.length,2);
  console.log("Validated closed parameters and populated storage metadata");
  const commands=one("local-command-inputs:");
  assert.equal(commands.length,3);
  for(const request of commands) {
    assert(contracts.Value.Check(contracts.CommandsListParamsSchema,request));
  }
  console.log("Validated three local command discovery requests");
  const audit=one("local-audit-projections:");
  for (const [params,result,page] of [
    [contracts.AuditListParamsSchema,contracts.AuditListResultSchema,audit.legacy],
    [contracts.AuditActivityListParamsSchema,contracts.AuditActivityListResultSchema,audit.activity],
  ]) {
    assert(contracts.Value.Check(params,audit.params),"local audit parameters");
    assert.equal(page.events.length,8);
    assert(contracts.Value.Check(result,page),"local audit projection");
  }
  console.log("Validated both local run audit requests and eight-event pages");
  const inspections=one("local-run-inspection:");
  assert.equal(inspections.length,4);
  for(const [params,output] of inspections) {
    assert(contracts.Value.Check(contracts.AuditRunInspectParamsSchema,params),"inspection selector");
    assert(contracts.Value.Check(contracts.AuditRunInspectResultSchema,output),"inspection projection");
  }
  console.log("Validated local run/execution selectors and known/unknown admission views");
  const usageForms=one("usage-methods-fixture:");
  assert.equal(usageForms.length,3);
  const usageParams={"toolUsage.status":contracts.ToolUsageStatusParamsSchema,
    "toolUsage.import":contracts.ToolUsageImportParamsSchema,"toolUsage.reset":contracts.ToolUsageResetParamsSchema};
  assert.deepEqual(usageForms.map(item=>item.method).sort(),Object.keys(usageParams).sort());
  for(const {method,params} of usageForms){
    assert(contracts.Value.Check(usageParams[method],params),method);
  }
  console.log("Validated three offline tool usage requests");
  const previews=one("document-preview-inputs:");
  assert.equal(previews.length,2);
  for(const request of previews) {
    assert(contracts.Value.Check(contracts.SessionsFilesPreviewParamsSchema,request));
  }
  console.log("Validated two local document preview requests");
  const pins = one("pin-requests:");
  assert.equal(pins.length,4);
  for (const [index,request] of pins.entries()) {
    const schema = index === 1 ? contracts.SessionsPatchManyParamsSchema :
      index === 3 ? contracts.SessionsListParamsSchema : contracts.SessionsPatchParamsSchema;
    assert(schema && contracts.Value.Check(schema, request), "pin request " + index);
  }
  console.log("Validated", pins.length, "personal pin requests");
  const cards = one("card-requests:");
  assert.equal(cards.length, 5);
  for (const [index, request] of cards.entries()) {
    const schema = index === 1 ? contracts.ProgressCardGetParamsSchema : contracts.ProgressCardPutParamsSchema;
    assert(schema && contracts.Value.Check(schema, request), "progress card request " + index);
  }
  console.log("Validated", cards.length, "progress card requests");
  const goalRequests=one("goal-requests:");
  assert.equal(goalRequests.length,7);
  for(const [index,request] of goalRequests.entries()){
    const schema=index===0 ? contracts.ChatSendParamsSchema :
      index===6 ? contracts.SessionsGoalClearParamsSchema : contracts.SessionsGoalUpdateParamsSchema;
    assert(schema && contracts.Value.Check(schema,request),"goal request "+index);
  }
  console.log("Validated",goalRequests.length,"goal request shapes");
  const {requests: actions,results}=one("themes-fixture:");
  assert.equal(actions.length,5);
  for (const [i,name] of ["List","Set","Import","Get","Set"].entries()){
    const schema=contracts["Themes"+name+"ParamsSchema"];
    assert(schema && contracts.Value.Check(schema,actions[i]),"theme request: "+name);
  }
  const [catalog,selected,imported,inspected,restored]=results;
  assert.deepEqual(catalog.themes,contracts.BUILTIN_THEMES);
  assert.deepEqual(catalog.theme,contracts.BUILTIN_THEMES.find(t=>t.id==="claw"));
  assert.deepEqual(selected.theme,contracts.BUILTIN_THEMES.find(t=>t.id==="knot"));
  const normalized=contracts.normalizeThemeDefinition(actions[2].definition);
  assert.deepEqual(imported.definition,normalized);
  assert.deepEqual(inspected.definition,normalized);
  assert.deepEqual(restored.current,catalog.current);
  const fixture=one("theme-palette-fixture:");
  assert.deepEqual(contracts.normalizeThemeDefinition(fixture.input),fixture.normalized);
  assert(fixture.cases.length>=36);
  for(const [key,value,expected] of fixture.cases){
    const input=structuredClone(fixture.input);
    input.dark[key]=value;
    let outcome;
    try {contracts.normalizeThemeDefinition(input);outcome=true;} catch {outcome=false;}
    assert.equal(outcome,expected,"theme token: "+key+"="+value);
  }
  const ids=one("theme-ids-fixture:");
  assert(ids.length>=15);
  for(const [id,expected] of ids) assert.equal(contracts.isThemeId(id),expected,"theme id: "+id);
  const preferences=one("theme-preferences-fixture:");
  assert(preferences.length>=39);
  for(const [key,value,expected] of preferences) {
    assert.deepEqual(contracts.normalizeUiAppearancePreference(key,value) ?? null,expected,key+": "+value);
  }
  console.log("Validated",preferences.length,"appearance preferences");
  console.log("Validated 5 theme requests,",catalog.themes.length,"builtins,",fixture.cases.length,"tokens and",ids.length,"ids");

  // Use the real upstream in-memory task registry, not a local copy of
  // eviction policy. Random IDs and wall-clock stamps are deliberately
  // ignored here and exercised via the response schemas above instead.
  const retention=one("task-retention-fixture:");
  assert.equal(retention.length,3);
  const reg=contracts.TaskRegistry;
  const idsForTasks=[];
  const createTask=i=>{
    const row=reg.createTaskSuggestion({
      title:" Item "+i+" ",prompt:"x".repeat(40),tldr:" Test ",cwd:"/sandbox",
      sessionKey:"agent:main:main",agentId:"main"
    });
    assert.equal(row.status,"created");
    idsForTasks.push(row.suggestion.id);
    return row;
  };
  for(let i=0;i<100;i++)createTask(i);
  assert.equal(reg.beginTaskSuggestionAcceptance(idsForTasks[7]).status,"claimed");
  reg.completeTaskSuggestionAcceptance(idsForTasks[7],"agent:main:main");
  assert.equal(reg.dismissTaskSuggestion(idsForTasks[9]),true);
  for(let i=100;i<103;i++){
    const row=createTask(i);
    assert.deepEqual(row.evictedPendingSuggestions.map(s=>s.id),i===102?[idsForTasks[0]]:[]);
    assert.deepEqual(reg.listTaskSuggestions({}).map(r=>r.title),retention[i-100]);
  }
  console.log("Matched 103 task insertions and three retained queues against the upstream registry");
  // Skill library results are TypeScript-only. Independently check
  // parameter schemas and the tree-v1 digest, not a nonexistent result schema.
  const skillLines=lines.filter(line=>line.includes("library-fixture:"));
  assert.equal(skillLines.length,1);
  const {requests,reads}=JSON.parse(skillLines[0].split("library-fixture:")[1]);
  const uploaded = lines.filter(line=>line.includes("upload-fixture:"));
  assert.equal(uploaded.length,1);
  const staged = JSON.parse(uploaded[0].split("upload-fixture:")[1]);
  assert.deepEqual(staged.requests.map(req=>req.action),["begin","chunk","chunk","commit"]);
  requests.push(...staged.requests);
  reads.push(staged.read);
  const operations=["Save","List","Save","Read","Mutate","Mutate","Upload","Upload","Upload","Upload"];
  assert.equal(requests.length,operations.length);
  for(const [index,op] of operations.entries()){
    const schema=contracts["SkillsLibrary"+op+"ParamsSchema"];
    assert(schema);
    assert(contracts.Value.Check(schema,requests[index]),"library params: "+op);
  }
  const hash=data=>createHash("sha256").update(data).digest("hex");
  assert.equal(reads.length,3);
  for(const {entry,content,files} of reads){
    const manifest=[{path:"SKILL.md",content},...files]
      .sort((a,b)=>a.path<b.path?-1:a.path>b.path?1:0)
      .map(({path,content})=>({path,sha256:hash(content),sizeBytes:Buffer.byteLength(content),executable:false}));
    assert.equal(entry.revision,hash(JSON.stringify(["openclaw.skill-library.tree.v1",manifest])));
    const label=entry.slug.replace(/-+/g,"_").slice(0,9).replace(/_+$/,"");
    assert.equal(entry.name,"s_"+label+"_"+entry.skillId.replaceAll("-","").slice(0,20));
  }
  console.log("Validated ten library requests and three revision trees");
}
