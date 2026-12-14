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
or presets, selected days, hours and sessions, a recent-key roster, and
bounded pages. Default to the main agent unless a key selects another.
`agentScope: "all"` explicitly expands that selection and is incompatible
with a key or agent. The authenticated v4 gateway keeps these reports
admin-only and unadvertised. An operator read/write scope is insufficient.

- `projection: "overview"` fixes the page size at 50, matching the pinned
  handler. A non-projected sort or query uses `limit` (1 to 1000).
  The table includes matches; the accounting set additionally intersects
  `selectedSessions`. Paging and `recentKeys` restrict displayed rows,
  not accounting. A selected UTC hour matches whole sessions. Selected
  days restrict compact row and table totals; `costDaily` and `modelDaily`
  retain the other calendar dates for the otherwise matching sessions.
- Search labels, keys and IDs with bare text or named fields. Quotes
  retain spaces. Only the `key`, `id` and `session` fields interpret `*`
  and `?` as wildcards. Example: `agent:main key:*:session:* mintokens:2k`.
  Selected categorical terms such as repeated model names are alternatives.
  Numeric bounds accept decimal `k` and `m` suffixes. Unlike upstream,
  malformed or unsupported terms are errors, not ignored warnings.
- Groupings report observed agents, channels, models and provider. Missing
  display attribution can come from the largest compatible measured model
  total, never overwriting a conflicting override. Tool results are not
  invocation counts. The `coverage` fields flag unavailable error and
  invocation counts. No transcript-text search, tool-name or chat-type
  indexing, historical/archive or creator merge, latency estimates,
  non-UTC conversion, context weights or durable cost ledger is implied.
- `sessions.usage.timeseries` with `key` reads measured responses for the
  current instance, in timestamp order. Up to `maxPoints` buckets (default
  200, maximum 1000) carry cumulative cost and token totals. Missing provider
  counts are reported separately. As in the upstream handler, date bounds
  on this endpoint accompany `selectedDays`. The legacy `sessionKey`
  spelling still returns a local history-event timeline, not billing.
- The v4 WebSocket `sessions.usage.logs` is a separate, content-bearing
  admin read. For a main-agent local chat it returns the latest plain user
  and assistant turns in chronological order (default 200, maximum 1000).
  Previews stop at 2000 UTF-16 code units plus an ellipsis. Commands, tool
  output, injected turns and recognized inbound envelopes are omitted, not
  rendered. This is not secret scrubbing: treat user and model text as
  private. No per-message cost is invented. Older transports retain their
  separate history-event view.

## Verification

Run the [gateway replay procedure](modern-gateway.md) against each **trusted**
pinned source tree. `check-openai-profiles.mjs` imports that checkout's
model profile policy with Node 24+ and compares the eight catalog entries
and a two-request Persistent exchange. Rust loopback fixtures use a dummy
key; they check paths, headers, transformed bodies, continuation, malformed
replies and failure handling. No live inference or account check is needed.
