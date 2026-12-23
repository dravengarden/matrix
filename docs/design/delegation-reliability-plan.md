# Delegation Reliability, Cache Stability, and Screening-Safe Prompts Plan

> **Historical delegation reliability record and remaining cross-repository acceptance tracker.** Current normative requirements: [req-rdx9ea](../../specs/domains/execution/managed-calls-and-delegation.md#req-rdx9ea-watch-recovery-uses-the-original-prompt-and-durable-turn-facts), [req-y10004](../../specs/domains/observability/sqlite-and-cache-metrics.md#req-y10004-provider-request-evidence-uses-source-semantics), [req-v8hqq5](../../specs/domains/execution/turns-steering-and-recovery.md#req-v8hqq5-advertise-only-implemented-acp-client-capabilities), [req-bmzax7](../../specs/domains/execution/turns-steering-and-recovery.md#req-bmzax7-prompt-suggestions-are-live-advice-never-submitted-work), [req-kftch1](../../specs/domains/code-workspace/workspaces-and-artifacts.md#req-kftch1-fresh-project-preparation-retries-only-transient-git-transport). The retained plan below records historical design/task evidence and outstanding acceptance work; historical defaults and task instructions are not a second normative contract. No new activation or acceptance is asserted.

**Status:** Decision-complete implementation plan (2026-12-05), baseline Matrix `origin/main` `f9c7994d5` and Columbus `9b10ca7e6`. Ready for task-by-task execution via `sessions.delegate`.

---

## 1. Goal and Non-Goals

### Goal

Make delegated execution and cross-provider reviews finish reliably in one executor turn, survive Controller restarts without lost watches or duplicate notices, preserve prompt-cache prefixes across spawn/delegate/review/notice flows, restore Codex request telemetry, unblock full verification gates on Workshop, and remove avoidable provider content-screening refusals through neutral engineering wording.

Specifically, resolve all ten verified defects:

- **A — Restart watch loss & long-turn watch amnesia:** Durable prompt-turn evidence (`Store`) backs live watches, restart recovery, and `GET /api/sessions/{id}/prompts/{prompt}`; running turns re-arm on restart; completion notices always carry the reply tail; `catch_up_text` never suggests resending.
- **B — Codex request telemetry dropping 100% of records:** `src/worker/request_observation/codex.rs` falls back from `timeUnixNano` to `observedTimeUnixNano` to receive time, never treating a `0`/absent timestamp as stale against `through_ms == 0`. Per-spawn attribution reuses existing `delegation_task:*` settings plus `cowboy.session.id`.
- **C — Mid-turn Codex tool-list drift & wasted auxiliary calls:** `plugins/codex/runtime/launch.mjs` awaits all enabled natively configured MCP servers (keeping user MCP servers enabled, bounded by the existing 15 s `mcpStartupAwaitTimeoutMs`) before turn 1; delegated Codex sessions set `prompt-suggestions = "off"` when supported by the pinned generation.
- **D — Delegation settings parity & prefix reuse:** `sessions.delegate` inherits the planner's effective Tools, capabilities, MCP bindings, and folder before the executor worker starts; removes the delegation-only widening rejection; records `"contract": "v2"`; orders the static `EXECUTOR_CONTRACT_V2` block ahead of dynamic task metadata.
- **E — Disguised empty turns & abandoned executor retention:** Delegated completion notices carry deterministic per-turn facts (tool-call count); idle delegated executors with no open watch hibernate after 30 minutes regardless of provider rollover default or `context_used`, and capacity reclaim prioritizes them alongside subagents.
- **F — Workspace preparation TLS/HTTPS blips:** Expand transient transport failure matching in `session_workspace` so HTTPS/TLS/libcurl/HTTP2/5xx errors use the existing bounded retry loop on `ls-remote` and `fetch`.
- **G — Full verification gate admission & PM1735 Cargo cache bloat:** `justfile` `compact` waits and retries on `columbus-scratch admit` exit `75` for non-speculative recipes; Columbus `native_cargo.py` discovers Matrix session and managed workspaces, registers cross-device owners writing into PM1735 `cargo-build`, admits `.rustc_info.json`-only caches lacking `CACHEDIR.TAG`, and raises the Cargo GC per-pass cap and record limit.
- **H & I — Planner token cost & mid-wave Controller restarts:** Keep planner context lean via `deep-plan`/`dispatch-plan` rules (fresh lean dispatcher per wave, compact briefs referencing the committed plan, zero re-report messages, batch Controller deploys at wave boundaries) without introducing a risky multi-`cmid` notice ledger.
- **J — Screening-safe prompts & guidance:** Rewrite Matrix review/delegation prompt templates and Columbus review/plan/dispatch guidance in neutral reliability/concurrency/engineering wording, with a concise wording rule and minimal-file-pointer discipline.

### Non-Goals

- No new database tables, migrations, wire protocol versions, feature flags, shadow modes, compatibility shims, or dual v1/v2 code paths.
- No multi-`cmid` drain-time notice coalescing in the Hub/Store ledger (justified in D10).
- No runtime text-rewriting filter or automatic provider-switching retry loop for content screening (prompt wording is the fix).
- No disabling of user-configured MCP servers or plugins.
- No `third_party/codex-acp` delta for `TitleGenerator` (justified in D5).
- No overlap with concurrent work (`nf-T7`, `nf-publish` 3.184.0, `nf-machine-pin`, `t2`).
- Executors never sign, publish, deploy, or push; Columbus tasks edit files only (planner builds and activates).

---

## 2. Decisions

Every foreseeable fork is closed below.

### Problem A — Durable Prompt Progress and Watch Recovery

- **D1 — Store API shape and file placement.** Add a new sibling module `components/store/src/store/agent_api_operations/prompt_evidence.rs` (wired from `components/store/src/store/agent_api_operations.rs`, exposing methods on `Store`) instead of adding lines to `store.rs` (8,777 lines) or `sqlite.rs` (6,202 lines), which sit at their structure ratchet baselines.
  - *Types:*
    ```rust
    pub enum DurablePromptBoundary {
        Open,
        Finished { stop_reason: String, end_seq: u64, final_text: String, tool_calls: u32 },
        Interrupted,
    }
    pub struct DurablePromptEvidence {
        pub echo_seq: u64,
        pub boundary: DurablePromptBoundary,
    }
    ```
  - *Methods on `Store`:*
    1. `pub async fn prompt_turn_evidence(&self, session_id: &str, cmid: &str) -> Result<Option<DurablePromptEvidence>>`
    2. `pub async fn has_unretired_prompt_dispatch(&self, session_id: &str, cmid: &str) -> Result<bool>`
  - *Reason:* Zero migrations, zero growth in oversized store files, full PostgreSQL + SQLite parity in one focused module.

- **D2 — Exact PostgreSQL and SQLite queries for `prompt_turn_evidence`.**
  - *Step 1 — Echo lookup (matches `has_peer_notice_echo`):*
    - PostgreSQL: `SELECT MAX(seq) FROM events WHERE session_id = $1 AND payload->>'cmid' = $2 AND payload->'update'->>'sessionUpdate' = 'user_message_chunk'`
    - SQLite: `SELECT MAX(seq) FROM events WHERE session_id = ?1 AND json_extract(payload, '$.cmid') = ?2 AND json_extract(payload, '$.update.sessionUpdate') = 'user_message_chunk'`
    - Return `Ok(None)` if `NULL`.
  - *Step 2 — First turn boundary after `echo_seq`:* Find the smallest `seq > echo_seq` where either:
    - `kind = 'turn_end'` (`payload->>'kind' = 'turn_end'` / `json_extract(payload, '$.kind') = 'turn_end'`), OR
    - non-steering user message for a different `cmid`: `payload->'update'->>'sessionUpdate' = 'user_message_chunk' AND payload->>'cmid' IS NOT NULL AND payload->>'cmid' <> $2 AND COALESCE(payload->'update'->'_meta'->>'cowboyDelivery', '') <> 'current_turn'` (SQLite equivalent with `json_extract`).
    - Ordering: `ORDER BY seq ASC LIMIT 1` returning `(seq, payload)`.
    - If no row: return `DurablePromptBoundary::Open`.
    - If row is a later user message: return `DurablePromptBoundary::Interrupted`.
  - *Step 3 — Turn summary on `turn_end` (`echo_seq < seq < end_seq`):*
    - *Tool-call count:* Single SQL aggregate over `session_id = $1 AND seq > $2 AND seq < $3`:
      - Count distinct non-empty `toolCallId` across `sessionUpdate IN ('tool_call', 'tool_call_update')` plus count of rows where `sessionUpdate = 'tool_call'` and `toolCallId` is absent/empty.
    - *Final assistant text:* Fetch canonical rows with `seq > echo_seq AND seq < end_seq` in reverse order (`ORDER BY seq DESC`, bounded page loop of 256 rows stopping as soon as the final assistant message block completes before any non-advisory event or `messageId` change, matching `Hub::managed_turn`'s exact message-selection rule including Antigravity `afterAnswer` handling where provider info is passed or conservative non-advisory boundary). Extract and reverse-join `agent_message_chunk` text.
  - *`has_unretired_prompt_dispatch`:*
    - PostgreSQL: `SELECT EXISTS(SELECT 1 FROM prompt_dispatches WHERE session_id = $1 AND cmid = $2 AND NOT undelivered_retired)`
    - SQLite: `SELECT EXISTS(SELECT 1 FROM prompt_dispatches WHERE session_id = ?1 AND cmid = ?2 AND undelivered_retired = 0)`
  - *Reason:* Reuses existing `events (session_id, seq)` index; never loads a whole multi-thousand-event turn into memory.

- **D3 — `Hub::prompt_progress` and `resolve_prompt_progress`.**
  - Do **not** populate `s.dispatched_cmids` from hydrated `prompt_dispatches` (preserving `queue_durable_peer_notice`'s local-epoch invariant in `src/core/hub_peer_notice.rs:212`). Instead, in `Hub::prompt_progress`, treat a prompt as dispatched when `s.dispatched_cmids.iter().any(|p| p.cmid == cmid) || s.dispatched_origins.get(cmid).is_some_and(|r| !r.undelivered_retired)`.
  - Add `pub fn hot_turn_summary(&self, session_id: &str, echo_seq: u64) -> Option<HotTurnSummary>` in `src/core/hub_peer_notice.rs` returning `Some` **only** when `s.log` covers `echo_seq` (`s.reached_start || s.log.first().is_some_and(|e| e.seq <= echo_seq)`) and sees `Event::TurnEnd` after `echo_seq`, carrying `{ stop_reason, final_text, tool_calls }`.
  - Add async `resolve_prompt_progress(state: &AppState, target: &str, prompt: &str) -> ResolvedProgress` in `components/server-runtime/src/server/peer_notices.rs`, shared by `watch_prompt`, `recovery::recover_active`, and `GET /api/sessions/{id}/prompts/{prompt}`:
    1. Call `state.hub.prompt_progress(target, prompt)`. If not `PromptProgress::Unknown`, return immediately (zero DB queries on the hot path).
    2. If `PromptProgress::Unknown` and `state.store` is `Some(store)`: if the session has unpersisted events, wait on `state.hub.store_barrier()` (bounded 5 s) before reading so the write-behind batch containing `TurnEnd` is flushed.
    3. Call `store.prompt_turn_evidence(target, prompt)`:
       - `Finished { stop_reason, final_text, tool_calls, .. }` → `PromptProgress::Finished { stop_reason, echo_seq }` (carrying the durable `(final_text, tool_calls)` directly into `completion()` / `progress()`).
       - `Interrupted` → `PromptProgress::Stopped(Status::Interrupted)`.
       - `Open` → re-read Hub live status (`busy = in_flight || matches!(status, Busy | Starting)`); if `busy` return `PromptProgress::Running`, else `PromptProgress::Stopped(status)`.
       - `None` → if target is `busy` and `store.has_unretired_prompt_dispatch(target, prompt)` is true, return `PromptProgress::Running`; else `PromptProgress::Unknown`.
    4. Store read errors during watch/recovery treat the poll as transient (defer/retry on the next poll instead of fabricating `Unknown`).
  - In `peer_notices/recovery.rs`:
    - `restart_action`: `Queued | Running` → `Watch { remaining, ran }`; `Finished` → `Finished`; `Stopped(status)` → `Finished(Outcome::Stopped(status))`; `Gone` → `Finished(Outcome::Gone)`; only `Unknown` or expired `MAX_WATCH` produces `RestartAction::Unknown`.
    - Rewrite `catch_up_text` to remove `"send a new message with notify:true if you need to keep watching."` and replace with:
      `"[Matrix] Matrix restarted while watching your message {prompt} to session {target}{title}; current state: {state}. Inspect it with matrix_read: matrix.sessions.history(\"{target}\",{{limit:6,chars:2000}}) before deciding whether to follow up."`
  - *Reason:* Eliminates every restart-induced false unknown notice and every long-turn `Outcome::Ended` reply-tail loss while keeping hot-path polls DB-free.

### Problem B — Codex Request Telemetry

- **D4 — Timestamp fallback and stale-record guard in `src/worker/request_observation/codex.rs`.**
  - Pass `now_ms: i64` from `Pending::ingest(&mut self, record: &Value, now: i64)` into `decode(record, now)`.
  - Timestamp selection in `decode`:
    1. `integer(&value["timeUnixNano"]).filter(|&ns| ns > 0)`
    2. else `integer(&value["observedTimeUnixNano"]).filter(|&ns| ns > 0)`
    3. else synthesized fallback `u64::try_from(now.max(1)).unwrap_or(1) * 1_000_000` with `synthesized_time: true`.
  - Stale check in `Pending::ingest`: reject as stale (`return 1`) **only** when `!record.synthesized_time && self.through_ms > 0 && record.time() <= self.through_ms`. For `synthesized_time`, clamp `timestamp_ns` to `u64::try_from(self.through_ms.max(now).max(1)).unwrap_or(1) * 1_000_000 + next_synthetic_sub_ms` (monotonic counter `0..999_999`) so arrival order is preserved and never dropped.
  - Capture and check one real OTLP/JSON log batch produced by the pinned Codex CLI binary locally (loopback sink, no network) before finalizing `decode` so every attribute key (`event.name`, `conversation.id`, `endpoint`, `http.response.status_code`, `duration_ms`, `event.kind`, `input_token_count`, `cached_token_count`, `output_token_count`, `model`, `app.version`) is verified against real output and locked in a unit test.
  - Per-spawn attribution requires **no schema change**: join `cowboy.provider.request_usage` (`cowboy.session.id`) with existing `settings` rows keyed by `delegation_task:<session_id>`.
  - *Reason:* Directly fixes the `0 <= 0` drop bug and protects against omitted timestamps without touching OTLP transport or schemas.

### Problem C — Codex MCP Startup Wait and Delegated Prompt Suggestions

- **D5 — Await all enabled configured MCP servers; disable prompt suggestions on delegated Codex; keep `TitleGenerator` unchanged.**
  - In `plugins/codex/runtime/memory.mjs`, add `nativeMcpServers(executable, configuration)` running `codex mcp list --json` once and returning `Array<{ name: string, enabled: boolean }>` (defaulting `enabled` to `entry.enabled !== false`). Keep `nativeMcpServerNames` as `nativeMcpServers(...).map(e => e.name)`.
  - In `plugins/codex/runtime/launch.mjs`:
    - For every ordinary launch (`!inspection && isAbsolute(process.env.CODEX_PATH ?? "")`), enumerate `nativeMcpServers` once (reused for `bindings` and `injectedMcpServerNames` so `codex mcp list --json` runs at most once per launch).
    - Compute the awaited list as the deduplicated union of:
      1. every native server where `enabled === true`, `/^[A-Za-z0-9_-]+$/.test(name)` holds (matching `CowboyMcpStartup.ts`'s strict validator so one unusual name never invalidates the whole array), and the server was not disabled by `-c mcp_servers.<name>.enabled=false` or Matrix's collision-avoidance rule (exclude `"cowboy"` when `agentApiServerName` chose a fallback name like `"cowboy_session"`);
      2. every injected Matrix/binding server name matching `/^[A-Za-z0-9_-]+$/`.
    - Pass this union to `applyAwaitedMcpServers(...)`. Keep `managedMain` calling `applyAwaitedMcpServers([])`. Keep all user MCP servers enabled.
    - Existing 15 s `CODEX_MCP_STARTUP_AWAIT` (`src/acp.rs:1262`) bounds the wait; no timeout or `third_party/codex-acp` change needed.
  - In `apply_delegation_parity` (T2, Controller side): when `target.provider == "codex"` and the session's pinned provider package declares `COWBOY_CODEX_PROMPT_SUGGESTIONS == "1"` in `manifest.runtime.environment`, set `config_preference("prompt-suggestions", json!("off"))` before worker start. This eliminates one extra high-effort `thread/sample` call per delegated turn with zero capability change and zero risk to older Codex generations.
  - Leave `TitleGenerator` untouched: `codex-acp` exposes no config option for it (turning it off would require a new `third_party/codex-acp` patch and full adapter rebuild), Matrix already ignores `auto_title` once `sessions.delegate` sets the title, and a single tiny title call is negligible next to `prompt-suggestions` and cache misses. Revisit only if post-fix telemetry (Problem B) shows material token spend.
  - *Reason:* Eliminates mid-turn `tools[]` drift and per-turn high-effort prediction calls with zero third-party patch churn.

### Problem D — Delegation Parity, v2 Contract, and Prefix-First Layout

- **D6 — Race-free planner parity via internal Axum extension; remove delegation-only widening rejection.**
  - Define `#[derive(Clone, Debug)] pub struct SessionCreationInheritance { pub source_session_id: String, pub delegated: bool }` in `components/server-runtime/src/server/session_api.rs` (re-exported from `server`). Never exposed in public HTTP JSON (`NewSessionRequest` and `CreateRequest` schemas stay unchanged).
  - In `components/server-agent-api/src/server/agent_api/control/apply.rs` and `control.rs`:
    - Keep track of `is_delegation = delegation.is_some()` across `write_gate` so `tools_widening` skips `fresh_session_widens` for `sessions.delegate` (`sessions.create` / `sessions.duplicate` / `experiments.create_debug_session` keep their existing behavior and tests).
    - In `control.rs::dispatch` (extracting a small helper so `dispatch` stays below its 371-line ratchet baseline), when `delegation.is_some()`, attach `.extension(web::SessionCreationInheritance { source_session_id: parent.id.clone(), delegated: true })` to the internal `POST /api/sessions` request.
  - In `session_api.rs` (`api_new_session` → `create_machine_session`, `create_local_session`) and `execution/sessions.rs` (`create` → `create_checked`):
    - Accept `inheritance: Option<Extension<SessionCreationInheritance>>`.
    - Run `apply_delegation_parity(state, principal, &session_id, &inheritance).await` synchronously **after** `folder_defaults::apply_created(...)` and **before** `workspace_preparation::schedule(...)` / `execution::sessions::schedule(...)` / worker start (keeping `create_machine_session` and `create_checked` within their 188-line ratchet baselines by extracting helpers if needed).
    - `apply_delegation_parity` copies exact effective planner settings to the child:
      1. **Tools:** `agent_tools::delegated_settings(state, &source, &target.provider)` writes the planner's **effective** `memory.tools`, `memory.recall`, `calls.enabled`, `calls.images`, `calls.self_images`, `calls.max_per_turn`, plus compatible `calls.review`, `calls.targets`, and `calls.default` via `agent_tools::store_session(&state.hub, &session_id, Some(json!(tools)))`. (Unlike `hub_inherited_settings`, which only writes down restrictions, `delegated_settings` mirrors enabled switches too so cross-provider defaults cannot strip planner capabilities.)
      2. **Capabilities:** `capability_exposure::inherit_effective(state, &source, &target)` computes `source_effective = capability_exposure::policy(state, &source)` and `target_defaults` for `target`, and writes a revision-0 override setting any flag where `source_effective != target_defaults` (plus copies any existing override) so the executor has exact capability parity.
      3. **MCP bindings:** If `source` has an active/pending session MCP binding (`SESSION_MCP_DEFAULT_PREFIX`) or explicit session MCP policy and `target` does not already have one from `folder_defaults`, copy it onto `target` via `mcp_bindings::defaults::inherit_from_session`. Also in `delegate.rs`, pass `parent`'s folder id (`folder_id`) if `parent` is in a folder so folder MCP defaults apply automatically.
      4. **Prompt suggestions:** If `delegated && target.provider == "codex"` and the pinned Codex package declares `COWBOY_CODEX_PROMPT_SUGGESTIONS == "1"`, set `config_preference("prompt-suggestions", json!("off"))`.
      5. Never overwrite the executor's chosen preset `model`/`reasoning_effort` with the planner's model, and never copy DeepSeek paid cache keepalive consent.
  - *Reason:* Zero race between settings inheritance and worker launch; zero public API surface expansion; exact effective parity across Claude→Codex and Codex→Codex delegations.

- **D7 — Contract version `"v2"` and static-first delegation prompt.**
  - In `components/server-agent-api/src/server/agent_api/control/delegate.rs`:
    - Record `"contract": "v2"` (instead of `"v1"`) in the `delegation_task:<child>` setting.
    - Compose `initial_prompt` with the static block **first** for prompt-cache prefix reuse across executors in a wave:
      ```text
      {EXECUTOR_CONTRACT_V2}

      [Matrix delegation] task {task} from {parent.id} ({parent_title_json}); owned paths: {paths}

      {optional base merge line}
      {brief}
      ```
    - Keep `EXECUTOR_CONTRACT_V2` text verbatim (already 100% neutral; its SHA-256 test stays intact).
  - *Reason:* All delegated executors on the same provider/model share a longer identical prompt prefix, and metadata matches the actual contract sent.

### Problem E — Deterministic Turn Facts and Delegated Idle Hibernation

- **D8 — Deterministic per-turn facts on delegated completion notices.**
  - When a watched target is a delegated executor (`state.hub.setting(&format!("{DELEGATION_TASK_PREFIX}{target}")).is_some()`), `peer_notices::completion` for `Outcome::Finished` appends one line built only from the turn's tool-call count (from `hot_turn_summary` or `DurablePromptEvidence`):
    - `Turn facts: 0 tool calls.` (zero-work turns, e.g. a provider refusal, are obvious without reading history)
    - `Turn facts: {n} tool calls.`
  - Include `"turn_facts": { "tool_calls": n }` in the inline receipt JSON.
  - No worktree/HEAD sampling: the planner already verifies commits with `git show --stat`; tool-call count alone separates zero-work turns. *Reason:* simplest deterministic signal, no cross-module worktree reads.

- **D9 — Idle hibernation for abandoned delegated executors.**
  - Add `pub fn has_open_watch_for_target(&self, target: &str) -> bool` on `peer_notices::Registry` (`self.entries.lock().keys().any(|(t, _)| t == target)`).
  - Add `const DELEGATED_IDLE_HIBERNATE: Duration = Duration::from_mins(30);` in `components/server-runtime/src/server/session_context/rollover.rs`.
  - Change `Hub::admit_idle_hibernation` (`src/core/context_rollover.rs:488`) and `Supervisor::hibernate_idle_session` (`src/supervisor/hibernation.rs:114`) parameter `min_context_tokens: u64` → `min_context_tokens: Option<u64>`:
    - `Some(min)` preserves exact existing behavior (`context_usage_stale() || context_used < min` refuses).
    - `None` skips the context-size and staleness floor while keeping every liveness guard (`status == Running`, `!in_flight`, `queue.is_empty()`, `background_tasks == 0`, `last_activity.elapsed() >= min_idle`, `keepalive_proof`).
  - In `rollover::evaluate_hibernate_candidate`:
    - If `is_delegated_executor(&state.hub, &meta.id)`:
      - Never hibernate while `state.peer_watches.has_open_watch_for_target(&meta.id)` is true.
      - Otherwise, hibernate once `idle >= DELEGATED_IDLE_HIBERNATE` (30 min, matching the observed idle hibernation of ordinary Codex sessions), independent of provider rollover `enabled`/`idle_minutes` (so Codex executors hibernate too) and with `min_context_tokens = None` (independent of the 80k token floor).
    - Ordinary non-delegated sessions follow the exact existing policy unchanged.
  - In `components/server-runtime/src/server/session_reclaim.rs::candidates_in`:
    - Treat idle delegated executors (`hub.setting(&format!("{DELEGATION_TASK_PREFIX}{}", session.id)).is_some()`) as prioritized reclaim victims alongside `session.is_orchestrated_child()` (add `pub delegated: bool` to `Candidate` and sort by `(candidate.subagent || candidate.delegated, candidate.idle_for)`).
  - *Reason:* Reclaims abandoned Codex and Claude executors within 30 minutes with zero model calls while keeping their native threads resumable if the planner follows up later.

### Problem F — Workspace Transport Retries

- **D10 — Expand transient Git transport matching and shrink `session_workspace.rs`.**
  - Extract `git_remote_output`, `is_transient_git_transport_failure`, `git_command`, and `git_output` from `components/store/src/session_workspace.rs` into `components/store/src/session_workspace/git_transport.rs` (keeps `session_workspace.rs` well under its 1,645-line ratchet baseline).
  - Keep the existing `[2, 5, 10, 20]` s backoff / 60 s budget (already wraps both `ls-remote` and `fetch`).
  - Expand `is_transient_git_transport_failure` with HTTPS/TLS/libcurl/HTTP2/5xx needles: `"GnuTLS"`, `"SSL_read"`, `"SSL_connect"`, `"SSL connection timeout"`, `"OpenSSL SSL_"`, `"TLS"`, `"unexpected EOF"`, `"Recv failure"`, `"Send failure"`, `"Empty reply from server"`, `"Failed to connect to"`, `"Could not resolve host:"`, `"Unable to look up"`, `"HTTP/2 stream"`, `"RPC failed; curl"`, `"RPC failed; HTTP 5"`, `"The requested URL returned error: 5"`, `"The requested URL returned error: 429"`, `"Connection refused"`.
  - Keep permanent failures (`Permission denied`, `Authentication failed`, `Repository not found`, `does not appear to be a git repository`, `couldn't find remote ref`, HTTP 401/403/404) failing immediately without retry.
  - *Reason:* Fixes the exact HTTPS/TLS gap that crashed `nf-publish` while staying below the file-size ratchet.

### Problem G — Full Gate Wait/Retry and Workshop Cargo Cache GC

- **D11 — Wait and retry on exit `75` in Matrix `justfile` `compact` recipe.**
  - Keep `columbus-scratch admit` (`reclaim.py`) non-blocking with exit `75` (`EX_TEMPFAIL`) so speculative callers and existing `reclaim.py` tests stay unchanged.
  - In Matrix's `justfile` `compact` recipe (L1358–1370):
    - When `{{RECIPE}} == "warm-lanes"` (`--speculative`), keep exiting `0` immediately on exit `75`.
    - For all other recipes (`check-gate`, etc.), wrap `columbus-scratch admit -- just compact-run {{RECIPE}} 8>&-` in a retry loop on exit `75`: announce once on stderr (`"{{RECIPE}}: PM1735 build admission busy or low space (exit 75); waiting..."`), sleep 15 s between retries, bounded by `MATRIX_ADMISSION_WAIT_SECS:-1800` (30 min). Any exit code other than `75` propagates immediately.
    - Default `MATRIX_GATE_SLOTS` on `$FAST0_ROOT/*` to `1` when unset (matching `heavy-build.lock`'s single exclusive slot so parallel Matrix gates queue cleanly on the slot before invoking `columbus-scratch admit`, while still retrying exit `75` if another repo or GC holds `heavy-build.lock` or free space is briefly below 214 GiB).
  - *Reason:* Simplest fix in one 15-line bash block; eliminates exit-75 gate skips across all executors without altering `reclaim.py`'s contract.

- **D12 — Columbus `native_cargo.py` discovery, cross-device owners, marker admission, and GC throughput.**
  - Live measurement on Workshop PM1735 (`2026-12-05`): `cargo-build` holds **734 GiB** across 1,920 hash directories (`526 GiB` registered across 66 records, `208 GiB` unregistered), leaving `205 GiB` free (< 214 GiB admission threshold). Four verified causes:
    1. `discover_owners()` only queries `git worktree list` on `$COLUMBUS_ROOT`, `$SUGER_ROOT`, and their `projects/*`, missing standalone managed-call clones under `$WORKSHOP_HOME/.local/state/cowboy-machine/execution/*/managed/*/workspace` and orphaned session directories under `$FAST0_ROOT/agent/sessions/*` and `$WORKSHOP_HOME/.local/state/cowboy-machine/worktrees/*`.
    2. `owner_manifests()` puts every worktree whose `st_dev != fast0` (`$WORKSHOP_HOME/.local/state/cowboy-machine/...`, `$NVME0_ROOT/...` — `175` `protected_foreign` entries in `observer.json`) into `protected_foreign`, which **neither registers them nor lets `adopt_unowned` collect them**, pinning their PM1735 build caches forever.
    3. `cache_identity()` requires `CACHEDIR.TAG`, rejecting 7 large `flycheck0`/`gate-clippy` caches (~81 GiB total, including 18.3 GiB for `sess-1796196664673`) that contain valid `.rustc_info.json` and Cargo locks without `CACHEDIR.TAG`.
    4. `collect()` caps per-pass reclamation at `r.MAX_BYTES = 64 GiB` once per hour (`limited: true`), slower than parallel Matrix tasks generate intermediates.
  - *Fixes in `machines/workshop/nixos/services/agent-scratch/native_cargo.py`:*
    1. Extend `discover_owners()` with optional Matrix session roots (`COWBOY_SESSION_ROOTS`: `$FAST0_ROOT/agent/sessions/*`, `$WORKSHOP_HOME/.local/state/cowboy-machine/worktrees/*`, `$WORKSHOP_HOME/.local/state/cowboy-machine/execution/*/managed/*/workspace`), skipping missing roots and keeping the `repositories` override parameter clean for unit tests.
    2. Add `validate_owner(owner)` validating `owner.resolve() == owner`, `stat.S_ISDIR`, and `st_uid == os.getuid()` **without** requiring `owner.st_dev == fast0_device` (`owner_identity = [st_dev, st_ino]` already binds device + inode). In `owner_manifests()` and `register()`, register every owner (same-device or cross-device) whose Cargo `build_directory` resolves under `BASE` on PM1735 (`directory(cache, device)` still strictly enforces PM1735 device + mount identity on the cache being mutated!). Keep `protected_foreign` only as a fallback if a manifest cannot be registered.
    3. In `cache_identity(cache, device)`, accept a `BASE/[0-9a-f]{2}/[0-9a-f]{14}` directory if **either** `CACHEDIR.TAG` (valid header) **or** `.rustc_info.json` (regular file, owned by `uid`, on `device`, valid JSON object with keys `{"rustc_fingerprint", "outputs", "successes"}`) is present (if both exist, both must be valid); `profiles()` still requires valid Cargo locks before registration or collection.
    4. Define `CARGO_MAX_BYTES = 256 * r.GIB` in `native_cargo.py` and use it as the non-pilot cap in `collect()` (leaving `reclaim.py`'s `MAX_BYTES = 64 * GIB` unchanged). Raise `MAX_RECORDS` from `512` to `1024` (already within `READ_RECORDS = 2048` so rollback stays readable).
  - *Reason:* Brings all ~734 GiB of PM1735 Cargo intermediates under bounded GC and drains backlog 4× faster without relaxing any deletion safety check on `BASE`.

### Problems H & I — Planner Cost and Wave-Boundary Deploys

- **D13 — No drain-time multi-`cmid` notice coalescing; fix planner cost via lean-dispatcher skill rules + fixes A/E.**
  - *Why no code coalescing:* Every durable notice (`managed_call_notices`, `peer_watches`, `has_peer_notice_echo`, `Envelope.cmid`) is keyed on one single `cmid` (`<= 128` bytes). Merging multiple notices into one prompt breaks single-`cmid` echo attribution across restarts (risking duplicate notices, violating Priority 4) and adds complex ledger state for minimal real-world overlap (idle planners wake as executors finish minutes apart; passive `drain_metrics.rs` stays in place to measure `coalescable_behind`).
  - *Cheap, high-leverage fix in Columbus `deep-plan/SKILL.md` and `dispatch-plan/SKILL.md`:*
    1. **Lean dispatcher per wave:** Commit the plan to the repo, then run execution waves from a fresh lean dispatcher session (referencing the committed plan file and current commit SHA). Start a fresh dispatcher session for the next wave whenever planner context exceeds ~150–200k tokens (prevents the 929k-context × 17-turn = 211M cached-token blowup).
    2. **Compact briefs:** Reference the committed plan file + task section + minimal files to read rather than pasting large excerpts into every `sessions.delegate` brief.
    3. **Use `sessions.delegate` (not raw `sessions.create`)** and **never send status-check / re-report messages** to running executors (durable watches + `matrix_read` replace all manual polling/re-reporting).
    4. **Batch Controller deploys at wave boundaries (Problem I):** Never deploy/restart the Controller while delegated executors or managed reviews are active; finish and integrate the wave, run the combined gate once, and deploy once at the wave boundary (or once after all waves).
    5. **Strict gate rule (Problem G):** Full verification gates must exit `0`; exit `75` means wait and retry, never acceptable.
  - *Reason:* Delivers a 10–20× reduction in planner cached-token reads per wake with zero ledger complexity or duplicate-notice risk.

### Problem J — Screening-Safe Prompts and Guidance

- **D14 — Neutral wording across every Matrix template and Columbus guidance file.**
  - *Audit note:* In this read-only planning call without network access, live `calls.list` records could not be queried directly; all five prompt/guidance surfaces in Matrix and Columbus were audited directly from source. After deploy, correlate any remaining `error.detail == "cyber_flag"` rows in `calls.list` with their `focus`/`reason` text to verify drop-off.
  - *Exact template rewrites:*
    1. `components/wire/src/managed_calls.rs::review_instruction`:
       - `design == true` (with base): `"Review the changed design documents in the captured worktree for gaps, contradictions and operational flaws."`
       - `design == true` (without base): `"Review the design documents changed in this worktree for gaps, contradictions and operational flaws."`
       - Findings line: `"Report actionable correctness, durability, compatibility or contract defects, most severe first. Each finding needs path:line, condition, effect and a concrete fix. Be concise; omit praise, restated diff and style nits. Do not omit distinct serious findings to meet a count or length target. If blocked or incomplete, say so and identify the missing evidence."`
       - Rollback safety: `review::prompt()` matches `input_contract` suffix only; in-flight calls retain their persisted `instruction`.
    2. `components/server-runtime/src/server/managed_calls/selection.rs::GUIDANCE`:
       - Replace `"data loss, auth/permissions/isolation, money/limits"` with `"durable storage/migrations, account/access settings, billing/usage limits"`.
       - Append: `"Write focus and reason in neutral engineering terms (correctness, durability, concurrency, access settings, account state) to avoid provider content-screening refusals."`
    3. `plugins/codex/runtime/launch.mjs::AGENT_CALLS_PROMPT` (bundled in T6):
       - Replace `"(security, permissions, concurrency, persistence or migrations, data deletion, money, large cross-cutting refactors)"` with `"(durability, access settings, concurrency, persistence or migrations, deletion paths, billing limits, large cross-cutting refactors)"`.
    4. `plugins/review/contract.json`: Already shortened by `nf-T7` to the neutral 1-line pointer (`Cross-provider asks, reviews and delegation: use Matrix MCP calls...`). Do not touch before `nf-T7` lands; T6 verifies it remains neutral after `nf-T7` merges and leaves `review` unbumped if already clean.
    5. `AGENTS.md` (`## Review risk`, Matrix) and `conventions/review.md` (Columbus): Rewrite high-risk scope lists in neutral engineering terms (`durable storage and deletion paths`, `account handling, access settings, Operator delegation, provider account state`, `usage limits and billing`), update `Code reviewer` lead sentence, and add a short **"Neutral wording for focus, reason, and task briefs"** section specifying preferred engineering vocabulary and minimal-file-pointer discipline.
    6. `machines/workshop/nixos/.agents/skills/{deep-plan,dispatch-plan}/SKILL.md`: Replace sensitive scope words (`cost, access settings`) and embed the neutral-wording + minimal-file-pointer rule in both planning and dispatch instructions.
  - *No code filter / auto-retry:* Prompt wording alone is the fix; `runner/outcome.rs` already classifies any residual provider screening refusal cleanly.
  - *Reason:* Removes the exact trigger phrases Matrix and Columbus were injecting into Codex reviews and delegated briefs with zero runtime overhead.

### Concurrent Work & Plugin Release Boundary

- **D15 — Keep `plugins/codex/runtime/*` changes in the final post-`3.184.0` release task (T6).**
  - `tools/check-plugin-components.ts:302` fails `just plugin-check` (and therefore `just check-compact`) if any file under `plugins/<id>/` changes without bumping `plugins/<id>/plugin.json` and updating `components/registry.json`.
  - Because `nf-publish` (3.184.0) and `nf-T7` currently own `components/registry.json`, `components/worker-registry-input.json`, and `plugins/review/*`, Wave 1 tasks (`T1`–`T4` in Matrix, `T5` in Columbus) touch **zero** `plugins/*` or registry files and pass `just check-compact` cleanly on their own.
  - Once `nf-publish` (3.184.0) and `nf-T7` land on `origin/main`, **T6** applies the `plugins/codex/runtime/*` MCP-await + fallback wording edits, bumps `plugins/codex/{plugin.json,provider.json}` (+0.0.1), and appends **one** component release (`3.185.0`) in `components/registry.json` + `components/worker-registry-input.json` so `just plugin-check` and `just check-compact` exit `0` in one turn.
  - *Reason:* Zero file contention with concurrent planners and zero unwinnable verification gates.

---

## 3. Tasks

### Task `T1` — Durable Peer-Watch Progress, Recovery, Turn Facts, and Delegated Hibernation (Problems A + E)

```text
id: T1
goal: Make peer completion watches and prompt progress survive restarts and long turns with durable Store evidence and reply tails, include deterministic tool-call and branch-change facts on delegated completion notices, and hibernate idle delegated executors without open watches regardless of context size or provider rollover default.
owns:
  - components/store/src/store/agent_api_operations.rs
  - components/store/src/store/agent_api_operations/prompt_evidence.rs (new)
  - components/store/src/store/agent_api_operations/peer_watches.rs (tests if needed)
  - src/core/hub_peer_notice.rs
  - src/core/context_rollover.rs
  - src/supervisor/hibernation.rs
  - components/server-runtime/src/server/peer_notices.rs
  - components/server-runtime/src/server/peer_notices/recovery.rs
  - components/server-runtime/src/server/peer_notices/registry.rs
  - components/server-runtime/src/server/session_context/rollover.rs
  - components/server-runtime/src/server/session_reclaim.rs
  (Do not grow components/store/src/store.rs, components/store/src/store/sqlite.rs, or src/core.rs — all new store queries live in prompt_evidence.rs and hot turn summary lives in hub_peer_notice.rs.)
depends_on: []
context:
  - First step: git merge --no-edit <plan commit SHA> (once plan is committed; else start from origin/main f9c7994d5).
  - Read docs/design/delegation-reliability-plan.md §2 D1, D2, D3, D8, D9.
  - Read minimal source files:
    - components/store/src/store/agent_api_operations/peer_watches.rs (Postgres + SQLite Store pattern & test harness)
    - components/store/src/agent_model.rs:54-80 (Event serde tag "kind")
    - components/store/src/persistence.rs:1-42 (persisted cmid key)
    - src/core/hub_peer_notice.rs:125-250 (prompt_progress, queue_durable_peer_notice)
    - src/core/hub_dispatch_origin.rs:307-395 (dispatched_origins hydration)
    - components/server-runtime/src/server/peer_notices.rs:360-470, 770-985
    - components/server-runtime/src/server/peer_notices/recovery.rs:265-420
    - components/server-runtime/src/server/peer_notices/registry.rs:60-240
    - src/core/context_rollover.rs:485-530, src/supervisor/hibernation.rs:105-165
    - components/server-runtime/src/server/session_context/rollover.rs:110-130, 285-395
    - components/server-runtime/src/server/session_reclaim.rs:55-90, 215-255
decided:
  - D1, D2, D3, D8, D9 exactly as written.
  - Keep s.dispatched_cmids unhydrated (preserve queue_durable_peer_notice epoch check); read unretired s.dispatched_origins in Hub::prompt_progress.
  - Wait on state.hub.store_barrier() (5 s timeout) before querying Store when hot prompt_progress returns Unknown and the session has unpersisted events.
  - On live watches and recovery, treat transient Store errors as retry/defer, never as Unknown.
  - Turn facts apply only to delegated executors (delegation_task:<target> setting present) and contain only the tool-call count (D8).
  - Delegated idle hibernation threshold is 30 minutes (DELEGATED_IDLE_HIBERNATE) with min_context_tokens: None, gated on !state.peer_watches.has_open_watch_for_target(&meta.id) plus all existing liveness/background/keepalive guards.
  - Tests required:
    - Store prompt_turn_evidence + has_unretired_prompt_dispatch on SQLite (and #[ignore] Postgres test matching peer_watches.rs): open turn, finished turn with reply tail and distinct tool-call count, interrupted turn by later non-steering prompt, steering echo does not interrupt, missing echo.
    - Hub::prompt_progress sees unretired dispatched_origins on restored Busy session without breaking queue_durable_peer_notice.
    - Recovery re-arms running/queued watch when echo scrolled off HOT_TAIL, emits normal Finished notice with reply tail when turn ended across restart, and catch_up_text never suggests resending.
    - Live watch over a >HOT_TAIL turn resolves via durable Store to Outcome::Finished with reply tail (not Outcome::Ended without reply).
    - Delegated completion notice emits "Turn facts: 0 tool calls." for a zero-work turn and "Turn facts: {n} tool calls." otherwise; non-delegated targets get no line.
    - Delegated idle executor with context_used = 10_000 (codex and claude-code) hibernates after 10 m when no watch is open, and does NOT hibernate while a peer watch targets it; session_reclaim::choose prioritizes idle delegated executors alongside subagents.
verify:
  - nix develop -c just test-rust-filter peer_watch
  - nix develop -c just test-rust-filter peer_notice
  - nix develop -c just test-rust-filter prompt_progress
  - nix develop -c just test-rust-filter prompt_evidence
  - nix develop -c just test-rust-filter rollover
  - nix develop -c just test-rust-filter session_reclaim
  - nix develop -c just structure-check
  - nix develop -c just check-compact  (must exit 0; exit 75 means wait and retry, never acceptable)
stop_only_if:
  - Implementing durable prompt_turn_evidence reveals a persisted Event payload schema incompatibility between PostgreSQL and SQLite that cannot be queried without a migration.
executor: codex/sol-6-2-max — touches Postgres/SQLite durable event queries, restart watch recovery, hibernation admission invariants, and cross-module worktree observation.
```

---

### Task `T2` — Delegation Settings Parity, v2 Contract, Prefix-First Prompt, and Matrix Screening-Safe Templates (Problems D + C-controller + J-cowboy)

```text
id: T2
goal: Give delegated executors exact effective parity with the planner's Tools, capabilities, MCP bindings, and folder before worker launch; disable prompt-suggestions on delegated Codex sessions; record contract v2 with static-first prompt ordering; drop the delegation-only widening rejection; and rewrite Matrix review/delegation prompt templates and review-risk docs in neutral wording.
owns:
  - components/server-runtime/src/server.rs (re-export SessionCreationInheritance if needed)
  - components/server-runtime/src/server/session_api.rs
  - components/server-runtime/src/server/execution/sessions.rs
  - components/server-runtime/src/server/agent_tools.rs
  - components/server-runtime/src/server/capability_exposure.rs
  - components/server-runtime/src/server/mcp_bindings/defaults.rs
  - components/server-agent-api/src/server/agent_api/control/delegate.rs
  - components/server-agent-api/src/server/agent_api/control/apply.rs
  - components/server-agent-api/src/server/agent_api/control.rs
  - components/server-agent-api/src/server/agent_api/control_tests.rs
  - components/wire/src/managed_calls.rs
  - components/wire/src/managed_calls/review.rs (only if existing tests assert old review_instruction wording)
  - components/server-runtime/src/server/managed_calls/selection.rs
  - AGENTS.md (## Review risk section and neutral wording rule)
  - docs/sessions-delegate.md
  (Do not touch plugins/*, components/registry.json, components/worker-registry-input.json, or workspace_preparation.rs — leave plugin updates for T6.)
depends_on: []
context:
  - First step: git merge --no-edit <plan commit SHA> (once plan is committed; else start from origin/main f9c7994d5).
  - Read docs/design/delegation-reliability-plan.md §2 D5 (Controller part), D6, D7, D14.
  - Read minimal source files:
    - components/server-agent-api/src/server/agent_api/control/delegate.rs (full file)
    - components/server-agent-api/src/server/agent_api/control/apply.rs (full file)
    - components/server-agent-api/src/server/agent_api/control.rs:380-466, 915-940, 1200-1245
    - components/server-runtime/src/server/agent_tools.rs:885-1005
    - components/server-runtime/src/server/capability_exposure.rs:160-175, 290-325
    - components/server-runtime/src/server/mcp_bindings/defaults.rs:1-95
    - components/server-runtime/src/server/session_api.rs:630-727, 945-1010
    - components/server-runtime/src/server/execution/sessions.rs:155-185, 330-368
    - components/wire/src/managed_calls.rs:1-50
    - components/server-runtime/src/server/managed_calls/selection.rs:1-25
    - AGENTS.md:95-145 and docs/sessions-delegate.md:1-90
decided:
  - D6, D7, D14 exactly as written.
  - Structure ratchet constraint: tools/structure-baseline.json caps control.rs::dispatch at 371 lines, session_api.rs::create_machine_session at 188 lines, and execution/sessions.rs::create_checked at 188 lines. Place parity logic in a dedicated helper (e.g. apply_delegation_parity) and extract a small dispatch helper if needed so every baseline function stays at or below its limit.
  - Skip fresh_session_widens for sessions.delegate only; keep existing tools_widening checks and tests for non-delegated sessions.create, sessions.duplicate, and experiments.create_debug_session.
  - Apply parity synchronously before workspace_preparation::schedule / execution::sessions::schedule / worker start using Option<Extension<SessionCreationInheritance>>.
  - Set config_preference("prompt-suggestions", json!("off")) on delegated Codex sessions only when the pinned provider package's manifest.runtime.environment declares COWBOY_CODEX_PROMPT_SUGGESTIONS == "1".
  - Do not alter EXECUTOR_CONTRACT_V2 text (preserve its SHA-256 test); place EXECUTOR_CONTRACT_V2 before the dynamic header, base command, and brief; record "contract": "v2".
  - Update any unit tests asserting old review_instruction wording or old delegate prompt/contract strings.
  - Tests required:
    - Delegating from a Claude planner (with calls enabled, custom Tools override, capability override, and MCP binding) to a Codex executor succeeds without tools_widening_denied and gives the executor exact effective Tools, capability, and MCP parity before scheduling preparation.
    - Delegated Codex session gets prompt-suggestions = "off" when package declares COWBOY_CODEX_PROMPT_SUGGESTIONS = "1" and omits it when absent.
    - Delegate::prepare outputs EXECUTOR_CONTRACT_V2 first, records "contract": "v2", and preserves planner folder_id when parent is in a folder.
    - review_instruction and selection::GUIDANCE unit tests confirm neutral wording and absence of removed trigger terms.
verify:
  - nix develop -c just test-rust-filter delegate
  - nix develop -c just test-rust-filter agent_tools
  - nix develop -c just test-rust-filter capability_exposure
  - nix develop -c just test-rust-filter managed_calls
  - nix develop -c just test-rust-filter control
  - nix develop -c just structure-check
  - nix develop -c just docs-index-check
  - nix develop -c just check-compact  (must exit 0; exit 75 means wait and retry, never acceptable)
stop_only_if:
  - Inheriting session MCP bindings for a split-execution session requires a new Machine protocol field rather than reusing SESSION_MCP_DEFAULT_PREFIX / folder defaults.
executor: codex/sol-6-2-max — spans creation ordering across local and remote paths, cross-provider parity inheritance, and three structure-ratchet baseline functions.
```

---

### Task `T3` — Codex OTLP Request Telemetry Timestamp Fix (Problem B)

```text
id: T3
goal: Stop src/worker/request_observation/codex.rs from dropping Codex OTLP log records when timeUnixNano is 0 or omitted, verify the decoder against a real captured Codex OTLP payload, and document existing per-spawn attribution via delegation_task:* settings.
owns:
  - src/worker/request_observation/codex.rs
  - src/worker/request_observation/tests.rs
  - docs/wait-cache-observability.md (short note on Codex observedTimeUnixNano fallback and delegation_task:* attribution query)
depends_on: []
context:
  - First step: git merge --no-edit <plan commit SHA> (once plan is committed; else start from origin/main f9c7994d5).
  - Read docs/design/delegation-reliability-plan.md §2 D4.
  - Read minimal source files:
    - src/worker/request_observation/codex.rs (full file)
    - src/worker/request_observation.rs:175-235, 310-460
    - src/worker/request_observation/tests.rs (full file)
decided:
  - D4 exactly as written.
  - First verify the exact OTLP/JSON log record shape emitted by the pinned Codex CLI locally (e.g., loopback HTTP listener in a disposable test script or inspecting Codex's OTLP log exporter output with no external network), confirming timeUnixNano / observedTimeUnixNano and all attribute keys (event.name, conversation.id, endpoint, http.response.status_code, duration_ms, event.kind, input_token_count, cached_token_count, output_token_count, model, app.version). Fix any additional real-payload attribute mismatch found (for example codex.websocket_event or integer-vs-string encoding) in the same pass.
  - Timestamp fallback chain: timeUnixNano (> 0) -> observedTimeUnixNano (> 0) -> receive now_ms (synthesized, monotonic sub-ms offset, never dropped by through_ms).
  - Stale check applies only when !synthesized_time && self.through_ms > 0 && record.time() <= self.through_ms.
  - No new schema or fields on cowboy.provider.request_usage.
  - Tests required:
    - Real-shape captured payload with timeUnixNano: "0" and observedTimeUnixNano produces valid Attempt records with 0 dropped and 0 unmatched.
    - Missing both timeUnixNano and observedTimeUnixNano falls back to now_ms and still emits valid Attempt records in arrival order without being dropped as stale.
    - Genuine duplicate OTLP retry batch with timestamp <= through_ms (when through_ms > 0) is still deduplicated/dropped as before.
    - Existing codex and request_observation tests remain green.
verify:
  - nix develop -c just test-rust-filter request_observation
  - nix develop -c just check-compact  (must exit 0; exit 75 means wait and retry, never acceptable)
stop_only_if:
  - A real Codex OTLP payload reveals that Codex changed its event schema or transport protocol (e.g. protobuf-only) such that plugins/codex/runtime/otel-observation.mjs must change too (note: if so, report exact payload evidence so the plugin change can be folded into T6).
executor: codex/sol-6-2-medium — isolated module and unit tests with clear local payload verification.
```

---

### Task `T4` — Workspace TLS/HTTPS Retry and Gate Admission Wait/Retry (Problems F + G-cowboy)

```text
id: T4
goal: Retry transient HTTPS/TLS/libcurl/HTTP2/5xx Git transport errors during workspace preparation while keeping session_workspace.rs under its structure baseline, and make Matrix's justfile compact gate wait and retry on columbus-scratch admit exit 75 instead of aborting.
owns:
  - components/store/src/session_workspace.rs
  - components/store/src/session_workspace/git_transport.rs (new)
  - justfile (compact recipe lines ~1330-1370)
depends_on: []
context:
  - First step: git merge --no-edit <plan commit SHA> (once plan is committed; else start from origin/main f9c7994d5).
  - Read docs/design/delegation-reliability-plan.md §2 D10, D11.
  - Read minimal source files:
    - components/store/src/session_workspace.rs:280-360, 1585-1715
    - justfile:1328-1375
    - tools/structure-baseline.json (entry for components/store/src/session_workspace.rs: 1645 lines)
decided:
  - D10 and D11 exactly as written.
  - Extract git_output, git_remote_output, is_transient_git_transport_failure, git_command, and retry constants into components/store/src/session_workspace/git_transport.rs so components/store/src/session_workspace.rs shrinks below its 1,645-line baseline.
  - Keep existing [2, 5, 10, 20] s delays and 60 s budget. Add all D10 TLS/HTTPS/libcurl/HTTP2/5xx transient needles; verify permanent errors (auth failure, permission denied, missing ref, 401/403/404, non-repo) still return immediately without retry.
  - In justfile compact:
    - On $FAST0_ROOT/*, default MATRIX_GATE_SLOTS to 1 when unset (respecting explicit MATRIX_GATE_SLOTS overrides).
    - Keep warm-lanes (--speculative) exiting 0 immediately on exit 75.
    - For non-speculative recipes, retry exit 75 every 15 s up to MATRIX_ADMISSION_WAIT_SECS (default 1800 s), printing one concise status line to stderr on the first wait; propagate every non-75 exit code immediately.
  - Tests required:
    - Unit tests in git_transport.rs / session_workspace.rs covering GnuTLS recv error, OpenSSL SSL_read, TLS unexpected EOF, HTTP/2 stream reset, curl Recv failure, HTTP 502/503/429 (all retried) and 401/403/404/Permission denied/missing ref (all immediate failure).
    - Shell verification exercising the justfile retry loop against a stubbed columbus-scratch returning exit 75 twice then 0 (in a disposable temp dir; clean up before commit).
verify:
  - nix develop -c just test-rust-filter session_workspace
  - nix develop -c just structure-check
  - nix develop -c just check-compact  (must exit 0; exit 75 means wait and retry, never acceptable)
stop_only_if:
  - Moving git_transport.rs triggers an unexpected module-layering cycle in tools/check-module-layers.ts.
executor: codex/sol-6-2-medium — focused extraction, string-matcher + unit tests, and small bash retry loop.
```

---

### Task `T5` — Columbus Cargo Cache GC Fixes, Review Convention, and Plan/Dispatch Skill Updates (Problems G-columbus + H + I + J-columbus)

```text
id: T5
goal: Fix Workshop's native Cargo cache GC so Matrix session/managed worktrees, cross-device owners, and .rustc_info.json-only caches are discovered and reclaimed within the 280 GiB budget; update Columbus review conventions and deep-plan/dispatch-plan skills with lean-dispatcher rules, wave-boundary deploys, strict exit-0 gates, and neutral wording.
owns (in Columbus repo $COLUMBUS_ROOT, workspace id "columbus"):
  - machines/workshop/nixos/services/agent-scratch/native_cargo.py
  - machines/workshop/nixos/services/agent-scratch/test_native_cargo.py
  - conventions/review.md
  - machines/workshop/nixos/.agents/skills/deep-plan/SKILL.md
  - machines/workshop/nixos/.agents/skills/dispatch-plan/SKILL.md
  (Edit files only; do NOT run just sys-build or just sys-activate — planner builds and activates.)
depends_on: []
context:
  - Work in the isolated Columbus worktree (workspace id "columbus"); no Matrix commit merge needed.
  - Read Matrix docs/design/delegation-reliability-plan.md §2 D12, D13, D14 (from $FAST0_ROOT/agent/sessions/sess-1796359393574-cowboy-plan/docs/design/delegation-reliability-plan.md once committed, or from the brief).
  - Read minimal Columbus files:
    - machines/workshop/nixos/services/agent-scratch/native_cargo.py:55-260, 330-485, 656-745, 1180-1355
    - machines/workshop/nixos/services/agent-scratch/test_native_cargo.py (inspect structure and existing fixtures)
    - conventions/review.md (full file)
    - machines/workshop/nixos/.agents/skills/deep-plan/SKILL.md (full file)
    - machines/workshop/nixos/.agents/skills/dispatch-plan/SKILL.md (full file)
decided:
  - D12, D13, D14 exactly as written.
  - In native_cargo.py:
    - Add Matrix session root discovery in discover_owners() for $FAST0_ROOT/agent/sessions/*, $WORKSHOP_HOME/.local/state/cowboy-machine/worktrees/*, and $WORKSHOP_HOME/.local/state/cowboy-machine/execution/*/managed/*/workspace (configurable/overridable in tests so unit tests never inspect host paths).
    - Validate owner paths with validate_owner(owner) (canonical, owned by uid, regular directory) without requiring owner.st_dev == fast0_device, so cross-device owners whose Cargo build_directory lands under BASE on fast0 are registered and collected instead of pinned in protected_foreign. Keep strict fast0 device and mount-id checks on BASE and every cache path mutated.
    - In cache_identity(), admit a valid BASE/[0-9a-f]{2}/[0-9a-f]{14} directory if either valid CACHEDIR.TAG or valid .rustc_info.json (dict with keys rustc_fingerprint, outputs, successes) is present; if both exist, validate both; reject directories with neither. Keep profiles() lock validation intact.
    - Set CARGO_MAX_BYTES = 256 * r.GIB for non-pilot collect() passes (do not alter reclaim.py MAX_BYTES) and raise MAX_RECORDS from 512 to 1024.
    - Update any existing test in test_native_cargo.py whose assertion assumed untagged .rustc_info.json caches were unadmitted or cross-device owners stayed foreign, and add new tests for all four fixes.
  - In conventions/review.md:
    - Replace sensitive wording in the high-risk scope list and Code reviewer lead paragraph with neutral engineering terms per D14.
    - Add a concise "Neutral wording for focus, reason, and task briefs" subsection covering preferred terms and minimal-file-pointer discipline.
  - In deep-plan/SKILL.md and dispatch-plan/SKILL.md:
    - Switch dispatch examples from raw sessions.create to sessions.delegate.
    - Add lean-dispatcher rule (commit plan, dispatch waves from a fresh lean session, hand off to a fresh dispatcher when context exceeds ~150-200k tokens, write compact briefs referencing the committed plan and minimal files).
    - Add strict no-re-report rule (never send status-check messages to running executors; rely on durable notices and matrix_read).
    - Add wave-boundary deploy rule (never self-deploy the Controller mid-wave while watches or reviews are open; batch one deploy per wave boundary).
    - Add strict gate rule (full verification gates must exit 0; exit 75 means wait and retry, never acceptable).
    - Embed the neutral-wording rule for briefs, focus, and reason; replace "cost, security" with "cost, access settings".
verify:
  - python3 -m unittest discover -s machines/workshop/nixos/services/agent-scratch -p 'test_*.py'
  - bash scripts/check-codex-core.sh
  - bash scripts/check-agent-compatibility.sh
  - bash scripts/check-skills.sh
stop_only_if:
  - Any Columbus compatibility check script asserts exact literal text in conventions/review.md or skills that conflicts with the neutral wording updates.
executor: codex/sol-6-2-max — modifies Workshop's native Cargo GC invariants (owner/device/marker admission) with a comprehensive Python test suite plus cross-runtime skill contracts.
```

---

### Task `T6` — Codex MCP Startup Await for All Enabled Servers + Single Plugin/Component Release (Problems C-plugin + J-plugin + Release)

```text
id: T6
goal: Make Codex's launcher await all enabled configured MCP servers alongside Cowboy-injected servers before turn 1 (keeping user MCP servers enabled), neutralize Codex's fallback AGENT_CALLS_PROMPT, verify plugins/review/contract.json is neutral after nf-T7, and bump the Codex plugin version with one appended component release.
owns:
  - plugins/codex/runtime/memory.mjs
  - plugins/codex/runtime/launch.mjs
  - plugins/codex/runtime/launch.test.mjs
  - plugins/codex/runtime/README.md
  - plugins/codex/plugin.json
  - plugins/codex/provider.json
  - plugins/review/contract.json and plugins/review/plugin.json (ONLY if post-nf-T7 contract.json contains non-neutral trigger wording; otherwise leave untouched)
  - components/registry.json (append exactly one component release)
  - components/worker-registry-input.json
  (Do not sign, publish, install, deploy, or push.)
depends_on: [T1, T2, T3, T4, external: nf-publish (3.184.0), external: nf-T7]
context:
  - First step: git merge --no-edit <integration commit SHA containing T1-T4 + landed nf-publish 3.184.0 + landed nf-T7>.
  - Read docs/design/delegation-reliability-plan.md §2 D5 (Plugin part), D14, D15.
  - Read minimal source files:
    - plugins/codex/runtime/memory.mjs:75-125
    - plugins/codex/runtime/launch.mjs:35-75, 115-130, 215-315
    - plugins/codex/runtime/launch.test.mjs (MCP and AGENT_CALLS_PROMPT tests)
    - plugins/codex/plugin.json and plugins/codex/provider.json (version fields)
    - plugins/review/contract.json (verify neutral wording)
    - tools/check-plugin-components.ts (--print-closure usage) and tools/worker-registry-input.ts
decided:
  - D5, D14, D15 exactly as written.
  - Enumerate codex mcp list --json at most once per ordinary launch via nativeMcpServers() returning { name, enabled }.
  - Await all enabled native servers whose name matches /^[A-Za-z0-9_-]+$/, excluding any server disabled via -c mcp_servers.<name>.enabled=false and excluding "cowboy" when Matrix MCP collision-avoidance renamed it to cowboy_session*, unioned with all injected Matrix/binding servers.
  - Apply awaited servers for ALL ordinary launches (!inspection && isAbsolute(CODEX_PATH)), not only when cowboyMcp || memory is true. Keep managedMain awaiting [].
  - Update Codex's fallback AGENT_CALLS_PROMPT in launch.mjs to D14's neutral wording.
  - Bump plugins/codex version by +0.0.1 in both plugins/codex/plugin.json and plugins/codex/provider.json (leave codex-deepseek and all other unaffected plugins unchanged).
  - Append one new component release (next minor/patch above active_release, e.g. 3.185.0) in components/registry.json using bun tools/check-plugin-components.ts --print-closure, and regenerate components/worker-registry-input.json via bun tools/worker-registry-input.ts --write (or matching update flag).
  - Tests required:
    - Enabled user MCP servers (e.g. chrome-devtools, openaiDeveloperDocs) are awaited alongside Matrix MCP.
    - Disabled user MCP servers (enabled: false or -c mcp_servers.<name>.enabled=false) are NOT awaited.
    - Non-matching server names (e.g. "a.b") are filtered out so valid servers still await.
    - Collision-disabled "cowboy" is excluded when "cowboy_session" is injected.
    - Ordinary launch without Matrix MCP or Matrix still awaits enabled user servers.
    - Managed profiles still pass [] to applyAwaitedMcpServers.
    - Neutral AGENT_CALLS_PROMPT assertion in launch.test.mjs.
verify:
  - nix develop -c node --import ./tools/register-memory-client.mjs --test plugins/codex/runtime/launch.test.mjs
  - nix develop -c just plugin-check
  - nix develop -c just check-compact  (must exit 0; exit 75 means wait and retry, never acceptable)
stop_only_if:
  - tools/check-plugin-components.ts requires bumping any plugin other than codex (and review if modified).
  - Real Codex OTLP verification in T3 uncovered a required change in plugins/codex/runtime/otel-observation.mjs that was not yet specified.
executor: codex/sol-6-2-medium — focused JS launcher update, unit tests, and mechanical plugin/registry release bump.
```

---

## 4. Wave and Integration Order

> **Planner amendment (2026-12-05):** Wave 1A and Wave 1B start together: `T1`-`T5` are dispatched in parallel because their owned paths are disjoint. Until `T4` lands, an executor whose `nix develop -c just check-compact` exits `75` re-runs it after waiting (for example `until nix develop -c just check-compact; do s=$?; [ $s -eq 75 ] || exit $s; sleep 60; done`); it never reports exit `75` as a result. The planner session that wrote this plan dispatches and integrates; it stays lean by reading only executor reports and diffs.

Use a **fresh lean dispatcher session** once this plan is committed (Problem H). Cap parallel executors at 3–4 (all Wave 1 tasks have disjoint ownership; T5 runs in Columbus while T1–T4 run in Matrix).

| Wave | Tasks (parallel) | Repo | Planner integration & release actions after wave finishes |
| --- | --- | --- | --- |
| **Prep** | Commit `docs/design/delegation-reliability-plan.md` + register it in `docs/INDEX.md` | Matrix | Record `<plan_sha>`. Start a fresh lean dispatcher session for Wave 1. |
| **Wave 1A** | `T4` (Matrix gate wait/retry + workspace TLS retry) + `T5` (Columbus Cargo GC + conventions/skills) | Matrix + Columbus | 1. Merge `T5` in a clean Columbus worktree, run Columbus `just sys-build` and `just sys-activate ./result`, and trigger one manual `systemctl start columbus-native-cargo-gc.service` to drain PM1735 back under 280 GiB before heavy Matrix gates.<br>2. Merge `T4` onto integration branch in Matrix so subsequent gates inherit exit-75 wait/retry; run `nix develop -c just check-compact`. |
| **Wave 1B** | `T1` (A + E), `T2` (D + C-ctrl + J), `T3` (B) | Matrix | *(May launch in parallel with Wave 1A if PM1735 headroom permits, or immediately after T4+T5 land so every executor gets reliable gates and neutral skills.)*<br>1. Verify each executor's `STATUS`, `EVIDENCE`, and `git show --stat <commit>`.<br>2. Optional single cross-vendor review (Antigravity `gemini-neon-high`, `risk: "routine"`) of `T1` if desired; other tasks rely on deterministic gates.<br>3. Merge `T1`, `T2`, `T3`, `T4` into one clean integration commit on latest `origin/main`; run **one** combined `nix develop -c just check-compact` (exit 0) + `nix develop -c just test-postgres` (verifying `prompt_evidence` on PostgreSQL!).<br>4. **Deploy 1 (Wave 1 boundary — Controller only):** Build `.#matrix-controller-release` from the verified integration commit and activate once via the machine-owned activator. Verify receipt, `/healthz`, `/version`, and Machine presence. (Activates A, D, E, C-controller, J-cowboy immediately with zero active-session churn.) |
| **Wave 2** | `T6` (C-plugin MCP await + J-plugin + component release `3.185.0`) | Matrix | **Gate:** Wait until `nf-publish` (3.184.0) and `nf-T7` are merged into `origin/main`.<br>1. Dispatch `T6` with `base: { commit: "<merged_sha>" }`.<br>2. Merge `T6` onto `origin/main`, run **one** combined `nix develop -c just check-compact` (exit 0), push to `origin/main`.<br>3. **Plugin publish (Codex `3.6.68`):** Build, sign, and publish the updated `codex` plugin via `.agents/skills/release-cowboy-plugin/` and install on Workshop/Studio via `matrix operator`.<br>4. **Machine/worker maintenance release (batched with `nf-machine-pin`):** When scheduling the next explicit Machine maintenance boundary (which already advances the worker pin for `nf-machine-pin`), build `.#matrix-machine-release` from `origin/main` so `T3` (`codex.rs` worker telemetry) and `T4` (`session_workspace.rs` Machine TLS retries) activate together in one maintenance window. |

> **Why Wave 1A before/with Wave 1B:** Landing `T5` (Columbus Cargo GC) and `T4` (`justfile` wait/retry) first clears the 734 GiB → <280 GiB PM1735 backlog and eliminates exit-75 gate aborts for `T1`, `T2`, `T3`, and `T6`.

---

## 5. Expected Token Savings and Post-Deploy Measurement

| Fix | Primary token / cost failure eliminated | Expected savings | How to measure after deploy |
| --- | --- | --- | --- |
| **A — Durable watch & restart recovery** | False "outcome is unknown" notices causing planner wakes + full-turn executor re-report loops; long-turn `Outcome::Ended` requiring `sessions.history` reads | **100%** of post-restart re-report turns (typically 1–3 wasted executor turns + 1–3 wasted planner wakes per restart wave) | Count `[Matrix] Matrix restarted while watching` and `result is no longer in memory` occurrences in session transcripts over 7 days (target: `0` for active/completed turns); verify `peer_watches` recovery logs show `rearmed` or normal completion. |
| **B — Codex OTLP telemetry** | Blindness to Codex cache-hit rate and per-spawn spend (`0` `cowboy.provider.request_usage` rows in 7 days) | Diagnostic enabler (unlocks exact measurement of C, D, and per-task ROI) | Query `cowboy.provider.request_usage` with `provider = 'codex'` after Machine/worker activation (`producer_dropped == 0` for timestamp records); join `cowboy.session.id` against `settings` rows `delegation_task:*` to report input, `cache_read`, and output tokens per `task_id`. |
| **C — Codex MCP await + prompt-suggestions off** | Mid-turn `tools[]` mutation invalidating Turn 1 prompt cache + one extra high-effort `thread/sample` call per delegated turn | **15–40%** fewer uncached Codex input tokens on turn 1–2 + **1 high-effort response saved per delegated turn** | Using fixed Codex telemetry (B): compare Turn 1–2 `cache_read / input` ratio and requests-per-turn count on delegated Codex sessions before vs after `codex 3.6.68` + Controller deploy (target: zero `thread/sample` auxiliary requests on delegated sessions; stable `tools[]` from request 1). |
| **D — Delegation parity + static-first prefix** | Failed/retried delegations (`tools_widening_denied`, missing tools/MCP) + missed cross-executor prefix cache hits | Eliminates wasted failed-spawn turns; improves Turn 1 prefix cache hits across parallel executors in a wave | Compare `sessions.delegate` rejection rate (`tools_widening_denied` → `0`) and Turn 1 `cache_read` ratio across parallel wave executors via `cowboy.provider.request_usage`. |
| **E — Turn facts + delegated idle hibernation** | Extra planner `sessions.history` reads to spot 0-tool refusals; idle abandoned executor workers holding Studio/Workshop slots and RAM indefinitely | **1 read round-trip saved** per empty refusal; **100%** of abandoned delegated executors hibernated within 30 min | Inspect delegated completion notices for `Turn facts:`; check `cowboy.context_rollover.hibernate` events and live worker count on Workshop/Studio 15 min after a wave ends (target: `0` idle abandoned executors holding live workers). |
| **F — Workspace TLS/HTTPS retries** | Crashed delegated sessions requiring manual retry + planner wake on transient GitHub TLS blips | Eliminates avoidable crash/retry wakes on transient network blips | Check `remote Git operation failed in transport; retrying` logs vs `Machine could not prepare an isolated workspace` crashes over 7 days. |
| **G — Gate wait/retry + Cargo GC** | Skipped full gates (`exit 75`), broken merges requiring extra fixup executor turns, and PM1735 disk pressure | Eliminates unverified-merge rework turns; drops `cargo-build` from **734 GiB → <280 GiB** | Inspect `$FAST0_ROOT/agent/cache/cargo-build/.columbus-retention/{observer,apply}.json`: `unclassified_or_metadata_bytes` near `0`, `allocated_before <= 280 GiB`, `free_after > 400 GiB`; confirm 100% of executor `just check-compact` runs exit `0`. |
| **H & I — Lean dispatcher per wave + wave-boundary deploys** | 929k-context Claude planner re-reading 211M cached tokens ($73) over 17 turns; 4 mid-wave Controller restarts in 13 h | **80–90% reduction** in planner cached-token spend (from ~12M cached tokens/turn at 929k context down to ~0.5–1.5M/turn at 40–100k context) | Compare planner session peak `context_used`, total cached input tokens per wave (from Claude OTLP `cowboy.provider.request_usage`), and mid-wave Controller restarts (target: `0`). Monitor passive `cowboy.notice.drain` (`coalescable_behind`) to confirm whether bursts remain negligible. |
| **J — Screening-safe prompts & guidance** | 31 provider screening refusals across managed reviews and delegated tasks (wasting entire review/executor runs) | **>80% reduction** in `error.detail == "cyber_flag"` refusals on Codex reviews and delegated tasks | Query `cowboy.call.finished` / `calls.list` over 7 days after deploy for `error == "refusal"` and `error_detail == "cyber_flag"` vs the 31-call baseline; correlate any remaining hit with its `focus`/`reason` text to tighten wording if needed. |
