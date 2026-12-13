// Compare Rust's synthetic catalog + loopback payloads with the selected
// OpenClaw OpenAI plugin. Use reviewed source checkouts only (Node >=24).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
const [, , file, schema, ...trees] = process.argv;
assert(file && schema && trees.length === 1, "usage: node check-openai-profiles.mjs TRACE SCHEMA.mjs UPSTREAM");
const { calculateUsageCost } = await import(pathToFileURL(schema).href);
const lines = readFileSync(file, "utf8").split(/\r?\n/u);
function fixture(tag) {
  const rows = lines.filter(line => line.includes(tag));
  assert.equal(rows.length, 1, "missing or repeated " + tag);
  return JSON.parse(rows[0].slice(rows[0].indexOf(tag) + tag.length));
}
const [{ models }] = fixture("direct-fixture:");
const [first, next] = fixture("responses-wire-fixture:");
for (const tree of trees) {
  const root = join(tree, "extensions", "openai");
  const plugin = JSON.parse(readFileSync(join(root, "openclaw.plugin.json"), "utf8"));
  const { providers: { openai: provider } } = plugin.modelCatalog;
  assert.equal(provider.api, "openai-responses");
  assert.equal(provider.baseUrl, "https://api.openai.com/v1");
  const profiles = provider.models.filter(m => /^gpt-6[.-]/u.test(m.id) && m.status !== "deprecated");
  assert.equal(profiles.length, 8);
  const policy = await import(pathToFileURL(join(root, "model-profile-policy.ts")).href);
  const defaults = readFileSync(join(root, "model-profiles", "openai.yml"), "utf8");
  assert.match(defaults, /parallelCalls:\s*true\s*$/mu);
  assert.match(defaults, /verbosity:\s*low\s*$/mu);
  const params = policy.prepareModelProfileExtraParams({
    defaults: { tools: { parallelCalls: true }, generation: { verbosity: "low" } },
  });
  for (const ref of profiles) {
    const model = models.find(m => m.provider === "openai" && m.id === ref.id);
    assert(model, "missing model " + ref.id);
    const classes = policy.resolveModelProfileClasses({provider:"openai", modelId:ref.id, classes:[]});
    assert.deepEqual(classes, ["openclaw:openai"]);
    for (const key of ["name", "contextWindow", "contextTokens", "reasoning", "input"]) {
      assert.deepEqual(model[key], ref[key], ref.id + " " + key);
    }
    if (ref.compat.defaultThinkingLevel) {
      assert.equal(model.thinkingDefault, ref.compat.defaultThinkingLevel);
    }
    assert.equal(ref.compat.supportsTemperature, false);
    const levels = model.thinkingLevels.map(v => v.id);
    if (ref.compat.thinkingLevels) assert.deepEqual(levels, ref.compat.thinkingLevels);
    const wireEfforts = [...new Set(levels.filter(v => v !== "persistent").map(v => ref.thinkingLevelMap[v] ?? v))];
    assert.deepEqual(wireEfforts, ref.compat.supportedReasoningEfforts);
    assert.deepEqual(model.serviceTiers, ref.compat.supportedServiceTiers);
  }
  for (const body of [first, next]) {
    assert.equal(body.model, "gpt-6.3-astra");
    assert.equal(body.store, false);
    assert.equal(body.text.verbosity, params.text_verbosity);
    assert.equal(body.parallel_tool_calls, params.parallel_tool_calls);
    assert.deepEqual(body.reasoning, { experimental: { persistent: { deadline: "24h" } } });
    assert.deepEqual(body.include, ["reasoning.encrypted_content"]);
    assert.deepEqual(body.tools.map(t => t.type), ["function","clock"]);
    for (const key of ["previous_response_id","temperature","top_p","reasoning_effort"]) {
      assert(!(key in body));
    }
  }
  assert.deepEqual(next.input.slice(0, first.input.length), first.input);
  assert.deepEqual(next.input.slice(first.input.length).map(v => v.type), [
    "reasoning_deadline", "current_time_reminder", "clock_call", "clock_call_output",
    "reasoning", "function_call", "function_call", "function_call_output", "function_call_output",
  ]);
  const prices = fixture("price-fixture:");
  const covered = new Set();
  assert.equal(prices.length, profiles.length * 4);
  for (const {model, tier, prompt, observed} of prices) {
    assert([272000, 272001].includes(prompt));
    assert(["priority","default"].includes(tier));
    const ref = profiles.find(m => m.id === model);
    assert(ref);
    covered.add([model, tier, prompt].join("/"));
    const base = calculateUsageCost({input:prompt-200,output:100,cacheRead:150,cacheWrite:50}, ref.cost);
    // The pinned providers/openai-responses-shared.ts uses 2x Fast for GPT-6.
    const multiplier = tier === "priority" ? 2 : 1;
    for (const field of ["input", "output", "cacheRead", "cacheWrite", "total"]) {
      assert(Math.abs(base[field] * multiplier - observed[field + "Cost"]) < 1e-10, model + " " + field);
    }
  }
  assert.equal(covered.size, prices.length);
  console.log("Validated", profiles.length, "model profiles, two direct request samples and", prices.length, "tariff cases against", tree);
}
