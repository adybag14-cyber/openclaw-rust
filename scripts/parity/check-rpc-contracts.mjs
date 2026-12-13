// Compare Rust's actual synthetic dispatcher replies to exported upstream
// TypeBox result schemas, not a local copy of those schemas.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
const [, , log, ...inputs] = process.argv;
assert(log && inputs.length, "usage: node check-rpc-contracts.mjs LOG SCHEMA.mjs ...");
const lines = readFileSync(log,"utf8").split(/\r?\n/u);
const groups = {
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
}
