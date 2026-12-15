# OpenClaw v4 gateway interoperability

## Local settings and session cards

### When the updater should say no

The Rust service is not a managed JavaScript checkout. It used to report
an update and restart as successful when it had performed neither.
A valid `update.run` request to this unmanaged service now gets a
**handled refusal**, not a job. Check the application result even when
the outer request succeeded:

```json
{
  "runId": null,
  "ok": false,
  "code": "unmanaged-package-install",
  "message": "Update this installation with its original installation method.",
  "result": { "status": "skipped", "reason": "unmanaged-package-install" }
}
```

There is no restart token, handoff or sentinel. The service does not
look for Git, run a package manager or echo session delivery details.
It accepts the existing optional session key, note, delay and positive
timeout parameters. A missing parameter and an explicit null are not
interchangeable. Checkout or installation objects are not supported.

On a signed v4 administrator connection, `update.status` accepts `{}`
or `{"refreshCheckout": false}`. It reports `sentinel: null` and
`updateAvailable: null`. The second null means **no cached offer**, not
that an online check found the installation current. An explicitly
configured `update.channel` can add `effectiveChannel`. Requests for a
fresh checkout check are unavailable.

### Preview one conversation

A signed v4 local reader can send
`{"sessionKey":"agent:main:webchat:dm:example"}` to
`controlUi.sessionPreview`. Use the actual key returned by the local
session list. A successful card includes the resolved key and agent
ID. Text fields are optional. The title, derived title and latest
message preview each fit at most 200 UTF-16 code units without
splitting a Unicode scalar. This upper bound does not restore text
trimmed earlier by the session list.

A valid but unavailable key produces `{"status":"unavailable"}`.
This includes other agents' keys, cron sessions, subagents, archived
or snoozed rows and mismatched local routing metadata. Only the
ordinary local catalog is searched, not a provider or a shared
project. The card does not contain conversation history, routing
destinations, agent credentials or the underlying session ID.

### Choose a voice preference without starting audio

`tts.personas` still lists the single-owner configuration. On signed v4
connections, operators with write or admin scope can now call
`tts.setPersona` with `{"persona":"guest-2"}` if that ID is configured.
The reply and subsequent list use the canonical ID. Unknown IDs and
display labels are not guessed; the previous choice survives a bad
request.

To select no persona, pass `{"persona":null}`. A blank string, `off`,
`none` and `default` also mean no selection. This overrides a configured
default rather than restoring it. An omitted field or additional field
is rejected. A preference survives the client disconnect but not a
restart of the local Rust service. A configured preferences file
remains unsupported.

This only changes the gateway's in-memory preference and the active
ID returned by the signed persona list. It does not change legacy
`tts.status`, provider credentials, synthesis or audio output.

### Verification of this increment

| Windows x64 GNU (Rust 1.83.0) | Passed / failed / ignored | Optimized executable SHA-256 |
| --- | ---: | --- |
| Default | 641 / 0 / 2 | `b03af734bf3819f8b205546fa9564e645222ec417466824ae2185699e1987eef` |
| SQLite feature | 645 / 0 / 2 | `456550f4216cf434c1282a6553a036785e799f0ee22e04615f327e9746018d89` |

Both executables passed the authenticated local CLI smoke and compiled
method inventory check. Both profiles passed strict all-target Clippy.
Formatting and 63 nonempty CP1 selectors passed. Each pinned client
was checked against 13 wire cases and 213 RPC samples per profile.
The two opt-in cases are separate, not counted as passing here.
The Windows process check does not establish graceful signal shutdown
on Linux or any external service behavior.

The selectors matched 220 distinct passing test names per profile.

### Repeat these comparisons

Use the per-profile test log and the checked-out upstream source as in
the local session examples below. Only pass reviewed source from a
matching pin. These scripts replay selected upstream code and compare
the resulting objects with Rust, not an installed gateway.

```sh
builder="$OUT/node_modules/esbuild"
node scripts/parity/check-update-state.mjs "$TEST_LOG" \
  "$UPSTREAM/src/gateway/server-methods/update-run.ts" \
  "$UPSTREAM/src/infra/update-runner-install-surface.ts" \
  "$UPSTREAM/src/infra/update-channels.ts" \
  "$UPSTREAM/src/gateway/server-methods/update-status.ts"
node scripts/parity/check-session-hover.mjs "$TEST_LOG" \
  "$UPSTREAM/src/gateway/server-methods/control-ui.ts" \
  "$UPSTREAM/src/shared/text-truncate.ts" \
  "$UPSTREAM/packages/normalization-core/src/record-coerce.ts" \
  "$UPSTREAM/packages/normalization-core/src/utf16-slice.ts" "$builder"
node scripts/parity/check-speech-choice.mjs "$TEST_LOG" \
  "$UPSTREAM/src/gateway/server-methods/tts.ts" \
  "$UPSTREAM/src/tts/tts-settings.ts" \
  "$UPSTREAM/packages/normalization-core/src/string-coerce.ts" "$builder"
```

The updater comparison uses the unmanaged, non-container refusal
and a status with no active run, cached offer, schedule or sentinel.
The hover comparison covers parsing and projection, not host
discovery. The persona comparison uses an inert preference writer;
it verifies selection, clearing, rejection and later reads. Signed
client tests of the Rust service run separately on loopback.

## Trim and delete notifications

A local client using `sessions.compact` with an explicit `maxLines`
now gets an error for an absent session. A retained empty local chat
reports `compacted: false` and “No chat history to compact.” An
already-short history also remains unchanged. Neither no-op causes a
`sessions.changed` event. A completed trim carries `compacted: true`
and keeps the keyed local `historyReset` hint.

A successful `sessions.delete` publishes one keyed removal and an
unkeyed roster refresh. Only the keyed notice carries the reset hint.
Deleting an already absent key does not rewrite the local snapshot
or tell any view to reset. Messages and archive paths are not included
in either notice.

This is local line trimming and local roster invalidation. It does
not implement model-based compaction, remote storage, terminal drain,
or worktree preservation. Without `maxLines` the existing bounded
local default still applies.

### Fixed tests and newer upstream sources

The executable comparisons below use the fixed v2026.12.11 and
`216226e6e0f9` inputs. A separate source check on 2026-12-15
compared each pin with [v2026.12.12](https://github.com/openclaw/openclaw/tree/7ee53dbe2ecd10dd503a769da5d1395b4fa25e36)
and [a development snapshot](https://github.com/openclaw/openclaw/tree/d6c2bfa404cb786dbbbc5159e5e13ce116fb8e4c),
respectively. The three TypeScript fragments selected by
`check-trim-notices.mjs` were byte-identical to their paired
counterparts. The surrounding handlers have changed, so this is
not an end-to-end test of either newer build.

### Verification of this increment

| Windows x64 GNU (Rust 1.83.0) | Passed / failed / ignored | Optimized executable SHA-256 |
| --- | ---: | --- |
| Default | 679 / 0 / 2 | `c3baceff8addf6cc1436a59c7582de54b1eb41064e2ad9d36498745be52bd844` |
| SQLite feature | 683 / 0 / 2 | `88e842c4b947f271b930fec5e8f9ce4613347d42446cb7fa83038dc2a6094dcd` |

Both executables passed the authenticated local CLI smoke and compiled
method inventory check. Both profiles passed strict all-target Clippy.
Formatting and 68 nonempty CP1 selectors passed. Each pinned client
was checked against 13 wire cases and 261 RPC samples per profile.
The two opt-in cases are separate, not counted as passing here.
The Windows process check does not establish graceful signal shutdown
on Linux or any external service behavior.

Each profile covered 257 distinct CP1 test names. At each pin, the notice comparison matched four synthetic mutation and no-op paths.

### Reproduce the notice comparison

Supply one pinned checkout at a time and the unfiltered Rust test output:

```sh
node scripts/parity/check-trim-notices.mjs "$TEST_LOG" "$UPSTREAM" "$ESBUILD"
```

The checker runs only the two source-pinned emission paths with an
inert receiver. It compares the method, mutation result, keyed versus
unkeyed audience, reason, and compaction flag. It does not run either
upstream mutation, read a transcript, or connect to an agent.

## Reading a branch menu

A local client may request `sessions.branches.list` before the first
message. For an admitted, uncreated key the answer is
`{"branches":[]}`. No session is created. An invalid key, a mismatched
agent, or an entry selector on a list request is still rejected.
Rewinding, forking or switching an unknown conversation is still an
error.

An existing `sessions.subscribe` listener can tell what changed from
the `sessions.changed` payload:

| Action | Reason | Session to refresh | History reset |
| --- | --- | --- | --- |
| Create | `new` | New session | Absent |
| Fork | `fork` | Child session, not the original | Absent |
| Rewind | `rewind` | Original session | True |
| Switch | `branch-switch` | Original session | True |

Clients checking for `new` after a fork or `switch` after a leaf
change should use the new reasons above. The event carries a key, not
the editor content. Refresh from the acknowledged local session; this
does not grant access to a different agent or remote project.

### Verification of this increment

| Windows x64 GNU (Rust 1.83.0) | Passed / failed / ignored | Optimized executable SHA-256 |
| --- | ---: | --- |
| Default | 677 / 0 / 2 | `679b3f4dabb48862ea54d4c8c63b41fdf878cb0fd4cf76b67006e23441f234f5` |
| SQLite feature | 681 / 0 / 2 | `164991a1ef97ead08d0f2c336684da9c0b4cd444a33ca211fafc77ad6e599f71` |

Both executables passed the authenticated local CLI smoke and compiled
method inventory check. Both profiles passed strict all-target Clippy.
Formatting and 68 nonempty CP1 selectors passed. Each pinned client
was checked against 13 wire cases and 261 RPC samples per profile.
The two opt-in cases are separate, not counted as passing here.
The Windows process check does not establish graceful signal shutdown
on Linux or any external service behavior.

Each profile covered 255 distinct CP1 test names. At each pin, the branch comparison matched two fresh reads and three lifecycle event projections.

### Reproduce the branch comparison

Run this once per pinned checkout with the full uncaptured Rust test
output. The last argument is the path to the existing esbuild module:

```sh
node scripts/parity/check-branch-notices.mjs "$TEST_LOG" "$UPSTREAM" "$ESBUILD"
```

The checker locks both upstream source files as one pair. It exercises
the fresh read after admission with no stored row. For the mutation
path it reads just the code constructing the notification after a
successful operation and compares the target and reason. It does not
execute the upstream mutations, authorization layer, or database.

## Local session discussion availability

Use `session.discussion.info` to decide whether to show a discussion
link. This local gateway has no discussion provider. For example, a
signed v4 operator with read access can ask about a local main-agent
session key:

```json
{"sessionKey":"agent:main:session:unopened","agentId":"main"}
```

The response is `{"state":"none"}`. Hide the link. This says nothing
about whether the session exists. An operator with write access gets
the same result from `session.discussion.open`: it neither creates a
session nor generates a title, posts a message, or opens a URL.

The gateway checks the authenticated device, operation scope and
target first. An invalid or out-of-scope target fails instead of being
reported as a session without discussions. Supply a local text key
(`main`, `agent:main:main`, or a supported local `session:` or
`webchat:dm:` suffix), optionally with a matching main agent. The
request is closed: an identity field, URL or null agent is not valid.
This implements only the absent-provider branch. A gateway with
discussion plugins needs separate provider, title and failure handling;
a provider failure must not be reported as `none`.

### Verification of this increment

| Windows x64 GNU (Rust 1.83.0) | Passed / failed / ignored | Optimized executable SHA-256 |
| --- | ---: | --- |
| Default | 675 / 0 / 2 | `40b1c11f522f03b12bb03102a50e2cca7693e680dcad68e7482e1f403e2dc025` |
| SQLite feature | 679 / 0 / 2 | `0a201ef59a9e824380e935bed50d5cf67751af84532f85feb2a5f724066fcc03` |

Both executables passed the authenticated local CLI smoke and compiled
method inventory check. Both profiles passed strict all-target Clippy.
Formatting and 68 nonempty CP1 selectors passed. Each pinned client
was checked against 13 wire cases and 261 RPC samples per profile.
The two opt-in cases are separate, not counted as passing here.
The Windows process check does not establish graceful signal shutdown
on Linux or any external service behavior.

Each profile covered 253 distinct CP1 test names. Each upstream pin checked the local no-provider behavior and the request and result contracts.

### Reproduce the no-provider comparison

Use a complete Rust test log with test stdout. Pass one matching pinned
checkout and the local esbuild path:

```sh
node scripts/parity/check-discussion.mjs "$TEST_LOG" "$UPSTREAM" "$ESBUILD"
```

The harness uses the pinned handler through its no-provider branch and
the pinned agent selection functions, with local key parsing, one main
agent and no persisted owner or provider. Twelve successful calls and
four pre-provider refusals are compared per pin. It does not test a
real registry, plugin or store. The contract checker separately runs
the pinned input and result schemas; the v4 client covers signed and
unsigned access, write scope and invalid targets.

## Resetting a session progress card

A session that has never had a card still starts at revision 1 after
a reset. Once there has been a card, clearing it removes all its text
but keeps a revision counter. Resetting the session advances the
counter even when there is no longer a visible card.

For example, put a card at revision 1, clear it with `expectedRevision: 1`,
reset twice, and put a replacement. The replacement now has revision
5, not 3. A delayed clear for revision 3 must leave that replacement
alone. Always use the revision you read rather than guessing the next
one. A clear against the wrong revision returns the current card to
its authorized caller, not confirmation that it was removed.

This concerns resets of the **same key**, not deletion and recreation,
and does not change who can read a card, local storage choices,
or the absence of provider-driven refresh.

### Verification of this increment

| Windows x64 GNU (Rust 1.83.0) | Passed / failed / ignored | Optimized executable SHA-256 |
| --- | ---: | --- |
| Default | 673 / 0 / 2 | `631efc013bc788f47d48ad7a326ea874634d971139b8b39ddd8b45c8d58c644e` |
| SQLite feature | 677 / 0 / 2 | `2ca93d21207b1a0939203a3d2cdd579b88cba5086940fc18221c6c938e0e42e8` |

Both executables passed the authenticated local CLI smoke and compiled
method inventory check. Both profiles passed strict all-target Clippy.
Formatting and 68 nonempty CP1 selectors passed. Each pinned client
was checked against 13 wire cases and 249 RPC samples per profile.
The two opt-in cases are separate, not counted as passing here.
The Windows process check does not establish graceful signal shutdown
on Linux or any external service behavior.

Each profile covered 251 distinct CP1 test names. At each pin, the reset projection agreed on all 13 snapshots.

### Reproduce the revision comparison

Run against the same two pinned OpenClaw sources used for the wire
checks. Pass the complete Rust test log, including test stdout:

```sh
node scripts/parity/check-card-revisions.mjs "$TEST_LOG" \
  "$UPSTREAM/src/session-cards/progress-card-store.ts" "$ESBUILD"
```

The checker runs the upstream reset and update-builder functions on a
one-row fixture. It checks the session filter, absence of a live-only
filter, cleared fields and revision increment. This is not a test of
the upstream SQLite adapter or worker. The separate signed GatewayClient
test exercises repeated resets and stale clears over loopback.

## Check the latest closed transcript

A signed administrator using the [offline snapshot endpoint](#read-only-offline-transcript-snapshots)
can call `transcripts.status` with `{}` to find the last updated session
that contains at least one turn. No selector or other parameter is valid.

The result's `latestTranscript` is a summary, not an array of turns. It
is null when all sessions are empty. The snapshot has no database revision
clock, so the stop time is its update time. A session that started first
can therefore be the latest to finish. Ties favor the later start and
then the lexicographically smaller session ID. The 1 MiB response limit
applies to the entire result, including speaker labels.

Here `enabled: false` describes **capture**, not whether the snapshot
can be read. The provider, configured source and active session lists
are empty. The service does not start recording, load a plugin or
contact a service. The ordinary gateway has no such endpoint.

### Verification of this increment

| Windows x64 GNU (Rust 1.83.0) | Passed / failed / ignored | Optimized executable SHA-256 |
| --- | ---: | --- |
| Default | 671 / 0 / 2 | `774a7c09340259f57b6ad32073eca1d890701e1127d96747e3dc75458389418a` |
| SQLite feature | 675 / 0 / 2 | `67571f593042a6970f1898c7295296cbb61daf3f67b12833d5e5bf5b2c1fbbc8` |

Both executables passed the authenticated local CLI smoke and compiled
method inventory check. Both profiles passed strict all-target Clippy.
Formatting and 68 nonempty CP1 selectors passed. Each pinned client
was checked against 13 wire cases and 249 RPC samples per profile.
The two opt-in cases are separate, not counted as passing here.
The Windows process check does not establish graceful signal shutdown
on Linux or any external service behavior.

Each profile covered 249 distinct CP1 test names. Eight status projections matched at each pin, including empty sessions and ordering ties.

### Reproduce the status comparison

Use the [archive comparison](#reproducing-the-archive-comparison)
with the same Rust test log. The checker also evaluates the pinned
latest-entry query against closed in-memory fixture rows and applies
the pinned final status projection with no capture lifecycle inputs.
This checks filtering, ordering and public fields. It does not run a
database, compare database collation or exercise plugin discovery.

## Moving through local chat history

Ask for the latest messages with, for example,
`{"sessionKey":"main","limit":10}`. Save `deltaCursor` if you want to
watch for new messages. Use the response's **olderCursor** to move
backward instead. Pass that opaque value as `cursor` with the same
`sessionKey` and projection options. To move toward the tail, do the
same with **newerCursor**. Neither direction repeats the anchor.
An offset page may also include `nextOffset`, but a numeric offset can
shift as messages arrive. A page cursor can follow the original boundary.

Use `messageId` for a first window around one known local message. An
optional `sessionId` can confirm its generation. Do not send a standalone
`sessionId`, combine `offset` with `messageId`, or mix either selector
with a cursor. These combinations and malformed page tokens are errors,
not requests for the latest message.

The client must still be allowed to read the selected session. A token
does not select a different one. The local source field binds the key,
generation and projected prefix. Appends preserve the prefix. A stale
boundary returns an empty `messages` array with `windowReset: true`;
fetch a new tail rather than advancing. The existing append-only delta
protocol still uses `kind: "delta"` or `kind: "reset"`, which is separate.

The local reader projects retained plain messages and accounts for the
serialized message-array size. A too-large required message fails rather
than leaving a hole beside the anchor. Reduce `maxChars` on a fresh
window, or increase `maxBytes`. The byte limit here does not include
the entire transport frame. These tokens are not for use across
implementations: an upstream database source is not a Rust session.

### Verification of this increment

| Windows x64 GNU (Rust 1.83.0) | Passed / failed / ignored | Optimized executable SHA-256 |
| --- | ---: | --- |
| Default | 669 / 0 / 2 | `0bf81034e442cc1876a0acdadf99469ee209f402647b8451a923f3ca4126dd26` |
| SQLite feature | 673 / 0 / 2 | `44ea76be1bc336177b6c87422bf0b54e2f6ba115c6d21d2a7b0a1ba7d3ebfe8d` |

Both executables passed the authenticated local CLI smoke and compiled
method inventory check. Both profiles passed strict all-target Clippy.
Formatting and 68 nonempty CP1 selectors passed. Each pinned client
was checked against 13 wire cases and 241 RPC samples per profile.
The two opt-in cases are separate, not counted as passing here.
The Windows process check does not establish graceful signal shutdown
on Linux or any external service behavior.

Each profile covered 247 distinct CP1 test names. Both pinned range and cursor comparisons passed 100 windows and five selector errors per profile.

### Reproducing the history comparison

```sh
node scripts/parity/check-history-windows.mjs "$TEST_LOG" "$UPSTREAM" "$OUT/node_modules/esbuild"
```

The fixture has seven synthetic plain messages, each with one ID.
It compares visible IDs, both encoded cursors, offset boundaries and
selector errors with the reviewed upstream TypeScript range and cursor
functions. The upstream helper reads the same message IDs through its
own metadata convention. A closed fixture-only schema hook accepts only
these seven IDs, both directions and the exact session and source.
This differential exercises wire encoding and ranges, not Zod validation. A separate signed client walks a completed
local exchange and checks that a different session cannot be selected
by reusing a cursor. This is not a test of durable transcript databases,
grouped tool output, short links, hidden activity or channel-specific
history rendering.

## Finding a session by its metadata

Use `sessions.list` with `{"search":"sky map","searchTitlesOnly":true}`
to find a saved label such as **Sky—Map**. This filter uses the label and
explicit presentation name, not a title inferred from the first message.
Asking for a derived title or a preview still controls the response.
It does not make private text a way to find the session.

| Field | What matches |
| --- | --- |
| Label or presentation name | Literal text, or words after NFC normalization and punctuation and whitespace folding. |
| Category | The same matching rule, unless `searchTitlesOnly` is set. |
| Session key, ID, public kind, explicit provider, model, or `provider/model` | Literal substrings only, unless `searchTitlesOnly` is set. For example, `map-2` matches the key fragment `map-2`, but `map 2` does not. |

All fields use case-insensitive matching, including both lowercase forms
of Greek sigma. A punctuation-only query still needs a literal match.
An empty or whitespace-only search does not narrow the results. Missing
fields are not filled by opening a transcript or resolving a provider.

To find text in a conversation use `sessions.search` and pass it in
`query`. An optional `scope.search` narrows sessions by metadata first.
Searching for the same body text in both places can exclude the session.
For example, `{"query":"sample question","scope":{"pinned":true}}` searches
the messages of pinned sessions without a separate metadata restriction.

### Verification of this increment

| Windows x64 GNU (Rust 1.83.0) | Passed / failed / ignored | Optimized executable SHA-256 |
| --- | ---: | --- |
| Default | 666 / 0 / 2 | `7f5dfa34504bbeb7c28879479536df5aeb78760f7f3d5d37b84572f90f15c5b4` |
| SQLite feature | 670 / 0 / 2 | `254c3fba06f5152330d6993f4d731c8bf31ea966871688f3106d1506de1daae2` |

Both executables passed the authenticated local CLI smoke and compiled
method inventory check. Both profiles passed strict all-target Clippy.
Formatting and 68 nonempty CP1 selectors passed. Each pinned client
was checked against 13 wire cases and 241 RPC samples per profile.
The two opt-in cases are separate, not counted as passing here.
The Windows process check does not establish graceful signal shutdown
on Linux or any external service behavior.

All 68 selectors matched at least one passing test (244 distinct names per profile). Each profile matched the same 46 metadata queries in each of two cache orders at both upstream pins.

### Reproducing the metadata comparison

```sh
node scripts/parity/check-roster-search.mjs "$TEST_LOG" "$UPSTREAM" "$OUT/node_modules/esbuild"
```

Compare the Rust fixture to the pinned upstream filter on a direct
session with explicit model metadata. The same 46 queries run in both
orders to exercise cached fields. This compares static matching, not
upstream delivery channels, inferred model selection, group labels,
activity predicates, database reads or other session visibility rules.
Unicode versions in Rust and the JavaScript engine can also differ.
The signed client checks first-message exclusion and explicit text search
separately. Neither requires reading personal messages.

## Read-only offline transcript snapshots

Use this opt-in mode for **one synthetic, closed snapshot**, not for
recording. It listens on authenticated loopback only. It has no capture
device, model, provider, path parameter, file browser or persistent archive.
The ordinary gateway does not advertise or serve transcript reads.

### A small example

`gateway run --transcript-stdin` reads one UTF-8 JSON object to EOF on a
nonterminal pipe. Use the existing local gateway-token option, for example
the process-local `OPENCLAW_RS_GATEWAY_TOKEN` environment variable supplied
by an isolated test harness. Do not include a real credential in a command,
a transcript or a saved fixture. The archive refuses an empty token, an
overridden gateway URL or audit-only mode. The mode uses a standalone,
fixed `127.0.0.1:18789` endpoint, not a preexisting gateway, and skips the
ordinary TOML, local-store and model initialization path.

```json
{
  "version": 1,
  "sessions": [
    {
      "sessionId": "sketches",
      "title": "Sketch club",
      "providerId": "fictional",
      "startedAt": "2026-03-20T10:00:00.000Z",
      "stoppedAt": "2026-03-20T10:30:00.000Z",
      "utterances": [
        {"sequence": 1, "text": "Context:"},
        {"sequence": 2, "text": "Draw a triangle."}
      ]
    }
  ]
}
```

Only a signed v4 operator with `operator.admin` can read this content.
A read or write scope by itself is insufficient, even though the
portable policy classifies these methods as read operations. Anonymous,
legacy and unsigned administrative requests cannot read the archive.
No other RPC is available on this endpoint. Stopping it discards the
in-memory data; replacing it requires starting a new instance.

### Requests

| Method | Example parameters | Behavior |
| --- | --- | --- |
| `transcripts.list` | `{"query":"triangle","limit":1}` | Lists summaries newest first. Equal dates sort by session ID. |
| `transcripts.get` | `{"selector":"2026-03-20/sketches","includeUtterances":true,"limit":1}` | Reads one stored row. Here that row is a prompt echo, so the page is empty **and still has a next cursor**. |
| `transcripts.export` | `{"selector":"2026-03-20/sketches","format":"jsonl"}` | Returns bytes encoded as base64, their decoded size, a MIME type and a suggested filename. No file is written. |

Use the returned selector and opaque cursor, not a filesystem path or
an offset. Keep the same filters when continuing a page. Listing also
accepts `agentId`, `accountId`, `providerId`, inclusive `startedAfter` and
exclusive `startedBefore`. The text match is literal, with ASCII case
folding over the supplied fields. There is no search of hidden URLs or
external data. Limits default to 50, with maxima of 200 for lists and
100 for paged utterances. The `query` bound is 256 UTF-16 code units.
The response omits utterances unless explicitly requested.

Without a cursor, limit or query, `get` returns the legacy recent window
(up to 2,000 utterances, text truncated safely to 4,000 UTF-16 code units,
no per-turn IDs). Legacy presentation and Markdown export sort timed
runs in speech order. A missing start time fences off the runs around
it. Paged reads and JSONL preserve append order. Speaker labels are
disambiguated in append order before prompt echoes are filtered out,
so skipped text cannot renumber subsequent speakers. The only export
formats are `markdown` and `jsonl`. Treat the decoded text as untrusted
data, not active content.

### Boundaries

- Input is at most 6 MiB, 64 sessions, 8,192 total turns and 16 KiB of
  text per turn. Structural, size or date errors reject the entire input.
  Session times use canonical millisecond UTC, as above. Sequences must
  increase within each session and fit in a nonnegative JS safe integer.
- IDs accept a restricted ASCII alphabet and no path separators. Session
  selectors must be unique ignoring ASCII case. Sessions may add
  `accountId` and `agentId`. A turn may add `id`, `startedAt`, `endedAt`,
  `speakerId`, `speakerLabel` and the boolean `final`. Unknown fields,
  positional rows, terminal escape bytes and bidirectional overrides are
  rejected. Tabs and line breaks in text are rendered as literal escapes.
- List and get responses are limited to 1 MiB, **including** legacy
  reads (stricter than upstream's large legacy window). Request a smaller
  page if necessary. Decoded export bodies are limited to 4 MiB. Overflows
  fail rather than presenting incomplete results.
- This is an in-memory projection for closed, post-hoc data. There is no
  live status or subscription, summary generation, historical database
  migration, speaker identification, source-URL handling or recording.

### Verification of this increment

| Windows x64 GNU (Rust 1.83.0) | Passed / failed / ignored | Optimized executable SHA-256 |
| --- | ---: | --- |
| Default | 664 / 0 / 2 | `d9c7a84f5518eff636bf6259eb706601468a7461246d7aeadd5e892cc6ce36ff` |
| SQLite feature | 668 / 0 / 2 | `e5c3779b26b99ec82d9b5b8b1c1ec995da8a7ed6b9405f5c739fa2fd8485b45e` |

Both executables passed the authenticated local CLI smoke and compiled
method inventory check. Both profiles passed strict all-target Clippy.
Formatting and 68 nonempty CP1 selectors passed. Each pinned client
was checked against 13 wire cases and 241 RPC samples per profile.
The two opt-in cases are separate, not counted as passing here.
The Windows process check does not establish graceful signal shutdown
on Linux or any external service behavior.

The selectors matched 242 distinct passing test names per profile. For both profiles each pinned upstream source independently matched six list, five read and two export projections. The optimized CLI also refused four startup cases: missing authentication, an overridden gateway URL, audit-only mode and empty input. These checks do not establish live recording or all upstream transcript behavior.

### Reproducing the archive comparison

Use one reviewed upstream checkout and one profile's Rust test log.
The comparison rejects unknown or mixed upstream source identities.

```sh
node scripts/parity/check-transcript-archive.mjs "$TEST_LOG" "$UPSTREAM" "$OUT/node_modules/esbuild"
```

The check uses the upstream public library, cursor, projection, speech
ordering, artifact and speaker logic with three synthetic sessions.
Callbacks supply the expected database rows. The comparison does not
exercise database queries or collation. Only canonical UTC dates and IDs
are used; the checked subset does not include general ANSI parsing, source
locator normalization, long-text truncation or summary rendering. Rust
unit tests cover the local input limits separately. The signed client
test uses a second private loopback listener and checks both admission
and refusal, separately from the ordinary gateway.

## Observing an active conversation

A signed v4 local reader can ask for a small completion signal on a
live connection. This is a separate step from subscribing:

1. Subscribe to the conversation with `sessions.messages.subscribe`, or
   subscribe to the local roster with `sessions.subscribe`.
2. Set `sessions.observer.visibility` to `{"visible":true}` on that same
   connection. The reply is `{"ok":true}`. Visibility by itself does not
   subscribe the reader to any sessions.
3. A committed local assistant reply can now produce a
   `session.observer` event. Its payload contains the session and agent
   keys, a local revision, an update timestamp, a short fixed headline
   and `health: "done"`. If both subscriptions apply there is still only
   one observation per reply.
4. Send `{"visible":false}` to stop these signals. This does not
   unsubscribe the reader from regular events.

The visibility flag belongs to one connection. A reconnect starts hidden;
an old update is not replayed when visibility returns. The signal is not
a transcript, a model-generated judgment, a warning or a claim about work
outside the local reply. A request accepted into a queue, a user message
or an interrupted turn is not itself a completion. This implementation
does not implement critical broadcasts to hidden recipients, detached
observer workers or persisted observer history.

### A local board consists of tabs only

`board.get` reads the layout for an available local conversation.
A signed v4 connection with an active local profile and read access
is required. The first read can return empty lists and revision zero.
It does not reserve the board. The first successful edit binds it to
the signed actor and this instance of the session. Another device
cannot claim that layout simply by having a higher operator role.

For `board.update`, pass the same session key and an array named
`ops`. Use a signed writer or administrator. Here is one request:

```json
{
  "sessionKey": "agent:main:webchat:dm:example",
  "ops": [
    {"kind":"tab_create", "tabId":"summary", "title":"Summary"},
    {"kind":"tab_create", "tabId":"sources", "title":"Sources", "chatDock":"left"},
    {"kind":"tabs_reorder", "tabIds":["sources","summary"]}
  ]
}
```

The four operations are `tab_create`, `tab_update`, `tab_delete` and
`tabs_reorder`. Each request is bounded to 32 operations and the layout
to 16 tabs. Use lowercase ASCII letters, digits or hyphens in IDs
(1–40 bytes). The default chat dock is on the right. A batch must
validate and persist in full before the in-memory layout changes.
Each accepted, nonempty batch adds one to the revision. The revision
is a result, not a client-supplied write precondition. An empty batch
behaves as a read but still needs write permission. An edit can send the
calling connection a `board.changed` notification with a key and
revision, not the layout.

The response always has an empty `widgets` array. This method provides
no widget renderer, shared board, document access, control grants,
approval workflow, custom markup or action dispatch.

### Hiding a row from Involving Me

From a signed v4 socket with a local profile, read the current `key`
and `sessionId` from `sessions.list`. Send `sessions.setInvolvement`
with the current ID, not a saved ID from before a reset:

```json
{
  "key": "agent:main:webchat:dm:example",
  "expectedSessionId": "id-from-the-current-row",
  "hidden": true
}
```

The reply contains `ok`, the canonical `key` and
`hiddenFromInvolvingMe`. Set `hidden` to false to undo it. Read
permission suffices because this can only affect the caller's own view.
Refresh on a `sessions.changed` event with reason `involvement`.
Repeating a request that leaves the flag unchanged produces no refresh.

The ordinary list does **not** drop the row. Apply this flag only in the
personal view. It also appears on eligible rows in initial subscription
lists, scoped search results and session details. It never removes a
conversation from search, grants membership, changes a pin or updates
activity. A second signed profile cannot see the first profile's choice
by asking as an administrator. The local key is derived from the signed
profile and the session incarnation. A reset discards the old choice.

This covers active, ordinary sessions of the local main agent. No
collaboration service, profile aliases, membership generations, remote
identity resolution or incognito sessions are implemented here. At most
64 profiles can hide a given row at once. Reaching the bound rejects a
new hide without evicting a prior choice; unhide still works.

### Verification of this increment

| Windows x64 GNU (Rust 1.83.0) | Passed / failed / ignored | Optimized executable SHA-256 |
| --- | ---: | --- |
| Default | 654 / 0 / 2 | `5c893d529e0079d818720313f13c29e5724b47c84ef2dea4b5691927f395d9f5` |
| SQLite feature | 658 / 0 / 2 | `73b05743f6cc5bcb84f0c0748f015a5ba94c4ece01f0a13cf1170bfc115dee24` |

Both executables passed the authenticated local CLI smoke and compiled
method inventory check. Both profiles passed strict all-target Clippy.
Formatting and 65 nonempty CP1 selectors passed. Each pinned client
was checked against 13 wire cases and 228 RPC samples per profile.
The two opt-in cases are separate, not counted as passing here.
The Windows process check does not establish graceful signal shutdown
on Linux or any external service behavior.

The selectors matched 232 distinct passing test names per profile.

For each profile, both pinned upstream sources independently matched the eight observer visibility examples, 15 tab batches (including six rejected transactions) and the 11 personal visibility writes with 22 profile projections. These focused comparisons exercise the documented subset, not every gateway handler or live integration.

### Reproducing the local conversation comparisons

Use the exact reviewed upstream checkout, per-profile test log and
JavaScript toolchain from the parity instructions. Each invocation
checks the upstream file identities before running the comparison.

```sh
builder="$OUT/node_modules/esbuild"
node scripts/parity/check-observer.mjs "$TEST_LOG" \
  "$UPSTREAM/src/gateway/session-observer-rpc.ts" \
  "$UPSTREAM/src/gateway/session-observer-audience.ts" \
  "$UPSTREAM/packages/gateway-protocol/src/schema/sessions.ts" "$builder"
node scripts/parity/check-board-tabs.mjs "$TEST_LOG" \
  "$UPSTREAM/src/boards/board-layout.ts" \
  "$UPSTREAM/packages/gateway-protocol/src/schema/board.ts" "$builder"
node scripts/parity/check-involvement.mjs "$TEST_LOG" \
  "$UPSTREAM/src/gateway/server-methods/sessions-mutations.ts" \
  "$UPSTREAM/src/gateway/session-row-presentation.ts" \
  "$UPSTREAM/packages/gateway-protocol/src/schema/sessions-involvement.ts" "$builder"
```

The three comparisons cover eight observer audience combinations,
15 tab batches and 11 personal visibility requests with 22 viewer
projections. Each exercises selected upstream functions with inert
inputs, not a second installed server. Signed client checks against
Rust run separately over authenticated loopback; the hosted CI suite
is a distinct gate.

## Local session activity and inspection

Two existing reads now keep their separate views in sync, and two new
methods report information the local service can actually establish.
These are single-owner paths. They do not unlock the host filesystem,
other devices, external audit databases or active maintenance.

### Search without hiding edits

On a live local chat, call `sessions.files.list` with a `sessionKey`
and, optionally, `search`. After the session edits `USER.md`, a search
for `"  No match  "` returns an empty `browser.entries` but keeps that
change in `files`. Before this fix, the search could hide the edit.
The browser echoes the trimmed search **without changing its case**.
A complete list omits `truncated`. When both are present, `memory.md`
sorts before `MEMORY.md`; they are still different documents.

Only the nine eligible in-memory bootstrap names can appear. Relevance
comes from the matching local writer receipt, not the current query or
a claim that every read was logged. A session reset changes the binding.
There is no recursive traversal, host-path fallback or generic locale
collation. The eight upstream cases compare the browser result and
the independent touched-file name/kind selection against a synthetic
directory. The string normalizer trims a byte-order mark but keeps
U+0085. The tests simulate the directory, path resolution and
metadata for edited files. They do not read any user files.

### Find a message in pinned conversations

On a signed v4 connection, negotiate `personal-session-pins` and
`session-search-match-lines`. After pinning a conversation with that
device, call `sessions.search` with an input such as:

```json
{"query":"loopback response","scope":{"pinned":true},"limit":5}
```

The prefix of a conversation may have been trimmed as older messages
left the local window. Search cannot recover that history. It uses
the same roster and personal pins as the session list, so an unpinned
result cannot leak in from another filter. Do not combine `scope`
with `sessionKeys` or `agentId`. A plain search still accepts those
older filters. Without the match-line capability no line references
are added.

The query accepts up to 4,096 UTF-16 code units. The default limit
is 10 and the maximum is 25. At most 2,000 eligible sessions are
considered. Each inspected message costs its UTF-8 size times the
number of search terms against an 8 MiB work budget. Treat
`truncated: true` as an incomplete result, not evidence that no
other conversations match.

### Inspect a local admission

Use the `runId` returned by the local chat turn on the same signed
connection. Pass `{ "runId": "..." }` to `audit.run.inspect`; then
pass `{ "executionId": "..." }` with the returned execution ID.
Choose one selector per request. Supplying both is invalid. A new
connection does not inherit these receipts.

The result is an admission record. It is **not** proof of who made
the request, an approval or a policy decision. This path labels
coverage `unattributed` and says which evidence is missing. Neither
chat text nor the caller can supply the admission stamp.

### Check the local session store

A signed administrator can call `sessions.storage.status` with `{}`.
One row describes the default local agent. `hotTranscripts` counts
distinct retained, nonempty windows, not messages. In memory,
`databaseBytes` is zero. For an installed JSON store, the byte count
and inventory come from the same successful snapshot. The store
identifier is a logical URI, never the underlying host path.

This service has no cold archive or maintenance process. Their
counters remain zero. The optional SQLite feature is a separate
state backend, not the cold session library. The upstream SQLite
comparison uses an isolated control database, not a user database.

### Verification of this increment

| Windows x64 GNU (Rust 1.83.0) | Passed / failed / ignored | Optimized executable SHA-256 |
| --- | ---: | --- |
| Default | 630 / 0 / 2 | `8d8c78f86415dd9ef53fe66a76a2050d0c89b7976d1808c050242ad256cb1e15` |
| SQLite feature | 634 / 0 / 2 | `83faf60ca9408755ba9304247fbdec36312aa4617f409701010ad0964f95a872` |

Both executables passed the authenticated local CLI smoke and compiled
method inventory check. Both profiles passed strict all-target Clippy.
Formatting and 60 nonempty CP1 selectors passed. Each pinned client
was checked against 13 wire cases and 208 RPC samples per profile.
The two opt-in cases are separate, not counted as passing here.
The Windows process check does not establish graceful signal shutdown
on Linux or any external service behavior.

### Repeat the scoped comparisons

Use the two pinned checkouts described below, each with original LF
source. Repeat for each native profile. Supply the output of the full
serial `cargo test --locked -- --test-threads=1 --nocapture` run,
not a truncated console transcript. These commands use the same
esbuild installation as the schema checks. Use a Node version with
`node:sqlite` for the isolated cold-store control.

```sh
builder="$OUT/node_modules/esbuild"
node scripts/parity/check-transcript-search.mjs "$TEST_LOG" \
  "$UPSTREAM/src/config/sessions/session-transcript-search-policy.ts" \
  "$UPSTREAM/packages/normalization-core/src/utf16-slice.ts" "$builder"
node scripts/parity/check-run-inspection.mjs "$TEST_LOG" \
  "$UPSTREAM/src/audit/execution-identity-context.ts" \
  "$UPSTREAM/src/audit/execution-decision-receipts.ts" "$builder"
node scripts/parity/check-session-storage.mjs "$TEST_LOG" \
  "$UPSTREAM/src/config/sessions/session-cold-storage-inventory.ts" \
  "$UPSTREAM/src/gateway/session-cold-storage-maintenance.ts" "$builder"
node scripts/parity/check-file-browser.mjs "$TEST_LOG" \
  "$UPSTREAM/src/gateway/server-methods/workspace-files.ts" \
  "$UPSTREAM/src/gateway/server-methods/workspace-fs.ts" \
  "$UPSTREAM/src/shared/search-case.ts" \
  "$UPSTREAM/packages/normalization-core/src/string-coerce.ts" "$builder"
```

Run these scripts only on reviewed source. Each comparison is limited
to the selected upstream logic and synthetic controls, not a live
upstream Gateway. Both pinned clients also connected directly to the
local Rust loopback server in the separate v4 tests described below.

## Local avatar and read-only catalogs

Use a signed v4 operator on a single-owner instance. A signed reader
can change **their own** avatar, even without the general write scope.
The new methods are absent from unsigned discovery. Labels are visible
to authorised clients; keep private data out of those labels.

### Change the picture on this device

1. Read `users.self` and use the ID from your current profile.
2. Call `users.setAvatar` with exactly `profileId`, `mime` set to
   `image/png`, and `avatarBase64` (the PNG bytes in standard base64,
   without a data URL prefix). The device must already have the profile.
3. Use the returned `profile` and `avatarRevision`. The revision is
   the SHA-256 of the decoded PNG in hexadecimal followed by `-png`.
   Repeating identical content keeps the same revision. The response
   contains metadata, not the image or an address for downloading it.

This is a narrow image format: 1–512 pixels per side, at most 512 KiB
decoded, 8-bit non-interlaced grayscale, grayscale with alpha, RGB or
RGBA. Re-export without optional metadata or a palette if needed. CRCs,
compressed data length, scanline lengths and row filter tags are
checked before committing. No URL, SVG, file path or system image
decoder is accepted. The current identity and stored state are
rechecked before publication. A different profile ID is rejected.

**Storage and compatibility.** The local profile file is not encrypted.
A profile saved with the new avatar field cannot be read by older
versions that reject unknown fields. Back up the existing profile
before using this feature if you need to roll back. This does not
synchronise images with remote accounts or expose an HTTP asset route.

### Inspect configuration without starting a provider

* `storage.locations.list` takes `{}` and returns `locations`, ordered
  by name. Each item contains only `name`, `provider` and `encrypted`.
  The boolean reports configured encryption intent, not whether a
  passphrase works. The local projection accepts at most 256 entries.
  There is no filesystem or network probe, secret lookup or disclosure
  of a storage destination.
* `tts.personas` takes `{}` and returns `active` and `personas`.
  The active ID is the configured default if present in the list,
  otherwise null. At most 128 personas and 32 provider entries per
  persona are supported. IDs are normalised, including the `edge` to
  `microsoft` provider alias. Labels, descriptions, provider names and
  fallback policy can be returned, but not provider settings. This is
  not a voice service query. A preferences-file override, ambiguous
  aliases or unsupported metadata cannot be projected as a partial
  inventory.

Both methods use a current local configuration snapshot. A changed
authority, shared ownership or custom role definitions prevent a
response. They neither execute tools nor activate plugins.

### Reproduce the scoped checks

Use the pinned LF checkout and native test log described below. With
the same esbuild module as the contract harness, run for **each** pin:

```sh
node scripts/parity/check-avatar-revision.mjs "$TEST_LOG" \
  "$UPSTREAM/src/state/user-profiles-internal.ts" "$OUT/node_modules/esbuild"
node scripts/parity/check-storage-catalog.mjs "$TEST_LOG" \
  "$UPSTREAM/src/storage/locations.ts" "$OUT/node_modules/esbuild"
node scripts/parity/check-tts-personas.mjs "$TEST_LOG" \
  "$UPSTREAM/src/tts/tts-settings.ts" "$OUT/node_modules/esbuild"
```

These compare the upstream ETag formatter, location ordering and
encryption flags, and four speech configuration projections. They do
not execute the upstream database, secret store or speech runtime.
The signed upstream client exercised a valid avatar, identical replay,
invalid input and foreign-profile rejection, and empty catalog reads,
with read, write and administrator scopes on both pins. Populated and
malformed catalogs are tested with isolated fixtures.

| Windows x64 GNU (Rust 1.83.0) | Passed / failed / ignored | Optimized executable SHA-256 |
| --- | ---: | --- |
| Default | 618 / 0 / 2 | `db18d1a136b1326fec94c5af12c2da5e471e021b50c566cad0921907454de85a` |
| SQLite feature | 622 / 0 / 2 | `0e05c54108fee2c281db13f9128f8f145575388fe172b46ea75bad5f6a97220d` |

Both executables passed the authenticated local CLI smoke and compiled
method inventory check. Both profiles passed strict all-target Clippy.
Formatting and 59 nonempty CP1 selectors passed. Each pinned client
was checked against 13 wire cases and 191 RPC samples per profile.
The two opt-in cases are separate, not counted as passing here.
The Windows process check does not establish graceful signal shutdown
on Linux or any external service behavior.

The compiled compatibility command uses its embedded manifest
(`ae9d98c`), not the source of the two SDK builds. The separate
[gap ledger](gateway-gaps.md) compares the signed release and the
development snapshot and records what is still missing.

## Local activity and offline tool usage

The activity revision registered **245** operations and matched **212** core
names on both fixed snapshots (201 advertised). Of the remaining 372
release and 375 development names, 17 have separately verified retirement
responses, not working operations. [The gap ledger](gateway-gaps.md)
separates local functionality from that name inventory.

### Offline tool-usage reports

This gateway supports `toolUsage.status`, `toolUsage.import` and
`toolUsage.reset` for a signed, authenticated v4 administrator on the local
`main` agent. Use the existing single-owner session store. Configured
ownership, role maps and live prompt ranking are not supported. These
methods neither invoke tools nor give callers access to tools.

1. Read `toolUsage.status` with `{"limit":10}` for a ranked summary.
   A real local session key can be included; a ranked prompt snapshot
   is never invented. The `enabled` flag describes live ranking, not the
   availability of offline reports.
2. Preview `toolUsage.import` with `{"sinceDays":14,"dryRun":true}`.
   Review the counts of successful and excluded events. Use the same
   request with `dryRun:false` to commit that import. Imports count
   only the still-visible, uncovered portion of the requested interval,
   not an all-time total. A repeat covering no new events adds no score.
3. `toolUsage.reset` with `{}` clears scores and imported intervals,
   not chat history. It changes the index generation. Reimporting still
   present events after a reset is intentional.

Only runtime-bound completion markers can contribute. The old store format
remains readable, but text-only histories do not retrospectively prove an
execution succeeded. Keep a private backup if switching versions: an
older writer can drop optional measurement fields on the next save.
Missing, inherited, cancelled, pending, failed, unknown and wrapper
events do not add to the score. The report uses core
tool identities only. It does not label plugin, MCP, provider-native or
arbitrary command activity as a measured local core operation.

The numeric oracle runs only the pinned upstream decay and merge helpers
(14-day half-life, 90-day retention). It does not run an upstream tool or
session importer. To compare with either fixed pin, use the LF checkout
from the bundle procedure and the same Rust test log as the schema tests:

```sh
node scripts/parity/check-tool-usage.mjs "$TEST_LOG" \
  "$UPSTREAM/src/agents/tool-usage.ts" "$OUT/node_modules/esbuild"
```

This is not full parity with upstream's SQL index or catalog. There is no
background live-ranking writer, cold-store loader, external plugin
inventory, automatic command activation or access to another agent's
history. The imported history is bounded; results cannot reconstruct a
deleted or truncated session. No raw result text is returned.

### Connection-local activity reports

The v4 `audit.list` and `audit.activity.list` routes share a bounded
view of the signed reader's own local-chat connection. They present
accepted turns in reverse sequence order. A completed request contributes
one start and one terminal event. Cancelling a turn records the result
of cancellation, not a fictitious success. Replaying the idempotency
key of an already accepted turn does not create new events.

For example, send `{"agentId":"main","kind":"agent_run","limit":10}`
to either method. If the response includes `nextCursor`, pass it as
`cursor` to the same method on the same connection. `after` and `before`
are inclusive Unix-millisecond bounds. Use the returned opaque `runId`,
not the raw request identifier, to filter a run.

The response omits message bodies, provider output, account identities,
device IDs and local paths. Activity reports add the v1 event type to
the same metadata projection. They do not expose tool or channel logs.
A session reset, archive or store change can remove a run from this
view. Disconnection ends access. The report is bounded by retained runs
and by a 30-day upper age limit; it is **not** a durable or complete
security log. Turning off `logging.audit.enabled` suppresses new
observations rather than clearing history.

To check the two shapes against the pinned upstream projections, reuse
the LF sources, test log and bundled esbuild dependency:

```sh
node scripts/parity/check-local-audit.mjs "$TEST_LOG" \
  "$UPSTREAM/src/gateway/server-methods/audit.ts" "$OUT/node_modules/esbuild"
```

Only the reviewed projection functions execute. This comparison verifies
field conversion, not upstream event storage, cross-user access, retention
policies, live channels or supervisor-level auditing.

### Verification of local reports

| Native Windows GNU (1.83.0) | Passed / failed / ignored | Optimized executable SHA-256 |
| --- | ---: | --- |
| Default | 609 / 0 / 2 | `fbd22dd53e0ae461abcbc89a6075bf543ae6f15a0ba5f5f80b35fa5b2452310a` |
| SQLite feature | 613 / 0 / 2 | `d2854456d82d54fbd2e2e3ac44c600fbb53a48fc7f1457f37fe322e51fb6d837` |

The base runs do not include the two opt-in tests. The upstream v4
client ran separately on both profiles against each of the two fixed
pins. Each pin/profile checked 13 wire samples and 188 RPC fixtures plus
session access, actual paginated start/finish metadata, idempotent
retry, result redaction, role denial and the import preview. The signed
mock turn uses a local loopback fixture. No new tool is invoked to
produce a usage sample and no external account is needed.

Both executables were rebuilt from the verified package source. Each
passed the local authenticated CLI smoke and the compiled inventory
check. Windows process cleanup is not a Linux shutdown test. Both
profiles passed strict all-target Clippy and format checks. CP1 now
selects both nested Rust suites explicitly and verifies nonempty results.

## Previous local discovery and migration compatibility

| Input | Git commit | Core names matched | Advertised names matched |
| --- | --- | ---: | ---: |
| v2026.12.11 | [15f856a](https://github.com/openclaw/openclaw/tree/15f856ab7c63f5817ca790b51c387292725127cb) | 207 / 584 | 196 / 557 |
| Development, 2026-12-14 | [216226e](https://github.com/openclaw/openclaw/tree/216226e6e0f95893b2c12eade065994e766de7d2) | 207 / 587 | 196 / 560 |

Only two local routes were added; **17** deliberately retired handlers
remained separate from the 240 operations at that revision. They can report
compatibility errors to authorized clients but cannot execute actions.
See the [gap ledger](gateway-gaps.md) for the workload without them.

## Earlier local-read snapshot

| Input | Git commit | Core names matched | Advertised names matched |
| --- | --- | ---: | ---: |
| v2026.12.11 | [15f856a](https://github.com/openclaw/openclaw/tree/15f856ab7c63f5817ca790b51c387292725127cb) | 205 / 584 | 194 / 557 |
| Development, 2026-12-14 | [216226e](https://github.com/openclaw/openclaw/tree/216226e6e0f95893b2c12eade065994e766de7d2) | 205 / 587 | 194 / 560 |

At that revision, 238 Rust declarations left **379** and **382** core names
unmatched respectively. This is an inventory, not a percentage of
functionality. See the [gap ledger](gateway-gaps.md) for ownership limits,
visibility and per-family checks. The separate embedded policy snapshot
is unchanged. Interpret older figures below only at their stated pins.

## Earlier personal sidebar test inputs

The runtime is a Rust implementation, not a bundled copy of the upstream
TypeScript process. Test sources from [OpenClaw](https://github.com/openclaw/openclaw):

| Input | Git commit | Core names matched | Advertised names matched |
| --- | --- | ---: | ---: |
| v2026.12.10 | [0f68edc](https://github.com/openclaw/openclaw/tree/0f68edcaed4adacaf1ce2df4d887bf603949b664) | 198 / 584 | 187 / 557 |
| main snapshot on 2026-12-14 | [ae9d98c](https://github.com/openclaw/openclaw/tree/ae9d98c0c7f056dc4731d176a5c2d6ee8ca17f40) | 198 / 587 | 187 / 560 |

These are exact-name intersections with 231 registered local routes, up from
100 core and 90 advertised matches on the pre-change tree. A name match says
nothing about side effects or payload completeness. The denominator includes
the appended and central tables, excludes runtime plugins, and distinguishes
unadvertised methods from the public list. Earlier snapshots used a different
surface. Do not interpret a changed denominator as removed Rust handlers.
Compared with the previous 27bc906 snapshot, ae9d98c changes no core
names, scope, introduction or visibility fields in the extracted registry.
This pass adds eighteen overlapping routes. **389** core names and **373**
advertised names at the main pin still have no local counterpart.
The two figures overlap and must not be added together.

## What now works

- An upstream **GatewayClient** from each pin connects to a loopback Rust
  standalone server, both with just the configured shared token and with
  an additional ephemeral Ed25519 proof. Tests call health, list scheduler
  jobs, request chat startup, check discovery, enforce read-only scope and
  exercise session creation with a signed operator.write client. An actual HTTP loopback fixture
  answers a text turn, a title, a prediction and a side question; the client checks scope, incognito handling, the event, retried receipt, history
  and search result. It also archives and resumes a session, receives a
  viewer update, transfers a ZIP in chunks and checks that session usage,
  its time series and log previews are denied to ordinary read/write
  scopes, but available to an authenticated admin. The local provider
  mock is not billable, so token totals and time series stay empty.
  The operator subset accepts protocol 4. The live Rust
  CLI consumes the upstream response envelope, including symbolic errors.
- A supplied device proof must be v3, match the key hash and connection nonce,
  be within two minutes, and cover the declared client metadata and scopes.
  It never substitutes for the gateway token/password. There is no pairing
  database, device-token issuance, worker or node admission on this v4 path.
  Explicit unsupported profile selectors are rejected, not silently ignored.
- The original unversioned WebSocket and HTTP envelopes remain available.
  HTTP data endpoints **including webhook ingestion** now use
  `Authorization: Bearer <gateway credential>` when authenticated. The
  control page accepts that credential in memory only. Do not expose plain
  HTTP or unencrypted WebSockets to an untrusted network. An intentionally
  anonymous gateway is restricted to loopback.
- `cron.get`, `cron.scratch.get` and `cron.scratch.set` operate on the selected
  local scheduler store. Scratch is admin-only, never returned in job listings,
  bounded to 256 KiB of UTF-8, and supports compare-and-swap. A stale revision
  returns `ok:false` and the current revision. Clearing a prior value retains
  its revision tombstone until job deletion. The local JSON store is not an
  upstream SQLite database. Do not point it at an upstream data directory.
- `cron.list` supports filtering, compact rows, bounded offset pages and
  snapshot revisions. Supported jobs are still at, every and cron only.
  Names sort by Unicode lowercased text rather than locale-specific ICU;
  delivery previews are rejected, not synthesized.
- `cron.runs` accepts a job ID or an all-job page with status, delivery,
  agent, run ID, query, direction and offset filters. One local dispatch
  receipt is not an agent transcript or evidence of successful delivery.
  Both views omit upstream-only diagnostics and delivery traces. The local
  queue keeps up to 500 runs per job and 4,096 total. Deleted jobs age out
  of memory and are not persisted. File-backed jobs save IDs, timing,
  statuses and an optional opaque local chat binding, not task text. After a restart the
  summary and session fields may be absent. Old version-1 stores without
  run metadata still load. Invalid snapshots or failed replacements leave
  the current scheduler state intact.
- `cron.history` is a v4 authenticated operator read. Use `id` and an exact
  `runId` or `runAtMs` from `cron.runs`. A successful, non-delivering main
  system event with **explicit** `sessionKey: "main"` can reference a local
  main chat that already existed at dispatch. This reads that **live chat
  generation**, not a time slice or a generated answer. Force and due ticks
  both bind the job, run, selected stores and session generation. An unbound,
  legacy, ambiguous, remote, archived, redirected or reset target is unavailable;
  there is no fallback by job text or client-supplied session. Only a retained
  ordinary local conversation can be read. Pages run newest to oldest in
  chronological order per page, up to 200 messages and 4 MiB escaped data.
  The cursor must still match the same retained projection. No isolated sessions,
  arbitrary transcript files, shared roles or delivery records are supported.
- `chat.startup`, `chat.history` and `chat.message.get` read one local session.
  A history cursor returns a delta or an explicit reset on a changed prefix.
  The existing 400-event retained window applies. `chat.metadata` provides
  the local model catalogue and conditional command revisions. Shared-profile
  history, pending inputs, short-ID startup and model-account previews are
  not implemented here. The local command list is empty.
- `config.schema.lookup` reads only the documented local schema, never
  current secret values. Dotted properties, array indices, wildcards and
  sensitive hints work for the supported subset. `.` selects the root.
  The schema describes the gateway document, not the bootstrap TOML file.

### Optional signed-device profiles

Profiles are off unless `device_profiles_path` is set in the local TOML
`[gateway.server]` table. Choose a new absolute filename in a **private**,
trusted local directory, separate from configuration and session stores.
Restart the standalone server to change this setting. Credentialed loopback
and a valid v4 device proof are required: the gateway credential alone does
not select a profile. Back up the file and keep one writer. Contents are
plaintext; Windows inherits the parent directory ACL. The Unix file must
not be accessible by group or other users. Link paths are refused.

- `users.self` and `users.setDisplayName` select the verified device. A
  profile ID in the request cannot select another device. `users.list`
  returns the current profile, or public device summaries to an admin.
  There are no accounts, email links, external roles or Git identities.
- `users.prefs.get` and `users.prefs.set` handle selected keys, compare
  `expectedEntries`, return conflicts and delete with null. Up to 32 changes
  per call, 128 keys per profile and 4 KiB encoded JSON per value. Background,
  attribution identity and automation-dismissal metadata are not generally
  writable. `cron.acknowledgeFailure` uses a current local job and updates
  only the caller's dismissal preference, never the job.
- `users.personalFile.get` and `users.personalFile.set` support one private
  note for the local main agent, up to 4,000 UTF-16 units. Pass null as
  `expectedHash` for an absent note or its prior SHA-256 when editing.
  Notes are not sent to a model or used as instructions. Profile data does
  not enter the ordinary agent workspace.
- The file holds at most 64 device profiles and 4 MiB total. A new device
  key creates a different identity. This is not a migration of an upstream
  account database. Cross-device sync is not supported.

### Local themes and preference events

When redistributing binaries, include the [upstream MIT notice](manifest/openclaw-LICENSE.txt)
for the embedded theme definitions. The parity runtime image installs it
under /usr/share/doc/openclaw-agent-rs/.

When signed local profiles are enabled, `themes.list` and `themes.get`
return the eleven upstream built-in descriptors and this profile's
imported palettes. `themes.set` and `themes.import` require
`operator.write` or administrator scope. Use an unqualified local ID
when importing and `user/<id>` to select it. For example, set
`{"id":"knot","mode":"dark","appearance":{"accent":"#34a7eb"}}`.
Pass `null` to clear an override. Profile defaults are Claw and system
mode. Unsupported explicit modes are rejected; a switch to a
single-mode palette can move an incompatible retained mode.

The Rust gateway stores normalized, inert definitions (4 KiB each) in
the same atomic device-profile store as preferences. It does not
execute plugins, parse arbitrary CSS, fetch artwork, discover additional
themes, configure a system-wide theme or render a UI. Existing profile
limits still apply. Generic preference writes cannot author definitions
or bypass the writer requirement for appearance changes. Successful
changes publish `users.prefs.changed` with the affected keys, never
their values, only to active readers of the same signed profile.
Re-fetch preferences after reconnect. No-op or failed writes do not
produce false notifications.

The descriptor catalogue and token rules derive from OpenClaw's MIT
licensed `packages/gateway-protocol/src/theme*.ts`. See
[upstream attribution](manifest/openclaw-LICENSE.txt). The replay
checks actual returned metadata against the bundled `BUILTIN_THEMES`,
normalizes a palette through upstream code, and compares accepted and
rejected token and ID cases. On these pins the theme results themselves
are TypeScript-only, not covered by a result TypeBox schema.

### Explicit local goals

With authenticated standalone local chat enabled, a verified device with
`operator.write` (or administrator) can add this intent to a normal v4
`chat.send` request. Use a new idempotency key, a current millisecond
timestamp and the current `sessionId` for an existing conversation:

```js
const start = {
  sessionKey, sessionId, idempotencyKey: crypto.randomUUID(),
  message: "Check the two missing cases",
  intent: { kind: "session-goal-start", version: 1, issuedAtMs: Date.now() },
};
await client.request("chat.send", start);
const { session } = await client.request("sessions.describe", { key: sessionKey });
await client.request("sessions.goal.update", {
  sessionKey, sessionId: session.sessionId, goalId: session.goal.id,
  operationId: crypto.randomUUID(), issuedAtMs: Date.now(), action: "pause",
});
```

- `sessions.goal.update` admits pause, block, edit, replace, resume and
  complete. Replacement checks the current session, version and latest
  local user run. `sessions.goal.clear` uses the same identity fields
  without an action. Reset drops the goal and its retry records.
- Start and explicit, idle resume each admit at most one ordinary text turn.
  A busy session can update its status without a new turn. There is no
  automatic continuation, interruption of an already-running turn,
  budget policy, usage-limit enforcement, or `get_goal` tool. Resume places
  the objective and optional operator note in the local prompt instead of
  instructing a model to invoke an unavailable tool. The token baseline
  is explicitly not fresh. Do not infer zero usage from this field.
- The structured goal is shown by `sessions.describe` to the same signed
  device. **This does not make a shared transcript private.** Text sent
  to the model, including start and resume prompts, lives in the ordinary
  conversation. Goals and notes also persist in the session store when
  configured. Neither is suitable for secrets.
- Reuse the same operation ID and identical parameters for retries.
  Retain up to 256 unexpired receipts per session; reject overflow rather
  than forgetting a live retry. Apply the stable release's 24-hour validity
  and five-minute clock-skew bound. Reject stale incarnations and attempts
  to replace a different device's goal. A replay after a restart never
  fabricates a run status if the live run ledger is missing.
- This route is limited to the existing local main-agent session types,
  excludes tools and attachments, and does not implement hosted sharing,
  provider-managed goals or agent scheduling. Local text-only goal and
  card operations accept up to 256 KiB of compact JSON parameters.
  UTF-8 and JSON escapes count toward this limit; the individual text
  limits below also apply.

### Progress cards

A verified device with a local profile can call `progressCard.get` on a
supported main-agent session. With write access it can call
`progressCard.put` to replace that session's card, not merge individual
fields. The first write binds the card to this device. Other devices
receive no card, cannot overwrite it, and receive no change notice, even
with an administrator scope. This is deliberately narrower than hosted
session sharing. Card text is not model input and is never executed here.

```js
const { card } = await client.request("progressCard.put", {
  sessionKey,
  markdown: "Checking results",
  plan: [{ step: "Read the receipt", status: "in_progress" }],
});
// A concurrent replacement wins over a stale clear.
const after = await client.request("progressCard.put", {
  sessionKey, expectedRevision: card.revision,
});
```

A card accepts 8,192 UTF-8 bytes of Markdown and up to 50 steps of up to
512 UTF-8 bytes each. Only one step may be in progress. Limits apply before
removing invisible format characters. Use an empty update for an
unconditional clear. Use `expectedRevision` only for a conditional clear;
a stale revision leaves the current card unchanged. Revisions survive a
clear or reset so that a delayed clear cannot remove a newer card at that
key. A deleted and re-created session row is a new revision history;
fetch the current card anew rather than reusing an old revision.
Same-profile `progressCard.changed` notices carry only the session key
and revision (null on clear), not text. Cards use the configured local
session store. The agent-generated `progressCard.refresh` action, full
sharing policy and remote progress tools are **not** implemented.

### WebSocket liveness and aggregate counters

The v4 transport sends a Ping every 25 seconds when no reply is pending.
The normal grace period is 25 seconds after a successful Ping write,
checked on timer ticks. The main-snapshot browser Control UI has a
90-second deadline and a four-byte sequence: a matching or empty Pong is
accepted; an old nonempty sequence is ignored. The browser copilot uses
the normal path. Writes have a 25-second timeout. A bounded reader can
process Pongs while an RPC is waiting and preserves request order. It
backpressures the socket when full. The legacy wire does not receive these
Pings. JSON tick events are independent.

`system.info` accepts only an empty object on an authenticated v4
operator connection with read access (including compatible write or
administrator grants). Windows and Linux report platform, architecture,
the native gateway PID, server uptime, CPU parallelism available to this
process and aggregate physical memory. Free memory uses Windows available
physical bytes or Linux MemAvailable with a MemFree fallback. This is not
a cgroup limit or a promise of free commit. If counters cannot be read the
request fails; this route is not advertised on unsupported platforms.

Machine name, host name, OS release and Node version are deliberately
empty, even to administrators. No paths, disk or network information,
CPU model, process instance identity, environment, settings, version
inference or other process details are provided. This is a subset of the
upstream schema, not full system diagnostics.

### Local task suggestions

`taskSuggestions.create`, `list`, `dismiss`, and `accept` are distinct
from the existing per-message `session.suggestions.*` API. They use a
volatile, signed-device inbox. Listing requires read scope, creation
and dismissal require write, and accepting requires admin and explicitly
configured **loopback** chat. The source must be an existing unarchived
main-agent chat. An absolute cwd is descriptive metadata only; this
gateway does not open it or create a process. No worktree, cloud
profile, project launch, script execution, or channel delivery is
supported. The default upstream worktree mode is deliberately rejected.

Acceptance requires `{"taskId":"...","mode":"session"}`. The prompt
is submitted through ordinary local chat admission against the same
session ID and store. Only an idle session and a valid text turn of
at most 12,000 characters are eligible; this path never interrupts an
existing turn. A rejected admission stays pending. The receipt means
the turn was admitted, not that the provider completed it. Concurrent
and repeated accepts of a retained task return its original key
without another turn. The terminal chat event belongs to the submitting
connection. Inspect normal session history after reconnect.

The queue retains at most 100 records and 2 MiB of serialized
suggestions across devices. It evicts the caller's oldest dismissed,
then accepted, then pending items, not another profile's work. If the
remaining space belongs to other devices it refuses the request.
`task.suggestion` creation and resolution notices are private to that
profile. A stale source or generation is discarded on the next
operation. Suggestions do not survive server restart.

### Find a local conversation again

An authenticated operator can discover `sessions.catalog.route` for
`catalogId: "rust-local"`. This provider exposes only the local main,
webchat DM and ordinary session namespaces, never terminal histories,
filesystem sessions or other tools' home directories. These are **shared
gateway conversations**, not signed-device private notes. Select `agentId`
explicitly outside main. Search by name, key or thread prefix.

1. `sessions.catalog.list` returns one gateway host and a page of rows.
   Use `metadataOnly: true` for the descriptor alone. Pass a host's
   `nextCursor` as `cursors.gateway` with the same catalog ID and filters.
   A stale cursor is an error: repeat from the first page. A prefix does
   not grant access: require a unique match and use its full thread ID.
2. `sessions.catalog.read` takes the catalog, host and exact thread ID.
   Its cursor pages backward, with each page in chronological order.
   Only visible text turns are returned. No credentials, routing properties,
   command fallbacks or raw tool arguments are included. The local transcript
   retention and text size limits still apply.
3. `sessions.catalog.resolve` returns the current session key and ID, or
   null for an absent generation. `sessions.catalog.continue` requires write
   scope and returns the local key for resuming chat. It does not start a
   turn, create an account or launch a terminal. No foreign import, external
   hosts or cross-profile selectors are implemented.
4. For an idle, ordinary main-agent chat other than the primary session,
   use the full `threadId` with `catalogId: "rust-local"`, `hostId: "gateway"`
   and `confirmNoOtherRunner: true` on `sessions.catalog.archive` (write).
   This changes sidebar visibility, not read access or transcript retention.
   It clears a snooze and prevents a new local chat turn until resumed.
   `sessions.catalog.continue` restores visibility. Repeating a completed
   operation on the same generation is safe. Local run admission is
   conservative: an unrelated busy runner may delay the edit. There is
   no external runner coordination. List hidden rows with `archived: true`
   or include both states with `archived: "all"` in v4 `sessions.list`.

### Live device state

- `presence.activity` records an app interaction only for the calling live
  WebSocket. `presence.query` lists the signed device's own live connections
  and supports person and device selectors. Other profiles are not visible
  even to an administrator. Last activity expires with its connection;
  neither addresses nor location are collected. At most 64 simultaneous
  connections for this feature per device. Enable signed profiles as above.
- `sessions.viewers.set` replaces the calling signed connection's
  declaration with up to 32 local main-agent `sessionKeys` (empty clears).
  Keys are normalized, deduplicated and sorted. This grants no access and
  makes no assertion that those rows exist. `system-presence` in v4
  includes the calling device's declarations. A coalesced `presence`
  event carries a fresh viewer snapshot for that device on a change or
  disconnect. No imported viewer claims or other devices' watched keys
  are forwarded.
- `gateway.identity.get` requires an authenticated gateway. Returns the public
  Ed25519 key and its SHA-256 identifier for the lifetime of this process.
  This key is **not persistent** across restarts, and does not pair a client
  or establish trust in a remote host.
- Like the TypeScript handlers at both pins, `chat.toolTitles` checks the
  request and returns the explicit disabled response. It does not generate
  titles, log arguments or call a model.

### A private skill library

This is a **text authoring library**, not an installer. It requires the same
explicit device profile setup as above. Only the owner can see a bundle,
including in the presence of other admin devices. A signed reader can list
and read, and an operator with write scope can save and mutate. Use the same
client identity across restarts. Neither scripts nor extra instructions are
loaded into the agent.

- Signed v4 readers can browse their **own** `personal` category with
  `skills.categories` and `skills.search`. Browse cursors bind the owner,
  filter and ordered current revisions; free-text matches rank by exact slug,
  prefix, substring and description. This is not the public registry.
- Pass a result's revision-qualified `installRef` as `slug` to `skills.detail`,
  append `/SKILL.md` and use it as `path` for `skills.files.get`, or pass
  the reference as `skillKey` to `skills.skillCard` for the author's optional
  `references/skill-card.md`. These are opaque local keys, not filesystem
  paths. Modified or removed references fail. The wire field is named
  `installRef` but these references are **not installable**. No security
  scan, automatic trust, third-party browsing, installation or execution.
- `skills.library.list` returns an owner's index. `team` returns no entries.
  `skills.library.read` takes a `skillId` and optional exact `revision`.
- `skills.library.save`: create with `expectedRevision: null`; update with
  `skillId` and the last observed `expectedRevision`. Submit an immutable
  lower-case slug (letters, digits, hyphens), a UTF-8 SKILL.md in
  `content` (64 KiB), and at most eight optional UTF-8
  `references/<slug>.txt` or `.md` files (8 KiB each). Unspecified support
  files are dropped unless explicitly listed under `retainFiles`. No binary
  content, executable files, archive extraction, host paths or network I/O.
  Only a simple two-field front matter block is accepted:

  ```markdown
  ---
  name: quick-note
  description: Prepare a short note
  ---
  Text goes here.
  ```

- For a new entry, `skills.library.upload` accepts `action: "begin"`
  with the slug, ZIP `sizeBytes` and lowercase hex `sha256`. Send one
  or more `chunk` actions with the returned `uploadId`, decoded byte
  `offset` and canonical Base64 `data`. `commit` takes just the ID and
  action. A repeat commit refers to the same entry, not a new install.
  Stages survive restart in the protected profile store. They expire
  one hour from begin; the next successful upload transaction prunes
  expired data. At most 16 pending stages and 512 KiB reserved per
  device (32 and 1 MiB across devices), 64 stages plus receipts per
  device, 256 KiB decoded per chunk. The store's total cap still applies.
  Only simple single-disk ZIP32 stored or deflated archives with the
  same restricted text tree work. Both directory views, CRCs and byte
  limits are checked in memory. No passwords, links, executable modes,
  extra fields, streamed descriptors, comments, ZIP64 or filesystem
  extraction. Never send secrets or unreviewed instructions here.
- `skills.library.mutate` requires the current digest. Actions are
  `enable`/`disable` (stored preference only), `rollback` to a saved
  digest, or `remove` (permanently drops this entry and its history from
  the next store snapshot). Up to 32 entries per profile and 16 distinct
  revisions per entry, within the overall 4 MiB profile store limit. No
  background activation, session assignment, team sharing, ClawHub or
  auto-install. Independent from the old in-memory `skills.install` registry.
- `skills.update` now masks every environment value and the API key in
  replies. A returned `__OPENCLAW_REDACTED__` keeps the current value; an
  explicit blank clears it.

### Config revisions and local projects

- Use an authenticated administrator for `config.set`, `config.patch`,
  `config.apply` or `secrets.reload`. The WebSocket read view exposes only
  selected UI, session and TTS fields, without the store path or raw document.
  Administrator views and write replies mask recognized credential fields,
  headers and credential-bearing URLs. Free text or a custom plugin's
  arbitrary field is **not** a safe place for a secret.
- Fetch a fresh `config.get` and pass its opaque `hash` as `baseHash`.
  `__OPENCLAW_REDACTED__` preserves the hidden value at its original location,
  not across stores or when an array containing secrets is edited. Write the
  complete intended array explicitly instead. The current local `config.apply`
  remains a merge with restart *request* metadata; it does not restart a host.
- One writer per store. Use a trusted, private local directory, not a shared
  tree. Supply `config.storePath` via `config.patch` with an absolute path
  to a new file or a matching Rust store envelope (4 MiB limit). Repeat
  this selection after starting a new process. Generic JSON, redirected
  envelopes, symlinks and Windows reparse points are refused. This mode
  neither converts an upstream config file nor encrypts the store. Explicitly
  switching by patch opens the selected document or its defaults, not a copy
  of the previous document. On failure the prior active state is retained.
- `projects.list` returns workspace and registered rows on a single-owner
  gateway. For an existing checkout, set `projects.allowedRoots` to trusted
  absolute local directories. An admin can then `projects.register` its exact
  root, `projects.rename` the record or `projects.remove` **only the record**.
  Records use the same configuration revision and disk commit path. This
  registry checks normal `.git` directory markers, not repository contents.
  No Git subprocess, hooks, remotes, cloning, checkout deletion, worktree
  indirection, multi-owner filtering, observed groups or path disclosure.
  Names themselves are visible to authenticated readers.

### Local diagnostics and routing

An authenticated reader can use `diagnostics.capabilities` for a non-invasive
report of the actual Rust target. It does not advertise Node, browser, profiler
or native-module qualification. `diagnostics.lanes` reads the attached session
scheduler, per-session backlog totals and (if configured) the live local-chat
admission ledger. These aggregate views overlap: do not add their counts.
There is no synthetic worker memory or Postgres census. A dispatcher without
an attached scheduler returns an unavailable error.

`diagnostics.stability` keeps the latest 1,000 local dispatcher outcomes and
policy decisions in memory. It excludes its own diagnostic calls, user data,
RPC names, session keys, error text and direct wire-only events. Numeric
`sinceSeq` is exclusive. The count, bounds and summary cover all retained
matches before the latest `limit` items are selected. Reconnect after a
restart with a fresh cursor. It is not a persisted audit log.

`voicewake.routing.get` projects `voicewake.routing` from the local gateway
document. The result includes an ordered normalized trigger table (at most
512 rules of 256 UTF-8 bytes each), its update timestamp and a default target.
The target is the current conversation, a single agent or a single session.
This does not open a microphone, invoke an agent or read another runtime's
machine-state database. `chat.startup` and `chat.metadata` now use the same
OpenAI model details and v4-safe projection as a detailed `models.list`.

### Negotiated personal pins

A v4 operator can opt into `caps: ["personal-session-pins"]` at connect
time. In that mode `sessions.patch` and `sessions.patchMany` with a
boolean `pinned` change the verified device's `ui.railShortcuts`
preference. The existing Rust admin check for these patch RPCs is still
required, as are configured profiles and a device signature. Do not mix
a personal pin edit and a shared row edit. No authenticated profile means
no pin edit or pin filter, **not** a fallback to a shared write.

```js
// On a signed connection with the cap, bind an edit to this incarnation.
await client.request("sessions.patch", {
  key, expectedSessionId: sessionId, expectedArchived: false, pinned: true,
});
const sidebar = await client.request("sessions.list", {
  rowMode: "sidebar", pinned: true, limit: 20,
});
```

- Pinning is limited to active, awake, root conversations in the supported
  local main-agent namespaces. Batch preconditions are evaluated under
  one row snapshot; missing or changed rows get individual errors.
  Explicitly unpin an archived conversation to remove its shortcut.
- Shortcut order controls the pinned section of updated-time pages. A
  `session-rail:` entry is a separate shortcut, never an implicit pin.
  The local 4 KiB preference limit still applies. Invalid stored arrays
  must be repaired explicitly, not silently replaced.
- Personal changes emit a profile preference notice only on an actual
  commit. They do not update shared timestamps or invalidate other
  operators' rows. List, initial subscription, description, create
  replays and ordinary patch results omit shared pin timestamps. An
  archived or snoozed row loses its effective pin until it returns.
  Direct edits to the private rail via `users.prefs.set` require
  `operator.write` or higher; they do not write a shared session.
  A read-only Control UI device using a compact or sidebar list without
  a pin filter gets a device-local roster without pin fields.
- Clients without the capability retain the old shared pin behavior.
  These are local device identities, not user-account aliases, hosted
  member permissions, project shortcuts, archive undo or an automatic
  migration of legacy pins.

### Local operators and discovery

- An authenticated v4 socket can opt in to `sessions.subscribe` for
  roster invalidations (optionally with a current list), or to
  `sessions.messages.subscribe` for one local, main-agent chat. The latter
  accepts a named subscription, can include initial retained history, and
  emits `session.message` for committed local model inputs and replies.
  Messages are not included in roster notices. Subscribe to one specific
  chat to receive its text; an operator with ordinary session read access
  may already read the same retained history. Stop that stream with
  `sessions.messages.unsubscribe`. Session changes are hints to refresh:
  a reconnect can replay recent history using a cursor and message IDs.
  Each connection has a 64-subscription limit. Lagging connections and
  connections to a replaced session store must reconnect. No wildcard
  message bodies, approvals, live tool output or nonlocal delivery streams.
- The v4 `sessions.list` response uses public row projections, not
  the private local delivery/override record. It supports paging,
  shared pins before updated-time ordering, label and group filtering, title/key search,
  optional previews and conditional sidebar refresh via `ifRowsRevision`.
  Alternative orders are `activity` (latest retained text send or updated time)
  and `lastInteractionAt` (retained local user input, or zero); neither
  inherits the sidebar pin order. See [negotiated personal pins](#negotiated-personal-pins).
  A changed page is resent in full. There are no computed owner facets,
  activity pulses or shared row dictionaries. Unsupported filters fail
  instead of leaking unrelated rows. A blank group selects ungrouped rows.
- Admins can change category, pin, explicit unread or snooze state on
  existing main-agent chats via `sessions.patch` and `sessions.patchMany`.
  Batches have at most 100 unique local targets. An expected session,
  category or explicit unread timestamp can detect stale rows. Valid targets
  commit together with the group catalog, with ordered per-target results
  for missing or stale rows. Unsupported fields reject the request. There
  are no batch permission, model, owner or execution changes. An
  archive-only edit requires the matching `expectedSessionId` per
  target; do not combine it with other mutations.
  Future wake times hide a row from the active v4 list; use `snoozedOnly`
  for that subset. Marks are explicit; there is no delivery/read tracking.
- `sessions.files.list`, `.stat` and `.get` browse existing, whitelisted
  UTF-8 documents (256 KiB per read) in the current main agent's **shared
  in-memory** workspace. `.set` is admin-only and requires the old content
  SHA-256; also pass `expectedSource` from the read to catch a session reset
  or a change of workspace. The file browser lists available documents,
  while `files` reflects edits last made from that session. No disk,
  attachment, worktree or remote execution fallback; no caller-supplied
  paths beyond exact supported document names. In-memory files do not
  survive a workspace change or process restart.
  The source token and last-writer attribution now bind the selected session
  store and key as well as generation and agent workspace. Re-read documents
  to obtain new tokens after upgrading. A copied session store does not
  inherit write receipts. Archived, spawned, nonlocal or redirected sessions
  cannot use these operations. No historical `messageEntryId` lookup.
- `sessions.files.preview` is authenticated v4 read-only. It accepts the
  exact current local document text as `html` (256 KiB maximum). The ready
  subset has a strict authored CSP and only balanced attribute-free formatting;
  see `HEAD`/`FOOT` in `src/gateway/session_files.rs` for the exact envelope.
  There are no scripts, assets, renderer, grant or preview-release claims.
  `allowScripts` never relaxes the policy. Unsupported markup returns
  `status: "unsupported"` with an empty `html` rather than reflecting it;
  stale document text is rejected.
- `sessions.groups.list`, `.create`, `.put`, `.rename` and `.delete`
  act on the same catalog and labels as `sessions.create` and sidebar
  `sessions.patch`. Deleting a group unsets matching categories and does
  **not** delete the sessions. Reordering cannot discard a group with
  members. The Rust implementation keeps `.defaults` and `.update`
  preset metadata behind authenticated admin scope. Ordinary writers
  cannot rename or remove a group with a private preset. A stored working
  directory or worktree preference is metadata only; the local operator
  never opens a directory, creates a worktree or runs commands for it.
- `sessions.create` supports an ordinary local chat, generated or explicit
  `agent:<id>:webchat:dm:<id>`, `agent:<id>:session:<id>` or main key. It
  supports a label, display name, model and thinking level. Creation never
  launches a run. Computer, worktree, policy, attachment and initial-message
  options are not accepted. Retry receipts are hashed and stored with the
  active session, not retained across session deletion. A changed
  request with the same receipt is rejected. A supplied existing key without
  a token adopts the row without relabeling it.
- `sessions.describe` defaults to no previews. `sessions.get` returns a
  recent message window (1–1,000), and is not advertised, like upstream.
  `sessions.search` ranks literal, normalized local transcript matches by
  hit count and recency. It supports agent and explicit-key filters, or
  a limited list scope (agent, label, active minutes, global, unknown,
  subagent and cron flags). It reports truncation when the result or scan
  budget is reached (25 hits, 2,000 sessions, 8 MiB text). No remote
  catalog, archived file fallback, delegated recall or pending-input receipts.
- `session.reactions.list/set` and `session.suggestions.add/list/resolve`
  require a verified v4 device proof **and** the gateway credential.
  Reads and mutations respect operator read/write scopes. The identity is
  a session-specific pseudonym for the verified key, not a pairing record.
  Reactions attach only to projected messages on the active path (up to 512
  per session), and never mirror to another service. At most 32 pending
  suggestions or 256 KiB are retained per session. Only their author and
  signed administrators may read or resolve them (edit or dismiss, not
  automatic send or queue). They never enter the model prompt. Keyed,
  signed subscribers get matching events; a roster feed is insufficient.
  Reset drops feedback and forks start empty. No team membership or
  shared-resident authorization model is implied.
- Signed local `session.typing` can push transient hints to signed
  subscribers for the selected session only. Previews are optional and
  limited to 400 code points; cursors index UTF-16. Throttled and stale
  hints are dropped rather than deferred. The server does not write them
  to the transcript. A broadcast indicates enqueue, not a delivery receipt.
- `agents.workspace.list` and `agents.workspace.get` require a credential
  on the standalone server. They expose only the existing, flat document set
  of `memory://` agents, never directory traversal or files from host disk.
  Previews accept an exact bootstrap or memory document name and at most
  256 KiB of UTF-8 text. No image or subdirectory support in this store.
- `memory.status` reports the current local provider state, not key status or
  global record counts. Pass `version:2` to `memory.search` for up to 50
  retained-session hits with provider-scoped references. `memory.get` accepts
  one returned `reference` plus optional 1-based `from` and `lines` (200 by
  default, at most 500). Missing, mismatched or stale references do not
  fall back to a file lookup. Neither operation exposes host paths. Results
  cut off by the page size or a request for unindexed memory files report
  partial coverage. There is no provider plugin, free-form path, cursor,
  shared-resident policy or remote embedding service. Both search versions
  and reads require a configured credential on the standalone server.
- `memory.search` version 1 searches retained session vectors with keyword
  weights, not a hosted provider. It requires a configured agent and returns
  logical paths. Recall and graph counts now filter before ranking; old
  punctuation-folded graph session keys are not trusted for ownership and
  remain on disk. New mentions populate the isolated key namespace.
  A failed store switch leaves the previous memory store selected. Reads do
  not overwrite the backing store. Session and memory file replacement no
  longer unlinks the previous file before rename.
- `sessions.fork` and `sessions.rewind` split **before** a user
  message on the active path, returning its editor text. Forking creates
  a different session with none of the source's role, label, delivery,
  execution settings or audit decisions. Rewinding preserves the original
  path, including the selected question, as an alternative. Use
  `sessions.branches.list` to find retained tips, then
  `sessions.branches.switch` to choose one. Rewind and switch require
  admin; ordinary local fork requires write. HTTP/model requests are not
  made by these operations.
  Only local main-agent text conversations qualify. No file, media,
  workspace or repository state is copied or restored. Up to eight
  alternative paths, 1 MiB of encoded data per session; operations that
  exceed either limit or displace audit decisions fail. An effective
  compaction or reset clears alternatives. Switching never carries
  session settings between sessions. No branch action changes a running
  conversation; abort an active turn first.
- `models.list` selects local configured, provider-only or combined views
  and filters by provider. [Eight OpenAI profiles](openai-direct.md) carry
  thinking levels, context and input metadata. This is discovery, **not**
  an account or inference test. Refresh reads current local configuration;
  there is no provider probe or separate automatic utility runtime.
- `tools.effective` projects the local model's tool definitions through
  the same matcher used before a model call. Its diagnostics are a preview
  before failover, not a permission grant. Execution-time checks still run.

### Text turns against a real loopback model

For a POSIX binary-to-binary smoke test, run `cargo build --locked`,
then `python3 scripts/parity/check-local-chat.py target/debug/openclaw-agent-rs`.
This uses a temporary copy of the example TOML, a random credential and
two local ports. It starts the actual standalone gateway, runs the CLI in
separate processes and checks the HTTP request, returned text and history.
The endpoint is a deterministic HTTP fixture, not a model benchmark.
A network namespace with loopback only is sufficient.

The standalone v4 server has an **opt-in** text path. Add this to the
administrator's existing configuration, not to a chat frame:

```toml
[gateway.server.local_chat]
address = "127.0.0.1:8080"
model = "replace-with-the-loaded-model-id"
enable_suggestions = false
enable_companion = false
```

Use an authenticated standalone server bound to loopback. The address must
be a numeric loopback socket pointing to your own local
`POST /v1/chat/completions` endpoint. The Rust client uses no proxy,
redirects, ambient API key, external functions or file attachments here.
Neither the remote operator nor `config.patch` may choose a different URL
or model. This path sends the prompt and up to 32 recent local-chat messages
(48,000 characters) to that local service. Use a service you trust. The
feature is disabled without the static config and requires a restart to
change. Test fixtures bind ephemeral ports; they do not load real weights.

For separate text-only side questions, opt into `enable_companion = true`.
Authenticated v4 operators with read scope can use `sessions.companion.ask`
and `sessions.companion.state` against an idle, existing local chat. The
configured model receives the local text context, supplied selection and
previous side exchanges. These are **not** turns in the main chat.
Each socket can retain up to four histories of 24 exchanges or 64 KiB each.
A changed text context or session generation invalidates the history. It is
not saved or shared between connections. Write scope allows
`sessions.companion.reset`, including cancellation by matching `cancelAskId`.
At most two model calls globally (one per socket), 30 seconds each. Closing
the socket drops the pending request; computation may continue in the model
server. No image attachment, alternate model, tools or remote account.

Optional composer help requires `enable_suggestions = true` and a v4
authenticated operator with write scope. The fixed local model can suggest a
`sessions.title.prepare` label (main agent only; incognito or empty input
returns null) or a `chat.predict` follow-up to the latest completed pair
from the same socket and session generation. The gateway never commits,
sends or acts on a suggestion. A local model may still log its inputs.
Only one helper runs at a time, with a five-second model timeout. Busy,
obsolete or unsuitable suggestions return null. No personal or remote
model selection, cross-client history lookup or automatic titles.

`sessions.send` uses the same authenticated text endpoint. It takes
`key` (an existing local chat, or `main`) and `message`. Send a
unique `idempotencyKey` to make retries safe; omit it for a fresh turn
each time. This path does not implement mentions, attachments or a
thinking override. It requires a live v4 WebSocket for the terminal event.

The main-agent keys allowed for `chat.send` are `main`,
`agent:main:main` and ordinary local session keys described above. The
service acknowledges a saved input and then sends a private `chat` final,
error or aborted event to the initiating connection. Final replies come
from an actual HTTP completion, **not a delay**. No streaming, side runs,
remote delivery or tool use. A disconnect cancels the local request; a
model server may still finish computing. A reset or conflicting append
prevents a late reply from being stored against new history. The live CLI
waits for a newly started turn before closing its socket and returns both
the receipt and the final event. For example, with a running gateway and
your local config under ~/.config:

```sh
openclaw-agent-rs --config ~/.config/openclaw-local.toml gateway call \
  --live-service --method chat.send --json \
  --params '{"sessionKey":"main","message":"Hello","idempotencyKey":"sample-1"}'
```


Retry with the identical message, key and `idempotencyKey` for the current
receipt. Only one in-flight run per key and eight total are accepted. The
in-memory receipt window is bounded to 1,024 runs. Recorded IDs in retained
history are rejected rather than replayed after a service restart. Cancel
an active text turn with `chat.abort` or `sessions.abort`. Without the
local model setting, the v4 server does **not** advertise or synthesize
model completions. The old unversioned local chat command remains a
receipt-only compatibility path, not an inference service.

## Local use

```bash
cargo run --locked -- gateway --json compatibility
cargo run --locked -- gateway call --method models.list --params '{"view":"all","provider":"openai","includeDetails":true}' --json
cargo run --locked -- gateway call --method tools.effective --params '{"sessionKey":"main"}' --json
cargo run --locked -- gateway call --method config.schema.lookup --params '{"path":"memory.recallTopK"}' --json
cargo run --locked -- gateway call --method cron.list --params '{"compact":true,"limit":10}' --json
```

The local call path creates a new dispatcher per invocation. For stateful jobs
or sessions use a single configured standalone service and pass `--live-service`
to `gateway call`. Supply the credential via the normal configuration, not shell
history. A stock gateway requiring device enrollment may reject a Rust CLI
without that enrollment; the v4 operator checks do not bypass that policy.

### Private questions

A shared secret plus verified v4 device proof and `operator.questions`
(or `operator.admin`) grants an inbox for **that key only**. A separate
administrator key cannot read it. A local main-agent session binding also
requires read access; it is cancelled if the session is replaced, removed
or archived. A scope request is not an identity: this local shared-key
mode has no upstream pairing database. The legacy and HTTP routes cannot
supply a signed principal and do not serve inbox contents.

`question.request` takes one to three ordinary questions. `question.list`
orders pending items oldest first. `question.get` can also inspect a
terminal result during the 15-second retention window. `question.waitAnswer`
does not block the socket: a client can send `question.resolve` to answer
or cancel while waiting. Wait timeout returns `pending`; it does not expire
the request. A resolution ID is returned only by wait with explicit opt-in.
Requested/resolved events are private, not published through the general
session broadcaster. A lagging peer is disconnected and must re-list.
The inbox is memory-only, not a permanent audit trail.

The local limits are 96 retained questions overall, 12 per device,
96 KiB per input, a 256 KiB per-device record budget for new admissions,
eight simultaneous waits per connection and 32 waiters per record.
Requests default to 15 minutes; local timeouts are capped at 24 hours.
Plain text, single/multiple choices, ordinary form strings, empty answers,
custom lines and HTTP(S) link metadata are supported. No automatic
navigation, uploads, resources, previews, secret-store or credential collection,
agent-run impersonation, hosted channel delivery or delegated producer.
The optional `resolvedBy` field is caller-supplied text, not an identity grant.

## Reproduce

Start with a **trusted** clean checkout in `UPSTREAM` at one of the commits
above. Node 26.12.1, esbuild 0.28.2, TypeBox 1.4.5, ws 8.23.0, ipaddr.js 2.5.0
and @noble/hashes 2.4.0 were used. Provision these dependencies in a disposable
`OUT/node_modules` from reviewed locks. They are test-only, not runtime Rust
requirements. No upstream project bootstrap or package install occurs in the
scripts. The client and TypeBox tests intentionally execute only the trusted
local bundles passed by their caller.

```bash
PIN=$(git -C "$UPSTREAM" rev-parse HEAD)
node --test scripts/parity/gateway-registry.test.mjs
node scripts/parity/gateway-registry.mjs "$UPSTREAM" snapshot "$OUT/registry.json"
node scripts/parity/bundle-gateway-contracts.mjs "$UPSTREAM" "$PIN" "$OUT"
cargo test --locked -- --test-threads=1 --nocapture gateway::session_pins::tests:: gateway::session_card::tests:: gateway_server::system_info::tests:: gateway_server::heartbeat::tests:: gateway::questions:: gateway::chat_reads:: gateway::config_lookup:: gateway::config_commit:: gateway::projects:: gateway::local_profiles:: gateway::presence:: gateway::session_catalog:: gateway::session_batch:: gateway::session_files:: gateway::cron_v4:: gateway::cron_runs:: gateway::cron_history:: v4_cron_history_wire gateway_identity:: gateway_wire:: v4_negotiate gateway_catalog:: gateway::session_ops:: gateway::session_groups:: gateway::session_feedback:: gateway::session_list:: gateway::session_streams:: gateway::session_branches:: gateway::discovery:: gateway::openai_direct:: gateway::openai_audio:: gateway::openai_meter:: audio_upload_requires_an_authenticated_admin gateway::memory_provider:: gateway::workspace:: gateway::local_chat:: v4_local_chat_round_trip >"$OUT/trace.log"
node scripts/parity/check-gateway-wire.mjs "$OUT/trace.log" "$OUT/$PIN.mjs"
node scripts/parity/check-rpc-contracts.mjs "$OUT/trace.log" "$OUT/$PIN.mjs"
node scripts/parity/check-openai-profiles.mjs "$OUT/trace.log" "$OUT/$PIN.mjs" "$UPSTREAM"
node scripts/parity/check-question-behavior.mjs "$OUT/trace.log" "$UPSTREAM"
node scripts/parity/check-pin-behavior.mjs "$OUT/trace.log" "$UPSTREAM"
node scripts/parity/check-heartbeat.mjs "$OUT/trace.log" "$UPSTREAM"
node scripts/parity/check-goal-behavior.mjs "$OUT/trace.log" "$UPSTREAM"
node scripts/parity/check-card-behavior.mjs "$OUT/trace.log" "$UPSTREAM"
node scripts/parity/check-usage-overview.mjs "$OUT/trace.log" "$OUT/$PIN-overview.mjs"
if [ "$PIN" = ae9d98c0c7f056dc4731d176a5c2d6ee8ca17f40 ]; then
  node scripts/parity/check-usage-behavior.mjs "$OUT/trace.log" "$UPSTREAM"
fi
OPENCLAW_TEST_GATEWAY_CLIENT="$OUT/$PIN-client.mjs" cargo test --locked upstream_gateway_client_v4_interop -- --ignored --nocapture
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --all-targets --features sqlite-state -- -D warnings
cargo test --locked -- --test-threads=2
cargo test --locked --features sqlite-state -- --test-threads=2
```

Use an absolute `OUT`. The real client test runs against a disposable server,
not a user's live gateway. Previous Linux x86-64 results with Rust 1.83.0 (27bc906 main comparison)
on 2026-12-13: **527 passed** (default), **531 passed** (SQLite); two
opt-in tests excluded from each bulk run. The upstream client test was
then run separately for both pins and both feature sets. The other
opt-in, a live provider smoke, was deliberately not run. Each trace
selected 107 passing Rust tests from its corresponding suite; replays
are not additional independent unit tests.

Against **both** pins, the TypeBox harness validated
13 gateway envelopes (including separate connect and hello checks) and 116 RPC/event
result samples for chat, scratch, configuration, projects, sessions, files, profiles, models and tools. The fixture trace contains
only synthetic inputs; the health payload is reduced to its success flag.
The library check separately validates ten request samples against each
pin's parameter schemas, and recomputes the three recorded revisions in Node
using upstream's tree-v1 serialization and command naming. Its outputs are
TypeScript types rather than runtime schemas, so are **not** counted as
TypeBox result checks.

The usage checks require upstream sources (including `src/shared` and
`src/infra`), not just packages. Both pinned overview reducers were run
on three synthetic local rows with separately specified activity times:
18 cases compare page and selected key order, counts, filters, message
and token distributions, agent, channel, model, provider and calendar
totals, including selected days, hours,
absent keys, numeric query, wildcard keys, quoted labels, sort, offset
and recent-key restrictions.
At the main pin, two source-hash-checked pure reducers also compare ten
model-attribution cases and seven time-series limits. These are not live
provider, archive, client UI or whole-gateway differential tests. See
[accounting limits](openai-direct.md).

Regenerate the static snapshot only from a reviewed clean revision. The
PowerShell scripts generate deterministic UTF-8/LF reports and preserve the
historical audit baseline:

```powershell
node scripts/parity/gateway-registry.mjs $Upstream snapshot parity/manifest/upstream-gateway.json
./scripts/parity/method-surface-diff.ps1 -UpstreamRepoPath $Upstream
./scripts/parity/build-scoreboard.ps1
```

### Extra checks for the 2026-12-14 local-read increment

Use the two exact source revisions in [the gap ledger](gateway-gaps.md),
not a moving branch. For the extra checks below use Node 24 or later,
a separate disposable absolute `OUT` directory, and a clean full upstream
checkout. As well as the packages for the normal SDK build, `OUT/node_modules`
must contain `parse5@8.0.1`, the exact dependency declared at both pins.
These checks load trusted source code in process. They are not network
queries and do not require a real account, provider or device token.

Run the trace, bundle, wire, RPC, model-profile and usage-overview
steps above for each pin and Cargo profile. The old question, pin,
heartbeat, goal and card reducer checks are for their historical pins;
do not silently substitute new sources into those checks. With `PIN` set to
the checked-out SHA, the SDK bundle must be
named `$PIN-client.mjs`. Save one client run per pin in an SDK log:

```sh
OPENCLAW_TEST_GATEWAY_CLIENT="$OUT/$PIN-client.mjs" \
  cargo test --locked upstream_gateway_client_v4_interop -- --ignored --nocapture \
  > "$OUT/$PIN-sdk.log" 2>&1
node scripts/parity/check-operator-admission.mjs "$OUT/$PIN-sdk.log" "$UPSTREAM" "$PIN"
node scripts/parity/check-session-preview.mjs "$OUT/trace.log" "$UPSTREAM" "$PIN" "$OUT"
```

For the SQLite variant add `--features sqlite-state` before the test
selector. The first comparison reads only the synthetic hello catalogs
(a token-authenticated reader without a device signature, a signed reader,
a signed writer, and a signed admin). It checks advertised names and
fixed scopes against the original upstream `operatorScopeSatisfied`
implementation; dynamic entries are counted separately. It is neither a
claim that all authorized operations are offered nor an exhaustive call
matrix. The second applies the original upstream HTML analyzer to a
ready authored document and a no-policy document; the latter's markup
is deliberately withheld by the local implementation.

The current registry has the same 587 policy rows as the older embedded
development snapshot. The stable release lacks three later names; it
is not the same source revision. Keep historical verification below
separate from these observations.

### Discovery and retired responses

With the CLI `local_chat` fixture enabled, the local catalog advertises
one text alias, `/stop`, and no native integrations. Omit `projectId` and
either omit the provider or use `webchat`. Select `main` or an existing
unarchived local chat. A write-scoped operator may send the existing alias;
a reader seeing it does not acquire send privileges. Declining to infer
`/new`, `/reset`, provider-specific aliases or user skill commands prevents
presenting text that the local dispatcher might otherwise send to a model.

For the background preference, use signed `users.background.get {}` on a
configured private profile. `asset` is null. To set an asset-free theme,
an authenticated writer may use `users.prefs.set` with this payload:

```json
{
  "expectedEntries": { "ui.background": null },
  "entries": {
    "ui.background": {
      "source": { "kind": "theme" },
      "showOnNewSession": true,
      "showInSessions": false,
      "presentation": "faded",
      "visibility": 0.5
    }
  }
}
```

The precondition above means no stored preference yet. To change it,
send the prior value rather than null. Set the entry to null to clear it.
The only sources are `none` and `theme`; arbitrary image uploads, serving
and custom asset identifiers are not enabled here.

The scope checks distinguish advertised compatibility replies from local
features. Follow the local-read bundle procedure with the exact two pinned
upstream trees. On each pin, check one SDK run:

```sh
node scripts/parity/check-retired-skills.mjs "$OUT/$PIN-sdk.log" "$UPSTREAM" "$OUT/$PIN-retired.mjs"
```

This runs the original TypeScript handler functions with their original
`ErrorCodes` and `errorShape` exports. The SDK test captures the code
and message from actual correlated v4 calls. A denied scope is an access
error rather than the retirement reply. This does not add executable
operations to the 17 retired names.

### Discovery verification

Native Windows GNU x86-64 (Rust 1.83.0), locked dependencies, no live
provider or account. The targeted run also uses the original upstream
`GatewayClient` with loopback fixtures instead of accepting a hand-made
wire message as evidence. The two pins each verified:

- 13 wire frames plus connect and hello, 188 RPC fixture lines. These are
  sample counts, not distinct features or a compatibility percentage.
- `/stop` listed and sent to an idle local chat without provider dispatch;
  signature-bound themes, expected-value updates and asset refusal.
- 32 migration replies across 17 retired names and four SDK identities.
  Fixed-scope matches for unsigned reader, signed reader, writer and admin:
  68/68, 93/93, 131/132 and 203/210 advertised. The unmatched denominators
  here are one and seven dynamic policy decisions excluded by the checker,
  not counted as passes.
- The original HTML policy analyzer saw both the accepted and unsupported
  document fixtures. The shared profile and tariff checks exercised eight
  model profiles, two direct samples and 32 tariff cases.

| Profile | Passed / failed / ignored | Optimized binary SHA-256 |
| --- | ---: | --- |
| Default | 591 / 0 / 2 | `aaa1b3d868a6c9bcaec25504adf4205e66cce9aae427e0b1573e2b844fb0bddf` |
| SQLite | 595 / 0 / 2 | `319e682355e07210122a70e02fe643109b8fd7fd97d52bf4c6ce8cff6da79272` |

The default test executable was warm: the suite ran again after checking
all 101 inputs from the private source snapshot. SQLite recompiled. Both
optimized binaries were rebuilt and ran the authenticated loopback CLI
proof with three simulated responses, retry and branch checks, authored
preview and a scheduled reminder history. Strict all-target Clippy passed
on both profiles, as did rustfmt and five registry tests.
The first optimized SQLite smoke was rejected: its hash and method
count still matched the previous executable (238). After invalidating
the package timestamp without changing source bytes, both fresh builds
reported 240 operations with 207 core and 196 advertised matches.
The table identifies the accepted builds only.

A 2026-12-14 source recheck at development
[`f641963c`](https://github.com/openclaw/openclaw/tree/f641963c4beec34722406b4d777669015b5a6e6e) found the same
Git blobs at 17 specific paths, including both core descriptor files,
the protocol version and the command, user, and retirement handlers.
This is not a new test run or a claim about the entire later tree.

The Windows smoke script terminates its owned process after the checks.
It does not prove graceful POSIX shutdown. The two opt-in tests remain
ignored in the base suites; v4 SDK interop ran separately above.

### Verification of the local-read increment

On Windows x86-64 GNU, the locked Rust 1.83.0 test suites passed **584**
(default) and **588** (`sqlite-state`). Each ignored two opt-ins. We then
ran the real loopback v4 GatewayClient test independently for both Cargo
profiles on both pins. The live provider test stayed off. Node 26.13.0
checked 13 wire samples and 179 RPC result samples per profile and pin;
these are examples, not counts of methods. The profile, tariff and
usage-overview probes used synthetic inputs. Rustfmt, both all-target
Clippy runs with warnings denied, and the four registry tests passed.
Both optimized desktop executables passed a separate-process local CLI
smoke: a mock HTTP model on loopback, a duplicate turn, fork/rewind/switch,
a source-bound edit and authored preview, and an explicitly selected main
chat read through a forced local scheduler run. No real credentials or
deliveries were used. The Windows fixture ended its own test child; that
is not a graceful shutdown or POSIX signal test.

For a separate binary check, use the optimized executable for each
feature set *before* the next build replaces it. On Windows the explicit
smoke option isolates the fixture and terminates its own server process;
this is not the POSIX graceful-shutdown test.

```powershell
python -I scripts/parity/check-local-chat.py --windows-smoke target/release/openclaw-agent-rs.exe
```

The fixed-scope admission comparator inspected the following real
`hello-ok` frames using the pinned policy and the original upstream
`operatorScopeSatisfied` implementation. Both profiles and both pins
gave the same counts. Dynamic policy decisions are explicitly excluded
from that check; it is one-way, not proof that every allowed route exists.

| Identity | Advertised | Checked fixed | Dynamic (not checked) |
| --- | ---: | ---: | ---: |
| Token-only read | 62 | 62 | 0 |
| Signed read | 86 | 86 | 0 |
| Signed write | 125 | 124 | 1 |
| Signed admin | 191 | 184 | 7 |

All four frames per run had no duplicate, unknown or hidden methods.
The new personal library reads were absent from the token-only view.
Each build also produced two document samples checked against each
upstream HTML analyzer, covering the allowed envelope and a document
without the required policy. This does not extend the preview to arbitrary
HTML.

### December 14 personal sidebar verification

On Windows GNU Rust 1.83.0, the locked default suite passed **568**
tests and SQLite passed **572**. Both passed twice, excluding two opt-ins. We ran the
GatewayClient opt-in separately on both profiles and both pins above.
The external-provider test stayed off. Both feature sets passed
`clippy --all-targets -- -D warnings` and optimized CLI checks. The
authenticated loopback server ran two local text turns, retried a turn,
read history and edited branches. This used a synthetic local model.
Process-handle cleanup was tested, not graceful Windows Ctrl+C.

Each feature set produced 145 passing trace tests. On each pinned
checkout, 13 wire frames, 166 RPC results/events and four pin request
examples passed the schema checks. The pin checker reads and verifies
seven Git blobs from that revision. It runs the TypeScript navigation
and pin-policy functions on 60 shortcut edits, 240 projected ranks and
21 additional rank checks. The checks include archive state, a snooze
expiry equality boundary, an off-rail key and child sessions. They
do not cover hosted identities or arbitrary parent/child topologies.

Five simultaneous v4 connections covered an owner, a second read-only
tab on the same identity, a different administrator, an older client
and a token-authenticated operator without a device proof. The test
checked cross-profile isolation, initial subscriptions, stale targets,
mixed personal/shared edits, two preference notices, batch failures,
and a repeated create request after a legacy client pinned the row.
The additional profile tests cover reopening, failed commits and two
concurrent additions. The method-name counts did not change.

A follow-up against [39ac427](https://github.com/openclaw/openclaw/tree/39ac427f0a0835424dce32c1cdd18d0d96791512)
(10:20:48 UTC, December 14) found 1,813 changed paths from ae9d98c,
but no change to protocol 4 or the 587 core descriptor records.
We separately bundled the client, schemas and overview reducer at that
commit. Both feature sets passed the client exercise above, the same
13 wire and 166 result samples, eight model profiles, two request
samples, 32 tariff cases and 18 overview selections. These are checks
on the same local fixtures, not independent traffic samples.
This does **not** repin the general suite or implement new upstream
features. For example, the newer usage schema allows an `activity`
projection; Rust does not infer creator attribution from a device or
provide that projection. Remote worker steering is not supported.

### December 14 goals, cards, playback and transport

Using Rust 1.83.0 on Windows GNU, the default suite passed **562**
tests and the SQLite suite passed **566**. Both excluded two opt-ins;
the genuine GatewayClient interop test was then run separately with
each feature set and each trusted checkout. The live-provider opt-in
was not run. Loopback responses came from local fixtures. The client
tested one goal start, concurrent identical manual resumes with one
model request, a stale operation, card replacement and conditional clear.

For each profile, a 139-test trace produced 13 wire frames and 163
RPC result/event samples per upstream pin. The harness also checked
seven goal requests, five card requests, and 20 card input cases. The
development pin supplied 32 reducer outcomes and 15 heartbeat checkpoints.
The stable pin supplied seven goal-time boundaries and seven heartbeat
checkpoints. These models differ, so the two samples are not interchangeable.

The initial SQLite run caught two queued-playback failures: a 54.41 s
test interval spanned just 43.08 s of recorded wall time. The queue now
uses elapsed time for deadlines and leaves epoch time for display. New
tests inject both directions of wall-clock correction, a late enqueue
and a retiring worker. The original playback assertions and timeouts
are unchanged. These checks concern queue state, not audible output.

Both optimized executables were also exercised through the CLI and
authenticated loopback WebSocket with two local text turns, a retry,
history, branch editing, and eight denials of unsigned direct calls.
A separate real-time SQLite binary run observed Pings at 25, 50 and
75.015 seconds on the responding CLI connection. A silent copilot
connection closed at 50 seconds. The Control UI connection that replied
with the wrong sequence closed at 115 seconds. This was an external
socket check on Windows with process-handle teardown, not a Ctrl+C
test, GPU test or measurement on a physical mobile device.

### December 14 themes and task suggestions

The Windows GNU Rust 1.83.0 test executables passed **540 default** and
**544 SQLite** tests. Each excludes two opt-ins. We ran the real upstream
GatewayClient opt-in separately on both profiles and both pinned revisions;
no live-provider test was run. The admin scenario submits two concurrent
accept requests, checks that only one is admitted and inspects the one
additional prompt received by the loopback HTTP model fixture.

For each profile a 119-test subset produced 13 wire samples plus 144 RPC
result/event samples. For both trusted checkouts the harness also compared
39 appearance preferences, five theme requests, all 11 bundled themes,
37 token values, 15 IDs, and the results of 103 insertions including three
retained queues from the upstream task-suggestion registry. These are
protocol fixtures and bounded local behavior checks, **not** feature
parity with every plugin, channel, destination or storage backend.

### December 14 question checkpoint

This earlier measurement refers to [f5d3f5a](https://github.com/adybag14-cyber/openclaw-rust/commit/f5d3f5a71c6995bc349bee937e8d91c2620647ea), before themes and task suggestions.

Using Windows GNU Rust 1.83.0, the SQLite test executable passed 537 tests.
Two opt-ins were excluded from that run. The real upstream gateway-client
test was then run separately on both pins, including multiple signed peers,
unsigned denial and the wait/answer exchange on a single socket. The other
opt-in, live provider access, was not run. 112 tests selected from the
Windows suite produced 126 result/event samples checked against each
pin, including ten question samples. The separate answer oracle compares
14 valid and invalid outcomes with the reviewed upstream TypeScript
canonicalizer and validator. Capture stdout as UTF-8 without console code
page conversion (one input deliberately includes a Unicode BOM).

### December 13 verification record

The Rust source at [083b41b](https://github.com/adybag14-cyber/openclaw-rust/commit/083b41b34f151fa9a780bd63fc069a7f8193fe3e)
was checked with Rust 1.83.0 and the locked dependency graph. The follow-up
fixes the report scripts and container bases, not the Rust implementation.

| Local environment | Default | `sqlite-state` |
| --- | ---: | ---: |
| Windows GNU | 513 passed | 517 passed |
| Linux x86-64 (WSL) | 514 passed | 518 passed |

Two tests are ignored by default. The upstream client test was run separately
against both pins. The external OpenCode credential test was **not** run.
Both Windows Clippy passes used `--all-targets -- -D warnings`.
Replay and CP1–8 ran 201 nonempty fixture selectors locally, including
overlapping cases. The optimized Linux binaries passed the separate-process
CLI probe and both upstream client probes with a local HTTP fixture,
without internet access. These checks prove the tested flows, not provider,
plugin, UI or complete gateway parity. At the main pin 410 core method names
are still absent, including 37 in `sessions` and 29 in `skills`.

[The initial CI run](https://github.com/adybag14-cyber/openclaw-rust/actions/runs/49163659974)
passed replay and CP1–8. Its scoreboard failed when PowerShell forwarded
a Windows-style relative path to native Node on Linux. Its Docker smoke
failed when Debian 11 security-package downloads returned HTTP 404.
Validate the fix with the commands above, using `.\openclaw-upstream` on
Linux as well as `./openclaw-upstream`. The Debian 12 image check must
still build and launch the container. A local smoke in the extracted
Bookworm filesystem is not a substitute for the Docker job.

Subsequent [baseline CI on 26cd5e0](https://github.com/adybag14-cyber/openclaw-rust/actions/runs/49173222690)
passed all eleven jobs including scoreboard and Docker smoke. This is
historical evidence, not a CI result for the question changes.
