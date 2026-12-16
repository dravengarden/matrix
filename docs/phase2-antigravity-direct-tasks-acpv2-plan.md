---
type: design_plan
status: proposed
revision: 4
supersedes: revision-3
review_round_1: call-e63d8aa892ddfa97623d524e
review_round_2: call-490e9af4c91683ef070ba11a
review_round_3: call-4262ce2c690ad0c8a7fdfc7a
base_commit: 10168fd431a3265aba74e82140b0c18d9ae8fce0
---

# Phase 2 Plan: Antigravity Direct Native Mode, Unified Tasks UI, Capability-Gated MCP Demotion, and Negotiated ACP v2

> **Status**: Proposed design and phased implementation plan (**Revision 4**, incorporating all 22 Round 1 findings from `call-e63d8aa892ddfa97623d524e`, all 15 Round 2 findings + 5 disposition refinements from `call-490e9af4c91683ef070ba11a`, and all 16 Round 3 findings from `call-4262ce2c690ad0c8a7fdfc7a`).
>
> **Owner decision for Milestone 2.2A** (2026-12-03). The owner selected Option **2A** for interactive `direct-native` sessions on Hawk, Falcon, and MacBook Air. The admission gates still apply. The owner declined a separate account and requested static review in place of further live testing for now. See the [single-account amendment](#38-single-account-development-and-admission).

---

## 0. Baseline, Workspace State, and Execution Rules

### 0.1 Completed Phase 1 Baseline

- **Worktree**: `$FAST0_ROOT/agent/worktrees/cowboy/acp-upgrade-and-native-bg`
- **Branch**: `task/acp-upgrade-and-native-bg`
- **Commit**: `10168fd431a3265aba74e82140b0c18d9ae8fce0` (`chore(acp): upgrade agent-client-protocol 5.6.1, codex-acp 2.13.0, claude-agent-acp 0.114.0`)
  - Rust `agent-client-protocol` `3.6.0` -> `5.6.1` (`agent-client-protocol-schema` `1.13.0` -> `1.22.0`).
  - `third_party/codex-acp` rebased (8 deltas) onto `v2.13.0` (`@openai/codex 0.173.0`).
  - `third_party/claude-agent-acp` fast-forwarded (0 deltas) to `v0.114.0` (`@anthropic-ai/claude-agent-sdk 0.3.333`) with `plugins/claude-code/runtime/launch.mjs` updated for `--await-initialize` and `--initialize-fields=settings`.
  - Component release `3.180.0` appended, all 7 `agent_provider` plugins bumped +1 patch, `components/worker-registry-input.json` regenerated, `flake.nix` `cowboy-cargo-deps` vendor hash updated (`sha256-VHvQj2TFEZzkOK++/qmLT01PJ5PdCy4gQ1Q/fVymoKU=`).
  - Full foreground `nix develop -c just check-compact` passed with exit code `0`.
- **Upstream Note**: `origin/main` is at `d58d1357f` (component release `3.179.0`). Before pushing or cutting any further component release, fetch `origin/main`, verify `components/registry.json`, rebase/integrate, and re-run foreground `just check-compact`.

### 0.2 Hard Execution Rules for Implementers (GPT Sol)

1. **Worktree Isolation**: Stay strictly inside `$FAST0_ROOT/agent/worktrees/cowboy/acp-upgrade-and-native-bg`. Never edit `$COLUMBUS_ROOT` or `$COLUMBUS_ROOT/projects/cowboy`.
2. **Always Run `just check-compact` in Foreground**: Matrix `background: true` (`bg-*`) commands execute inside `__bg-init` (`components/machine/src/background_commands/init.rs:167`), which masks `/sys/fs/cgroup` with read-only `tmpfs`, causing `cowboy-machine::machine_plugins::account_sandbox::tests::same_boot_direct_usage_unit_recovers_while_daemon_alive_when_containment_exited` to fail with `containment is not cgroup v2`. Always run `nix develop -c just check-compact` in a foreground command session with real `cgroup2fs` and PATH prefix `/run/wrappers/bin:/run/current-system/sw/bin:/etc/profiles/per-user/draven/bin:$PATH`.
3. **Never Bypass Host Guards**: Respect `columbus-scratch` (>= 214 GiB free on `$FAST0_ROOT`) and `MATRIX_GATE_SLOTS`. Never run destructive host cleanup without user approval.
4. **Release, Migration, & Contract Discipline**:
   - **Compatible-Readers-Before-Writers**: Deploy compatible readers (forward SQL migrations for BOTH PostgreSQL and SQLite, optional wire fields, legacy-scalar fallback, retained-worker capability flags, layout-aware purge) BEFORE enabling new writers.
   - Whenever `Cargo.lock` changes, refresh `cowboy-cargo-deps` in `flake.nix`.
   - Whenever `components/` or `plugins/` runtime sources change, append a new component release (never edit historical entries in `components/registry.json`), recompute closures with `bun tools/check-plugin-components.ts --print-closure`, validate with `bun tools/check-plugin-components.ts`, and regenerate `components/worker-registry-input.json` with `bun tools/worker-registry-input.ts --write`.
   - Whenever a new HTTP router/route is added, register it in `contracts/agent-api-coverage.json` (`merged_routers` + MCP mapping or explicit owned exception) so `product_api_and_commands_must_be_covered_or_have_an_owned_exception` passes.
   - Whenever a new `docs/*.md` page is added, link it in `docs/INDEX.md` and pass `bash tools/check-docs-index.sh`.
   - Never hand-edit `third_party/*/patches/*.patch` (use `bun tools/third-party.ts export <name>`), never raise `tools/structure-baseline.json`, and never touch `const VERSION` in `web/public/sw.js`.
   - Never push Matrix `origin/main`, mutate PRs, or deploy/activate on Hawk, OVH, Falcon, or MacBook Air without explicit user approval.

---

## 1. Complete Traceability Matrix (Rounds 1–3)

### 1.1 Round 3 Findings (`call-4262ce2c690ad0c8a7fdfc7a` — All 16 Resolved in Rev 4)

| R3 # | Severity | Resolution in Revision 4 |
|---|---|---|
| R3 #1 | Critical | Single-UUID purge (`purge.rs:424`, `native_conversation_purges/tests.rs:784`): NEVER delete the session directory when purging a single UUID (e.g. context renewal replacing old root with new root)! Delete ONLY the claimed UUID's artifacts (`conversations/<uuid>.db{,-wal,-shm}`, `annotations/<uuid>.pbtxt`, `brain/<uuid>`) via `openat2(RESOLVE_BENEATH)`, and remove the session directory ONLY after every member in its ownership ledger has independently cleared reference checks. Fence Machine rollback below the layout-aware purge version so old Machines never return false `Purged` when the legacy path is absent (Section 3.2.3). |
| R3 #2 | Critical | Writable native shell vs own-account OAuth token (`antigravity-real-accounts-design.md:72`): Explicitly gated on Owner Decision 2A vs 2B (Section 3.0). Under 2B (strict token isolation), workspace tools remain mediated via colocated relay so credential-bearing `agy` never runs model-directed shells; under 2A (owner-approved Codex-parity amendment to Goal 3 for interactive `direct-native` only), cross-account isolation, OVH `split-execution`, and ALL `managed-read-only` / read-only subagent roles still enforce strict token isolation verified by a hook-disabled disposable-credential canary on Linux and Darwin (Sections 3.0, 3.2, 4.5). |
| R3 #3 | Critical | Linux OS confinement profile updated to Matrix's full `[R3-3]` amendment (`antigravity-real-accounts-design.md:443`): dedicated account UID (`User=cga-<key>`) so `ProtectProc=invisible` isolates processes; `exec-confined` wrapper applying Landlock ABI 6+ (`LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET | LANDLOCK_SCOPE_SIGNAL`); `TemporaryFileSystem=` masking `/run` and `/var/run` (re-exposing only the unit's single bridge socket + `/run/systemd/resolve` ro); `IPAddressDeny=localhost link-local multicast` + host own addresses + RFC 1918/6598 (with `IPAddressAllow=127.0.0.53/32`); workspace mounted at an allowed neutral destination (`/workspace`, never nested under an `InaccessiblePaths=` parent like `/srv`); verified on each admitted host (Section 3.2.2). |
| R3 #4 | Critical | Switching a writable Direct-Native parent into `plan` mode (`launch.mjs:304`): Do NOT leave the live writable mount open! Entering `plan` mode transitions the session into a separately confined read-only process (`BindReadOnlyPaths=<workspace>`) before acknowledging `plan` mode, OR refuses the live mode switch if unable (plus tests missing hook on first invocation after switch; Section 3.3). |
| R3 #5 | Critical | Derive OS confinement uniformly from trusted `(enable_write_tools, enable_mcp_tools)` for **BOTH Tier A AND Tier B** (`subagents.rs:835` `SubagentLaunchPolicy`, `worker_execution.rs:124`)! Test all 4 `(write, mcp)` combinations. Fixed both Rev 3 contradictions: `(write=true, mcp=false)` gets a **writable** workspace with MCP disabled (not read-only), and Darwin Gate 5 tests workspace-write denial on read-only roles only (writable `direct-native` tests credential/sibling/host boundaries; Sections 3.5 & 4.5). |
| R3 #6 | High | Reversible Trash atomic admission (`session_trash.rs:59`, `background_commands/queries.rs:145`, `server/session_trash.rs:85`): Serialize task & subagent admission against the durable Trash transition in one DB transaction/admission fence; **remove** `mark_stopping_for_parent_delete` and `mark_closing_for_coordinator_delete` from reversible `server/session_trash.rs:85-86` (strictly permanent deletion only); test concurrent admission racing Trash AND successful Trash + Restore of an idle session with a dirty Tier B child worktree (Section 2.3). |
| R3 #7 | High | Unified Tier B Stop across ALL 4 callers (`subagents.rs:1294,1320`, `acp.rs:4885`): Route HTTP, legacy WS `try_handle_ui_cancel`, MCP `stop_subagent`, AND plan-mode watcher `stop_write_subagents_on_plan_mode` through ONE turn-targeted `stop_subagent_turn` operation; refuse stale clients lacking an observed target; derive worker `command_id` from full operation scope `(parent_session_id, subagent_id, turn_seq, operation_id)`; reconcile actual ACP cancel delivery (`delivered` vs `not_delivered` vs `unknown` at `acp.rs:4885`) before marking `cancel_state = 'accepted'` (Section 2.5). |
| R3 #8 | High | Worker pin preservation (`recovery.rs:576`): Restrict the 5-minute `LOST_TARGET_BACKGROUND_GRACE` strictly to ambiguous legacy scalar counts (never drop confirmed worker-owned pins after 5 minutes); track worker pins by `(owner_acp_session_id, source_kind)` inside the worker and emit `Some(0)` ONLY when every relevant session/child/source in that worker is current and empty; test Target loss > 5 min and child A `background: []` while sibling B is active (Sections 2.3 & 5.2). |
| R3 #9 | High | Direct-Native `Stop` hook generation correlation: Require Probe P3 to establish correlation at execution start (including quiet auto-resume outside Matrix prompt dispatch and same-process children); if correlation is ambiguous, retain the worker pin until reconciliation or confirmed worker reap; test delayed old idle callback racing a new start and hibernation (Sections 3.1 & 3.6). |
| R3 #10 | High | Separately confined Tier A child deadlock prevention: Allocate a distinct broker-owned `child_launch_id`, dedicated child storage dir, dedicated writer lock, and cleanup record BEFORE spawning (never reusing parent `cowboy_session_id` lock); when P4 forces single-process serialized account credentials, reject/demote separately confined Tier A spawning BEFORE the parent waits (falling back to mediated read-only or Tier B) so parent-waits-for-child cannot deadlock (Section 3.5). |
| R3 #11 | High | Colocated first durable CAS: register a non-runnable intent and commit the prepared cwd and binding together. Recover a lost commit response from the durable row. SQL NULL remains legacy (Section 3.4). |
| R3 #12 | High | Native task identity (`subagents.mjs:1541`): Include ACP entity type (`tool` | `terminal` | `subagent`) AND an immutable assignment generation (`turnCount` / monotonic assignment ID) in both public task identity and Stop precondition; withhold Stop (`stop_capability: "none"`) wherever an adapter cannot distinguish assignments (Section 2.4). |
| R3 #13 | High | Controller restart preservation of disconnected worker rows & pre-dispatch `command_id` (`background_commands/types.rs:130`): Persist last accepted worker task observations + source revisions in Store (forward PG/SQLite table) so disconnected rows survive Controller restart as `stale`; pair `controller_watermark_seq` with `controller_boot_epoch` (or persist watermark) so clients force full refetch on Controller restart; key pre-dispatch Target commands by durable `command_id` (exists before any Target lifetime is known; Section 2.4). |
| R3 #14 | High | Codex v2 decoupled open run (`RequiresAction -> Idle` + disconnect before idle + `idempotencyKey`): Track open run + settlement receipt independently of `ForegroundActivity`; settle `RequiresAction -> Idle` and reconcile authoritative resume snapshot against that open run receipt once (preserving `unknown` outcomes); pass durable ACP `idempotencyKey` on `session/prompt` insertion; test cancel while blocked in `RequiresAction` and disconnect right before idle (Section 5.2). |
| R3 #15 | High | Claude Stop false-completion prevention (`context-mod.js:635`, `relay/src/main.rs:127`): Persist `termination_cause` (`owner_cancelled` | `natural_exit` | `lifetime_lost`); on owner cancellation, **hold the waiter** through BOTH confirmed Target termination AND native `TaskStop` acknowledgement, then reap; remove the 6-bridge-error premature exit in `relay/src/main.rs:127` (treat bridge errors as `unconfirmed`); test cancellation yields 0 completion turns and natural exit yields 1 (Section 5.3). |
| R3 #16 | High | Phase 2.1 stream-local JSON-RPC ID redelivery (`facade.mjs:4304`): Verify invocation identity on actual Phase 2.1 binary `agy 1.5.20` AND `1.5.22`; whenever reconnect lacks a verified logical invocation ID, reconcile outstanding uncertain `commands.start` receipts against Controller (`matrix_receipt` / passive `commands.list`) before admitting a potentially repeated effect; test both changed-ID redelivery and independent streams reusing the same numeric JSON-RPC ID (Section 2.2). |

### 1.2 Round 1 & Round 2 Resolved Carry-Forward Summary

All 22 Round 1 findings (`call-e63d8aa892ddfa97623d524e`) and 15 Round 2 findings + 5 disposition refinements (`call-490e9af4c91683ef070ba11a`) remain fully integrated across Sections 2–6 (plan-gate action authz incl. `DefineSubagent`/`matrix_execute`; Rust `extension_broker.rs:565` `origin` provenance + live tool budget; visible v1 plan `failed`/`skipped` projection; capability-selected `reports_worker_pins` without `.or()` bug; 21-consumer ownership matrix; Target progress subscription + passive `no-store` HTTP/WS + `can_mutate` Viewer 403; repeated `--provider-runtime-machine` flags; non-circular Stage 1 Probes vs Stage 2 Canary Acceptance; Darwin 5-gate track decoupled from Codex D1 including both `facade.sock` and `owner.sock` `path_bytes + 1 <= 104`; fresh-v1 `LowerVersion` & `-32022` downgrade + outward v1 `acp_bridge.rs` normalization; source-built Claude v2 `_session/steering` delta via `tools/third-party.ts`).

---

## 2. Phase 2.1 — Low-Risk Foundation (Correctness, Unified Tasks UI, & Antigravity Hardening)

**Status**: Zero open product decisions. Ready for immediate implementation by GPT Sol.
**Deployment Order Rule**: Deploy compatible readers (forward Postgres + SQLite migrations, optional wire fields, `reports_worker_pins` capability check, legacy-scalar fallback, durable worker-observation store) **before** enabling new writers.

### 2.1 Workstream B (Phase 2.1 Bug Fixes Only — R1 #19)

- **File**: `components/server-runtime/src/agent_api.rs`
  1. Add `"subagents"` to `HELP_TOPICS`.
  2. Fix `COMMANDS_TYPES` status enum from `"timed_out" | "lost"` to `"expired" | "interrupted"` matching `components/store/src/store/background_commands/types.rs:50`.
- **No Demotion Yet**: Capability-gated MCP index demotion ships in Section 3.7 after unified task projection and owner-scoped Stop are live.
- **Verification**: Unit tests asserting `HELP_TOPICS` includes `"subagents"` and `COMMANDS_TYPES` matches every serialized `BackgroundCommandStatus` variant.

### 2.2 Workstream A5 — Antigravity Plan-Gate, Reconciled Invocation Receipts, Server-Owned Tool Budget, & Plan Semantics (R1 #2,#18,#20,#21; R2 #13, disp #20/#21; R3 #16)

1. **Action-Level Plan Gate (`antigravity-acp/plan-gate.mjs` & `proxy.mjs`)**:
   - Remove `"ManageSubagents"` and `"DefineSubagent"` from `PLAN_ALLOWED_TOOLS` (`plan-gate.mjs:24-35`).
   - Replace `planToolPolicy(toolName)` with `planToolPolicy(toolName, args)`:
     - `ManageSubagents`: `"allow"` ONLY when `args?.action === "list" || args?.action === "status"`; `"refuse"` for `"kill"`, `"kill_all"`, or missing/unknown action.
     - `DefineSubagent`: `"refuse"` in restricted/plan modes.
     - `matrix_execute` and every extension route: evaluate `args?.action` explicitly (allow only proven read-only actions; refuse destructive actions; `"approve"` bounded state changes with exact payload confirmation; unknown actions fail closed `"refuse"`).
   - `proxy.mjs:3577-3610` inspects `planToolPolicy(toolName, args)` before granting `allow_once`.

2. **Invocation Identity & Pre-Admission Receipt Reconciliation on Both `agy 1.5.20` and `1.5.22` (`facade.mjs:3742,4304`, `command_actions.rs:288`, `agent_api.rs:698` — R2 #13; R3 #16)**:
   - Recognize that `facade.mjs:4304` receives a **stream-local** JSON-RPC ID (`String(id)`): on a reconnected stream, a redelivered call can carry a *different* JSON-RPC ID, while an independent stream can reuse the same numeric ID (`1`, `2`, ...)!
   - **Namespace by Stream + Reconcile Uncertain Receipts Before New Admission**:
     - Verify invocation identity semantics on actual Phase 2.1 binary (`agy 1.5.20`) AND Phase 2.2A binary (`agy 1.5.22`).
     - Key in-stream entries by `(stream_id, upstream_invocation_id)` (preventing two independent streams reusing numeric ID `1` from colliding!).
     - Whenever a verified logical upstream invocation ID (stable across reconnects) exists, persist `logical_invocation_id -> { operation_id, canonical_args_digest, command_id? }` before dispatch so redelivery reuses the exact `operation_id` while a genuinely *new* concurrent identical call gets a distinct `operation_id`.
     - Whenever a reconnect lacks a verified logical invocation ID AND an outstanding uncertain `commands.start` receipt exists for `(session_id, canonical_args_digest)`, **reconcile the outstanding receipt first** against Controller via real Agent API calls (`matrix_receipt({ domain: "commands", operation })` and passive `matrix_read` `commands.list` / `commands.read`, `agent_api.rs:698` — never nonexistent `commands.status`) BEFORE admitting a potentially repeated effect; if still unresolved, return the unresolved receipt and suppress automatic duplicate start!
   - Retain `{ operation_id, command_id }` returned by Controller across reconnects; validate `commands.start` reply strictly (`command_id` non-empty string + valid status enum; malformed reply -> explicit error, never `unknown`/`running`); print `"Stopping"` while `stopping` and `"Stopped"` only on confirmed terminal state.

3. **Durable Subagent Persistence & Copy (`facade.mjs:391,4082`, `subagent-durable.mjs:153`)**:
   - Omit `background: true` from advertised `Subagent` schema when worktree support is absent; fix stale hook text; load persisted durable custom definitions on proxy startup/lookup before checking empty in-memory map and preserve `definitions` in list responses; replace `"isolated clone"` copy for `workspace: "branch"` with accurate Target Git worktree wording.

4. **Rust-Broker-Derived Provenance & Live Tool Budget (`src/worker_execution/extension_broker.rs:565`, `facade-tools.mjs:476-508`, `extensions.mjs:93`)**:
   - In `extension_broker.rs:565`, attach trusted `origin` derived from `Route`: `Route::Memory` -> `"cowboy_memory"` (Priority 1), built-in Matrix control/core -> `"cowboy_core"` (Priority 1), `Route::UserServer(_)` -> `"user_mcp"` (Priority 2, even if tool name starts with `memory_`).
   - Retained-worker fallback (when `origin` is absent): match `tool.server` strictly against the exact trusted Matrix/Zion server names from signed config (never `name.startsWith("memory_")`).
   - Enforce `AGY_MCP_MAX_TOOLS` (`90`) and `AGY_MCP_TOOL_BUDGET_BYTES` (`52_000`) across `[...baseTools, ...priority1, ...priority2]` on every emitted `tools/list`; fail proxy readiness if mandatory Priority 1 alone exceeds budget.

5. **Lossless Plan Status Projection (`presentation.mjs:307`, `acp_bridge.rs`)**:
   - Preserve exact status in `_meta.cowboy.step_status` (`pending | in_progress | completed | skipped | failed`) AND reflect `failed`/`skipped` visibly in v1 step `content` (e.g. `[FAILED] ...` / `[SKIPPED] ...`) so v1 editors (`acp_bridge.rs`) never misreport failed/skipped steps as successful `completed`. Retire `UpdatePlan` only after Phase 2.2A canary verifies direct/split traces AND outward `acp_bridge.rs`.

- **Verification**: Antigravity JS tests covering: plan-mode refusal of `ManageSubagents(kill/kill_all)`, `DefineSubagent`, and destructive `matrix_execute`; changed-ID redelivery after lost reply reconciled without duplicate start AND two independent streams reusing numeric JSON-RPC ID `1` staying isolated (R3 #16); `user_mcp` tool `memory_evil` classified Priority 2; oversized Priority 1 failing readiness; `acp_bridge.rs` v1 plan step rendering for `failed`/`skipped`.

### 2.3 Workstream C1 — Split Public `session.background_tasks` from Per-Source Worker Liveness Pins & Atomic Reversible Trash (R1 #7,#8; R2 #1,#8; R3 #6,#8)

#### Wire, Per-Owner Pin Aggregation, & Capability Contract

1. **Per-Owner/Per-Source Worker Pin Aggregation (`src/acp.rs`, `components/wire/src/runtime_wire.rs:149` — R3 #8)**:
   - Inside every worker, track active in-process pins in a structured map keyed by `(owner_acp_session_id, source_kind)` (covering root session native background work, each Tier A child session, and each Direct-Native execution pin), plus a `synchronized: bool` flag per active owner/source.
   - Compute `WorkerSnapshot.worker_pinned_background_tasks: Option<u32>` as:
     - `None` if ANY live owner/source in that worker is unsynchronized (e.g., `background: null` during v2 sync, or unconfirmed initial state);
     - `Some(total_active_pins)` ONLY when **every** relevant owner/source in that worker is current/synchronized (so one child reporting `background: []` NEVER sets worker pins to `Some(0)` while another child or sibling source still holds a pin!).
   - Explicitly exclude Target `bg-*` commands and Tier B durable subagents from `worker_pinned_background_tasks`.
   - Keep `WorkerSnapshot.background_tasks: Option<u32>` for retained older workers and advertise explicit hello capability `reports_worker_pins: bool`.
   - **Strict Capability-Selected Reader (NO `.or()` fallback!)**:
     ```rust
     pub fn effective_worker_pins(&self, peer_reports_worker_pins: bool) -> Option<u32> {
         if peer_reports_worker_pins {
             self.worker_pinned_background_tasks // None refuses recycling; NEVER reads legacy field!
         } else {
             self.background_tasks
         }
     }
     ```
   - For any `Running` / `Draining` worker, `effective_worker_pins(...) != Some(0)` (including `None`) refuses hibernation, idle reclaim, crashed-worker drain, unattended provider update, and explicit-revive recycling.

2. **Controller Authoritative Public Count & Durable Recovery (`components/store/src/model.rs:369`, `src/core.rs`)**:
   - `SessionMeta.background_tasks: u32 = active_unified_rows_count + legacy_unobserved_extra_count`.
   - Remove blind zeroing of `s.meta.background_tasks` in `src/core.rs:3652,3658,3823`, `src/core/hub_queue/turn_lifecycle.rs:126,128`, and `src/remote_runtime/snapshot.rs:183` — apply source transitions and recompute from Unified Task Registry instead.

#### Complete 21-Consumer Ownership Matrix (Including R3 #6 & R3 #8 Fixes)

| # | Consumer File & Symbol | Gate Category | Authoritative Signal | Required Rule |
|---|---|---|---|---|
| 1 | `components/machine/src/machine_broker/account_unit.rs:713` (`hibernation_refusal`) | Machine hibernate | `worker.effective_worker_pins(peer.reports_worker_pins)` | Refuse if `!= Some(0)`. Serialized under broker pin-admission mutex. |
| 2 | `src/supervisor.rs:1150` (`hibernate_session`) | Manual hibernate | Live worker `effective_worker_pins(...)` | Refuse if worker pins `!= Some(0)` (allows hibernating parent while Target `bg-*` / Tier B runs). |
| 3 | `components/machine/src/machine_broker/worker_launch.rs:11` (`should_recycle_for_explicit_revive`) | Explicit generation revive | `worker.effective_worker_pins(peer.reports_worker_pins)` | Require `== Some(0)` before recycling `Running`/`Draining` worker. |
| 4 | `components/machine/src/machine_broker/crashed_drain.rs:1410,1530` | Broker crashed drain | `worker.effective_worker_pins(peer.reports_worker_pins)` | Require `== Some(0)`. |
| 5 | `src/worker/crashed_drain.rs:338` | Worker crashed drain | `worker.effective_worker_pins(true)` | Require `== Some(0)` (refuse `None` or `> 0`). |
| 6 | `components/server-runtime/src/server/session_reclaim.rs:63,79,247` | Idle worker reclaim | Runtime snapshot `effective_worker_pins` | Reclaim when worker pins `== Some(0)` even if Target `bg-*` / Tier B active. |
| 7 | `components/server-runtime/src/server/session_provider_updates.rs:179,187,209,291,559` | Automatic provider upgrade | Runtime snapshot `effective_worker_pins` | Allow upgrade when worker pins `== Some(0)`. |
| 8 | `src/core/hub_provider_pins.rs:696` | Hub automatic provider pin update | Runtime snapshot `effective_worker_pins` | Gate automatic switch on worker pins `== Some(0)`. |
| 9 | **`components/server-runtime/src/server/execution/recovery.rs:576,587` (R3 #8)** | Lost-Target recovery | `peer.reports_worker_pins` + `effective_worker_pins` | **Restrict 5-minute `LOST_TARGET_BACKGROUND_GRACE` strictly to ambiguous legacy scalar counts (`!peer.reports_worker_pins`)!** For confirmed worker-owned pins (`peer.reports_worker_pins && worker_pins > 0`), NEVER discard the pin after 5 minutes; keep waiting until worker-owned work settles or worker exits. |
| 10 | `server/session_context/fork.rs:97,773` & `session_context.rs:1050` | Session fork | Worker pins + active mutating Target/Tier-B query | Block fork while worker pins `!= Some(0)` or mutating Target `bg-*`/Tier-B work is active on source worktree. |
| 11 | `server/session_context/rollover.rs:120,916` & `src/core/context_rollover.rs:506` | Context rollover | Worker pins + detached ownership check | Block automatic rollover on worker pins `!= Some(0)`; explicitly preserve detached Target/Tier-B ownership or block clearly. |
| 12 | `src/core/session_triggers.rs:138` & `server/external_intake.rs:658` | Triggers & intake | Worker pins (`== Some(0)`) | Gate idle dispatch on worker pins. |
| 13 | **`src/core/session_trash.rs:74` & `components/server-runtime/src/server/session_trash.rs:85` (R2 #1; R3 #6 — CRITICAL)** | **Reversible Trash** | **DB-transactional admission fence** across all affected sessions | (a) Serialize `background_commands` admission (`queries.rs:145`), Tier B subagent start/send, and managed-call admission against durable `trashed_at_ms` in the same DB transaction (rejecting task admission once Trash begins, and refusing Trash atomically if any affected session has active worker pins, Target `bg-*`, active Tier B turn, or active managed call); (b) **REMOVE** `mark_stopping_for_parent_delete` and `mark_closing_for_coordinator_delete` from `server/session_trash.rs:85-86`! Idle Tier B children and dirty child worktrees MUST stay completely untouched across reversible Trash and Restore! |
| 14 | **Permanent deletion coordinator** (`session_api.rs` / deletion receipts) | **Permanent deletion (R2 #1; R3 #6)** | Explicit durable queries | Reserve destructive cleanup (`mark_stopping_for_parent_delete`, `mark_closing_for_coordinator_delete`, Target `bg-*` stop) strictly for permanent deletion through its existing receipt & reconciliation path; Tier B worktrees/branches follow host retention/GC (`antigravity-m3-complete-subagents.md:107`). |
| 15 | `src/core.rs:3652,3658,3823` | Live event writer | Unified Task Registry recompute | Never blindly set `background_tasks = 0`. |
| 16 | `src/core/hub_queue/turn_lifecycle.rs:126,128` | Clean-recycle / turn reset | Unified Task Registry recompute | Clear only recycled worker incarnation's rows and recompute. |
| 17 | `src/remote_runtime/snapshot.rs:183` | Remote runtime snapshot | Unified Task Registry recompute | Apply per-incarnation worker snapshot without touching Target/Tier-B. |
| 18 | Store loaders (`sqlite/session_metadata.rs:53,58` & Postgres loader) | Startup restore | Fenced startup reconciliation | Seed Unified Task Registry from durable ledgers + persisted worker observations (Section 2.4). |
| 19 | `server/cache_metrics_api.rs:524` & `agent_api.rs:513` | Metrics & Agent API | Public `meta.background_tasks` | Authoritative unified active count. |
| 20 | `web/src/backgroundActivity.ts:10` (`waitingOnBackground`) | Web activity badge | Public `backgroundTasks > 0` | Remove `status === "running"` gate so hibernated parents with active Target/Tier-B work still display background activity. |
| 21 | `web/src/backgroundTaskSummaries.ts:419` (`barSummary`) & Web chrome | Web task bar & chrome | Unified `GET /tasks` rows + `unobserved_extra_count` | Compare total against all active unified rows, not only `workingSubagents`. |

### 2.4 Workstream C2 — Unified Tasks Read Model, Entity+Assignment Identity, Durable Worker Observations, Target Progress Subscription, & Strictly Passive HTTP/WS (R1 #9,#17; R2 #9,#14; R3 #12,#13)

1. **Unambiguous Entity-Typed & Assignment-Scoped Task Identities (R2 #9; R3 #12,#13)**:
   - Every task carries a collision-free canonical key:
     - **Target `bg-*` commands**: `(target_bg_command, command_id)` — keyed by durable `command_id` (`background_commands/types.rs:130`), which is stable even **before** any Target lifetime is known!
     - **Tier B durable subagent turns**: `(tier_b_durable, subagent_id, turn_seq)` — distinct per turn of a reusable child.
     - **Native ACP & Tier A tasks**: `(source_kind, owning_acp_session_id, worker_incarnation, entity_type, source_task_id, assignment_generation)` where:
       - `entity_type` is `"tool" | "terminal" | "subagent"` (preventing ACP tool ID and terminal ID collisions!);
       - `assignment_generation` is an immutable monotonic assignment number (for Tier A, `child.turnCount` from `antigravity-acp/subagents.mjs:1541`; for ACP v2 entities, the adapter's immutable entity/run generation). Where an adapter cannot distinguish reopened assignments, set `stop_capability: "none"`.
     - **Remote Claude keeper jobs (Phase 2.3 D2)**: `(remote_claude_keeper, target_keeper_lifetime_id, target_keeper_process_id)`.
     - **Managed calls**: `(managed_call, call_id)`.
   - **Authoritative Owner per Alias Group**: Tier B `subagent_turns` > parent `SUBAGENT_UPDATE` shadow; Target keeper record > remote Claude native terminal mirror; managed call ledger > transcript call anchor.

2. **Durable Worker Observations & Boot-Epoch Watermark Across Controller Restarts (R3 #13)**:
   - Add a lightweight durable table `session_worker_task_observations` (forward Postgres + SQLite migrations) persisting the last accepted non-terminal (and recent terminal) worker-sourced task observations + `(worker_incarnation, source_rev)` per session!
   - On Controller restart:
     1. Reconstruct the Unified Task Registry from ALL 4 durable sources: `background_commands`, `subagent_sessions`/`subagent_turns`, `managed_calls`, AND `session_worker_task_observations` (marking persisted worker rows whose worker has not reconnected yet as `reporting_freshness: "stale"`, `stop_capability: "none"` — NEVER dropping disconnected direct-native/native rows!).
     2. Fence startup scans and buffered events against `session.clear_generation`, permanent deletion tombstones, and persisted terminal records.
     3. Pair every `controller_watermark_seq` returned to clients with `controller_boot_epoch` (UUID generated per Controller boot, matching existing `hub.boot_epoch()` in `background_tasks.rs:240`): whenever a client sees a changed `controller_boot_epoch` (or `watermark_seq` regression), it forces a full `GET /tasks` refetch rather than dropping updates behind a stale watermark!
   - **Per-Source Revision Merge & Disconnect Rule**:
     - Compare revisions strictly within each source (`worker_incarnation`, `target_lifetime`, `store_rev`).
     - On worker transport disconnect, preserve rows as `stale` with `stop_capability: "none"` (`docs/background-tasks.md:143`); only a complete snapshot from the same owner incarnation or confirmed worker exit removes missing members; a late snapshot with `source_rev <= terminal_rev` never resurrects a finished row.
     - Legacy scalar fallback: `unobserved_extra_count = legacy_k.saturating_sub(active_worker_rows)`.

3. **Unified Task DTO (`UnifiedTaskRow`)**:
   - `task_id`, `aliases`, `kind` (`command | subagent | call | tool`), `entity_type` (`tool | terminal | subagent | command | call`), `source` (`native_acp | target_bg_command | remote_claude_keeper | tier_a_subagent | tier_b_durable | managed_call | direct_native_observed`), `status` (`queued | starting | running | waiting_input | stopping | done | failed | stopped | expired | interrupted`), `needs_user_action`, `outcome_detail`, `reporting_freshness` (`live | stale | unreported`), `title`, `command_preview`, `started_at_ms`, `ended_at_ms`, `updated_at_ms`, `stop_capability` (`supported | none`), `output_capability` (`stream_offset | transcript | none`), `output_total_bytes`, `child_session_id`, `delivery_worker_epoch`, `delivery_turn_id`, `turn_seq`, `assignment_generation`, `anchor_seq`.

4. **Capability-Gated Target Progress Subscription (`components/wire/src/machine_protocol.rs:1340` — R2 #14)**:
   - Add `background_command_progress_v1` subscription on Machine wire: while an authorized UI client watches a running `target_bg_command`, Target pushes throttled (<= 1 Hz) `{ command_id, total_bytes, output_evicted }` progress notifications; client catches up via passive `GET /tasks/{id}/output?offset=last_next_offset` and resets cleanly on `output_evicted: true`. Older Machines degrade cleanly to on-open passive GET.

5. **3 Strictly Passive / Authorized HTTP Routes + Identical WS Filtering (`http_policy.rs:680` — R2 #14)**:
   - Verify `principal_can_see_session_meta` AND task ownership on `session_id` (plus child/Target resource ownership) on ALL 3 HTTP routes AND ALL WS `SessionTasksUpdated` / `SessionTaskOutputAvailable` subscriptions.
   - `GET /api/sessions/{session_id}/tasks`: strictly passive, `Cache-Control: no-store`, returns `{ session_id, controller_boot_epoch, controller_watermark_seq, complete, active_count, unobserved_extra_count, items }`.
   - `GET /api/sessions/{session_id}/tasks/{task_id}/output?offset=0&max_bytes=32768`: strictly passive (`withdraw_notice: false`, `wait_ms: 0` in `background_commands::read_command` — NEVER consumes agent completion notices!), `Cache-Control: no-store`.
   - `POST /api/sessions/{session_id}/tasks/{task_id}/stop`: classified `RouteAuth::ProductSessionMutate` enforcing `principal.can_mutate(owner)` (test `Viewer` -> `403 Forbidden`), requires caller `operation_id` + expected target precondition (`delivery_worker_epoch`/`delivery_turn_id`/`turn_seq`/`assignment_generation`), rejects `409` if `stop_capability === "none"`.
   - Register router and routes in `contracts/agent-api-coverage.json`.

### 2.5 Workstream C3 — Single Unified Tier B Turn-Scoped Stop Path & ACP Delivery Reconciliation (R1 #6; R2 #7; R3 #7)

1. **Single Turn-Targeted Stop Operation Across ALL 4 Callers (`subagents.rs:346,1143,1294,1320`, `src/worker.rs:1152`, `src/acp.rs:4885` — R2 #7; R3 #7)**:
   - Route **ALL FOUR** callers through one unified `stop_subagent_turn(state, parent_session_id, subagent_id, expected_target, operation_id)` function:
     1. New HTTP `POST /api/sessions/{id}/tasks/{task_id}/stop`;
     2. Legacy WebSocket `try_handle_ui_cancel` (`subagents.rs:1320`) — refuse stale clients that do not supply an observed target `(turn_seq, delivery_worker_epoch, delivery_turn_id)` instead of sending an unqualified `Cancel`!;
     3. MCP `stop_subagent` (`subagents.rs:1143`);
     4. Plan-mode watcher `stop_write_subagents_on_plan_mode` (`subagents.rs:1294`) — reads each active write-enabled child's persisted `subagent_turns` target and calls `stop_subagent_turn`!
   - **Forward Migrations (PostgreSQL + SQLite)** on `subagent_turns` (`migrations/0105_subagents.sql:63` + SQLite counterpart):
     - Add `delivery_worker_epoch TEXT`, `delivery_turn_id TEXT`, `delivery_cmid TEXT`, `cancel_operation_id TEXT`, `cancel_requested_at_ms BIGINT`, `cancel_state TEXT CHECK (cancel_state IS NULL OR cancel_state IN ('requested', 'queued', 'accepted', 'not_delivered', 'stale', 'failed', 'settled'))`, `cancel_error TEXT`.
     - **NEVER set `subagent_sessions.state = 'stopping'` on a turn Stop!** (Session-level `stopping` triggers destructive teardown in `reconcile.rs:148`.) Keep `subagent_sessions.state = 'running'` while turn `cancel_state IN ('requested', 'queued', 'accepted')` (rendered in UI as `Stopping`) and transition the child cleanly back to reusable `idle` on turn settlement — whether stopped or finished naturally!
   - **Full-Scope Command ID & Two-Stage Delivery Reconciliation (R3 #7)**:
     - Derive the worker `CancelTurn` `command_id` deterministically from the full scope `(parent_session_id, subagent_id, turn_seq, operation_id)`.
     - Persist `cancel_state = 'requested'` transactionally after verifying the active turn row matches `expected_target` (if turn already ended or advanced -> return `stale` without touching child).
     - Send existing fenced `WorkerCommand::CancelTurn { command_id, target: DeliveryTarget { worker_epoch, turn_id }, cmid }` (`src/worker.rs:1152`) and inspect BOTH stages:
       - Stage 1 (worker ACK): confirms only that cancel was **queued** (`cancel_state = 'queued'`, or `stale`/`failed` if worker rejected).
       - Stage 2 (ACP delivery result from `src/acp.rs:4885`): reconcile actual ACP `session/cancel` delivery — transition to `cancel_state = 'accepted'` ONLY on confirmed delivery; if ACP reports `not_delivered` or `unknown`, record `cancel_state = 'not_delivered'` / propagate failure cleanly through HTTP/WS/MCP and let reconciler retry/settle!
     - Reconcile Controller crashes between DB commit (`requested`) and dispatch/ACP delivery in `subagents/reconcile.rs`.
   - **Turn-Row-Scoped Outcome & Report**:
     - Populate `emit_parent_subagent_update` (`subagents.rs:346`) strictly from the `subagent_turns` row (`turn.state`, `turn.report`, `turn.error`, `turn.turn_seq`, `turn.delivery_worker_epoch`, `turn.delivery_turn_id`), NEVER from `rec.last_report` (`queries.rs:716`).

2. **Terminal Outcomes, Durable Stop Authority, & Unified Desktop/Mobile UI (`web/src/subagents.ts:221`, `transcript_anchors.rs:264`, `backgroundTaskAuthority.ts:399`)**:
   - Recognize `idle`, `done`, `failed`, `killed`, `cancelled`, `stopped` as terminal in `transcript_anchors.rs:264` and `web/src/subagents.ts:221`.
   - Fix `web/src/backgroundTaskAuthority.ts:404-415`: for `tier === "durable"` (Tier B), do NOT orphan or strip Stop grants on parent worker incarnation change; validate Stop against `(childSessionId, turnSeq, deliveryWorkerEpoch, deliveryTurnId)` from Controller `/tasks`.
   - Compact background task bar + unified Drawer (Desktop) / Bottom Sheet (Mobile): active loading spinner (no `Working` pill), explicit terminal badges, passive live output tail viewer, child transcript drill-in, honest Stop only when `stop_capability === "supported"` and `can_mutate`, leaving room for Swarm.

- **Phase 2.1 Verification**:
  - Rust + Postgres + SQLite tests: (1) concurrent task/child admission racing reversible Trash serializes cleanly AND successful Trash + Restore of an idle session leaves its dirty Tier B child worktree intact (R3 #6); (2) stale Turn-N Stop via HTTP, legacy WS `try_handle_ui_cancel`, MCP, and `stop_write_subagents_on_plan_mode` all return `stale` without cancelling Turn N+1, and ACP `not_delivered` does not mark `accepted` (R3 #7); (3) Target loss > 5 min does NOT drop confirmed worker-owned pin, and child A `background: []` does NOT zero worker pins while child B is active (R3 #8); (4) Controller restart preserves disconnected worker observations as `stale` and bumps `controller_boot_epoch` forcing client refetch (R3 #13); (5) passive `GET /tasks/{id}/output` keeps `background_command_notices` unconsumed with `Cache-Control: no-store`, and `Viewer` POST `/stop` returns `403`; (6) `facade.mjs` changed-ID redelivery & cross-stream ID reuse tests (R3 #16).
  - Web tests (`cd web && bun run test`) + foreground `nix develop -c just check-compact` exit `0`.

---

## 3. Phase 2.2A — Antigravity Direct Native Mode on Linux (Hawk & Falcon First) + `agy 1.5.22`

### 3.0 Required Pre-Implementation Owner Trust-Boundary Decision (R3 #2)

In `docs/antigravity-real-accounts-design.md:72`, Goal 3 requires that even if an Antigravity hook fails, model-driven tools cannot read the account's own OAuth token. Because official `agy` is a closed-source binary that spawns native `run_command` shells inside its own process/credential boundary, enabling writable native `run_command` in the same credential-bearing `agy` process is physically incompatible with Goal 3 unless the vendor separates credentials from tool execution. The owner selected Option 2A on 2026-12-03. The decision is recorded in [Goal 3](antigravity-real-accounts-design.md#trust-model-owner-decision-2026-11-18). The decision considered the following options.

- **Option 2A (Recommended for True Direct Native UX — Codex/Claude Parity on Dev Hosts)**:
  - Explicitly amend `docs/antigravity-real-accounts-design.md` Goal 3 **strictly for interactive `direct-native` dev sessions** on trusted personal development hosts (`hawk`, `falcon`, `macbook-air`), aligning interactive Antigravity with the owner-accepted `[R3-1]` trust model already in force for native Codex and Claude Code on Hawk (where model-driven local shell commands run inside the dev workspace).
  - Cross-account isolation remains required for every new role. New restricted roles require Goal 3 and `[R3-3]` evidence before admission. The deployed OVH split-execution boundary is described in §3.2 and its rollout policy in §3.8.
- **Option 2B (Strict Own-Token Separation Even on Dev Hosts — Colocated Mediated Execution)**:
  - Keep Goal 3 unchanged everywhere: run `agy` inside a `[R3-3]` credential-isolated unit with zero native filesystem/shell access, and execute workspace tools via a local Matrix execution relay on the same host (eliminates OVH WAN RTT while preserving strict OAuth token separation, at the cost of keeping Matrix MCP facade tools instead of native `agy` `run_command`/`edit_file`).
- **Automated Gate Rule**: Unless the owner explicitly ratifies Option 2A in `docs/antigravity-real-accounts-design.md` (or Probe P4 proves `agy 1.5.22` itself isolates credentials from native tools in a hook-disabled disposable-credential canary), interactive colocated Antigravity may use Option 2B only after its isolation requirements are verified. Owner selection of Option 2A also requires the admission evidence in §3.8.

### 3.1 `google-antigravity-cli 1.5.22` Packaging & Two-Stage Probes vs Canary Acceptance

1. Upgrade `components/provider-runtime/lock.json` `google-antigravity-cli` to `1.5.22` (`linux_x64`, `linux_arm64`, plus `mac_arm64` metadata for Phase 2.2B while keeping `provider.json` Linux-only until Phase 2.2B passes).
2. **Stage 1 — Vendor Evidence (raw `agy 1.5.22`)**. See the [preflight evidence](experiments/antigravity-1.5.22-native-preflight.md).
   - **P1 (Hook Failure Modes)**: Test missing binary, unparseable `hooks.json`, timeout, non-zero exit, and disconnected socket on both Rust (`hook.rs`) and JS (`hook.mjs`) hooks. Record explicitly whether any failure mode fails open.
   - **P2 (`PreToolUse` vs Permission Ordering & Arg Mutation)**: Trace `edit_file` (multi-hunk), `write_file`, `run_command`, `manage_task`.
   - **P3 (`Stop.fullyIdle` Start Correlation & `update_steps` Wire Shapes — R3 #9)**: Trace exact hook fields available at execution start vs `Stop` callback across normal turns, live background commands/daemons, `1.5.19` quiet auto-resume (starting outside Matrix prompt dispatch!), same-process children, cancel, and disconnect. Establish whether `Stop` carries a reliable Cowboy-correlatable start/turn identifier; also trace `update_steps` live & replay with `skipped`/`failed`.
   - **P4 (Credential Backend, Token-Isolation Canary, & Concurrent Internal Refresh)**: Test whether `agy 1.5.22` separates credentials from native tools in a hook-disabled disposable-credential canary; verify the live credential backend and login/logout artifacts under the actual launcher environment, including D-Bus and XDG settings. Evidence from two concurrent sessions plus one usage probe across an actual OAuth refresh is required before relaxing serialization for 1.5.22.
3. **Stage 2 — Post-Implementation Canary Acceptance (on isolated canaries AFTER 2.2A code is built, BEFORE expanding the allowlist)**:
   - **A1 (Full `[R3-3]` OS Sandbox Proof with Hook Disabled — R3 #2,#3)**: On every admitted Linux host, run with hook deliberately disabled on both Rust and JS hook builds for all restricted roles (`split-execution`, remote & colocated `managed-read-only`, read-only Tier A & Tier B children): prove denied host file reads, denied sibling-account reads, denied workspace writes, denied abstract Unix sockets & signals (Landlock ABI 6+), denied loopback/RFC1918/host-IP connections (except `127.0.0.53/32`), and denied own-credential reads (disposable canary).
   - **A2 (Approval, Plan-Mode Switch, & 4-Combination Child Matrix — R3 #4,#5)**: Prove two concurrent identical calls require two single-use grants; prove switching writable parent into `plan` mode transitions to a read-only-mounted confined process (or refuses) and test missing hook on first invocation after switch; test all 4 `(enable_write_tools, enable_mcp_tools)` combinations for BOTH Tier A and Tier B!
   - **A3 (Single-UUID Purge Under Context Renewal & WAL Crash — R3 #1, R2 #4)**: SIGKILL before `session/new` UUID registration and mid-SQLite-WAL transaction; verify context-renewal purge deletes ONLY the old UUID while leaving the replacement root conversation completely intact; verify old-Machine rollback fencing!
   - **A4 (Outward `acp_bridge.rs` v1 Plan Fidelity)** & **A5 (Orchestrator Model Grant `accounts.antigravity_orchestrator_grants`, `session_configuration.rs:65`)**.

### 3.2 Explicit Execution Mode, Full `[R3-3]` Linux Confinement, & Single-UUID-Safe Per-Session Storage (R1 #1,#5; R2 #2,#4; R3 #1,#2,#3)

1. **Explicit ACP launch mode**. The signed Provider profile supplies exactly one `--cowboy-execution-mode` argument. This uses the existing launch contract across retained Workers. The proxy checks the mode, managed profile and private execution descriptor before touching the account policy or starting `agy`. A missing, unknown or mismatched mode exits 64 after reporting an ACP startup error.
   - `split-execution` requires the ordinary execution binding and the installed launcher requires `COWBOY_EXECUTION_DESCRIPTOR`.
   - `managed-read-only` requires the signed read-only profile and its managed execution binding. The Target's profile still has to agree during readiness.
   - `direct-native` is refused until a verified colocated binding and a live per-launch attestation are available.

2. **Linux confinement prerequisite `[R3-3]`**. The [current architecture](architecture/04-providers.md#colocated-direct-native-antigravity) uses daemonless user units and a shared account-native home. The retired `account_sandbox_v1` launcher cannot supply confinement. Design a supported platform supervisor with separate identities, protected policy and credentials, workspace mounts appropriate to the role, closed IPC and process boundaries, and verified egress. A1 must cover hook-independent denial for restricted tools, including access to the account's own credentials. If the vendor's tool and credential access cannot be separated, keep that role unavailable. For writable Option 2A, add a Linux canary proving isolation from sibling accounts, other providers' credentials, host state and out-of-unit launches, with hooks disabled and synthetic data. The own-account exception is limited to the interactive role already specified in §3.0.

3. **Shared native HOME and single-UUID purge (R3 #1)**. Every credential-owning operation uses the vendor-managed account `native/home`. Matrix never places credentials into a session directory by copying, moving, linking or mounting them. Defer per-session HOME until vendor support and custody are established. Record UUID ownership and layout before dispatch, and reconcile interrupted registration conservatively. A purge deletes only the claimed UUID's conversation database and sidecars, annotation and brain artifacts, using bounded path resolution and the existing live-reference checks. Test context renewal with both UUIDs present and retain replacement history. Fence purge dispatch on a Controller/Machine capability when any new layout or purge contract requires compatible readers. Preserve legacy shared-layout records and never remove the shared home during a conversation purge.

### 3.3 Native Approval Final Enforcement Point & Safe Plan-Mode Transition (R1 #2; R2 #3; R3 #4)

- **Hard Plan-Mode Refusal**: Plan/restricted modes refuse mutating tools immediately without forwarding an owner approval prompt.
- **Single-Use Bound Grants**: Bind every forwarded approval grant to `(authenticated_tool_name, unique_invocation_id, owner_epoch, turn_id, canonical_final_args_digest, mode_generation)`, consumed atomically on first dispatch (two concurrent identical calls require two separate grants).
- **Mode-Switch Plan Confinement (R3 #4 — CRITICAL)**:
  - Because `agy` command hooks can fail open on parse/config errors (`launch.mjs:304`), simply revoking grants while keeping a writable mount on a Direct-Native parent is NOT sufficient to establish a read-only `plan` mode boundary!
  - When a live writable Direct-Native parent transitions to `plan` mode:
    1. Increment `mode_generation`, revoke all pending approval prompts, and drain/cancel running writable native work;
    2. **Transition the session into a separately confined read-only worker process** (using Section 3.2.2 Colocated `managed-read-only` OS sandbox with `BindReadOnlyPaths=<worktree>:/workspace`) BEFORE acknowledging `plan` mode to the client;
    3. If transitioning to a read-only process is unavailable or fails (and `1.5.22` lacks a verified immutable denial), **refuse the `plan` mode switch** rather than acknowledging an unenforced writable `plan` mode!
    4. Test a deliberately missing hook on the **first invocation after switching into `plan` mode** and prove OS write denial holds.
- **Probe P2 Fallback**: For any native operation where P2 does not prove an immutable post-approval final enforcement point, keep it mediated through Matrix's facade (`Facade.answerOnce`) or deny it.

### 3.4 Durable colocated binding and workspace preparation (R3 #11)

The static review `call-c16ead8f89fdc8c866459d6a` identified pre-CAS recovery and uncertain commit handling as high risk. Stage the wire and Store contracts first. Ordinary registration continues to use its existing records. A finalized colocated record remains non-runnable until Controller, Machine and Worker support the admission contract.

- `ColocatedPendingV1` binds a fresh preparation ID to the session, Machine, workspace, source path, and named Antigravity account. The Store returns the current auth and Provider generations before a preparation request and checks them at finalization. After a generation change, the pending intent can be retried with fresh evidence. A finalized worktree binding survives re-login and Provider reload, and launch admission must use the current generations. Future registration must await the durable insert. Require the exact signed direct-native profile and compatible capabilities before enabling that writer. Keep legacy SQL NULL, split bindings, target-local managed children and Automation records on their existing paths.
- `ColocatedBindingV1` retains the exact pending intent plus the verified isolated worktree and its Machine-attested incarnation. Reject shared roots, foreign worktrees and a cwd at, below or above the source path. Resolve any alias through the Machine before persisting the canonical source. Both records have closed fields. Managed children keep their existing dedicated bindings.
- The PG and SQLite transaction compares the decoded pending intent and cwd under the same lock used by Trash, then writes cwd and binding together. It preserves custom titles. The driver reads the durable record before asking the Machine to prepare and after any uncertain commit. An accepted successor is adopted as stored. A competing reply for the same intent returns the stored winner. An insert retry recognizes the finalized successor only for the exact creation intent. Trash pauses preparation and retains its binding. After Restore, await the Hub store barrier before rechecking the row. Missing or permanently deleted rows have a separate outcome.
- Before enabling a writer, add Controller recovery and publication. A restored pending session resumes when the Machine connects even if status is Exited. A known preparation failure waits for explicit Retry, Reload or Send. Queued dispatch waits for preparation and revival refuses both record phases until admission is supported. Publish cwd, binding and Code incarnation together and share a closure fence with permanent deletion. Trash temporarily blocks preparation and Restore rechecks the durable row.
- Require a Machine reply that attests the session, worktree and incarnation before enabling production finalization. At launch, independently verify live per-launch capability and confinement. Retain the durable identity on revival.

### 3.5 Hybrid Tier A/B Subagents: Uniform `(write, mcp)` Confinement & Deadlock Prevention (R1 #4; R2 #6; R3 #5,#10)

- **Decision**: Use **Hybrid Tier A/B** in Direct Native Mode (block/hide `agy` built-in `invoke_subagent`, `swarm`, `run_workflow`).
- **Uniform 4-Combination Matrix for BOTH Tier A AND Tier B (`subagents.rs:835`, `worker_execution.rs:124` — R3 #5)**:
  Derive both OS confinement AND MCP channel policy strictly from the child's trusted `(enable_write_tools, enable_mcp_tools)` policy (`SubagentLaunchPolicy` for Tier B; definition policy for Tier A):
  1. `(write=true, mcp=true)`: Writable worktree (under Option 2A/2B policy) + full permitted MCP channel;
  2. `(write=true, mcp=false)`: **Writable** worktree (under Option 2A/2B policy) + MCP channel disabled (fixes Rev 3 contradiction!);
  3. `(write=false, mcp=true)`: Separately confined **read-only OS sandbox** (`BindReadOnlyPaths=<worktree>:/workspace`, full `[R3-3]` profile, NEVER sharing writable parent process!) + read-only-filtered MCP channel;
  4. `(write=false, mcp=false)`: Separately confined **read-only OS sandbox** (`BindReadOnlyPaths=<worktree>:/workspace`, full `[R3-3]` profile) + MCP channel disabled!
  - Test ALL 4 combinations for BOTH Tier A and Tier B (including proving a colocated read-only Tier B child cannot write to its worktree even with hook disabled!).
- **Independent Storage Identity & Deadlock Prevention for Separately Confined Tier A Children (R3 #10)**:
  - Before spawning a separately confined Tier A child process, the broker MUST allocate a distinct **`child_launch_id`**, dedicated non-credential state and ownership record, parent-turn ownership `(parent_session_id, parent_turn_id)`, broker worker pin, and confirmed cgroup/unit subtree cleanup record (NEVER reusing the parent's `cowboy_session_id` storage lock!).
  - **Serialized-Credential Deadlock Guard**: Under serialization, reject any child requiring a second credential-owning process before admission or wait. A read-only Tier A child cannot share a writable parent. Refuse same-account Tier B start/send and competing managed calls before creating work or waiting. The runtime reports unavailable separate child confinement and refuses a live writable-to-plan transition unless an independently confined transition can be established.

### 3.6 Direct Native Background Command Pinning & Start-Correlated Idle Release (R1 #7; R2 #8; R3 #9)

- Native `run_command` + `manage_task` remain native under Option 2A (mediated under Option 2B).
- **Start-Correlated Pin Acquisition & Fenced Release (R3 #9)**:
  - Acquire pin `(worker_epoch, activity_generation)` under the broker's hibernation-admission mutex BEFORE dispatching a turn (and immediately upon detecting any `1.5.19` quiet auto-resume start!).
  - Require Pre-Code Probe P3 to verify how `Stop` correlates to the exact execution start (including autonomous auto-resume and same-process children). Bind the captured start generation at execution start — NEVER read "current" generation when a delayed `Stop` arrives!
  - **Fail-Safe Ambiguous Rule**: If `1.5.22`'s `Stop` callback cannot be correlated unambiguously to an exact `(worker_epoch, activity_generation)` (or if quiet auto-resume starts without a correlatable start token), **retain the worker pin until explicit reconciliation or confirmed worker reap**!
  - Test a delayed old `Stop` callback racing a new turn start and hibernation admission.
- **Honest Outcomes**: Observed `direct_native_observed` rows report `stop_capability: "none"`, `output_capability: "none"`, and when settled via conversation-wide `Stop.fullyIdle == true` without task-specific exit evidence, report `outcome_detail: "ended (exit status unknown)"`, `reporting_freshness: "unreported"`.

### 3.7 Incremental Repeated-Flag Allowlist & Capability-Gated MCP Demotion (R1 #16,#19; R2 #15, disp #19)

1. **Repeated `--provider-runtime-machine` Flags (`src/serve_args.rs:226`)**:
   - Retain `ovh` and expand incrementally using **repeated flags** (NEVER comma-separated):
     `--provider-runtime-machine antigravity=ovh --provider-runtime-machine antigravity=hawk`
     (then add `--provider-runtime-machine antigravity=falcon` after Falcon passes canary acceptance).
   - Validate generated Columbus NixOS systemd ExecStart args in test before activation; preserve existing OVH session bindings on rollout/rollback; gate new launch/task fields on worker-generation acceptance (`flake.nix:1029`).
2. **Capability-Gated MCP Demotion (`agent_api.rs:388`, `antigravity-acp/launch.mjs:494`)**:
   - Key cached help payloads in `agent_api.rs:388` AND actual provider prompt-guidance producers (`antigravity-acp/launch.mjs:494` and sibling guidance builders) on `session_capability_revision`.
   - Omit `commands.*` from default `help("index")` only when `native_bg_commands_ready && !has_active_durable_jobs`; omit `subagents.*` only when `native_subagents_ready && !has_active_durable_jobs` (Antigravity Hybrid Tier A/B keeps `subagents.*` visible); omit `swarm.*` when no swarm is active. Explicit `help("commands")` / `help("subagents")` stays callable for recovery.


### 3.8 Single-account development and admission

The static review `call-37c8e16c19f4d81bf4ff342f` returned `needs-attention`. OVH's successful usage observation was on Provider 0.2.63 / agy 1.5.20. P4 remains open for 1.5.22. The dedicated-account and soak requirements in [requirements.md](requirements.md) remain in force. Preserve OVH's existing Revision 6 placement and concurrency policy. Hold the 1.5.22 upgrade on OVH and keep new Linux and Darwin admission closed pending the applicable acceptance gates.

Local work may advance on mode validation, binding CAS, scoped shared-layout purge, effective-argument approval binding, refusal paths, worker pins, capability-gated MCP presentation and synthetic confinement fixtures. Production isolation changes require a reviewed supervisor design and runtime evidence. Keep per-account placement bound to its enrolled native login and required OVH egress. Refuse cross-Machine fallback and leave multi-Machine sign-in for the same Google identity outside this rollout. Add no runtime-machine flags before acceptance.

For the proposed serialized profile, the resident Machine broker owns admission per native account and provider across retained generations. The Controller must require a compatible broker and bind the profile to one Machine, including during reconnect and rollback. All credential-owning operations, including workers, usage, login and logout, share the same admission boundary. Reserve durably before spawn with an operation ID and monotonic fence. Acquire once and return typed busy status on contention. Take the account fence before auth state and journal locks. Release those locks before any stop or wait. Usage reports busy without preempting the holder. Logout and an explicit owner stop use stop-and-confirm. A replacement worker inherits the reservation only after the predecessor's entire tree is confirmed gone.

Reconcile intent, ownership and exit evidence on broker restart. Hold the reservation until confirmed whole-tree exit for the exact lifetime or a proven reboot of its Machine. Unknown spawn or exit retains ownership. A cancelled operation cannot advance its reservation or dispatch with a stale epoch. Expose the holder and confirmed stop path so pinned work cannot silently strand the account. Cover simultaneous claimants, cancellation across reservation and spawn, broker restart, unresolved exit, surviving background work and logout while pinned in synthetic scenarios before activation.

---

## 4. Phase 2.2B — MacBook Air / Darwin Support (Independent 5-Gate Track)

**CRITICAL**: Do **not** add `--provider-runtime-machine antigravity=macbook-air` or enable macOS Antigravity auth until **all 5 gates** pass! Phase 2.2B is independent of Phase 2.3 (Codex D1 & Claude D2) and MUST NOT block Phase 2.3.

### 4.1 Gate 1: Isolated OS Credential Context & Disposable-User Personal Canary (R1 #3; R2 #5)

- **Never mutate `SecKeychainSetDomainSearchList`**.
- Require either a verified vendor-supported per-account file credential backend in `agy 1.5.22` (`mac_arm64`), OR a dedicated OS credential context per Matrix account (e.g., isolated macOS local user / security session unable to see or modify the operator's `login.keychain-db`).
- Fix `launch.sh:79` & `provider.json:407`: require explicit ACP logout RPC success AND verify real vendor account identity/unauthenticated state directly from `agy` (never infer logout from absence of Linux token file!).
- Run the canary in a **disposable macOS user context** with 1 personal-login canary + 2 disposable Matrix accounts testing login, logout, concurrent refresh, locked Keychain, and LaunchAgent restart.
- Explicitly classify Darwin Antigravity as interactive-login-only (excluded from unattended post-boot automation per `docs/requirements.md:103`) unless a non-Keychain vendor backend works headlessly after reboot.

### 4.2 Gate 2: Per-Platform & Per-Operation Policy Across All 6 Operations (R1 #15; R2 disp #15)

- Model policy per `(os, operation)` across `launch`, `login`, `logout`, `probe`, `browser`, `usage` (`host_usage.rs:124`, `provider-sdk`, `provider-ui/src/index.ts`, `machine_broker.rs:3236`, `network_policy.rs:75`, `native_usage.rs:189`, `named_native.rs:463`, `browser/network.rs:415`).
- Keep Linux strict fail-closed `ipv4_only_v1`; model Darwin preference separately (never claiming DNS ordering enforces IPv4 for `agy`); report Darwin usage cleanly as `unavailable` until a Darwin-native probe with ownership/cleanup is verified; sync `PROVIDER_SDK_VERSION` and add an **old-host / new-manifest compatibility test** before activation.

### 4.3 Gate 3: Darwin 104-Byte Short Private Socket Root for BOTH `facade.sock` AND `owner.sock` (R1 #22; R2 disp #22)

- Move BOTH `facade.sock` (`launch.mjs:583`) AND `owner.sock` + crash-cleanup discovery (`launch.mjs:390-425`) into a short private socket root (`/tmp/cb-agy-XXXXXX/`, `0700` owner check, mirroring `plugins/claude-code/runtime/launch.mjs:428`).
- Enforce `Buffer.byteLength(socketPath) + 1 <= (process.platform === "darwin" ? 104 : 108)` with exact boundary unit tests (`103` path bytes passes, `104` path bytes fails on Darwin) and long `the Darwin per-user temporary directory` `TMPDIR` coverage.
- The Gate 3 socket tests ran on MacBook Air (Darwin arm64) with a long `TMPDIR`. Both socket paths stayed within the private runtime root. The boundary tests passed, and crash cleanup removed only the private directory with a confirmed dead owner.

### 4.4 Gate 4: Darwin Machine MCP Transport Parity (R1 #11)

- Implement Darwin Unix-socket Machine MCP transport in `connection_extensions.rs:123` with parity tests, OR explicitly attest `matrix: false, user_mcp: false` in Darwin per-launch capability attestation (never advertise unsupported MCP servers).

### 4.5 Gate 5: Darwin OS Confinement per Advertised Role & Token Canary (R2 #5; R3 #2,#5)

- For **each** role advertised on Darwin:
  - **Read-only roles** (`managed-read-only`, read-only Tier A/B children, `split-execution`): require a verified macOS OS confinement profile (e.g., Seatbelt / dedicated restricted user) with a passing hook-disabled test proving denied workspace writes, denied host/sibling reads, denied unauthorized IPC, AND denied disposable-credential reads!
  - **Writable `direct-native`** (Option 2A vs 2B): test sibling-account isolation, host boundary, and (under Option 2B or vendor-separated credentials) hook-disabled disposable-credential read denial (fixes Rev 3 contradiction — writable `direct-native` is NOT tested for denying workspace writes!).
- **Admission Rule**: Disable EVERY role on Darwin at admission that lacks a passing Darwin confinement test (e.g., ship interactive `direct-native` only on MacBook Air while routing managed reviews/calls and split sessions to Linux Hawk/OVH).

---

## 5. Phase 2.3 — Negotiated ACP v2 Driver (Codex First, Then Claude)

**Dependency Note**: Phase 2.3 D1 (Codex) depends ONLY on Phase 2.1 shared task contracts and may start immediately after Milestone 2.1 without waiting for Phase 2.2A or 2.2B!

### 5.1 SDK v2/v1 Negotiation, `-32022` Policy, Fresh-Connection Downgrade, & Outward v1 Editor Bridge (R1 #12; R2 #10)

- **Files**: `src/acp.rs`, `src/acp_process.rs`, `components/cli/src/acp_bridge.rs:655,1645`.
- Offer ACP v2 (`unstable_protocol_v2`) ONLY for allowlisted adapters & profiles (D1: `codex`; D2: `claude-code` after Section 5.3; `antigravity` remains v1).
- **Initialize Downgrade & Error Table**:
  1. SDK `LowerVersion` (`v2_connection.rs:35`) -> tear down uninitialized v2 transport, open a **fresh v1 connection**, complete v1 `initialize` BEFORE `session/new`/`session/load`/`session/prompt`.
  2. JSON-RPC **`-32022` (`ErrorCode::UnsupportedProtocolVersion` / `UnsupportedProtocolVersionErrorData`)** -> if v1 is advertised in supported versions, open a fresh v1 connection (bounded once, never looping); otherwise fail closed with structured protocol-mismatch diagnostic.
  3. Malformed reply -> hard startup failure (no silent downgrade).
  4. Transport EOF/timeout -> bounded startup retry/failure.
- **Canonical Event Normalization**: Normalize BOTH v1 & v2 upstream notifications into Matrix's canonical internal schema BEFORE Store/Hub persistence, and project valid v1 events to Matrix's outward v1 editor bridge (`acp_bridge.rs:655,1645`) and one-shot CLI client so no v2 update is silently dropped.

### 5.2 D1 — Codex `2.13.0` ACP v2 Decoupled Open Run, Orthogonal Axes, & `idempotencyKey` (R1 #10; R2 #10; R3 #8,#14)

- **Files**: `src/acp.rs:4201`, `src/acp_prompt_finish.rs:112`, `src/acp_session_conformance_tests.rs`.
- **Decoupled Open Run + Three Orthogonal Axes (R3 #14)**:
  1. **Open Run & Settlement Receipt** (independent of foreground state!): Tracks `{ run_id (cowboy_turn_id | autonomous_cycle_id), prompt_idempotency_key, settled: bool, usage_consumed: bool }` across ANY foreground state (`Running`, `RequiresAction`, `Unknown`, disconnect, or `Replaying`)!
  2. **Prompt Delivery Axis**: `None | Sending { run_id, idempotency_key, cmid } | Accepted { run_id, message_id } | Ambiguous { run_id, idempotency_key }`.
     - Carry a durable ACP **`idempotencyKey`** on every `session/prompt` insertion so retry after ambiguous transport loss is idempotent instead of duplicating the prompt!
  3. **Foreground Activity Axis**: `Idle | Running | RequiresAction { pending_ids } | Unknown`.
     - Legal when `Running` precedes `session/prompt` ack; legal for self-started autonomous turns without prompt ack; **settles open run cleanly on BOTH `Running -> Idle` AND `RequiresAction -> Idle`** (e.g., cancellation while blocked on permission/elicitation!), AND reconciles an authoritative resume snapshot against the open run receipt **exactly once** if a disconnect hid the live idle transition (preserving `unknown` outcomes when `stopReason` is absent per `client.rs:2316`)!
  4. **Connection Replay Axis**: `Live | Replaying { buffered_snapshots }`.
     - Buffer pre-response authoritative snapshots during `session/load`/`session/resume` (do NOT suppress them at `acp.rs:4201`); tag replay snapshots so repeated historical `stopReason` / `usage` NEVER double-settles or double-counts usage!
- **Per-Owner Background Aggregation (R3 #8)**:
  - Each ACP session's `background: null` marks that session's pin entry unsynchronized (`worker_pinned_background_tasks = None`); `background: []` clears ONLY that session's pin entry (worker emits `Some(0)` ONLY when every session/child/source in that worker is synchronized and empty!).
- **Separate Cancellation Scopes**: Queued prompt withdrawal, foreground turn cancel, and individual terminal/background-task cancel.
- **Managed v2 Gate & Conformance Tests**: Gate Codex managed profiles (`review`, `calls`, `image`) on passing v2 tests against installed `codex-acp 2.13.0` covering auth, resume, read-only enforcement, structured output, **cancellation while blocked in `RequiresAction`**, **disconnect immediately before idle**, and child A `[]` alongside active sibling B!

### 5.3 D2 — Claude Code `0.114.0` Source-Built v2 Delta & Waiter-Held Target-First Bash Stop (R1 #13,#14; R2 #11,#12; R3 #15)

1. **Source-Built Claude v2 Extensions via `tools/third-party.ts` (`third_party/claude-agent-acp/upstream.json:11`, `plugins/claude-code/runtime/launch.mjs:1770`, `src/acp.rs:2728` — R2 #12)**:
   - Implement Matrix's v2 extensions (`_session/steering`, `advertiseCurrentTurn`, `installPostEditDiagnostics`, `installConfigurationEquivalence`, `disableIdleCompaction`, autonomous-cycle detection, managed read-only restrictions) as tracked source-built deltas exported via `bun tools/third-party.ts export claude-agent-acp` (or signed versioned adapter wrapper built in `provider-runtime`) for `claude-code`, keeping `claude-deepseek` independently pinned.
   - Run all traces (normal turn, self-started cycle, mid-turn `_session/steering`, post-edit diagnostics, managed read-only enforcement, cancellation) against the **assembled release artifact**.

2. **Remote Claude Bash: Execution-Keeper Three-ID Binding & Zero-False-Completion Stop (`context-mod.js:620,635`, `tools.mjs:4523,4622`, `plugins/claude-code/relay/src/main.rs:127,140` — R2 #11; R3 #15)**:
   - **Keeper Architecture**: Model remote Claude background Bash jobs under `source: "remote_claude_keeper"` via a dedicated keeper-process passive reader and Target-first cancellation route (not `background_commands` store rows).
   - **Durable Three-ID + Lifetime + Termination-Cause Ledger**:
     - Persist `(acp_terminal_or_tool_use_id <-> claude_native_task_id <-> target_keeper_process_id)` with `(native_owner_session_id, owner_epoch, target_keeper_lifetime_id, termination_cause: null | "owner_cancelled" | "natural_exit" | "lifetime_lost")` (reconciling partially created mappings). Target keeper state is authoritative owner in Unified Task Registry.
   - **Fix Premature Waiter Exit & Bridge-Error Exit (R3 #15 — CRITICAL)**:
     - **Remove** the 6-bridge-error premature exit in `plugins/claude-code/relay/src/main.rs:127`! Treat bridge transport failures as `unconfirmed` (retry/hold waiter until real Target evidence or confirmed keeper lifetime loss — NEVER exit without Target confirmation!).
     - Across BOTH Rust (`relay/src/main.rs`) and JS (`tools.mjs:4523,4622`), distinguish:
       1. `cancel_requested`: cancellation intent persisted (`termination_cause = "owner_cancelled"`) -> **waiter MUST stay held**!
       2. `unconfirmed`: transport/mapping uncertain -> **withhold Stop (`stop_capability: "none"`)**, keep waiter held until reconciled!
       3. `confirmed_terminal` (`natural_exit`): Target process exited naturally -> waiter exits cleanly once, producing **exactly 1** completion turn!
       4. `confirmed_cancelled` (`owner_cancelled`): Target process group confirmed exited/killed -> **KEEP WAITER HELD while native `TaskStop` (`context-mod.js:635`) is sent and acknowledged by Claude, THEN reap the waiter** so native Claude NEVER treats waiter exit as a completion and starts **0** spurious completion turns!
       5. `confirmed_lifetime_lost`: Target keeper lifetime confirmed dead -> waiter exits with lifetime-lost status.
   - **Verification**: Integration test with two concurrent remote Claude background Bash jobs (`Job A`, `Job B`) across execution-transport reconnect: (a) owner Stop on `Job A` confirms Target `Job A` exit AND native `TaskStop` ACK before reaping waiter -> produces **0** completion turns; (b) `Job B` finishes naturally -> produces **exactly 1** completion turn; (c) 6+ transient bridge errors do NOT prematurely exit waiter; (d) uncertain recovery withholds Stop.

---

## 6. Phased Execution Order & Milestone Exit Gates

Execute milestones in dependency order with the local-work exception in §3.8 (**Milestone 2.3 D1 depends only on 2.1 and MUST NOT wait for 2.2B**). Commit each milestone cleanly on `task/acp-upgrade-and-native-bg` only after its foreground exit gate passes:

1. **Milestone 2.1 (Workstreams B-fixes + A5 + C1–C3)** *(Ready to start immediately)*
   - Deploy compatible readers (Postgres + SQLite migrations for `subagent_turns` & `session_worker_task_observations`, wire `Option` fields, `reports_worker_pins`) before new writers.
   - Exit Gate: Antigravity JS tests (incl. R3 #16 redelivery/stream-ID reuse) + Rust/PG/SQLite tests (21-consumer matrix, R3 #6 Trash serialization & idle dirty-child restore, R3 #7 4-caller unified Stop & ACP delivery reconciliation, R3 #8 >5m Target loss & sibling `[]`, R3 #13 Controller restart stale retention & boot epoch, passive `GET /output` + `no-store` + Viewer `403`) + Web tests + `contracts/agent-api-coverage.json` + foreground `nix develop -c just check-compact` exit `0`.
2. **Milestone 2.3 (Negotiated ACP v2: D1 Codex -> D2 Claude)** *(D1 can start immediately after Milestone 2.1)*
   - **D1 (Codex)**: `LowerVersion` & `-32022` fresh-v1 downgrade + canonical event normalization + outward v1 `acp_bridge.rs` + decoupled open run + orthogonal axes + `idempotencyKey` + `RequiresAction -> Idle` & disconnect-before-idle tests + managed v2 profile tests + foreground `nix develop -c just check-compact` exit `0`.
   - **D2 (Claude)**: Source-built `claude-agent-acp` v2 delta via `tools/third-party.ts` (`_session/steering` + extensions, `claude-deepseek` pinned) + keeper-backed 3-ID Bash Stop + 0-turn-cancel / 1-turn-natural / >6-bridge-error waiter tests + assembled-release traces + foreground `nix develop -c just check-compact` exit `0`.
3. **Milestone 2.2A (Antigravity Direct Native on Linux: Hawk -> Falcon)** *(Option 2A selected in §3.0. Local work and production gates follow §3.8.)*
   - Stage 1: Retain P1–P3 evidence and the partial P4 record under `docs/experiments/`. Keep live P4 acceptance open.
   - Stage 2 (Code + Post-impl Canary): Implement `[R3-3]` OS confinement, single-UUID purge in the shared native layout with capability fencing, bound approvals + plan-mode RO process switch, `ColocatedPendingV1 -> ColocatedBindingV1` CAS, uniform 4-combo Tier A/B confinement + child-launch deadlock guard, start-correlated worker pin, and capability-gated MCP demotion -> pass foreground `nix develop -c just check-compact` exit `0` + Canary Acceptance A1–A5 on isolated Hawk canary + verify generated Columbus repeated `--provider-runtime-machine` flags before expanding `ovh` -> `ovh + hawk` -> `ovh + hawk + falcon`.
4. **Milestone 2.2B (MacBook Air / Darwin Support — Independent 5-Gate Track)**
   - Exit Gate: All 5 Darwin Gates pass (Gate 1 disposable-user credential canary, Gate 2 per-`(os, operation)` 6-op policy + old-host compat test, Gate 3 104B short root for `facade.sock` + `owner.sock`, Gate 4 Darwin MCP transport or explicit capability flag, Gate 5 Darwin OS confinement per advertised role with unconfined roles disabled at admission) + foreground `nix develop -c just check-compact` exit `0` before adding `macbook-air`.
