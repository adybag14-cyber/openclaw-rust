# Changelog

## Unreleased

### Highlights
- Respect negotiated personal session pins in protocol 4. Signed profiles can pin the same chat independently without changing shared pins for older clients.
- Schedule queued voice playback by elapsed time, not wall time. A clock adjustment cannot skip a clip or prolong the queue, and a late arrival no longer inherits an expired deadline.
- Add explicit signed local goal changes and guarded text-only resume. Keep structured goals device-bound while retaining prompts as ordinary transcript entries.
- Save and replace signed-device progress cards, refuse stale clears and emit revision-only notifications.
- Handle WebSocket liveness separately from application ticks, and expose a redacted system snapshot to authenticated Windows/Linux v4 readers.
- Choose and import local profile palettes; validate appearance values and send private preference change notices after an atomic save.
- Create, dismiss and inspect private task suggestions. Explicit administrator acceptance can admit one ordinary turn to the same local session; no worktree or cloud execution.
- Ask, wait for, list and resolve ordinary private questions over signed protocol-4 connections. Reuse the same socket during a wait; keep secret input and resource-binding requests unsupported.
- Archive and resume idle, generation-bound local conversations. Keep archive visibility distinct from access. Report viewer declarations only to the same signed device.
- Author private text skills through bounded, resumable ZIP upload and integrity-checked commit. Never extract paths, activate or install a bundle.
- Add measured session overview filters, calendar and model attribution, cumulative series and v4 admin-only local turn previews. Keep missing billing data distinct from a zero charge.
- Compare against v2026.12.10 and main `ae9d98c` using actual upstream clients and usage reducers. The static registry comparison is partial, not product parity.
- Resolve upstream paths before invoking native Node and Git from PowerShell. Move parity images to Debian 12 while retaining Rust 1.83.
- Support ephemeral text side chats with bounded context, cancellation and generation checks. Never append side answers to the main transcript.
- Add separately enabled local composer titles and next-message predictions for v4 operators. Limit suggestions to ephemeral text with no automatic sends.
- Order v4 session pages by eligible pins and recency, retained activity or user interaction.
- Discover and page local chat catalogues, read retained turns and resolve or resume an existing, generation-bound session.
- Project same-device online connections, expose process-local public gateway identity and match the disabled upstream tool-title contract.
- Save, read, compare and roll back private text-only skill bundles per signed device. Redact credentials in skills.update replies.
- Add optional loopback-only, signed device profiles with bounded private preferences, guarded personal notes and individual local cron dismissals.
- Support guarded sidebar batch edits, snoozed-session views and hash-checked in-memory text edits from existing main-agent chats.
- Add a local project registry, admin-only config writes, read projections, redacted round trips and atomic save-before-publish revisions. Use a dedicated Rust store, not a generic JSON file.
- Add private, bounded stability and lane reports, native runtime capabilities and wake-word routes. Share a v4-safe model projection across startup and discovery.
- Join direct token and cost receipts to retained session instances. Keep moderation actions separate from actual messages and use full filtered totals across pages.
- Meter direct OpenAI text turns from real response counters with UTC windows, agent filters and pinned Fast/long-context rate estimates. Stop reporting security actions as tokens.
- Support opt-in inline Astra transcription with complete-response checks. Require a gateway credential for agent runs and admin authority for voice transcription.
- Add direct stateless OpenAI Responses turns for eight GPT-6 profiles, including opt-in GPT-6.3 Astra Persistent tool continuation. Local v4 chat remains loopback-only.
- Support signed local reactions and private suggestions with scoped live updates, without external mirroring or automatic sends.
- Add bounded v4 browsing and UTF-8 preview for in-memory agent workspace documents. Disk roots are not exposed.
- Support provider v2 search, scoped references, bounded line reads and status for retained agent text; block anonymous memory reads.
- Add bounded cron run metadata, filterable v4 pages and atomic scheduler snapshot commits.
- Stream v4 roster updates and explicitly subscribed local transcripts with bounded queues and reconnect semantics.
- Add a persisted sidebar group catalog, session category edits and scoped, revision-aware v4 list pages.
- Support authenticated v4 sessions.send turns using the same local model and private event stream as chat.send.
- Add atomic local text session forks, rewinds and branch list/switch with retained-tip limits and active-run checks.
- Connect opt-in authenticated v4 chat to a loopback text model; record real replies, reject conflicting retries, guard stale history and support session/run cancellation. No external actions or credentials in this path.
- Add local session creation, retry protection, safe descriptions, transcript windows and scoped search. Replace session and memory store files without pre-deleting the old file.
- Add agent-isolated local memory search, model catalog filters and four upstream thinking profiles, and preview the local tool definitions actually offered after policy filtering.
- Add a shared-secret OpenClaw gateway v4 operator subset alongside the unversioned local protocol. Reject invalid proofs, unsupported profile binding and empty configured secrets.
- Require the gateway credential on protected standalone control HTTP endpoints and webhooks. Anonymous access is loopback-only.
- Add job lookup, revisioned scratch, filtered scheduler pages, schema lookup, session-local chat startup, metadata, message lookup and cursor reads.
- Audit the current core and appended gateway method descriptors, report missing methods explicitly, and add a live upstream client interoperability harness.

## v1.7.14 - 2026-02-28

### Highlights
- Restored full upstream parity coverage for latest OpenClaw release surfaces by implementing `secrets.reload` end-to-end in Rust gateway:
  - Added `secrets.reload` to `MethodRegistry`, `SUPPORTED_RPC_METHODS`, and RPC dispatcher routing.
  - Added `ConfigRegistry::reload_from_store` to rehydrate config snapshots from store-path sources before runtime synchronization.
  - Added gateway handler `handle_secrets_reload` that applies runtime sync across config/agents/memory/send/sessions/channels/cron/device/node/web-login/oauth/wizard registries and reports aggregate warning count.
  - Added regression coverage `dispatcher_secrets_reload_returns_ok_and_warning_count`.
- Refreshed parity artifacts and scoreboard after parity completion.
- Bumped package version to `1.7.14`.

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu fmt --all -- --check`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu test --features sqlite-state"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets --features sqlite-state -- -D warnings"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu build --release --features sqlite-state"`
- `./scripts/parity/method-surface-diff.ps1 -Surface both -UpstreamRepoPath ..\openclaw`
- `./scripts/parity/build-scoreboard.ps1 -IncludeGeneratedAt`
- `./scripts/parity/run-cp0-gate.ps1 -UpstreamRepoPath ..\openclaw`
- `./scripts/run-docker-parity-smoke.ps1`
- `wsl -d Ubuntu-20.04 -- bash -lc 'source $HOME/.cargo/env && cd /mnt/c/Users/Ady/Documents/openclaw-rust && CARGO_TARGET_DIR=target-linux-ubuntu20 cargo +1.83.0 build --release'`

## v1.7.13 - 2026-02-28

### Highlights
- Added Telegram callback completion flow for phone-origin auth handoff:
  - Added `/auth complete <provider> <callback_url_or_access_token> [session_id] [account]`.
  - Added support for `/auth complete <callback_url> [provider] [session_id] [account]`.
  - Added callback URL detection for localhost-style OAuth redirects pasted from mobile/browser sessions.
- Extended gateway `auth.oauth.complete` to accept callback URLs directly:
  - Added `callbackUrl` param support with session/provider/account resolution.
  - Added callback parsing for query and fragment fields (`access_token`, `code`, `state`, etc.).
  - Added callback-state based session correlation and provider/account fallback resolution.
- Added Codex PKCE start flow wiring for session-based callback exchange:
  - `auth.oauth.start` for `openai-codex` now emits a full authorization URL with `state + code_challenge`.
  - OAuth sessions now persist callback metadata (`oauthState`, `pkceVerifier`, `redirectUri`, `tokenUrl`, `clientId`, `authorizationUrl`).
  - Added auth completion support for code-exchange path when callback carries an authorization code.
- Added regression coverage:
  - Gateway callback completion path without explicit `sessionId`.
  - Telegram callback URL detector coverage for localhost-style callback payloads.
- Bumped package version to `1.7.13`.

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu fmt --all -- --check`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu test --features sqlite-state"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets --features sqlite-state -- -D warnings"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu build --release --features sqlite-state"`
- `./scripts/parity/method-surface-diff.ps1 -Surface both -UpstreamRepoPath ..\openclaw`
- `./scripts/parity/build-scoreboard.ps1 -IncludeGeneratedAt`
- `./scripts/parity/run-cp0-gate.ps1 -UpstreamRepoPath ..\openclaw`
- `./scripts/run-docker-parity-smoke.ps1`
- `wsl -d Ubuntu-20.04 -- bash -lc 'source $HOME/.cargo/env && cd /mnt/c/Users/Ady/Documents/openclaw-rust && CARGO_TARGET_DIR=target-linux-ubuntu20 cargo +1.83.0 build --release'`

## v1.7.12 - 2026-02-28

### Highlights
- Expanded Telegram auth operator flow for phone-driven browser-session handoff:
  - Added `/auth status [provider] [account]` for provider/account OAuth state checks.
  - Added `/auth bridge` diagnostics to probe configured ChatGPT bridge candidates and `/health` endpoints.
  - Added `/auth wait ... --timeout <seconds>` / `--timeout-ms` to tune long-lived browser auth waits.
- Added first-class Telegram TTS command surface and runtime delivery:
  - Added `/tts status|providers|provider|on|off|speak`.
  - Added multipart Telegram media upload path (`sendVoice`/`sendAudio`) so `tts.convert` output is delivered as playable audio, not text-only placeholders.
  - Added optional automatic audio reply emission when runtime TTS is enabled.
- Hardened gateway `tts.convert` behavior for bridge/runtime integration:
  - Added explicit `outputFormat` support (`mp3`, `opus`, `wav`) and validation.
  - Added `requireRealAudio` guard for callers that must reject simulated synthesis fallback.
  - Added deterministic WAV synthesis fallback bytes for simulated mode.
- Added regression coverage for new Telegram `/tts` parsing, auth wait timeout parsing, bridge URL normalization, and gateway `tts.convert` format validation.
- Bumped package version to `1.7.12`.

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu fmt --all -- --check`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu test --features sqlite-state"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets --features sqlite-state -- -D warnings"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu build --release --features sqlite-state"`
- `./scripts/parity/method-surface-diff.ps1 -Surface both -UpstreamRepoPath ..\openclaw`
- `./scripts/parity/build-scoreboard.ps1 -IncludeGeneratedAt`
- `./scripts/parity/run-cp0-gate.ps1 -UpstreamRepoPath ..\openclaw`
- `./scripts/run-docker-parity-smoke.ps1`
- `wsl -d Ubuntu-20.04 -- bash -lc 'source $HOME/.cargo/env && cd /mnt/c/Users/Ady/Documents/openclaw-rust && CARGO_TARGET_DIR=target-linux-ubuntu20 cargo +1.83.0 build --release'`

## v1.7.11 - 2026-02-27

### Highlights
- Hardened ChatGPT OAuth/browser-auth runtime for cross-platform and restart-safe operation:
  - OAuth credential store now defaults to `.openclaw-rs/oauth/sessions.json` (disk-backed persistence).
  - Added runtime/env overrides for OAuth store path, browser auth command/args/profile, and ChatGPT bridge candidate base URLs.
  - Added Linux-safe default browser auth launch path (`xvfb-run -a node scripts/chatgpt-browser-auth.mjs --engine puppeteer`) with improved runtime diagnostics for missing browser/display dependencies.
- Added live gateway RPC invocation mode for CLI parity/debug:
  - `gateway call --live-service` now connects to the configured gateway websocket endpoint, completes challenge/auth handshake, and executes the requested RPC method against the running service.
- Extended regression coverage:
  - OAuth runtime config parsing/normalization for ChatGPT bridge candidates and browser auth command resolution.
  - CLI parsing coverage for `gateway call --live-service`.
- Refreshed parity artifacts and scoreboard:
  - Rust method count: `132`
  - method-surface coverage: `100%` (base + handlers)

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu fmt --all -- --check`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu test --features sqlite-state"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets --features sqlite-state -- -D warnings"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu build --release --features sqlite-state"`
- `./scripts/parity/method-surface-diff.ps1 -Surface both -UpstreamRepoPath ..\openclaw`
- `./scripts/parity/build-scoreboard.ps1 -IncludeGeneratedAt`
- `./scripts/parity/run-cp0-gate.ps1 -UpstreamRepoPath ..\openclaw`
- `./scripts/run-docker-parity-smoke.ps1`
- `wsl -d Ubuntu-20.04 -- bash -lc 'source $HOME/.cargo/env && cd /mnt/c/Users/Ady/Documents/openclaw-rust && CARGO_TARGET_DIR=target-linux-ubuntu20 cargo +1.83.0 build --release'`

## v1.7.10 - 2026-02-27

### Highlights
- Added a local ChatGPT browser-session bridge server for OpenAI-compatible inference:
  - New script: `scripts/chatgpt-browser-bridge.mjs`.
  - OpenAI-compatible HTTP surface: `/v1/chat/completions` + `/health`.
  - Playwright-first execution with Puppeteer fallback.
  - Auto-detects installed browser automation dependencies from common local paths.
- Added browser-session model alias support for current ChatGPT web slugs:
  - Added default catalog aliases: `gpt-5.2-pro`, `gpt-5.2-thinking`, `gpt-5.2-instant`, `gpt-5.2-auto`, `gpt-5.2`, `gpt-5.1`, `gpt-5-mini`.
  - Added ChatGPT bridge model normalization for `gpt-5-2`, `gpt-5-1`, `gpt-5-mini` fallback candidate routing.
- Updated OAuth OpenAI runtime binding to include local browser-bridge loopback candidates:
  - `http://127.0.0.1:43010/v1`
  - `http://127.0.0.1:43010`
  - `https://chatgpt.com`
  - `https://chat.openai.com`
- Updated docs/config examples for browser-session setup:
  - `README.md`
  - `openclaw-rs.example.toml`
- Hardened standalone control HTTP coverage by adding retry handling in the GET test helper used by gateway control-plane integration tests.

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu fmt --all -- --check`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu test --features sqlite-state"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets --features sqlite-state -- -D warnings"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu build --release --features sqlite-state"`
- `./scripts/parity/method-surface-diff.ps1 -Surface both -UpstreamRepoPath ..\openclaw`
- `./scripts/parity/build-scoreboard.ps1 -IncludeGeneratedAt`
- `./scripts/parity/run-cp0-gate.ps1 -UpstreamRepoPath ..\openclaw`
- `./scripts/run-docker-parity-smoke.ps1`
- `wsl -d Ubuntu-20.04 -- bash -lc 'source $HOME/.cargo/env && cd /mnt/c/Users/Ady/Documents/openclaw-rust && CARGO_TARGET_DIR=target-linux-ubuntu20 cargo +1.83.0 build --release'`
- `node --check scripts/chatgpt-browser-bridge.mjs`
- Browser bridge HTTP smoke (`gpt-5.2-pro` / `gpt-5.1`) with ChatGPT authenticated profile:
  - `POST /v1/chat/completions` => `HTTP 200`
  - Assistant text returned and verified against exact expected token.

## v1.7.9 - 2026-02-27

### Highlights
- Added ChatGPT browser-session OAuth capture flow for OpenAI provider usage without API keys:
  - New helper script: `scripts/chatgpt-browser-auth.mjs`.
  - Playwright-first auth capture with Puppeteer fallback.
  - OAuth runtime settings now support configurable browser-auth command/args/profile directory.
  - `/auth start openai` now guides browser-session flow and `/auth wait openai` performs login capture + credential completion.
- Added OpenAI runtime OAuth credential binding:
  - When API key is missing and OAuth browser credential is present, runtime now routes OpenAI through website bridge with ChatGPT session auth.
  - Provider runtime override now injects ChatGPT bridge defaults/candidates automatically for authenticated browser sessions.
- Added ChatGPT official website bridge path in `src/website_bridge.rs`:
  - Native bridge invoke path for `chatgpt.com/backend-api/conversation`.
  - SSE/JSON parsing into OpenAI-compatible response shape.
  - Candidate model fallback chain for ChatGPT web invocation.
- Added model catalog entry for `gpt-5.2-thinking-extended` (provider: `openai`).
- Added regression coverage for:
  - OAuth runtime ChatGPT browser settings parsing.
  - Browser helper JSON output parsing.
  - OAuth credential selection by auth profile.
  - ChatGPT website bridge SSE parsing/model fallback candidates.
- Bumped package version to `1.7.9`.

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu test --features sqlite-state"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets --features sqlite-state -- -D warnings"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu build --release --features sqlite-state"`
- `node --check scripts/chatgpt-browser-auth.mjs`

## v1.7.8 - 2026-02-26

### Highlights
- Expanded `tools.catalog` payload parity in `src/gateway.rs`:
  - Added typed request params (`agentId`, `includePlugins`) with alias support.
  - Added upstream-shaped response fields (`agentId`, `profiles`, `groups`) with core grouped tool metadata.
  - Added unknown-agent validation and strict bad-request semantics.
- Expanded CLI/control parity in `src/main.rs`:
  - Added top-level `status` and `health` commands.
  - Added top-level `tools catalog` command with `--agent-id` / `--include-plugins`.
  - Added `gateway call` for direct arbitrary RPC method invocation (`--method`, `--params`).
- Added parser/regression coverage for new CLI surfaces:
  - `cli_parses_gateway_call_command_with_params`
  - `cli_parses_tools_catalog_command_with_agent_and_plugin_flag`
- Refreshed parity artifacts and scoreboard:
  - Rust method count: `132`
  - method-surface coverage: `100%` (base + handlers)
- Bumped package version to `1.7.8`.

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu fmt --all -- --check`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu test --features sqlite-state"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets --features sqlite-state -- -D warnings"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu build --release --features sqlite-state"`
- `./scripts/parity/method-surface-diff.ps1 -Surface both -UpstreamRepoPath ..\openclaw`
- `./scripts/parity/build-scoreboard.ps1 -IncludeGeneratedAt`
- `./scripts/parity/run-cp0-gate.ps1 -UpstreamRepoPath ..\openclaw`
- `docker buildx prune -af` (workstation BuildKit snapshot cache reset)
- `./scripts/run-docker-parity-smoke.ps1`

## v1.7.7 - 2026-02-26

### Highlights
- Added missing upstream RPC parity surface in `src/gateway.rs`:
  - `doctor.memory.status`
  - `tools.catalog`
- Wired both methods through the full gateway contract:
  - `MethodRegistry` method declarations
  - `SUPPORTED_RPC_METHODS` parity list
  - dispatcher routing and typed request param validation
- Added new deterministic handlers and response payload shaping:
  - memory status/pressure snapshot reporting for `doctor.memory.status`
  - runtime tool-catalog metadata reporting for `tools.catalog`
- Added strict request-shape regression tests:
  - `dispatcher_doctor_memory_status_rejects_unknown_params_and_returns_status`
  - `dispatcher_tools_catalog_rejects_unknown_params_and_returns_catalog`
- Refreshed parity artifacts and scoreboard:
  - Rust method count: `132`
  - method-surface coverage: `100%` (base + handlers)
- Bumped package version to `1.7.7`.

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu fmt --all -- --check`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu test --features sqlite-state"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets --features sqlite-state -- -D warnings"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu build --release --features sqlite-state"`
- `./scripts/parity/method-surface-diff.ps1 -Surface both -UpstreamRepoPath ..\openclaw`
- `./scripts/parity/build-scoreboard.ps1 -IncludeGeneratedAt`
- `./scripts/parity/run-cp0-gate.ps1 -UpstreamRepoPath ..\openclaw`
- `./scripts/run-docker-parity-smoke.ps1`

## v1.7.6 - 2026-02-26

### Highlights
- Hardened official website bridge routing for guest providers under mixed auth states:
  - Added explicit bridge-mode matching and loopback endpoint prioritization for `zai`, `qwen-portal`, and `inception`.
  - Added support for upstream `x-actual-status-code` override handling so HTTP-200 transport envelopes with effective 4xx/5xx statuses are treated correctly.
- Improved provider runtime fallback decisions in `src/gateway.rs`:
  - Guest bridge providers can now still attempt website bridge paths when stale/non-functional API keys are configured.
  - Loopback bridge candidates (`http://127.0.0.1:43010/...`) are auto-appended for guest bridge providers when applicable.
  - Direct provider request errors now include website bridge fallback failure context for faster debugging.
- Updated official Inception/Mercury bridge flow in `src/website_bridge.rs`:
  - Added direct completion-first strategy via `/api/v1/chat/completions` and `/api/chat/completions`.
  - Kept legacy chat-create completion flow as fallback when direct mode fails.
  - Relaxed auth token dependency for guest mode where endpoint behavior permits keyless completion.
- Extended Qwen guest bridge handling in `src/website_bridge.rs`:
  - Added v2 chat/create + completion path support with robust chat ID extraction from multiple response shapes.
  - Preserved v1 auth-backed fallback path for compatibility.
- Added/updated focused bridge and provider tests covering stale-key fallback, loopback endpoint detection, and direct-completion behavior.
- Added cross-platform test compatibility fix for secret echo assertions in `src/tool_runtime.rs`.

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu fmt --all -- --check`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu test --features sqlite-state"`
- `./scripts/parity/run-cp6-gate.ps1`
- `./scripts/parity/run-cp0-gate.ps1`
- Ubuntu 20.04 (WSL):
  - `cargo +1.83.0 fmt --all -- --check`
  - `cargo +1.83.0 clippy --all-targets -- -D warnings`
  - `cargo +1.83.0 test`
  - `cargo +1.83.0 build --release`
- Docker parity smoke:
  - `./scripts/run-docker-parity-smoke.ps1`

## v1.7.2 - 2026-02-25

### Highlights
- Added table (8) edge feature implementations (excluding autonomous self-forking) in `src/gateway.rs` and `src/gateway_server.rs`:
  - `edge.identity.trust.status`
  - `edge.personality.profile`
  - `edge.handoff.plan`
  - `edge.marketplace.revenue.preview`
  - `edge.finetune.cluster.plan`
  - `edge.alignment.evaluate`
  - `edge.quantum.status`
  - `edge.collaboration.plan`
- Added deterministic identity/reputation/trust synthesis helpers for decentralized trust snapshots and route summaries.
- Added Telegram OAuth control command support in `src/telegram_bridge.rs`:
  - `/auth providers`
  - `/auth start <provider> [account] [--force]`
  - `/auth wait <provider> [session_id] [account]`
  - `/auth wait session <session_id> [account]`
- Extended gateway and Telegram tests for the new edge methods and `/auth` command parsing.
- Bumped package version to `1.7.2`.

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu fmt --all -- --check`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu test --features sqlite-state"`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `wsl -d Ubuntu-20.04 -- bash -lc 'source $HOME/.cargo/env && cd /mnt/c/Users/adyba/openclaw-rust && CARGO_TARGET_DIR=target-linux-ubuntu20 cargo +1.83.0 build --release'`
- `./scripts/run-docker-parity-smoke.ps1`
- Ubuntu 20.04 RSS probe under active RPC traffic:
  - `MAX_RSS_KB=15744`
  - `MAX_RSS_MB=15.38`

## v1.7.1 - 2026-02-25

### Highlights
- Added Telegram model control command support in `src/telegram_bridge.rs`:
  - `/model list`
  - `/model list <provider>`
  - `/model <provider>/<model>`
  - `/model <provider> <model>`
- Added Telegram provider key patch command:
  - `/set api key <provider> <key>`
  - Applies hashed/base-protected config updates via `config.get` + `config.patch` into `models.providers.<provider>.apiKey`.
- Added catalog-aware command UX for Telegram model selection (provider/model validation and custom override hinting when model IDs are not present in current catalog).
- Extended provider alias normalization in `src/gateway.rs` and Telegram command parsing for key models.dev variants:
  - `fireworks-ai`, `moonshotai`, `moonshotai-cn`, `novita-ai`, `opencode-go`, `kimi-for-coding`, `inference`.
- Normalized `opencode_free`/`opencodefree` aliases to canonical runtime provider `opencode`.

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu fmt --all -- --check`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu test --features sqlite-state"`
- `./scripts/with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu build --release --features sqlite-state"`
- `./scripts/parity/run-cp0-gate.ps1`
- `./scripts/parity/run-cp6-gate.ps1`
- Ubuntu 20.04 (WSL): `cargo +1.83.0 check`, `cargo +1.83.0 test --no-run`, `cargo +1.83.0 build --release`
- Docker parity smoke attempted via `./scripts/run-docker-parity-smoke.ps1`, but Docker engine was not reachable on this workstation (`//./pipe/dockerDesktopLinuxEngine` not found).

## v1.6.6 - 2026-02-24

### Highlights
- Added profile-aware core/edge runtime defaults:
  - `runtime.profile` now supports `core` and `edge`.
  - TTS fallback order now respects profile defaults (core keeps offline `kittentts` opt-in; edge enables `kittentts` fallback by default).
  - `tts.status` now reports `runtimeProfile` and offline voice recommendation metadata.
- Added configurable self-healing policy controls for `agent` runtime retries:
  - `runtime.selfHealing.enabled`
  - `runtime.selfHealing.maxAttempts`
  - `runtime.selfHealing.backoffMs`
  - plus env overrides: `OPENCLAW_RS_AGENT_SELF_HEAL_ENABLED`, `OPENCLAW_RS_AGENT_SELF_HEAL_MAX_ATTEMPTS`, `OPENCLAW_RS_AGENT_SELF_HEAL_BACKOFF_MS`.
- Extended self-healing telemetry to include policy metadata under `runtime.selfHealing`:
  - `profile`, `maxAttempts`, `backoffMs`, `enabled`, `recovered`, `attempts`.
- Added/updated test coverage:
  - `dispatcher_tts_status_runtime_profile_controls_offline_defaults`
  - extended `dispatcher_agent_runtime_self_heals_with_fallback_provider_retry` assertions for policy metadata.

### Validation
- `cargo fmt --all -- --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test`
- `cargo test --features sqlite-state`
- `./scripts/parity/run-cp0-gate.ps1`
- `cargo +1.83.0-x86_64-pc-windows-msvc build --release`
- `wsl -d Ubuntu-20.04 -- bash -lc 'cd /mnt/c/Users/adyba/openclaw-rust && CARGO_TARGET_DIR=target-linux-ubuntu20 /root/.cargo/bin/cargo +1.83.0 check'`
- `wsl -d Ubuntu-20.04 -- bash -lc 'cd /mnt/c/Users/adyba/openclaw-rust && CARGO_TARGET_DIR=target-linux-ubuntu20 /root/.cargo/bin/cargo +1.83.0 test --no-run'`
- `wsl -d Ubuntu-20.04 -- bash -lc 'cd /mnt/c/Users/adyba/openclaw-rust && CARGO_TARGET_DIR=target-linux-ubuntu20 /root/.cargo/bin/cargo +1.83.0 build --release'`

## v1.6.5 - 2026-02-24

### Highlights
- Added light self-healing runtime retry for `agent` turns:
  - When the primary provider execution fails, the dispatcher now attempts bounded fallback-provider retries.
  - Added structured runtime telemetry under `runtime.selfHealing` (`enabled`, `recovered`, `attempts`).
  - Added recovery-path test coverage (`dispatcher_agent_runtime_self_heals_with_fallback_provider_retry`).
- Added offline voice expansion for TTS:
  - Added `kittentts` as a first-class TTS provider option (`tts.setProvider`, `tts.providers`, `tts.status`).
  - Added lazy local-binary detection via `OPENCLAW_RS_KITTENTTS_BIN` (+ optional args via `OPENCLAW_RS_KITTENTTS_ARGS`).
  - Kept graceful fallback to simulated output when local binary is unavailable.
- Added core/edge dual-track planning artifacts:
  - `CORE_EDGE_RELEASE_PLAN_TABLE3_TABLE4.md`
  - `.github/ISSUE_CORE_EDGE_RELEASE_PLAN.md`
- Added dual-tag release bundles:
  - `dist/release-v1.6.5-core/`
  - `dist/release-v1.6.5-edge/`

### Validation
- `cargo fmt --all -- --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test`
- `cargo test --features sqlite-state`
- `cargo +1.83.0-x86_64-pc-windows-msvc build --release`
- `wsl -d Ubuntu-20.04 -- bash -lc 'cd /mnt/c/Users/adyba/openclaw-rust && CARGO_TARGET_DIR=target-linux-ubuntu20 /root/.cargo/bin/cargo +1.83.0 check'`
- `wsl -d Ubuntu-20.04 -- bash -lc 'cd /mnt/c/Users/adyba/openclaw-rust && CARGO_TARGET_DIR=target-linux-ubuntu20 /root/.cargo/bin/cargo +1.83.0 test --no-run'`
- `wsl -d Ubuntu-20.04 -- bash -lc 'cd /mnt/c/Users/adyba/openclaw-rust && CARGO_TARGET_DIR=target-linux-ubuntu20 /root/.cargo/bin/cargo +1.83.0 build --release'`
- `cargo run -- doctor --non-interactive --json`
- `cargo run -- security audit --deep --json`
- Notes:
  - `scripts/parity/run-cp0-gate.ps1` was executed and reached the replay suite, but failed on this workstation due missing GNU linker runtime (`-lgcc_eh`). Release validation used the full MSVC + Ubuntu 20.04 matrix and parity corpus tests.

## v1.6.4 - 2026-02-22

### Highlights
- Added `src/persistent_memory.rs` implementing a Rust-native `zvec`-style vector memory backend with persistent disk snapshots, bounded retention, and cosine top-k recall.
- Added a Rust-native `graphlite`-style graph memory backend (session/concept nodes + mention/co-occurrence edges) with synthesized fact recall.
- Integrated persistent memory into `agent` runtime execution:
  - User and assistant turns are ingested into memory stores.
  - Memory recall context is injected into the provider prompt path as a bounded system message.
- Added memory runtime telemetry to `health` and `status` RPC payloads.
- Added config-driven memory runtime parsing from gateway config (`memory.enabled`, `memory.zvecStorePath`, `memory.graphStorePath`, `memory.maxEntries`, `memory.recallTopK`, `memory.recallMinScore`).
- Bumped runtime/tooling contracts to `v1.6.4` (`Cargo.toml`, `wit/tool.wit`, wasm registry WIT test fixture string).

### Validation
- `cargo fmt --all`
- `cargo check`
- `cargo test persistent_memory -- --nocapture`
- `cargo test cli_dispatch_rpc_status_returns_runtime_payload`
- `cargo test dispatcher_chat_methods_follow_parity_contract`
- `cargo clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-msvc check`
- `cargo +1.83.0-x86_64-pc-windows-msvc test --no-run`
- `cargo +1.83.0-x86_64-pc-windows-msvc build --release`
- `cargo run -- gateway --json status`
- `cargo run -- agent --message "memory integration smoke test" --session-key main --idempotency-key v164-smoke --json`

## v1.6.3 - 2026-02-22

### Highlights
- Added upstream-style security CLI parity surface: `openclaw-agent-rs security audit` with `--deep`, `--fix`, and `--json`.
- Added native security audit report model (`summary`, `findings`, optional deep gateway probe block) plus text/JSON rendering parity in CLI output.
- Added deterministic safe-fix flow for common foot-guns (`gateway.server.auth_mode=none`, broad group activation, empty command allow/deny lists) and best-effort permission tightening actions.
- Added filesystem-focused audit checks (config/state/quarantine existence, type mismatches, symlink warnings, unix permission findings).
- Extended CP7 parity gate fixtures to include the new security-audit CLI parsing path.
- Bumped runtime/tooling contracts to `v1.6.3` (`Cargo.toml`, `wit/tool.wit`, wasm registry WIT test fixture string).

### Validation
- `cargo fmt --all`
- `cargo check`
- `cargo test`
- `cargo clippy --all-targets -- -D warnings`
- `cargo build --release`
- `cargo run -- doctor --non-interactive --json`
- `cargo run -- security audit --json`
- `cargo run -- security audit --deep --json`
- `cargo test --features sqlite-state`
- `cargo clippy --all-targets --features sqlite-state -- -D warnings`
- `cargo build --release --features sqlite-state`
- `powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\parity\run-cp7-gate.ps1 -Toolchain 1.83.0-x86_64-pc-windows-msvc`
- `wsl -d Ubuntu bash -lc 'source $HOME/.cargo/env && cd /mnt/c/Users/adyba/openclaw-rust && CARGO_TARGET_DIR=target-linux cargo +1.83.0 check'`
- `wsl -d Ubuntu bash -lc 'source $HOME/.cargo/env && cd /mnt/c/Users/adyba/openclaw-rust && CARGO_TARGET_DIR=target-linux cargo +1.83.0 test --no-run'`
- `wsl -d Ubuntu bash -lc 'source $HOME/.cargo/env && cd /mnt/c/Users/adyba/openclaw-rust && CARGO_TARGET_DIR=target-linux cargo +1.83.0 build --release'`
- `docker run --rm ubuntu:20.04 bash -lc 'cat /etc/os-release'`
- `docker run --rm -v "C:/Users/adyba/openclaw-rust:/workspace" -w /workspace ubuntu:20.04 bash -lc '... CARGO_BUILD_JOBS=1 CARGO_TARGET_DIR=target-docker cargo +1.83.0 build --release -q && ./target-docker/release/openclaw-agent-rs doctor --non-interactive --json'`
- `docker run --rm -v "C:/Users/adyba/openclaw-rust:/workspace" -w /workspace ubuntu:20.04 bash -lc '... CARGO_BUILD_JOBS=1 CARGO_TARGET_DIR=target-docker cargo +1.83.0 test --no-run -q'`
- Notes:
  - Initial docker release build attempt without constrained jobs exited with `SIGKILL` (container memory pressure); retry with `CARGO_BUILD_JOBS=1` succeeded.
  - Docker `cargo test --no-run -q` exceeded the 30-minute command timeout on this workstation.

## v1.6.2 - 2026-02-22

### Highlights
- Replaced wasm stub execution with a real `wasmtime` runtime path (`src/wasm_runtime.rs`) while preserving policy-level fuel/memory/capability enforcement from `security.tool_runtime_policy.wasm`.
- Added dynamic WIT tool loading + schema generation (`src/tool_registry.rs`) and wired `wasm` actions for runtime registry listing and schema retrieval.
- Extended credential policy with `secret_names` and stronger bidirectional leak redaction across request/response paths (`src/security/credential_injector.rs` + tool runtime hooks).
- Expanded SafetyLayer integration from truncation-only to layered input/output scanning, sanitization, and review/block escalation (`src/security/safety_layer.rs`, `src/security/mod.rs`, `src/tool_runtime.rs`).
- Added new `[security.wasm]` config section with `tool_runtime_mode = "wasm_sandbox"` and WIT registry controls, synchronized into runtime policy (`src/config.rs`, `openclaw-rs.example.toml`, `src/gateway.rs`).
- Added `doctor` wasm checks for runtime mode, module/WIT roots, and optional wasmtime CLI visibility (`src/main.rs`).
- Bumped runtime/tooling contracts to `v1.6.2` (`Cargo.toml`, `wit/tool.wit`), plus new wasm runtime tests.

### Validation
- `cargo fmt --all`
- `cargo check`
- `cargo test`
- `cargo clippy --all-targets -- -D warnings`
- `cargo build --release`
- `cargo run -- doctor --non-interactive --json`
- `wsl -d Ubuntu bash -lc 'source $HOME/.cargo/env && cd /mnt/c/Users/adyba/openclaw-rust && CARGO_TARGET_DIR=target-linux cargo +1.83.0 check'`
- `wsl -d Ubuntu bash -lc 'source $HOME/.cargo/env && cd /mnt/c/Users/adyba/openclaw-rust && CARGO_TARGET_DIR=target-linux cargo +1.83.0 test --no-run'`
- `wsl -d Ubuntu bash -lc 'source $HOME/.cargo/env && cd /mnt/c/Users/adyba/openclaw-rust && CARGO_TARGET_DIR=target-linux cargo +1.83.0 build --release'`
- `docker run --rm ubuntu:20.04 bash -lc 'cat /etc/os-release'`
- `docker run --rm -v "C:/Users/adyba/openclaw-rust:/workspace" -w /workspace ubuntu:20.04 bash -lc '... CARGO_TARGET_DIR=target-docker cargo +1.83.0 check -q'`
- `docker run --rm -v "C:/Users/adyba/openclaw-rust:/workspace" -w /workspace ubuntu:20.04 bash -lc '... CARGO_TARGET_DIR=target-docker cargo +1.83.0 build --release -q'`
- `docker run --rm -v "C:/Users/adyba/openclaw-rust:/workspace" -w /workspace ubuntu:20.04 bash -lc './target-docker/release/openclaw-agent-rs doctor --non-interactive --json'`
- Note: `docker ... cargo test --no-run` on Ubuntu 20.04 hit container memory limits (`SIGKILL`) on this workstation; build/check/runtime smoke still completed.

## v1.5.2 - 2026-02-22

### Highlights
- Integrated IronClaw-inspired `wasm` runtime surface with capability-gated sandbox inspection/execute flow and policy-backed defaults under `security.tool_runtime_policy.wasm`.
- Added WIT tool interface scaffold at `wit/tool.wit` for contract-first portable tool hosting.
- Added runtime credential injection allowlist + bidirectional leak detection/redaction pipeline (`security.tool_runtime_policy.credentials`) and wired it through `exec`/`process` output handling.
- Added layered safety helper plumbing for defender evaluation and runtime output truncation/sanitization controls (`security.tool_runtime_policy.safety`).
- Added routines/orchestrator runtime surface via the new `routines` tool family with upsert/list/run/history actions (`security.tool_runtime_policy.routines`).
- Fixed workstation MinGW helper script to auto-detect valid toolchains (including WinGet WinLibs) instead of relying on hardcoded user-specific paths.

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu fmt --all -- --check`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `.\scripts\with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets --features sqlite-state -- -D warnings"`
- `.\scripts\with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu test --features sqlite-state"`
- `.\scripts\with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu build --release --features sqlite-state"`

## v1.0.2 - 2026-02-22

### Highlights
- Added native Telegram bridge runtime execution in standalone mode so Telegram is truly online (`running=true`) and can reply through Rust without external helper processes.
- Fixed standalone runtime shutdown flow for the bridge task lifecycle (clean abort/join handling).
- Added full technical system document `PROJECT_OVERVIEW.md` covering architecture, data flow, security, provider runtime, persistence, performance constraints, and operational release layout.
- Rebuilt and repackaged release artifacts for Windows and Ubuntu 20.04 compatible Linux bundles under `dist/release-v1.0.2`.

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu fmt --all -- --check`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `wsl -d Ubuntu-20.04 bash -lc "cd /mnt/c/users/ady/documents/openclaw-rust && rustup toolchain install 1.83.0 && CARGO_TARGET_DIR=target-linux cargo +1.83.0 build --release"`

## v1.0.1 - 2026-02-22

### Highlights
- Added official `chat.z.ai` guest-bridge flow support in the website bridge runtime path.
- Expanded OpenAI-compatible provider presets and alias normalization coverage for local runtimes, cloud providers, and router-style endpoints.
- Kept keyless OpenCode Zen free-model runtime defaults (`glm-5-free`, `kimi-k2.5-free`, `minimax-m2.5-free`) available for first-run onboarding.

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu fmt --all -- --check`
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `.\scripts\with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu test --features sqlite-state"`
- `.\scripts\with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets --features sqlite-state -- -D warnings"`
- `.\scripts\with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu build --release --features sqlite-state"`
- `wsl -d Ubuntu-20.04 ./scripts/build-ubuntu20.sh`

## v1.0.0 - 2026-02-22

### Highlights
- Completed Rust end-to-end control-plane and session parity coverage for the OpenClaw gateway surface (including `agent`, `sessions.*`, `chat.*`, `models.*`, `agents.*`, `exec.*`, `node.*`, `device.*`, `cron.*`, `skills.*`, and standalone server control HTTP).
- Added OpenAI-compatible provider runtime parity with configurable auth headers, request defaults, nested provider options, and provider alias normalization.
- Added website-bridge runtime support for keyless/official web fallback flows:
  - API modes: `website-openai-bridge`, `website-bridge`, `official-website-bridge`.
  - Configurable `websiteUrl` health probe and `bridgeBaseUrls` candidate failover chain.
  - OpenAI-compatible request shaping with optional auth headers and tool payload support.
- Added setup-ready free-tier defaults for OpenCode Zen models:
  - `glm-5-free`
  - `kimi-k2.5-free`
  - `minimax-m2.5-free`
- Preserved security controls and hardening behavior, including prompt-injection scoring, command guardrails, policy-bundle verification, host attestation checks, and loop detection escalation.

### Validation
- `cargo +1.83.0-x86_64-pc-windows-gnu fmt --all -- --check`
- `cargo +1.83.0-x86_64-pc-windows-gnu test`
- `cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets -- -D warnings`
- `cargo +1.83.0-x86_64-pc-windows-gnu build --release`
- `.\scripts\with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu test --features sqlite-state"`
- `.\scripts\with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu clippy --all-targets --features sqlite-state -- -D warnings"`
- `.\scripts\with-mingw-env.ps1 "cargo +1.83.0-x86_64-pc-windows-gnu build --release --features sqlite-state"`
- `.\scripts\parity\run-replay-corpus.ps1`
- `.\scripts\parity\run-cp8-gate.ps1`
- `.\scripts\parity\run-cp9-gate.ps1`
- Live bridge smoke tests against OpenCode Zen free models:
  - `gateway::tests::live_openai_compatible_opencode_smoke_when_credentials_are_configured` with `glm-5-free`
  - Same test with `kimi-k2.5-free`
  - Same test with `minimax-m2.5-free`
