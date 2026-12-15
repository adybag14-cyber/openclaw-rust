# OpenClaw gateway gap ledger

**Baseline:** [owner main after PR #5](https://github.com/adybag14-cyber/openclaw-rust/commit/eed812152ee6f330ffe195514a24768875532dce). The current code and later work are separate from these starting figures. The upstreams are [v2026.12.11](https://github.com/openclaw/openclaw/tree/15f856ab7c63f5817ca790b51c387292725127cb) and [2026-12-14 development](https://github.com/openclaw/openclaw/tree/216226e6e0f95893b2c12eade065994e766de7d2), not a moving branch. GitHub's tag verification reported valid for annotated tag `fa417fa0d0993b9a823945ffd51a607b15d81ab8`. No method is considered implemented merely because its name appears in the registry.

At 14:11 UTC on December 14, GitHub reported the same verified release
tag and [development head `7450cdb`](https://github.com/openclaw/openclaw/tree/7450cdb7e60be4a118ca222bdf531ac8004ecdf4).
The three core inventory/protocol files and the retired-skills handler
had identical Git blob IDs at `216226e` and `7450cdb`. This checks registry
drift only. The behavioral test pin remains `216226e`.

## Committed trim and delete events

A client no longer has to reload chat history because another client
asked to trim an already short conversation or delete a missing key.
A completed local deletion also refreshes the roster. See
[the exact scope](modern-gateway.md#trim-and-delete-notifications).
The local no-argument compaction operation remains a line budget,
not upstream model summarization.

On 2026-12-15, a separate name-only comparison against the core
descriptors at v2026.12.12 (`7ee53dbe2ecd`) found 230 of 585
names here; the development snapshot `d6c2bfa404cb` shared 230
of 589. These counts are not a measure of behavioral equivalence.

## Branch menus and change reasons

The local branch reader now distinguishes a valid empty menu from
an invalid request. It never creates a session. The change event for
a fork targets the child; switching an existing leaf still tells the
client to reset its history. No RPC name was added.

The [branch comparison](../scripts/parity/check-branch-notices.mjs)
checks what the two pinned handlers return or publish after admission
on synthetic inputs, not their storage or permission implementations.
Real signed tests cover opening the empty menu and a targeted fork.
Local tests also cover switching and rewind. This remains a bounded
text-only branch store, not repository branching or media restoration.

## Discussion admission without a provider

The signed v4 local gateway now distinguishes a missing discussion
provider from a denied or malformed request. `session.discussion.info`
requires read access, and `session.discussion.open` requires write
access. Both are limited to accepted local main-agent keys. There is
no provider discovery, shared membership, title generation or remote
open. The two names below count the absent-provider branch only.

| Snapshot | Matched core | Matched advertised | Missing names | Missing excluding 17 retired |
| --- | ---: | ---: | ---: | ---: |
| v2026.12.11 | 230 / 584 | 219 / 557 | 354 | 337 / 567 |
| Development `216226e` | 230 / 587 | 219 / 560 | 357 | 340 / 570 |

Of 263 local names, 11 match non-advertised core methods and 33 are
local-only. The last column removes error-only retirement replies from
both the missing count and total. These are names, not a percentage
of behavior implemented or an estimate of work hours.

## Progress-card reset lifecycle

No method names changed. Existing `progressCard.get` and
`progressCard.put` callers now see the counter advance on repeated
resets of a cleared card, as well as an active one. A signed
administrator can explicitly reset a session. Existing device isolation
and stale-revision guards still apply. No provider, refresh run,
cross-device sharing or deletion/recreation guarantee is added.

## Latest transcript in an offline snapshot

| Snapshot | Matched core | Matched advertised | Missing names | Missing excluding 17 retired |
| --- | ---: | ---: | ---: | ---: |
| v2026.12.11 | 228 / 584 | 217 / 557 | 356 | 339 / 567 |
| Development `216226e` | 228 / 587 | 217 / 560 | 359 | 342 / 570 |

Of 261 local names, 11 match non-advertised core methods and 33 are
local-only. The last column removes error-only retirement replies from
both the missing count and total. These are names, not a percentage
of behavior implemented or an estimate of work hours.

`transcripts.status` joins the three reads described at the prior
checkpoint. Only a signed administrator on the explicit snapshot
endpoint can obtain the latest nonempty summary. This is not live
transcription, provider discovery, access to a stored archive or
background processing. See [ordering and limits](modern-gateway.md#check-the-latest-closed-transcript).
The checkpoints below describe the methods and totals at each step.

## Local history navigation

No registry change. `chat.history` and session-key `chat.startup` now
distinguish a point-in-history walk from an append-only delta request.
The page range, selectors and cursor representation have separate
synthetic comparisons against both pins. See [local history navigation](modern-gateway.md#moving-through-local-chat-history)
for what happens when a retained boundary changes.

## Session metadata search

No method was added. The registry totals are unchanged from the offline
transcript increment below. The change is to `sessions.list` and to roster
filters inside `sessions.search`. Matching a query against a first message
in either path was inconsistent with the pinned upstream metadata filter.
The explicit transcript query still works. See the
[search comparison](modern-gateway.md#finding-a-session-by-its-metadata).

## Offline transcript reads

| Snapshot | Matched core | Matched advertised | Missing names | Missing excluding 17 retired |
| --- | ---: | ---: | ---: | ---: |
| v2026.12.11 | 227 / 584 | 216 / 557 | 357 | 340 / 567 |
| Development `216226e` | 227 / 587 | 216 / 560 | 360 | 343 / 570 |

Of 260 local names, 11 match non-advertised core methods and 33 are
local-only. The last column removes error-only retirement replies from
both the missing count and total. These are names, not a percentage
of behavior implemented or an estimate of work hours.

| Method | What was exercised locally | What it does not prove |
| --- | --- | --- |
| `transcripts.list` | Signed administrator, public projections, bounded filters and query-bound cursors. | No provider data, live state, or database-backed full text search. |
| `transcripts.get` | Artifact-only continuation, append and speech ordering, optional utterances, byte and text limits. | No stored notes, general source locator or large legacy response support. |
| `transcripts.export` | Exact synthetic Markdown and JSONL bytes, name, size and media type; bounded base64 response. | No file or capture access, summary rendering, model calls or writes. |

The opt-in listener exposes no other RPC. The ordinary gateway does not
offer these reads. See the [snapshot contract](modern-gateway.md#read-only-offline-transcript-snapshots).
Earlier checkpoints below report their own pins and totals.

## Update reporting, local previews and speech preferences

| Snapshot | Matched core | Matched advertised | Missing names | Missing excluding 17 retired |
| --- | ---: | ---: | ---: | ---: |
| v2026.12.11 | 220 / 584 | 209 / 557 | 364 | 347 / 567 |
| Development `216226e` | 220 / 587 | 209 / 560 | 367 | 350 / 570 |

Of 253 local names, 11 match non-advertised core methods and 33 are
local-only. The last column removes error-only retirement replies from
both the missing count and total. These are names, not a percentage
of behavior implemented or an estimate of work hours.

| Method | Behavior checked | Remaining boundary |
| --- | --- | --- |
| `update.run` | Correct refusal on an unmanaged installation; no success or restart claim. | No managed checkout, package updates, process signals, external handoff or restart. |
| `update.status` | Signed administrator reads a cached result. Five results matched the upstream status projection and exported schema. | No live refresh, installer, update source or run scheduler. |
| `controlUi.sessionPreview` | A signed client reads an actual local conversation card. Ten input cases and six projections matched both pinned helpers. | No shared sessions, provider or additional asset access. |
| `tts.setPersona` / `tts.personas` | Thirteen choices and reads matched the upstream handler with an in-memory preferences record. | No preferences file, synthesis change, voice or provider verification. |

These are three new names and two corrections to existing paths.
See [local settings and session cards](modern-gateway.md#local-settings-and-session-cards).
The ledgers below describe earlier checkpoints.

## Observer visibility, personal views and tab layout

| Snapshot | Matched core | Matched advertised | Missing names | Missing excluding 17 retired |
| --- | ---: | ---: | ---: | ---: |
| v2026.12.11 | 224 / 584 | 213 / 557 | 360 | 343 / 567 |
| Development `216226e` | 224 / 587 | 213 / 560 | 363 | 346 / 570 |

Of 257 local names, 11 match non-advertised core methods and 33 are
local-only. The last column removes error-only retirement replies from
both the missing count and total. These are names, not a percentage
of behavior implemented or an estimate of work hours.

| Method | What was exercised locally | What it does not prove |
| --- | --- | --- |
| `sessions.observer.visibility` | Signed reader, subscription and visibility, one persisted reply and metadata-only signal. | No utility model, critical-state fanout or historical replay. |
| `board.get` | Empty board, exact actor, stored layout after reopen and session reset. | Not a shared board or global namespace. |
| `board.update` | Four tab operations, atomic rollback, owner-scoped notice and revision. | No widgets, grants, markup, document storage or external actions. |
| `sessions.setInvolvement` | Signed local profile hide/unhide, stale ID, cross-view privacy, roster refresh, persisted choice and reset. | Not upstream membership, multi-person sharing or identity aliases. |

The most recent local proof is described in
[observer and layout notes](modern-gateway.md#observing-an-active-conversation).
The earlier ledgers below use the pins and totals of their own checkpoints.

## Session reads and activity evidence

| Snapshot | Matched core | Matched advertised | Missing names | Missing excluding 17 retired |
| --- | ---: | ---: | ---: | ---: |
| v2026.12.11 | 217 / 584 | 206 / 557 | 367 | 350 / 567 |
| Development `216226e` | 217 / 587 | 206 / 560 | 370 | 353 / 570 |

Of 250 local names, 11 match non-advertised core methods and 33 are
local-only. The last column removes error-only retirement replies from
both the missing count and total. These are names, not a percentage
of behavior implemented or an estimate of work hours.

The audit family now has all three names, but local admission records
do not provide full audit coverage. At the release pin 64 of 128 method
families still have no matching name; at the development pin, 65 of 129.

This increment introduced two exact names in existing families. It also
corrected two existing methods; those fixes do not raise the name count.

| Method | What was checked | What this does not establish |
| --- | --- | --- |
| `sessions.files.list` | The same modified file remains in the activity panel after a no-match search. Eight inert directory cases matched the pinned result selection and ordering. | Recursive host browsing, Git worktrees, broad path handling, third-party edits or complete read activity. |
| `sessions.search` | The same signed client compared filtered and unfiltered local results. Seven UTF-16 snippets and five line windows matched the upstream helpers. | General external transcript search, all ranking policies, or a benchmark of a large index. |
| `audit.run.inspect` | Both selectors located the same local chat admission. A new connection did not inherit it. Display and missing-record projections matched both pins. | A global audit database, attribution of a person, or a claim that a decision record exists. |
| `sessions.storage.status` | A signed administrator read local usage counts. Four inventories, idle-owner state and an isolated SQL control were compared. | A live upstream cold database, remote agent stores, cleanup, or retention enforcement. |

See [examples, test inputs and boundaries](modern-gateway.md#local-session-activity-and-inspection).
The numbers below describe earlier checkpoints.


## Local avatar and read-only catalogs

| Snapshot | Matched core | Matched advertised | Missing names | Missing excluding 17 retired |
| --- | ---: | ---: | ---: | ---: |
| v2026.12.11 | 215 / 584 | 204 / 557 | 369 | 352 / 567 |
| Development `216226e` | 215 / 587 | 204 / 560 | 372 | 355 / 570 |

Of 248 local names, 11 match non-advertised core methods and 33 are
local-only. The last column removes error-only retirement replies from
both the missing count and total. These are names, not a percentage
of behavior implemented or an estimate of work hours.

All three new methods have actual signed v4 loopback coverage. The
catalogs are projections, not active probes. Of 128 release method
families, 64 have no matching name; on the development pin, 65 of 129.
No family is considered complete merely because a method now appears.

| Method | Verified locally | Still missing |
| --- | --- | --- |
| `users.setAvatar` | A signed operator can replace only their own image. A changed local store blocks the write. | Remote identity backends, additional image formats and arbitrary path or URL loading. |
| `storage.locations.list` | Returns selected metadata from the single-owner configuration. | Service discovery, mount validation and shared-profile inventories. |
| `tts.personas` | Returns configured persona labels and default without provider settings. | Live voice service state, user preferences and any synthesis proof. |

See [usage and verification](modern-gateway.md#local-avatar-and-read-only-catalogs).
At the 18:29 UTC check on 14 December, [development tip `9564f5e`](https://github.com/openclaw/openclaw/tree/9564f5e277094a648660c1964b32cefb6937dec7)
was 135 commits beyond the pinned development snapshot. The 44 selected
source paths compared then had unchanged blob IDs. This was not an
end-to-end retest of that tip. The evidence below retains its original
revision boundaries.

## Local activity and offline tool-usage increment

The activity revision added two read-only projections and three
administrator-only accounting methods. They are narrower than a durable
audit database or an agent-wide SQL tool catalog. Both upstream inputs
are pinned: [v2026.12.11](https://github.com/openclaw/openclaw/tree/15f856ab7c63f5817ca790b51c387292725127cb)
and [development 216226e](https://github.com/openclaw/openclaw/tree/216226e6e0f95893b2c12eade065994e766de7d2).

| Snapshot | Matched core names | Matched advertised | Unmatched core | Excluding 17 retired |
| --- | ---: | ---: | ---: | ---: |
| Release | 212 / 584 | 201 / 557 | 372 | 355 / 567 |
| Development | 212 / 587 | 201 / 560 | 375 | 358 / 570 |

245 Rust operations include 11 matching non-advertised names and 33
local-only names. The last column removes 17 known retirement replies
from both numerator and denominator. It is still a count of names, not
a functional percentage or an estimate of implementation time.

| Surface | Local behavior and evidence | Not established |
| --- | --- | --- |
| `audit.list`, `audit.activity.list` | An accepted local turn records a start and one terminal outcome. Signed readers see only their own connection, only metadata and only runs still tied to a live local session. An inert lifecycle fixture compares eight events in both shapes with both pinned TypeScript mappers. | Durable SQL logs, other connections, shared agents, tool or channel audit feeds, compliance-grade retention. |
| `toolUsage.import` | A signed administrator can preview or apply an incremental scan. Repeated coverage, unknown source text and inherited observations do not add credit. A paired event fixture distinguishes an ordinary send from a runtime completion with identical visible content. | Cold storage, other agents, arbitrary plugins, live model ranking, inherited activity outside the retained store. |
| `toolUsage.status`, `toolUsage.reset` | Only confirmed local measurements contribute. Scores match both upstream scalar helpers on an exact half-life and 32 split-window examples in two orders. Reset clears the derived index and leaves retained history unchanged, including after a reopen. | General SQL or catalog equivalence, tool activation, credential handling or provider access. |

See [usage, privacy limits and test inputs](modern-gateway.md#local-activity-and-offline-tool-usage)
for reproducible examples. The earlier discovery and local-read results
below describe their original revisions.

## Separate feature discovery and migration compatibility

The discovery increment added **two** methods, not nineteen.
The 17 other names are [error-only upstream handlers](https://github.com/openclaw/openclaw/blob/15f856ab7c63f5817ca790b51c387292725127cb/src/gateway/server-methods/skills-retired.ts).
The upstream registry is append-only: old clients ask the former Workshop
proposal and curator routes and receive a migration message. Rust does not
execute these actions or implement Workshop through those replies.

| Snapshot | Matched core names | Matched public names | Unmatched names including retired | After removing 17 retired names |
| --- | ---: | ---: | ---: | ---: |
| v2026.12.11 | 207 / 584 | 196 / 557 | 377 | 360 / 567 missing |
| Dev 216226e | 207 / 587 | 196 / 560 | 380 | 363 / 570 missing |

The last column excludes only the 17 **verified** retirements; it does not
presume that every other declaration represents an independent feature.
The release and dev public surfaces still have 344 and 347 unmatched names
respectively after that adjustment. The runtime's original missing-name
vector includes the 17; the separate `retirementReplies` field explains
the gap. The domain checker exposes both literal tables and rejects overlap.
The upstream handler table and scope-filtered SDK results are compared
separately; a static match still cannot prove a behavioral result.

- `commands.list` discovers the actual text-only `/stop` path for configured
  local chat. The native provider surface is empty. There is no project,
  skill, plugin, installation or dispatch path through discovery.
- `users.background.get` reads a signed profile's inert theme/none setting.
  Asset operations remain unsupported. A read does not create a profile,
  and preference writes require an authorized writer. Any caller-supplied
  image locator or unrecognized metadata is rejected, not normalized into
  a resource reference or URL.
- `cron.bind` remains an explicit gap. The upstream method needs a trusted
  owner turn in the creator conversation and an internal management grant;
  an ordinary admin socket or matching caller-supplied ID is not that
  evidence. The existing local reminder history binding is distinct.

## Reproduce the surface audit

From this repo with Node 22+ and upstream directories containing the original LF bytes of the four files listed in [the checker](../scripts/parity/audit-gateway-domains.mjs):

```sh
node --test scripts/parity/gateway-registry.test.mjs scripts/parity/audit-gateway-domains.test.mjs
node scripts/parity/audit-gateway-domains.mjs "$RELEASE_ROOT" "$DEVELOPMENT_ROOT" > gateway-audit.json
```

The checker verifies Git blob IDs and reads the two upstream declaration tables as data, not executable code. It reports the exact current Rust source, per-family and per-method, including unsupported names, policy scope and visibility. To replay the *baseline* exactly, use the checker from [the original audit](https://github.com/adybag14-cyber/openclaw-rust/tree/d7b1b5f17bf3a3819132ed0ca71fccc1fbc6d6fa) against a copy of that revision containing the baseline `src/gateway.rs` (Git blob `92e26a4effd4042eb676f984a74cae946612b452`). The embedded runtime policy pin is not changed by the audit.

| Baseline (matched / total) | Released | Development |
| --- | ---: | ---: |
| Core declarations | 198 / 584 | 198 / 587 |
| Advertised in upstream policy | 187 / 557 | 187 / 560 |
| Unadvertised | 11 / 27 | 11 / 27 |
| Central dispatch (null family, already in counts above) | 9 / 27 | 9 / 27 |
| Families with zero name overlap (central counted once) | 68 / 128 | 69 / 129 |
| Rust declarations only | 33 / 231 | 33 / 231 |

The three development-only declarations are `talk.dictation.recovery` and `sessions.trajectoryArchive.{status,ack}`. Unadvertised does not mean unauthorized: e.g. `connect` is a reserved handshake, not a normal post-connect RPC; signed user preferences are private but can be advertised to eligible peers. Conversely “advertised” here is an upstream policy flag, **not** a promise that a given Rust client sees or may call it. Legacy aliases (`heartbeat`, `presence`, `sessions.status`) do not count as extra coverage. Rust-only names include local edge functions and older API surfaces. Runtime plugin additions are outside this denominator.

## Functional evidence, not just names

No whole domain has been shown equivalent by executing every upstream feature, negative case, lifecycle, and integration. “SDK” means the stock client performs specific operations against the Rust loopback; it is **not** a full upstream service. “Contract” compares selected emitted values with pinned TypeBox schemas. “Differential” compares a bounded set of values with TypeScript behavior. See [test procedure and historical pins](modern-gateway.md#reproduce). Counts below refer solely to the stable baseline family named in each row, not all subfamilies and not a percentage of working behavior.

| Area (family) | Names | Concrete partial evidence | Outstanding boundary |
| --- | ---: | --- | --- |
| Auth and transport (`connect`) | 1/1 | SDK, signed handshake, [wire checks](../scripts/parity/check-gateway-wire.mjs), bad scopes | Operator v4 only; no equivalent node admission, pairing database or device-token lifecycle. |
| Chat (`chat`) | 7/11 | [SDK](../scripts/parity/check-gateway-client.mjs) exercises retry, readback and negative checks on a fixture model | Hosted providers, all model turns, remote sharing and delivery are not certified. |
| Sessions (`sessions-read`) | 6/9 | [Local reads](../src/gateway/chat_reads.rs), [pin differential](../scripts/parity/check-pin-behavior.mjs) and SDK | Bounded retained events, not an upstream transcript store; no complete cross-device behavior. |
| Scheduler (`cron`) | 12/14 | [Receipt and filter tests](../src/gateway/cron_runs.rs), SDK listing | Receipts alone do not bind a transcript, certify external delivery or establish an owner turn. No baseline history or bind route. |
| Workspace (`sessions-files`) | 4/9 | [Local list/get/stat/set](../src/gateway/session_files.rs), contract and stale-write checks | In-memory named text only. No generic disk, host reveal, download grant, asset service or sandbox preview in baseline. |
| Skills (`skills`) | 9/37 | [Per-device saved library](../src/gateway/local_profiles/library.rs), SDK upload/read and removal | Not the global registry; no claim to remote security verdicts, safe activation or installer parity. |
| User state (`users`) | 7/33 | [Device profiles](../src/gateway/local_profiles.rs) and SDK | Not a hosted team/user account store. |
| Read-only capabilities (`system`) | 7/7 | [Aggregate counters](../src/gateway_server/system_info.rs), [heartbeat checks](../scripts/parity/check-heartbeat.mjs) | Local process data, not complete host diagnostics or every OS. |
| Models (`models`) | 1/1 | [Profiles and fixtures](../scripts/parity/check-openai-profiles.mjs) | A model list does not prove live inference, account setup or compatibility of all providers. |
| Config (`config`) | 6/7 | [Local compare-and-swap](../src/gateway/config_commit.rs), negative views | A restart request is not proof that the host restarted. |
| Devices (`nodes`) | 9/18 | Local control-plane fixtures | No end-to-end remote-node equivalence; not an authorization to perform actions. |
| Plugins, environments, terminal | 0/10, 0/15, 0/7 | No matching names in these families | Unsupported via these exact upstream calls. Do not infer the availability of privileged operations from other handlers. |

[PR #5 CI](https://github.com/adybag14-cyber/openclaw-rust/actions/runs/49264357214) and [merged-main CI](https://github.com/adybag14-cyber/openclaw-rust/actions/runs/49285437854) passed 11 jobs each. They cover selected fixtures and smoke paths, not every upstream behavior, all optional Compose/chaos cases, real external accounts or full SDK playback on every push. The signed `.11` check was a separate follow-up to the older PR test inputs. Counts of samples, CI jobs and registered names are **not additive**.

**Planning:** 386 stable core names were absent, or 370 when considering only advertised ones. Merely declaring every missing name in 48 hours would require more than eight per hour. This is a throughput requirement, not an ETA. Data migration, ownership, process lifecycle, collision/failure handling and side effects often span multiple methods, and even matching names need more behavior tests. The numbers cannot produce a defensible percentage of engineering effort or a finish date.

## Local-read increment after the baseline

| Registry (same two pinned revisions) | Exact names | Missing | Matched public names |
| --- | ---: | ---: | ---: |
| v2026.12.11 | 205 / 584 | 379 | 194 / 557 |
| Development, 2026-12-14 | 205 / 587 | 382 | 194 / 560 |

Rust declares 238 distinct names. All seven additions are public upstream.
The family counts move to 13/14 scheduler, 5/9 session files and 14/37
skills. They deepen three existing families, so the count of families
without **any** exact match does not change. The independent local
`MethodRegistry` test also caught seven mixed-case metadata lookups
(`question.waitAnswer`, two progress-card and four task-suggestion methods).
Those fixes do **not** add seven more names.

- [Scheduled transcript binding](../src/gateway/cron_history.rs):
  only an explicitly selected current local main chat. A tick cannot mint
  missing messages. No isolated-job or arbitrary-session access.
- [Local documents](../src/gateway/session_files.rs): source and relevance
  include store, session and generation. The reviewed exact text envelope
  can be previewed with no external resources; unsupported markup is
  deliberately withheld, unlike upstream's unsupported response.
- [Library discovery](../src/gateway/local_profiles/library/discovery.rs):
  read-only owner data under a signed local identity, not the global
  registry. The card is the author's text, not an independent scan.
- [Scope comparison](../scripts/parity/check-operator-admission.mjs):
  checks actual hello advertisements against upstream's method policy and
  compatibility function. This is not a test of all unadvertised calls,
  role combinations, dynamic method policies, or state transitions.

See the [bounded behaviors and reproduction](modern-gateway.md) for details.
No family has been certified fully equivalent.
