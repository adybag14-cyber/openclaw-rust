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
  "chat-fixture:": ["ChatMessageGet","ChatMessageGet","ChatHistoryCursor","ChatHistoryCursor","ChatHistoryCursor"],
  "typing-fixture:": ["SessionTyping","SessionTypingEventSchema","SessionTyping","SessionTypingEventSchema"],
  "reaction-fixture:": ["SessionReactionsSet","SessionReactionsList","SessionReactionsSet","SessionReactionEventSchema"],
  "proposal-fixture:": ["SessionSuggestionsAdd","SessionSuggestionsList","SessionSuggestionsResolve","SessionSuggestionEventSchema"],
  "workspace-fixture:": ["AgentsWorkspaceList","AgentsWorkspaceList","AgentsWorkspaceGet"],
  "runs-fixture:": Array(4).fill("CronRunLogEntrySchema"),
  "cron-fixture:": ["CronScratchSet","CronScratchGet","CronScratchSet","CronScratchSet","CronScratchGet"],
  "documents-fixture:": ["SessionsFilesList","SessionsFilesGet","SessionsFilesStat","SessionsFilesSet","SessionsFilesList"],
  "batch-fixture:": ["SessionsPatchMany","SessionRowSchema","SessionsPatchMany","SessionRowSchema"],
  "users-fixture:": ["UsersSelf","UsersSetDisplayName","UsersList","UsersPrefsSet","UsersPrefsSet","UsersPrefsGet","UsersPersonalFileGet","UsersPersonalFileSet","UsersPersonalFileGet"],
  "projects-fixture:": ["ProjectsRegister","ProjectsRegister","ProjectsRename","ProjectsList","ProjectsRemove"],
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
