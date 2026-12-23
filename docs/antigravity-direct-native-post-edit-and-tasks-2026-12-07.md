# Antigravity Direct-Native Post-Edit Diagnostics and Fine-Grained Task Reporting Plan (2026-12-07)

Decision-complete implementation plan for closing the two highest-ROI functional gaps in Antigravity colocated `direct-native` sessions (`workshop`, `attic`). Base Cowboy commit: `eaeb38090` (`origin/main`, Antigravity `0.2.80`, `cowboy-antigravity-acp` `1.0.62`, component release `3.200.0`).

## Goal and Non-Goals

- **Goal**:
  1. Enable Controller-side `code.post_edit` LSP diagnostics delivery for colocated Antigravity `direct-native` sessions (`RunMode::Native`), while keeping `split-execution` (`RunMode::Remote`) excluded so `facade.mjs` never double-delivers.
  2. Report fine-grained `DirectNativeObserved` background tasks (`run_command`, `invoke_subagent`, `swarm`, `run_workflow`, `schedule`) and exact active counts over `_cowboy/direct_native_activity`, project them into Cowboy's `worker_task::Report` (`Source::DirectNativeObserved`) pipeline, and release tracked worker pins cleanly once confirmed background work completes or is stopped.
  3. Ensure `run_command` tool cards in `direct-native` always normalize `kind: "execute"` when `agy` omits `kind` or sends `kind: "other"`, so shell-edit observation triggers reliably.
- **Non-Goals**:
  - Do not modify `plugins/**`, `components/registry.json`, `components/worker-registry-input.json`, or deploy/release in Wave 1 tasks (handled in the planner-owned release step after Wave 1 integration and verification).
  - Do not change `split-execution` (`RunMode::Remote`) post-edit diagnostics (`facade.mjs` + `/diagnostics` WS).
  - Do not change `Source::DirectNativeObserved` `stop_capability: "none"` or `output_capability: "none"` in `components/server-runtime/src/server/session_tasks/projection.rs` (upstream `agy` does not expose per-task terminal cancellation handles over ACP).
  - Do not add HTTP/SSE MCP proxying or `macos-aarch64` runtime packaging in this wave.

---

## Decisions

### D1. Controller-Side `code.post_edit` Delivery for Antigravity `direct-native` (`t1`)

- **Eligibility (`components/server-agent-api/src/server/agent_api/code_reads/codex_push.rs`)**:
  - Add helper `uses_cowboy_push(meta: &crate::core::SessionMeta) -> bool`:
    - Returns `true` when `codex(&meta.provider)` (`"codex"` or `"codex-*"`), OR
    - `meta.provider == "antigravity" && super::capability_exposure::RunMode::of(meta) == super::capability_exposure::RunMode::Native`.
  - Keep `codex(provider: &str)` intact (or unit-tested alongside `uses_cowboy_push`) so existing Codex logic stays clear.
  - Antigravity `RunMode::Remote` (`split-execution`, where `execution_binding` is present and `!binding.is_colocated()`) MUST return `false` so `facade.mjs` remains the sole diagnostics delivery path on remote sessions.
  - All existing gates continue to apply unchanged: `policy.post_edit != PostEditMode::Off`, `!state.hub.is_managed_child(&session)`, `state.hub.language_servers_allowed(&session)`.
- **Delivery route attribution (`components/server-agent-api/src/server/agent_api/code_reads/deliveries.rs`)**:
  - Add `Route::AntigravitySteering` serialized as `"antigravity_steering"` alongside `Route::Adapter` (`"adapter"`) and `Route::CodexSteering` (`"codex_steering"`).
  - In `codex_push.rs` `deliver(...)`, pick `Route::AntigravitySteering` when `info.meta.provider == "antigravity"`, otherwise `Route::CodexSteering`.
  - Existing steering fallback in `deliver(...)` already handles workers without `next_checkpoint` (`Err(reason) if reason.contains("next checkpoint is unavailable") => steer(false)`), which routes directly onto Antigravity `>= 0.2.79`'s current-turn `_session/steering` handoff.
- **Tests**:
  - Extend `codex_push/tests.rs` to verify `uses_cowboy_push` accepts Codex, Codex-DeepSeek, and colocated Antigravity (`RunMode::Native`), while rejecting Claude Code and split-execution Antigravity (`RunMode::Remote`).
  - Extend `deliveries/tests.rs` to cover `Route::AntigravitySteering` serialization as `"antigravity_steering"` and deduplication behavior.

### D2. Fine-Grained Direct-Native Background Task Reporting & Precise Pin Lifecycle (`t2`)

- **Backward-compatible `_cowboy/direct_native_activity` notification schema**:
  - Keep existing fields `sessionId: string` and `state: "active" | "idle"`.
  - Add two optional fields (backward-compatible with older workers that ignore unknown fields and older proxies that omit them):
    - `knownCount?: number | null`: non-negative integer when exact active background task count is known (zero indeterminate reasons active); omitted or `null` when any indeterminate reason (`daemon`, `schedule`, `workflow`, `unsolicited`, `overflow`) prevents exact counting.
    - `tasks?: Array<{ entityType: "terminal" | "subagent" | "tool", taskId: string, status: "queued" | "starting" | "running" | "waiting_input" | "stopping" | "done" | "failed" | "stopped" | "expired" | "interrupted", title: string, outcome?: string }>`: complete membership snapshot of tracked direct-native background tasks for the owner session (capped at 64 entries, keeping active entries first and the most recently updated terminal entries within the cap; titles trimmed to <= 200 chars).
- **Proxy tracking and precise pin release (`components/provider-runtime/packages/antigravity-acp/direct-native-pins.mjs` & `proxy.mjs`)**:
  - Initialize `proxy.directNativeTasks = new Map()` and `proxy.directNativeSwarmWorkers = new Set()` alongside `proxy.directNativeOpenTools` and `proxy.directNativePinReasons` in `proxy.mjs` (and clear them in `releaseDirectNativeActivity`).
  - Track concrete task rows whenever background-capable tools run in `direct-native`:
    - `run_command`: `entityType: "terminal"`, `taskId: "cmd:" + toolCallId`, title from `rawInput.toolSummary` or first non-empty line of `rawInput.CommandLine` (fallback `"Command"`). If `rawInput.IsDaemon === true` and status is not `failed`/`cancelled`, keep task status `"running"` and add `"daemon"` to `directNativePinReasons` (a daemon command persists after its start tool call completes). For non-daemon commands, status transitions `"running"` -> `"done"` / `"failed"` / `"stopped"` on terminal `update.status` (`completed` -> `"done"`, `failed` -> `"failed"`, `cancelled` -> `"stopped"`).
    - `invoke_subagent`: `entityType: "subagent"`, `taskId: "subagent:" + toolCallId`, title from `rawInput.Role` or `rawInput.TypeName` (fallback `"Subagent"`). Transitions to terminal status when the tool call ends.
    - `swarm`: when `(rawInput.action ?? rawInput.Action) === "add"` (not failed/cancelled), record worker name(s) in `directNativeSwarmWorkers` (supporting `name`, `n`, `tasks` suffixing `<name>-1..k` when present, fallback `toolCallId`), create `"subagent"` task rows (`taskId: "swarm:" + workerName`), and add `"swarm"` to `directNativePinReasons`. When `action === "kill"` completes: if a specific `name` is given, mark `"swarm:" + name` as `"stopped"` and delete `name` from `directNativeSwarmWorkers`; remove `"swarm"` from `directNativePinReasons` when `directNativeSwarmWorkers.size === 0` (or when no `name` was specified and all tracked swarm rows are marked `"stopped"`).
    - `run_workflow`: `entityType: "tool"`, `taskId: "workflow:" + toolCallId`, title from `rawInput.Description` (fallback `"Workflow"`). Synchronous workflows (`Number(rawInput.WaitMsBeforeAsync) > 0`) transition cleanly to terminal on completion without adding `"workflow"`; async workflows (`!(Number(rawInput.WaitMsBeforeAsync) > 0)`) remain `"running"` and add `"workflow"` to `directNativePinReasons`.
    - `schedule`: `entityType: "tool"`, `taskId: "schedule:" + toolCallId`, title from `rawInput.CronExpression` or `rawInput.DurationSeconds` or `rawInput.Prompt` (fallback `"Schedule"`). Non-failed schedules remain `"running"` and add `"schedule"` to `directNativePinReasons`.
  - **Confirmed cleanup transitions (fixing permanent pin leaks without weakening fail-closed safety)**:
    - `manage_subagents`: when `Action`/`action === "kill_all"` completes, mark all active `subagent:*` entries `"stopped"` and clear `invoke_subagent` entries from `directNativeOpenTools`. When `Action`/`action === "kill"` completes with `ConversationIds` / `conversation_ids`, mark matching tracked subagent entries `"stopped"` if their id matches; if no active `invoke_subagent` entries remain open in `directNativeOpenTools`, settle cleanly.
    - `manage_task`:
      - When `Action`/`action === "kill"` completes with `TaskId`/`task_id`: mark any matching tracked task (`cmd:<id>`, `schedule:<id>`, or title/id suffix match) as `"stopped"`. If no other active `"daemon"` tasks remain and the stopped task was a daemon (or only one daemon task was tracked), clear `"daemon"` from `directNativePinReasons`; likewise for `"schedule"`.
      - When `Action`/`action === "list"` completes and the tool update's content text unambiguously reports zero running background tasks (matches `/\b(no (running|active) (background )?tasks|0 running tasks|running tasks:\s*(none|0|\[\s*\]))\b/i` or trimmed text is `"[]"` / `"{}"`), mark active tracked daemon/schedule/workflow tasks `"done"` and clear `"daemon"`, `"schedule"`, and `"workflow"` from `directNativePinReasons`. Never clear reasons when output is absent or ambiguous.
  - **Notification emission**:
    - Emit `_cowboy/direct_native_activity` whenever `(state, knownCount, tasksSnapshot)` changes (not only when flipping `directNativePinned` from `false` to `true`), so live task additions, status transitions, and clean releases reach Cowboy immediately without redundant duplicate frames.
    - Compute:
      - `hasIndeterminate = proxy.directNativePinReasons.size > 0`
      - `activeTaskCount` = number of tracked entries in `directNativeTasks` with active status, combined with `proxy.directNativeOpenTools.size` (using unique keys so the same open tool is never double-counted).
      - `state = (hasIndeterminate || activeTaskCount > 0) ? "active" : "idle"`.
      - `knownCount = hasIndeterminate ? null : activeTaskCount`.
    - Preserve existing `releaseDirectNativeActivity(proxy, sessionId)` semantics on clean session close: mark any remaining active tracked tasks `"stopped"`, emit `{ sessionId, state: "idle", knownCount: 0, tasks: [] }` (or terminal snapshot, then clear maps so a clean close always resets `pins` to `Some(0)` and reports no active tasks).
  - **Direct-native `run_command` kind normalization (`components/provider-runtime/packages/antigravity-acp/presentation.mjs`)**:
    - In `presentDirectNativeToolCall`, when `rawName === "run_command"`, always ensure `kind: "execute"` when `toolCall.kind` is absent or `"other"`, in addition to promoting `toolSummary` to `description`.
- **Worker projection (`src/acp_direct_native.rs` & `src/acp_background_pins.rs`)**:
  - Extend `DirectNativeActivity` in `src/acp_direct_native.rs`:
    ```rust
    #[derive(Clone, Debug, serde::Serialize, serde::Deserialize, JsonRpcNotification)]
    #[notification(method = "_cowboy/direct_native_activity")]
    #[serde(rename_all = "camelCase")]
    pub(super) struct DirectNativeActivity {
        session_id: String,
        state: String,
        #[serde(default)]
        known_count: Option<u32>,
        #[serde(default)]
        tasks: Option<Vec<DirectNativeTask>>,
    }
    ```
    with `DirectNativeTask` (`entity_type`, `task_id`, `status`, `title`, `outcome: Option<String>`), bounded defensively (at most 64 tasks, non-empty `task_id` <= 256 chars, `title` truncated to 240 chars, `outcome` truncated to 240 chars; unknown `entity_type` falls back to `EntityType::Tool`; unknown `status` skips the entry).
  - In `src/acp_background_pins.rs`, add `pub(super) direct_native_background_tasks: u32` to `SessionActivity` (default `0`), folded into `reported_background_tasks()` via `.max(self.direct_native_background_tasks)`.
  - In `src/acp_direct_native.rs::observe`:
    - When `state == "idle"`: `pins = Some(0)`, `activity.direct_native_background_tasks = 0`.
    - When `state == "active"`:
      - If `known_count` is `Some(n)` with `n > 0`: `pins = Some(n)`, `activity.direct_native_background_tasks = n`.
      - Otherwise (`None` or `Some(0)` while `active`): `pins = None` (fail-closed indeterminate pin), `activity.direct_native_background_tasks = 0` (preserving existing test `direct_native_notification_pins_and_local_sink_delivers_unknown`).
    - When `tasks` is `Some(entries)`: build `worker_task::Report { source: Source::DirectNativeObserved, owner: notification.session_id.clone(), tasks, observed_at_ms, fresh: true }` and call `sink.report_worker_tasks(session_id, report)`.
  - Add thorough Rust unit tests in `src/acp_direct_native.rs` and Node tests in `direct-native.test.mjs` and `presentation.test.mjs`.

---

## Tasks (Wave 1 — Parallel, Orthogonal)

```text
id: t1
goal: Enable Controller-side code.post_edit LSP diagnostics delivery for colocated Antigravity direct-native sessions (RunMode::Native) while keeping split-execution (RunMode::Remote) excluded.
owns:
  - components/server-agent-api/src/server/agent_api/code_reads/codex_push.rs
  - components/server-agent-api/src/server/agent_api/code_reads/codex_push/tests.rs
  - components/server-agent-api/src/server/agent_api/code_reads/deliveries.rs
  - components/server-agent-api/src/server/agent_api/code_reads/deliveries/tests.rs
depends_on: []
context:
  - docs/antigravity-direct-native-post-edit-and-tasks-2026-12-07.md (D1)
  - components/server-agent-api/src/server/agent_api/code_reads/codex_push.rs
  - components/server-agent-api/src/server/agent_api/code_reads/deliveries.rs
  - components/server-runtime/src/server/capability_exposure.rs (RunMode::of)
decided:
  - Follow D1 verbatim.
  - Do not touch plugins/**, components/registry.json, components/worker-registry-input.json, or any files outside owns.
  - Do not push, build releases, or deploy.
verify:
  - nix develop -c cargo test -p cowboy-server-agent-api code_reads
  - nix develop -c just docs-index-check
stop_only_if:
  - A file outside owns must be modified to satisfy D1 or pass verification.
  - An existing test outside owned files fails because of an unexpected dependency.
executor: codex/sol-6-2-medium — focused Rust routing and telemetry change with complete spec and existing unit-test harness.
```

```text
id: t2
goal: Add fine-grained DirectNativeObserved task reporting, precise background-task pin lifecycle cleanup, and direct-native run_command kind normalization across antigravity-acp and the Rust ACP worker.
owns:
  - components/provider-runtime/packages/antigravity-acp/direct-native-pins.mjs
  - components/provider-runtime/packages/antigravity-acp/presentation.mjs
  - components/provider-runtime/packages/antigravity-acp/proxy.mjs
  - components/provider-runtime/packages/antigravity-acp/direct-native.test.mjs
  - components/provider-runtime/packages/antigravity-acp/presentation.test.mjs
  - src/acp_direct_native.rs
  - src/acp_background_pins.rs
depends_on: []
context:
  - docs/antigravity-direct-native-post-edit-and-tasks-2026-12-07.md (D2)
  - components/provider-runtime/packages/antigravity-acp/direct-native-pins.mjs
  - components/provider-runtime/packages/antigravity-acp/presentation.mjs
  - components/provider-runtime/packages/antigravity-acp/proxy.mjs
  - src/acp_direct_native.rs
  - src/acp_background_pins.rs
  - components/wire/src/worker_task.rs
decided:
  - Follow D2 verbatim.
  - Preserve full backward compatibility for legacy { sessionId, state } notifications in src/acp_direct_native.rs and existing direct-native tests.
  - Keep fail-closed behavior whenever indeterminate pin reasons remain active.
  - Do not touch plugins/**, components/registry.json, components/worker-registry-input.json, or any files outside owns.
  - Do not push, build releases, or deploy.
verify:
  - nix develop -c just provider-antigravity-check
  - nix develop -c just test-rust-filter direct_native
  - nix develop -c just test-rust-filter background_pins
stop_only_if:
  - A file outside owns must be modified to satisfy D2 or pass verification.
  - An existing test outside owned files fails because of an unexpected dependency.
executor: codex/sol-6-2-max — cross-boundary JS/Rust state machine with backward-compatibility and fail-closed pin-lifecycle invariants.
```

---

## Post-Wave Planner Steps (Not Delegated)

1. Verify `t1` and `t2` commits and test evidence, integrate both into `task/antigravity-direct-native-post-edit-tasks`, and run full foreground `nix develop -c just check-compact` (must exit `0`).
2. Run a cross-vendor code review if warranted (`claude-code/opus-high` for Codex-written changes, respecting review policy).
3. Request owner approval before cutting the combined Plugin/Component/Worker release (`cowboy-antigravity-acp` bump + `plugins/antigravity` bump + worker pin advance) and deploying Workshop Controller / Workshop & Attic Machines.
