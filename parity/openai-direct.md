# OpenAI profiles and stateless direct agent turns

This is the `agent` RPC's model loop, **not** the v4 loopback-only
`chat.send` or `sessions.send` service. Configuring a model does not
start a run or prove an entitlement. Executing `agent` can send session
history, prompts, recalled memory, tool definitions and tool results to the
configured provider and incur API charges. Only configure a trusted instance
and allowed tools. A ChatGPT subscription is not an API key.

## Selection

The release and main [contract inputs](modern-gateway.md#test-inputs)
declare eight non-deprecated GPT-6 profiles in
[the OpenAI plugin](https://github.com/openclaw/openclaw/blob/0f68edcaed4adacaf1ce2df4d887bf603949b664/extensions/openai/openclaw.plugin.json).
`models.list` shows native input capabilities, context and thinking options.
Model capabilities are **not** supported transport modalities: this runtime
sends text only. No model or provider becomes the default just from listing
these profiles.

For example, the following is a provider configuration fragment, not a
command to send a prompt. Keep the key out of configuration and logs. The
key can be supplied as `OPENAI_API_KEY` in the service environment.

```json
{
  "models": {
    "providers": {
      "openai": {
        "api": "openai-responses",
        "models": ["gpt-6.3-astra"],
        "params": {
          "maxTokens": 4096,
          "parallelToolCalls": false,
          "textVerbosity": "low"
        }
      }
    }
  }
}
```

Select `openai/gpt-6.3-astra` explicitly with `sessions.create` or
`sessions.patch`. The `agent` RPC's `thinking` parameter takes precedence
over stored `thinkingLevel`, then provider params, then medium. Standard
Astra 6.3 effort values are `low`, `medium`, `high`, `xhigh` and `max`.
`persistent` is a separate explicit opt-in for this model on the official
Responses route only. A model change that would invalidate an existing
Persistent selection must clear or replace that selection in the same patch.
The mode does **not** extend RPC timeouts or create a 24-hour background job.

The native Responses route requires `openai` and exactly
`https://api.openai.com/v1`. It accepts only the eight profiles above; on
other models keep the existing route. A GPT-6 profile explicitly targeting
the official Chat Completions endpoint via its standard v1 base also gets
the model-specific defaults, using the Chat wire format. Non-OpenAI
compatible servers and the separate website route are not Responses
transports. Neither direct route borrows website credentials, tries a
second provider after failure, uses proxy discovery nor follows redirects.
Only optional `OpenAI-Organization` and `OpenAI-Project` extra headers are
supported. A successful `agent` dispatch is not a completed turn: inspect
`runtime` and `agent.wait`.

## Wire contract

- Default tool parallelism and text verbosity come from the upstream
  [model profile](https://github.com/openclaw/openclaw/blob/0f68edcaed4adacaf1ce2df4d887bf603949b664/extensions/openai/model-profiles/openai.yml).
  Explicit `parallel_tool_calls`/`parallelToolCalls` and
  `text_verbosity`/`textVerbosity` override them. Chat sends `verbosity`
  and `max_completion_tokens`. Responses sends `text.verbosity` and
  `max_output_tokens`. The local tool loop still executes sequentially.
- The request accepts one token limit (16 to 128,000), `default` or
  `priority` service tier, optional text/JSON/JSON-schema output format
  and a supported effort. Priority is never implicitly enabled. Unsupported
  fields (including sampling and tool overrides), conflicting aliases and
  incompatible routes fail instead of silently mutating a request.
- Responses sends `store:false`, requests encrypted reasoning and flattens
  only policy-selected function definitions. Tool batches are checked for
  known names, unique IDs and object arguments before any execution. Each
  execution still passes through the existing Rust tool runtime policy.
- [Persistent](https://developers.openai.com/api/docs/guides/persistent-reasoning)
  omits effort, sets the experimental deadline to `24h` and adds the hosted
  clock. After a function call, the next request replays the exact previous
  input and output items, including deadline, timing, clock and encrypted
  reasoning, followed by the matching tool results. Missing state,
  incomplete responses, repeated calls or a changed deadline stop the
  turn. Neither server-side continuation IDs nor background execution are
  used. The replay state is scoped to one in-memory turn, not restored on
  restart and never written to the session history by this adapter.
- Boundaries: non-streaming JSON, no remote hosted tools other than the
  required clock, no live billing lookup, 4 MiB per reply, 16 MiB
  serialized request, up to 64 calls per batch and existing local runtime
  and transcript limits. These are safety bounds, not model limits.
  `store:false` is not a guarantee of zero provider retention.

## Separate inline audio option

The standalone gateway requires a configured credential for `agent` and
`edge.voice.transcribe`. Voice transcription now requires administrator
authority on WebSocket, including the legacy offline modes. The gateway
control API requires its configured bearer credential. Use a private, trusted
transport; never put an actual key or recording in documentation or logs.

For Astra, separately set `models.providers.openai.allowAudioTranscription`
to `true` on the official Responses configuration above. Even then, an
`edge.voice.transcribe` request must explicitly supply provider `openai`,
model `gpt-6.3-astra`, `mimeType` (WAV, MP3, M4A/MP4, OGG or audio WebM)
and `audioBase64` (standard Base64 of the recording, not a URL). Optional
`language` and `hintText` are sent with the recording to the OpenAI API.
These requests may incur charges. The Rust adapter has a 4 MiB decoded
limit; existing transport frame limits apply first. In particular, the
control HTTP request limit is 256 KiB including its JSON/Base64 overhead.
The upstream 50 MiB encoded ceiling is **not** the local limit.

The direct route accepts no local path, never sends the old `audioPath`
to a remote provider, and never substitutes simulated output for missing
credentials, failed requests or partial transcripts. No paid inference or
live recording is used in tests. The audio fixture checks HTTP shape and
completed transcript extraction, not real speech recognition.

## Cost window

`usage.cost` requires gateway authentication. It returns UTC `daily`
and `totals` records and legacy `summary` / `tokens` projections. It
covers direct text model **responses** (including repeated tool rounds), not
guessed tokens from security events. The pre-existing `actions` counters
describe retained session counters, not the cost period.

By default the scope is `main`, last 30 UTC days. Use `agentId` for
one agent, **or** `agentScope: "all"` for authorized aggregate use.
The ledger keeps the newest 8,192 entries in the current process only.
`coverage.evicted` marks an incomplete retained window. It stores day,
agent, model, totals and a one-way session-instance tag, never requests,
audio, model text or credentials.
Network failures without a response, other providers, local chat and
transcription are outside this ledger. A completed HTTP response without
usable usage data counts as missing rather than estimated zero usage.

Amounts are estimates in USD, **not an invoice**. The rate table reflects
the pinned plugin, not current market prices. As in the upstream calculator,
cached prompt tokens count toward the 272,000-token boundary and are
subtracted from ordinary input. The selected prompt tier applies to the
whole request. Served service tier overrides requested tier. The estimator
recognizes default, Fast/priority and flex rates; unknown rates do not get a
default price. A valid provider-reported cost replaces the estimated total,
not the estimated component rates. No estimated or reported amount is a
quota balance.

The local `sessions.usage` view joins that ledger to retained sessions
by a digest of the key and instance ID. Resetting a key does not transfer
the old charges to the new conversation. Retained replies for old or
deleted instances can still contribute to the process-level `usage.cost`.
`sessions.usage` separates messages, tool results and security decisions
from provider tokens. It supports an exact key, agent selection, UTC dates
or preset ranges, literal key/title/label search, selected days and sessions,
sorting by cost, recency, tokens or messages, and bounded offset pages.
Totals and breakdowns cover all matching rows, not just the displayed page.
The default scope is the main agent unless a key selects a different one.
No transcript-text search or historical family merge is performed by this
endpoint. Unsupported overview, time-zone and archive options are rejected.
The existing `sessions.usage.timeseries` and `sessions.usage.logs` are
separate history-event views, not provider billing or call logs.

## Verification

Run the [gateway replay procedure](modern-gateway.md) against each **trusted**
pinned source tree. `check-openai-profiles.mjs` imports that checkout's
model profile policy with Node 24+ and compares the eight catalog entries
and a two-request Persistent exchange. Rust loopback fixtures use a dummy
key; they check paths, headers, transformed bodies, continuation, malformed
replies and failure handling. No live inference or account check is needed.
