# Stage 3: Matrix-Hosted Swarm — Durable Multi-Agent Board, Owner-Paced Wakeup, Worktree Roster & Trusted Launch Policy

> **Superseded in part.** The Controller's swarm tables, coordinator and reconciler are gone. Swarm state now lives in the `swarm` Pack's actor, and a worker is a durable subagent. See `req-e1000r` in [`managed-calls-and-delegation.md`](../specs/domains/execution/managed-calls-and-delegation.md) and `req-sw4rm7` in [`chg-zvd8v2`](../specs/changes/chg-zvd8v2-actor-abi-v1/spec.md). Depth-2 helpers, `fork`, screenshots, coordinator wakeups and the stall watchdog were not carried over. The Machine, worker and MCP facade parts still apply.

**Status**: Design Revision 5 (finalized pre-implementation spec; closes all findings across 3 high-risk design reviews: `call-62588e2aab73521c2b5d19ca`, `call-b4676434d7e5171307eaa238`, and `call-ba1e8a3b72a1a5d2ddbc661b`)
**Scope**: Stage 3 (`feat/stage3-cowboy-swarm`) following Stage 1 (`docs/antigravity-d3-background-commands.md`, Machine protocol 57) and Stage 2 (`docs/antigravity-m3-complete-subagents.md`, Machine protocol 58, live-accepted on `antigravity 0.2.56`).
**Out of scope**: Stage 4 (Target-hosted `run_workflow`) and native ACP `session/fork` support in `agy` upstream (handled cleanly via bounded transcript-snapshot handoff today, with forward-compatible hook for future native fork).

---

## 1. Problem Statement & Goals

Native Antigravity (`agy`) exposes a built-in Swarm surface (`swarm`, `post_message`, `read_board`, `swarm_wait`, `claim_next`) plus companion `swarm_pane` (Overview plan + screenshot timeline) and `swarm_monitor` (3-minute `schedule` cron stall watchdog). In Matrix today (`hook.mjs:103-107`, `docs/antigravity-real-accounts-design.md:1572`), all of these built-ins are denied because:

1. **Wrong machine & empty workspace**: `agy` runs inside a unit-private empty directory on the runtime Machine (Studio), not on the Target Machine (Workshop) where the user's Git repository lives.
2. **Process-bound lifetime violates Studio hibernation**: Native swarm workers and `swarm_wait` / `schedule` monitors live inside one `agy` process tree, which Matrix hibernates on idle (`MemoryMax=8G`) and stops on turn end (`Ledger` invariant: no Target Machine execution outside an active turn).
3. **No durable shared state or observability**: Native `.system_generated/swarm/plan.json` and in-process message boards are invisible to Matrix's Controller, Web/Desktop UI, crash recovery, Clear/Delete fences, and provider-account controls.
4. **No safety or resource-cap enforcement**: Unbounded worker spawning, recursive helpers, or peer `@mention` ping-pong loops would exhaust Studio memory and consumer account quotas.

**Goals of Stage 3**:
- Deliver **Matrix-Hosted Swarm** as a Controller-owned, durable multi-agent orchestration layer over Matrix's existing execution, worktree (`Action::Prepare`), and durable notice-delivery primitives.
- **Zero `matrix-execution-host` or `executorDigest` changes**: Reuse existing Target Machine `Action::Prepare` (protocol 54 `base_session_id` + `include_uncommitted`) and `Action::Close`. Add one additive trusted worker launch gate (`SWARM_LAUNCH_POLICY_PROTOCOL_VERSION = 59` on `MACHINE_PROTOCOL_VERSION`) so Swarm worker permissions, read-only enforcement, depth limits, and extension allowlists travel through trusted launch input (`StartSession.swarm_policy` -> `--swarm-policy` -> 0600 execution `descriptor`), never optional Matrix MCP.
- **Eliminate blocking `swarm_wait` turns and LLM monitor crons**: Replace blocking waits with **Owner-Paced Async Wakeup** (capacity-gated `NoticeKind::Swarm` notices tracked by per-channel `delivered_seq` so digests are never re-delivered), and replace the native 3-minute `swarm_monitor` LLM worker with a **zero-token deterministic Controller Stall Watchdog**.
- **Fit cleanly inside `agy`'s 64 KiB MCP tool budget**: Expose a tight **2-tool MCP facade** (`Swarm` + `SwarmBoard`, ~2.2 KiB total schema) gated dynamically via `matrix_status` / `capabilities.experimental.cowboySwarm`.
- **Full SQLite + PostgreSQL parity**, crash-safe single-driver `PreparationV1`, non-circular confirmed cleanup, unified machine-wide child capacity caps (shared atomically with Stage 2 Tier B subagents under one global lock order), and first-class Web/Desktop Swarm Pane UI (Overview + Roster + Live Board + Owner steering).

---

## 2. Architecture Overview

### 2.1 Relationship to Stage 2 (M3 Durable Subagents)

Stage 2 (`subagents`) and Stage 3 (`swarms`) are complementary orchestration layers that share Matrix's underlying session, worktree, capacity-cap, child-isolation, and notice infrastructure without conflating their semantics:

| Dimension | Stage 2 — Durable Subagents (`M3`) | Stage 3 — Matrix-Hosted Swarm |
|---|---|---|
| **Topology** | Strictly star-shaped depth-1 (Parent <-> Child) | Coordinator (`depth=0`) + named workers (`depth=1`) + helpers (`depth=2`) over a shared durable Message Board |
| **Communication** | Direct `SendSubagentMessage` + 1:1 completion notice to parent | Append-only `#seq` Message Board with channels, per-channel `(last_read_seq, delivered_seq, pending_wake_seq)` cursors (`swarm_read_cursors`), `@mention` / `@all` routing, task queue (`claim_next`), and capacity-gated multi-member async wakeups |
| **Worker capabilities** | Leaf-only (`matrix_execute` completely blocked on worker) | Scoped `swarm.*` board/roster actions allowed in worker `extension_broker.rs` + Controller `agent_api` (`depth=1` may spawn/manage own helpers; `depth=2` board-only) |
| **Workspace modes** | Tier A `inherit` (in-turn proxy); Tier B `share` / `branch` | Durable `inherit` (read-only snapshot worktree), `share` (clean HEAD worktree), `branch` (dirty working-tree worktree) |
| **Runtime identity (worker-only)** | `SessionMeta.subagent_parent_id` + `SessionMeta.subagent_policy` + `StartSession.subagent_policy` (protocol 58) | **Workers only** carry `SessionMeta.{swarm_id, swarm_coordinator_id, swarm_member_id, swarm_member_name, swarm_policy}` + `StartSession.swarm_policy` (protocol 59). **Coordinators NEVER carry these `SessionMeta` fields** (looked up via `swarms.coordinator_session_id`). |
| **Shared child guard** | Unified `Hub::is_orchestrated_child` / `SessionMeta::is_orchestrated_child` predicate (`subagent_parent_id.is_some() || swarm_member_id.is_some()`, plus `is_managed_child` where applicable) enforced by a grep-ratchet test | Same unified predicate (zero drift between Stage 2 and Stage 3 gate coverage) |
| **Machine capacity pool** | Shared `store::child_capacity::check_machine_child_caps_tx` helper (`MAX_ACTIVE_DURABLE_CHILDREN_PER_MACHINE = 8`, `MAX_TOTAL = 32`) with one global lock order across BOTH `subagent_sessions` and `swarm_members` | Same shared helper used on `swarm.add` AND `admit_swarm_wake_tx` (`waiting -> working`) |
| **Stall recovery** | 30 s reconciler settles stuck turns | 30 s reconciler settles stuck turns + drains deferred cap-blocked wakeups + recovers missed coordinator/worker wakeups + deterministic 180 s Stall Watchdog notice to coordinator (including hibernated coordinators) |

### 2.2 Component Boundaries

1. **Controller (`components/server-runtime/src/server/swarms.rs` + `swarms/reconcile.rs`)**:
   - Single source of truth for Swarm lifecycle, roster, message board, channels, per-channel read/delivery cursors, task queue, Overview plan, capacity-gated wakeups, turn/wakeup budgets, model switches, context-snapshot forks, and stall detection.
   - Reuses `execution::sessions::schedule` as the **sole driver** of `Action::Prepare` (same crash-safe `PreparationV1` contract as Stage 2 §5.3).
   - Integrates into `NoticeKind::Swarm` (`swarm-notice:<swarm_id>:<participant_id>:<wake_generation>`) in `managed_calls/notice_delivery.rs` reusing the exact shared `parent_session_id` / `completion_id` CAS columns.
2. **Store (`components/store/src/store/child_capacity.rs`, `swarms.rs`, `migrations/0106_swarms.sql`, `migrations/sqlite/0081_swarms.sql`, plus Stage 2 `subagents/queries.rs` cap & lock-order unification)**:
   - Additive tables (`swarms`, `swarm_members`, `swarm_messages`, `swarm_read_cursors`, `swarm_tasks`, `swarm_notices`), shared unified machine-cap helper (`child_capacity.rs`) wired into BOTH `subagents/queries.rs` and `swarms.rs`, `copy.rs` export/import, and both-sides retention hard-delete protection.
3. **Agent API (`components/server-agent-api/src/server/agent_api/swarm_actions.rs`)**:
   - Read-only `matrix_read` helpers (`cowboy.swarm.status()`, `cowboy.swarm.board(...)`, `cowboy.swarm.models()`).
   - Mutating `matrix_execute` actions (`swarm.add`, `swarm.post`, `swarm.read`, `swarm.claim`, `swarm.complete_task`, `swarm.model`, `swarm.kill`, `swarm.title`, `swarm.plan`, `swarm.close`) with strict server-side role/depth/immutable-ID ownership enforcement and idempotent `operation_id` replay.
   - Advertises `"swarm": { "enabled", "worktrees", "max_workers", "max_depth" }` in `agent_api::status` and `capabilities.experimental.cowboySwarm` in `matrix mcp initialize`.
4. **Wire & Machine (`components/wire`, `components/machine`, `src/worker_execution/`, `src/remote_runtime.rs`)**:
   - Additive `StartSession.swarm_policy: Option<SwarmLaunchPolicy>` gated by `SWARM_LAUNCH_POLICY_PROTOCOL_VERSION = 59` (`MACHINE_PROTOCOL_VERSION = 59`).
   - Exhaustive `remote_runtime.rs` gate covering `CoreCommand::EnsureSession`, `CoreCommand::RecoverExecutionSession`, and `CoreCommand::ReadmitAccountSession`.
   - Machine broker verifies worker binary supports `--swarm-policy` (`ensure_worker_accepts_swarm_policy`) and passes it at spawn.
   - `matrix-acp-worker` writes `descriptor.swarm_policy`, enforces `read_only_gate` when `!enable_write_tools`, and enforces the strict Swarm Worker extension allowlist in `extension_broker.rs`.
5. **Antigravity ACP Proxy (`components/provider-runtime/packages/antigravity-acp/`)**:
   - Compact 2-tool facade (`Swarm`, `SwarmBoard`) in `facade-tools.mjs` + `swarm-durable.mjs`.
   - `launch.mjs` parses `descriptor.swarm_policy` fail-closed before `initialize` (mutually exclusive with `descriptor.subagent_policy`).
   - `projection.mjs` & `hook.mjs` route `/swarm` and denied native swarm built-ins to `mcp_matrix_Swarm` / `mcp_matrix_SwarmBoard`, and remove the "swarm is unavailable" note when `swarm.enabled === true`.
6. **Web & Desktop UI (`web/src/`)**:
   - Server-side `session_broadcast.rs` + Web/iOS sidebar filter hide `swarm_member_id != null` / `is_orchestrated_child` sessions from top-level session lists.
   - Surfaces a **Swarm** section inside Desktop/Mobile Tasks View (Overview Plan + Screenshot Timeline, Member Roster with Transcript / non-destructive Stop & Resume / destructive Kill controls keyed on immutable `member_id`, and Live Channel Board with Owner Compose Box).

---

## 3. Domain Model, Roles & Semantics

### 3.1 Swarm Lifecycle & Identity

- **Cardinality**: At most **one active Swarm** (`state IN ('active', 'closing')`) per coordinator session at a time. When a Swarm reaches `closed` (all members `killed`/`failed` AND `cleanup_state = 'confirmed'`), the coordinator may start a new Swarm later; historical `closed` swarms remain inspectable in read-only history.
- **Implicit Creation**: Calling `Swarm(action: "add" | "title" | "plan")` on an eligible coordinator session with no active Swarm atomically creates the Swarm (`swarm_id = "swm-" + 32 hex`, `state = 'active'`). Calling `Swarm(action: "status")` with no active Swarm returns `{ active: false, members: [], latest_seq: 0 }`.
- **Coordinator Eligibility** (fail-closed):
  - Must be an ordinary user-owned session (`!system`, `!meta.is_orchestrated_child()`, `binding.managed().is_none()`).
  - Must NOT be closing or trashed; provider account must be active (not disabled/suspended/revoking).
  - Confirmed session mode must be unrestricted (not `plan` mode; same `is_unrestricted_mode` check as Stage 2).
  - Target workspace must satisfy `binding.workspace.is_isolated_for(&coordinator_session_id)`, target Machine protocol `>= 54` (`FORK_WORKSPACE_MODE_PROTOCOL_VERSION`), and runtime Machine protocol `>= 59` (`SWARM_LAUNCH_POLICY_PROTOCOL_VERSION`).

### 3.2 Roster Names, Immutable Participant IDs, Sharding & Depth-2 Hierarchy

- **Immutable Participant Identity vs Reusable Display Name**:
  - Every non-coordinator member receives an immutable `member_id = "swm-m-" + 32 hex`. The coordinator's immutable participant ID is `"coordinator"` (UI owner posts use `"owner"`, system notes use `"system"`).
  - **ALL authority, ownership, claim, cursor, notice, system-mention targeting, REST member routes, and post-idempotency keys store immutable `participant_id` (`member_id` or `"coordinator"`), NEVER the reusable `name`!** Display names (`name`, `spawned_by_name`, `claimed_by_name`, `sender_name`) are stored purely for rendering and resolved to the current active `member_id` only at interactive tool-call time (`Swarm` / `SwarmBoard` user-facing `@handle` resolution).
- **Member Name Grammar**: `^[a-z0-9][a-z0-9_-]{0,23}$`, explicitly forbidding `"all"`, `"coordinator"`, `"owner"`, `"system"`, and `"coordinator-*"`.
- **Reusing Killed Names**: Active/unconfirmed member names are unique per swarm via partial unique index `WHERE NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')`. Once a member reaches `killed` (or `failed`) with `cleanup_state = 'confirmed'`, the name may be reused for a fresh worker with a new `member_id` and new conversation — and because all ownership, tasks, notices, system targets, and REST routes key on immutable `member_id`, the new worker **cannot** inherit the dead predecessor's helpers, claimed tasks, stale notice slots, or stray Stop/Kill requests!
- **Sharded Spawning (`n` or `tasks`)**:
  - Single worker: `add(name: "backend", brief: "...")` -> spawns `"backend"`.
  - Homogeneous copies: `add(name: "auditor", n: 3, brief: "...")` (`2 <= n <= 6`) -> spawns `"auditor-1"`, `"auditor-2"`, `"auditor-3"` (each validated `<= 24` chars).
  - Sharded targets: `add(name: "fix", tasks: ["pkg/a", "pkg/b"], brief: "...")` (`1 <= tasks.len() <= 6`) -> spawns `"fix-1"`, `"fix-2"`, combining each slice target with the shared `brief` and optionally creating linked `swarm_tasks` entries.
  - `n` and `tasks` are mutually exclusive.
  - All shards in one `add` call are admitted atomically in a single SQL transaction (all-or-nothing against capacity caps, `write_fence`, and name collisions) keyed by `(swarm_id, operation_id, shard_index)`.
- **Hierarchy & Ownership Matrix**:

| Action | Coordinator (`depth=0`) | Worker (`depth=1`) | Helper (`depth=2`) |
|---|---|---|---|
| `status` / `models` / `board.read` / `board.post` / `claim_next` / `complete_task` | Allowed | Allowed | Allowed |
| `add` | Allowed (creates `depth=1` worker, `spawned_by_id="coordinator"`) | Allowed (creates `depth=2` helper, `spawned_by_id=<self.member_id>`) | **Refused** (`max_depth_exceeded`) |
| `kill` | Allowed for **any** member | Allowed **only** for helpers where `spawned_by_id == <self.member_id>` | **Refused** |
| `model` | Allowed for **self** (next-turn) or any `waiting` member | Allowed for **self** (next-turn) or any `waiting` helper where `spawned_by_id == <self.member_id>` | **Refused** |
| `title` / `plan` / `close` | Allowed | **Refused** (`coordinator_only`) | **Refused** (`coordinator_only`) |

- **Helper Independence on Worker Kill**: Killing a `depth=1` worker does **NOT** kill helpers it spawned (`spawned_by_id == worker.member_id`), matching native Antigravity (`killing a worker does not kill its helpers`). Orphaned helpers remain killable by Coordinator and are always cleaned up on Swarm `close`, Coordinator Clear, Coordinator Delete, or Account Revocation.

### 3.3 Workspace Modes (`inherit` | `share` | `branch`) — Zero Target-Executor Changes

Matrix's `matrix-execution-host` isolates every session in its own Git worktree via `Action::Prepare` (protocol 54), and `Action::Close` tears down that session's keeper and worktree. Sharing one mutable directory across concurrent sessions would violate `Ledger` isolation, `git index.lock` safety, and `Action::Close` ownership.

Therefore, Stage 3 maps all three native `workspace` modes cleanly onto existing `Action::Prepare` with **zero `matrix-execution-host` or `executorDigest` changes**:

| `workspace` | `Action::Prepare` parameters | Default `enable_write_tools` | Intended Role & Guarantees |
|---|---|---|---|
| `"inherit"` *(default)* | `base_session_id: Some(spawner_session_id)`, `include_uncommitted: None` (snapshot of spawner's current working tree including uncommitted edits) | **`false`** (strictly read-only, enforced by Rust `read_only_gate`!) | Readers, reviewers, auditors, planners. Sees spawner's exact current files without write collisions; `Action::Close` is 100% independent. Requesting `read_only: false` with `"inherit"` is refused with `invalid_argument` (use `"share"` or `"branch"` for writable/test-running workers). |
| `"share"` | `base_session_id: Some(spawner_session_id)`, `include_uncommitted: Some(false)` (clean Git worktree from spawner's committed `HEAD`) | **`true`** (optional `read_only: true` allowed) | Parallel authors, builders, and test-running verifiers. Clean isolated branch `cowboy/<member_session_id>` in the shared Git object store. |
| `"branch"` | `base_session_id: Some(spawner_session_id)`, `include_uncommitted: None` (isolated Git worktree cloning spawner's committed + uncommitted changes) | **`true`** (optional `read_only: true` allowed) | Workers building on or verifying spawner's uncommitted edits. |

- **Landing Work Before `kill`**: `Swarm(action: "status")` and every worker's bootstrap context expose each member's `workspace_path` and `branch` (`cowboy/<member_session_id>`). Because all worktrees share the target repository's Git object store, Coordinator (or another member) can inspect diffs (`git diff HEAD..cowboy/<member_session_id>`) and merge/cherry-pick commits before calling `Swarm(action: "kill")`, which permanently tears down the worker's session and worktree.
- **No Privilege Escalation**: A `depth=1` worker whose own `enable_write_tools == false` **cannot** spawn a writable `depth=2` helper (`privilege_escalation_forbidden`). Similarly, a worker with `enable_mcp_tools == false` cannot spawn a helper with `enable_mcp_tools == true`.
- **Single-Driver Isolation Verification**: `execution/sessions.rs::verify_subagent_isolation` is generalized to `verify_child_workspace_isolation`, failing closed with `workspace_not_isolated` if `binding.workspace.is_isolated_for(session_id)` is false or `binding.workspace.cwd == spawner_cwd` for both Tier B subagents and Swarm members.

### 3.4 Model Switching (`action: "model"`) & Session Forking (`fork`)

#### Model Switching
- **Validation**: Validates requested `model` string (`1..=128` bytes) against the coordinator's confirmed `config_options` (`id == "model"`), reusing Stage 2's `validate_requested_model` so all members stay strictly within the same provider, account, and confirmed model catalog.
- **Two Explicit Modes (Other Member vs Self)**:
  1. **Switching another member** (Coordinator switching any member, or `depth=1` worker switching an owned helper with `spawned_by_id == self.member_id`):
     - Target member MUST be in `state == 'waiting'` (refuses `starting`, `working`, `stopping`, `failed`, `killed` with `member_not_waiting`).
     - Persists `swarm_members.model = Some(model)`, calls `hub.set_config_preference(&target_session_id, "model", Value::String(model))`, and if live dispatches `AgentCommand::SetConfigOption` (if hibernated, applies on next wake).
     - Appends a `system` board message targeting `target.member_id` (`Switched @<name> model to <model>` + optional `reason`).
     - If `resume != false` and `!target.held`, runs capacity-gated `admit_swarm_wake_tx` to wake the target on the new model.
  2. **Switching self** (Coordinator with `name` omitted/`"coordinator"`, or `depth=1` worker with `name` omitted/`<self>`):
     - Permitted **mid-turn** with explicit **"apply for next turn"** semantics (no `'waiting'` precondition, since the caller is mid-turn!).
     - Persists `swarm_members.model` (for workers) and `hub.set_config_preference(&self_session_id, "model", Value::String(model))`, dispatches `AgentCommand::SetConfigOption` when supported, appends a `system` board note, and does **not** self-wake.

#### Session Forking (`add(..., fork: "<member>" | "coordinator")`)
- **Truthful Current-Provider Behavior**: In Matrix today (`components/server-runtime/src/server/session_context/fork.rs:8`), `FORKABLE_PROVIDERS = ["claude-code", "codex"]`; Antigravity (`agy`) does not yet expose a verified native ACP `session/fork`.
- **Two-Mode Fork Contract**:
  1. **Native fork path (future / forkable providers)**: Reserved when `provider` is in `FORKABLE_PROVIDERS` and source is idle at a confirmed native thread.
  2. **Transcript-snapshot handoff (`fork_mode = "transcript_snapshot"`, default for Antigravity today)**:
     - **Fork Authority Scope (Prevents Cross-Member / MCP / Channel Leakage)**:
       - Coordinator (`depth == 0`) may fork `"coordinator"` or any non-starting member of this `swarm_id`.
       - A `depth == 1` worker may fork **ONLY itself (`<self>`) or an owned helper (`spawned_by_id == self.member_id`)** — NEVER `"coordinator"` and NEVER an unrelated peer (`fork_source_forbidden`).
     - **Content Redaction**:
       - Reads the source session's durable `events` up to its latest completed turn sequence (`forked_before_seq`), projecting user messages, assistant text answers, and compact tool-call headers up to a hard cap of **`48 KiB`** UTF-8 (most recent completed turns prioritized, oldest truncated with an explicit marker).
       - When the target worker has `enable_mcp_tools == false`, strips all MCP and Zion memory tool-result payloads (omitting external MCP/memory data from the snapshot).
       - Strips any `[Swarm]` board digest blocks belonging to channels not in the target worker's visible `channels_json`.
     - Persists `forked_from_participant_id`, `forked_from_session_id`, `forked_before_seq`, `fork_mode = 'transcript_snapshot'` on `swarm_members`, injects the fenced `<forked_context>` block into Turn 1 ahead of `brief`, and returns `fork_mode: "transcript_snapshot"` in the `add` response.

---

## 4. Message Board, Per-Channel Cursors, Tasks & Owner-Paced Wakeup Engine

### 4.1 Durable Append-Only Board, Channels & Per-Channel Read/Delivery Cursors

- **Per-Channel Watermarks (`swarm_read_cursors`)**:
  - Every participant (`participant_id = "coordinator"` OR immutable `member_id`) has one row per channel it has participated in or been mentioned on: `(swarm_id, participant_id, channel) -> (last_read_seq, delivered_seq, pending_wake_seq)`.
  - **`last_read_seq`** tracks explicit `SwarmBoard(action: "read")` coverage; **`delivered_seq`** tracks messages already delivered to the participant in an accepted/consumed `[Swarm]` wakeup digest (or explicitly read).
  - **Wake eligibility**: A participant `P` has **undelivered mentions** requiring a wakeup iff:
    `EXISTS (SELECT 1 FROM swarm_read_cursors WHERE swarm_id = $1 AND participant_id = $2 AND pending_wake_seq > MAX(last_read_seq, delivered_seq))` (written `GREATEST(last_read_seq, delivered_seq)` in Postgres / `MAX(last_read_seq, delivered_seq)` in SQLite).
  - **Posting NEVER advances `last_read_seq` or `delivered_seq`!** A board post updates ONLY the sender's `last_post_seq`, `last_post_at_ms`, and `swarms.last_activity_at_ms`.
  - **Contiguous-only read advancement with cursor UPSERT (caller `since` cannot skip or livelock)**:
    - Creating a member seeds its `"main"` cursor row at `0`, and adding a participant to any non-`"main"` channel in `channels_json` seeds that channel's cursor row at `0`.
    - In `SwarmBoard(action: "read", since?, channel?, limit?)`, `since` defaults to `MIN(last_read_seq)` across the queried visible channels (`0` if a row is absent).
    - `channel: Some(c)`: returns up to `limit` (default 50, max 100) messages in channel `c` with `seq > effective_since`. **UPSERTs** `swarm_read_cursors(swarm_id, participant_id, c)` advancing `last_read_seq = MAX(last_read_seq, highest_returned_seq_in_c)` and `delivered_seq = MAX(delivered_seq, last_read_seq)` **ONLY IF `effective_since <= existing_last_read_seq`** (treating absent row as `0`)! If a caller passes `since > existing_last_read_seq` (a jump/peek ahead), rows are returned read-only WITHOUT moving `last_read_seq` or `delivered_seq`.
    - `channel: None`: queries all channels visible to `participant_id` contiguously (`seq > effective_since ORDER BY seq ASC LIMIT limit`). For EVERY visible channel `c`, **UPSERTs** `swarm_read_cursors(swarm_id, participant_id, c)` advancing `last_read_seq` and `delivered_seq` to `highest_returned_seq` **ONLY IF `effective_since <= existing_last_read_seq`** — guaranteeing default reads never livelock at `seq 0` on boards with `> limit` messages!
- **Atomic Post Transaction**:
  - Executes inside one SQL transaction: verifies idempotency on `(swarm_id, sender_participant_id, operation_id)`, increments `swarms.next_message_seq`, updates `swarms.last_activity_at_ms = now`, inserts `swarm_messages`, updates sender's `last_post_seq`/`last_post_at_ms`, adds sender and explicitly targeted members to `channels_json` for non-`"main"` channels, and upserts `swarm_read_cursors(swarm_id, target_participant_id, channel).pending_wake_seq = MAX(pending_wake_seq, seq)` for each resolved target!
  - If an **Owner** board post (`sender_kind = 'owner'`) explicitly mentions a `held == true` worker, the same transaction clears `swarm_members.held = false` so the Owner's mention immediately resumes that worker.
- **Bounds & Mentions**:
  - `body`: `1..=16_384` bytes; `channel`: `^[a-z0-9][a-z0-9_-]{0,31}$` (default `"main"`, max 32 channels/swarm); `screenshot`: optional `{ path (<= 512 B), caption (<= 256 B) }`.
  - Controller strips fenced code blocks and inline backticks before parsing `@handle`, unioned with optional explicit `mentions: string[]`.
  - `"@all"` expands to Coordinator + all `state NOT IN ('stopping', 'failed', 'killed')` members in that channel, excluding the sender. Self-mentions are stripped; unknown `@handles` are ignored.
  - Non-coordinator `@all` broadcasts are throttled by `swarms.last_all_mention_at_ms` (`>= 10_000 ms` apart; throttled posts still land on the board with `warning: "all_mention_throttled"` without advancing other targets' `pending_wake_seq`).

### 4.2 Task Queue (`claim_next`, Overview Plan & Kill/Fail Requeue)

- **Durable `swarm_tasks` Table**:
  - Coordinator creates tasks via `Swarm(action: "plan", plan: { goal, threads, tasks })` or sharded `Swarm(action: "add", tasks: [...])`.
  - Any member can call `SwarmBoard(action: "claim_next", channel?)` to atomically claim the oldest `pending` task matching its visible channel:
    - PostgreSQL: `WITH next AS (SELECT task_id FROM swarm_tasks WHERE swarm_id = $1 AND status = 'pending' ... ORDER BY created_at_ms ASC, task_id ASC LIMIT 1 FOR UPDATE SKIP LOCKED) UPDATE swarm_tasks SET status = 'in_progress', claimed_by_id = $2, claimed_by_name = $3, updated_at_ms = $4 FROM next WHERE ... RETURNING *`.
    - SQLite: single `BEGIN IMMEDIATE` transaction selecting `LIMIT 1` and updating `WHERE status = 'pending'`.
  - `SwarmBoard(action: "complete_task", task_id, summary)` validates `claimed_by_id == Some(actor.member_id)` (or Coordinator) before marking `completed`, and posts a concise board note.
  - **Orphaned Task Recovery**: Whenever a member enters `stopping`, `failed`, or `killed`, the transition transaction atomically resets all `swarm_tasks WHERE swarm_id = $1 AND claimed_by_id = $2 AND status = 'in_progress'` back to `status = 'pending', claimed_by_id = NULL, claimed_by_name = NULL` and appends a `system` board note (`Requeued N tasks from @<name>`).
- **Swarm Overview Plan (`swarms.plan_json`)**: Bounded (`<= 32 KiB`), schema-validated JSON `{ goal: { title, line }, threads?: [...], tasks?: { ... } }` owned by Coordinator (replacing `.system_generated/swarm/plan.json`).

### 4.3 Capacity-Gated Owner-Paced Async Wakeup & Shared `notice_delivery` Contract

Swarm workers and Coordinator **never** block inside an open ACP turn waiting for board activity. `swarm_notices` reuses `components/store/src/store/managed_calls/notice_delivery.rs` directly:
- **Payload/identity immutability vs shared delivery-state CAS**: Identity and payload columns (`completion_id`, `swarm_id`, `parent_session_id`, `target_participant_id`, `target_seq`, `covered_cursors_json`, `notice_text`) are **immutable after insert**; ONLY the shared delivery-lifecycle columns (`state`, `dispatch_started_at_ms`, `dispatch_command_id`, `dispatch_worker_epoch`, `echo_seq`, `reason`, `last_undelivered_key`, `updated_at_ms`) transition exclusively via `notice_delivery.rs`'s `WHERE parent_session_id = $1 AND completion_id = $2` CAS!
- **Delivered-Digest Acknowledgment (`delivered_seq`, ONLY on `reason = 'turn_completed'`)**: Each `swarm_notices` row stores `covered_cursors_json` (`{ "<channel>": <last_included_seq> }`). Register `swarm_notices` in `components/store/src/store/managed_calls/notice_delivery/projection.rs::NOTICE_TABLES` so `upsert_event_batch_with_anchors` (`turn_end_fn`) and recovery (`reconcile_one_notice`) advance `swarm_read_cursors.delivered_seq = MAX(delivered_seq, covered_seq)` **strictly when transitioning a notice to `state = 'consumed'` with `reason = 'turn_completed'`** — NEVER on `accepted`, and NEVER on withdrawals or cancellations (`owner_stopped`, `write_fenced`, `session_cleared`, `board_read`, `turn_not_completed`, `unknown`)! Thus:
  - A completed turn that acted directly on its digest without calling `SwarmBoard(action: "read")` will **NEVER** self-wake in a loop.
  - A notice withdrawn or cancelled by Owner Stop or Plan Mode leaves `delivered_seq` untouched, so Resume / clearing `write_fence` always re-wakes the worker on the unprocessed mentions!

```mermaid
flowchart LR
    Post["Board Post #seq (@target in ch)"] --> Cursor["Atomic Tx: insert swarm_messages + set swarm_read_cursors.pending_wake_seq = #seq"]
    Cursor --> Busy{"Target busy or active notice in-flight?"}
    Busy -->|"yes"| WaitTurn["Coalesce in swarm_read_cursors only (never mutate notice payload)"]
    WaitTurn --> Settled["Post-commit event-batch TurnEnd hook (after swarm_notices settled to consumed)"]
    Busy -->|"no (idle / waiting)"| Admit["Worker: admit_swarm_wake_tx (lock order + caps + budgets + write_fence + held + account)<br/>Coordinator: admit_coordinator_wake_tx (budget + 2s cooldown)"]
    Settled --> Admit
    Admit -->|"cap / write_fence / held / cooldown"| Defer["Leave pending_wake_seq > MAX(last_read_seq, delivered_seq); drain on next slot free"]
    Admit -->|"admitted"| Notice["Insert swarm_notices (oldest-first contiguous prefix covered_cursors_json) + submit_automatic"]
    Notice --> Deliver["projection.rs turn_end_fn -> consumed (reason='turn_completed') advances delivered_seq"]
```

1. **Coalescing Before Notice Creation & Oldest-First Contiguous Digest Prefix**:
   - While a target has an active turn (`working`, or Coordinator busy) OR has an active `swarm_notices` row (`state IN ('enqueued', 'accepted')`), incoming posts ONLY advance `swarm_read_cursors.pending_wake_seq`.
   - Each target has at most ONE active (`enqueued` or `accepted`) notice at a time (`CREATE UNIQUE INDEX swarm_notices_one_active_idx ON swarm_notices (swarm_id, target_participant_id) WHERE state IN ('enqueued', 'accepted')`).
   - When admitted, Controller allocates a fresh monotonic `wake_generation`, queries undelivered messages **oldest-first (`seq ASC`)** where `seq > MAX(last_read_seq, delivered_seq)`, takes a **contiguous prefix** capped at 12 messages / 8 KiB, sets `covered_cursors_json[ch]` strictly to the **last included `seq`** for each channel in that prefix (never skipping over omitted older messages; any remaining tail stays undelivered for the next turn/drain!), inserts `swarm_notices(completion_id = "swarm-notice:<swarm_id>:<participant_id>:<wake_generation>", parent_session_id = <target_session_id>, state = 'enqueued')`, and calls `hub.submit_automatic(...)`.
2. **Capacity-Gated Worker Wake Admission (`admit_swarm_wake_tx`)**:
   - Runs inside the global lock order of `store::child_capacity` (§4.4):
     - Verifies `swarms.state == 'active'`, provider account is active, `!member.held`, and (if `member.enable_write_tools`) **`!swarms.write_fence`** (transactional DB check, zero Hub-memory TOCTOU!).
     - Verifies `member.state == 'waiting'`, no active `swarm_notices` row for `member_id`, and `EXISTS (swarm_read_cursors WHERE pending_wake_seq > MAX(last_read_seq, delivered_seq))`.
     - Enforces `member.turn_count < swarms.max_turns_per_member` (default 30, max 100) and `swarms.total_wakeups < swarms.max_total_wakeups` (default 200, max 500).
     - Enforces `active_workers < MAX_ACTIVE_WORKERS_PER_SWARM (6)` AND unified `active_durable_children < MAX_ACTIVE_DURABLE_CHILDREN_PER_MACHINE (8)`.
     - Enforces `now - member.last_wake_dispatched_at_ms >= 2_000` cooldown.
     - **On admission**: CASes `member.state = 'working'`, increments `member.turn_count += 1`, `member.active_turn_seq += 1`, `member.wake_generation += 1`, sets `member.turn_start_post_seq = member.last_post_seq`, `member.last_wake_dispatched_at_ms = now`, increments `swarms.total_wakeups += 1`, and inserts `swarm_notices`.
     - **On cap hit / cooldown / `write_fence` / `held`**: leaves `member.state = 'waiting'` and `swarm_read_cursors` intact. Whenever ANY Swarm worker or Tier B subagent settles (post-commit `TurnEnd` / kill), when `write_fence` clears, when Owner clicks Resume, or on the 30 s reconciler tick, Controller runs **`drain_deferred_swarm_wakes(runtime_machine_id)`** in FIFO order (`MIN(pending_wake_seq) ASC`), **skipping** any candidate refused for budget, `held`, cooldown, or `write_fence` and continuing to the next eligible candidate!
     - **On budget hit (persisted dedupe, zero notice-index collision)**: If `member.budget_notified_at_ms IS NULL` (for per-member cap) or `swarms.budget_notified_at_ms IS NULL` (for swarm cap), atomically sets `budget_notified_at_ms = now` and appends ONE `system` board message (`[Swarm Budget] ...`, targeting `"coordinator"` via `swarm_read_cursors`) — NEVER inserting a competing `swarm_notices` row!
     - **On durable dispatch failure** (e.g. account revoked / notice terminal `unknown` before reaching worker): reconciler rolls `member.state` back `working -> waiting` cleanly so no active slot is ever leaked.
3. **Coordinator Wake Admission (`admit_coordinator_wake_tx`)**:
   - Enforces `now - swarms.coordinator_last_wake_dispatched_at_ms >= 2_000` cooldown AND counts Coordinator wakeups against `swarms.total_wakeups < swarms.max_total_wakeups`.
   - Applies the **exact same persisted budget-alert branch**: when Coordinator wakes hit `total_wakeups >= max_total_wakeups`, sets `swarms.budget_notified_at_ms = now` (if null) and appends the `[Swarm Budget]` system board message targeting `"coordinator"`.
   - **Persisted one-shot budget alert override**: If `total_wakeups >= max_total_wakeups` AND `swarms.budget_notified_at_ms IS NOT NULL` AND **`swarms.budget_alert_override_used_at_ms IS NULL`**, `admit_coordinator_wake_tx` admits **exactly one** Coordinator wake (setting `budget_alert_override_used_at_ms = now` ONLY when admission actually succeeds past cooldown!) so Coordinator always learns the swarm paused even if the first attempt hit the 2 s cooldown. Coordinator wakes do not consume the worker active cap.
4. **Claim-Safe Withdrawal (Real `notice_delivery.rs` Path, Non-Delivering Reasons)**:
   - Used by `board_read` (`reason = 'board_read'`), Owner Stop (`reason = 'owner_stopped'`), Plan-Mode sweep (`reason = 'write_fenced'`), and Clear (`reason = 'session_cleared'`), matching `components/server-runtime/src/server/subagents.rs:1224-1247`:
     1. Acquire `hub.pending_commit_lock(target_session_id)`.
     2. Run store unstamped withdrawal (`WHERE parent_session_id = $1 AND completion_id = $2 AND state = 'enqueued' AND dispatch_started_at_ms IS NULL`, setting `state = 'consumed', reason = <explicit_reason>` — NEVER advancing `delivered_seq`!).
     3. If withdrawn, call `hub.clear_all_notice_claims(target_session_id, completion_id)` and `hub.withdraw_queued_by_cmid(target_session_id, completion_id)` (and for Owner Stop / Plan-Mode sweep on a not-yet-dispatched worker wake, CAS `member.state: 'working' -> 'waiting'` cleanly).
     4. If `dispatch_started_at_ms IS NOT NULL`, withdrawal safely no-ops (and Owner Stop / Plan-Mode falls through to `AgentCommand::Cancel`, whose `turn_end_fn` settles the cancelled turn as `unknown('turn_not_completed')`, also NEVER advancing `delivered_seq`!).
5. **Post-Commit `TurnEnd` Hook (Zero Race Against Event Batch Settlement — BOTH Workers AND Coordinator)**:
   - Because `notice_delivery/projection.rs::turn_end_fn` settles `swarm_notices` (`accepted -> consumed, reason = 'turn_completed'`) and advances `swarm_read_cursors.delivered_seq` inside `upsert_event_batch_with_anchors` asynchronously after Hub broadcasts `Event::TurnEnd` (`components/server-runtime/src/server.rs:~295`), immediate Swarm `TurnEnd` handling is driven by a **post-commit hook** invoked by the store writer right after `upsert_event_batch_with_anchors` commits any `TurnEnd` for a Swarm worker or Coordinator (eliminating any race against `swarm_notices_one_active_idx`, with the 30 s reconciler as durable backup):
     - **Worker post-commit `TurnEnd`**: Atomically settles `member.state: 'working' -> 'waiting'` (CAS on `active_turn_seq`), checks whether the worker posted during its turn (`last_post_seq <= turn_start_post_seq`) and if not appends a compact `system` board note targeting **`member.spawned_by_id` directly by immutable `participant_id`** (falling back to `"coordinator"` if `spawned_by_id` is no longer active — NEVER resolving reusable `spawned_by_name`!), then triggers `admit_swarm_wake_tx` if new undelivered mentions exist (`pending_wake_seq > MAX(last_read_seq, delivered_seq)`) AND calls `drain_deferred_swarm_wakes(runtime_machine_id)`.
     - **Coordinator post-commit `TurnEnd`**: Checks `swarm_read_cursors` for `participant_id = "coordinator"` where `pending_wake_seq > MAX(last_read_seq, delivered_seq)`; if true and no active notice is in flight, calls `admit_coordinator_wake_tx`.

### 4.4 Shared Unified Machine Capacity Helper (`store::child_capacity`) & Global Lock Order

Stage 3 extracts ONE shared store module **`components/store/src/store/child_capacity.rs`** used by BOTH `components/store/src/store/subagents/queries.rs` (`admit_subagent_start`, `admit_subagent_turn`) AND `components/store/src/store/swarms.rs` (`admit_swarm_add`, `admit_swarm_wake_tx`):

- **Strict Global Lock Order (Zero PostgreSQL Deadlocks)**:
  Every admission transaction in **both** `subagents/queries.rs` and `swarms.rs` MUST acquire locks in this exact order:
  1. **Machine cap advisory lock** (PostgreSQL): `SELECT pg_advisory_xact_lock(hashtext('cowboy_machine_child_cap:' || $1))` for `runtime_machine_id` (SQLite uses `BEGIN IMMEDIATE`).
  2. **Account registry row lock**: `provider_account_registries` `FOR UPDATE` (reusing `check_subagent_account_tx` / shared `check_account_active_tx`).
  3. **Parent/Swarm/Member row locks**: `sessions` / `swarms` / `swarm_members` `FOR UPDATE`.
  4. **Cap count & state mutation**.
  Stage 3 explicitly reorders Stage 2's `components/store/src/store/subagents/queries.rs` (`:361-367`, `:231`) to follow this exact global lock order and adds a concurrent PostgreSQL test mixing Tier B starts with Swarm adds/wakes!
- **Unified Constants & Identical Predicates**:
  - `MAX_ACTIVE_DURABLE_CHILDREN_PER_MACHINE = 8`:
    - `COUNT(*) FROM subagent_sessions WHERE runtime_machine_id = $1 AND state IN ('starting', 'running')`
    - `+ COUNT(*) FROM swarm_members WHERE runtime_machine_id = $1 AND state IN ('starting', 'working')`
  - `MAX_TOTAL_DURABLE_CHILDREN_PER_MACHINE = 32`:
    - `COUNT(*) FROM subagent_sessions WHERE runtime_machine_id = $1 AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')`
    - `+ COUNT(*) FROM swarm_members WHERE runtime_machine_id = $1 AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')`
  - Per-Swarm bounds: `MAX_ACTIVE_WORKERS_PER_SWARM = 6`, `MAX_TOTAL_MEMBERS_PER_SWARM = 16` (using the same `NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')` predicate).

### 4.5 Deterministic Controller Stall Watchdog (Replaces `swarm_monitor`)

Every 30 seconds, `swarms/reconcile.rs` runs three deterministic passes over every `active` swarm (zero LLM tokens, zero `schedule` cron):

1. **Missed-Wakeup & Deferred-Cap Recovery (Workers AND Coordinator)**:
   - Calls `drain_deferred_swarm_wakes(runtime_machine_id)` to admit eligible waiting workers (skipping `held`, budget-exhausted, cooldown, or `write_fence` members).
   - Recovers missed coordinator wakeups: if Coordinator has no active turn/queue (`!hub.session_has_pending_prompt_or_queue(coord_id)` and `status != Busy && status != Starting` — **including hibernated/exited coordinators**) AND has `swarm_read_cursors` with `pending_wake_seq > MAX(last_read_seq, delivered_seq)` for `>= 60 s` AND no active `swarm_notices` row, calls `admit_coordinator_wake_tx` (reviving Coordinator if hibernated).
2. **Stuck-Turn Reconciliation**:
   - Any member in `starting >= 90 s` (without an active `hub.has_swarm_start_in_flight(&session_id)` lease) fails cleanly with cleanup; any member in `working` with no Hub live/pending turn and no active unstamped `swarm_notices` row and no progress `>= 10 min` is reconciled via durable `events` history (same pattern as `subagents/reconcile.rs`).
3. **Global Quiescence Stall Notice** (`STALL_THRESHOLD_MS = 180_000` — 3 minutes):
   - Triggers iff:
     - All non-killed/non-failed workers are `waiting` (none `starting`/`working`/`stopping`), AND
     - Coordinator is idle (`status != Busy && status != Starting` — including hibernated/exited — and `!hub.session_has_pending_prompt_or_queue(coord_id)`), AND
     - No active `swarm_notices` row is in flight for this swarm, AND
     - At least one actionable condition holds: (`pending` or `in_progress` rows exist in `swarm_tasks`) OR (the latest board message was sent by a non-coordinator participant and `coordinator_last_post_seq < latest_message_seq`), AND
     - `now - swarms.last_activity_at_ms >= 180_000`, AND
     - **`swarms.last_stall_notified_seq < latest_message_seq`** (strictly once per board watermark — never loops or spams!).
   - Action: Atomically bumps `swarms.last_stall_notified_seq = latest_message_seq` and appends a `system` board message (`[Swarm Stall] ...`, targeting `"coordinator"` via `swarm_read_cursors`), then invokes `admit_coordinator_wake_tx` (reviving Coordinator if hibernated) so the stall report flows cleanly through the single-active-notice pipeline!

---

## 5. Security, Trusted Launch Policy & Isolation Boundaries

### 5.1 Trusted Launch Policy (`MACHINE_PROTOCOL_VERSION = 59`)

Never rely on optional Matrix MCP to tell a Swarm worker its role or restrictions. Following the exact fail-closed architecture established in Stage 2 (protocol 58):

1. **Wire Contract (`components/wire/src/runtime_wire.rs`, `machine_protocol.rs`)**:
   - Bump `MACHINE_PROTOCOL_VERSION` from `58` to `59`, adding `pub const SWARM_LAUNCH_POLICY_PROTOCOL_VERSION: u16 = 59;`.
   - Add `#[serde(default, skip_serializing_if = "Option::is_none")] pub swarm_policy: Option<SwarmLaunchPolicy>` to `StartSession`.
   - `SwarmLaunchPolicy` (`#[serde(deny_unknown_fields)]`):
     ```rust
     pub struct SwarmLaunchPolicy {
         pub swarm_id: String,
         pub coordinator_session_id: String,
         pub member_id: String,
         pub member_name: String,
         pub depth: u8,                // 1 or 2 only
         pub enable_write_tools: bool,
         pub enable_mcp_tools: bool,
     }
     ```
   - `StartSession` validation **rejects** any launch where both `subagent_policy.is_some()` and `swarm_policy.is_some()` (mutually exclusive).
   - `SwarmLaunchPolicy::validate()` enforces strict ASCII identifier grammar on `swarm_id`, `coordinator_session_id`, `member_id`, `member_name` and `depth == 1 || depth == 2`.
2. **Controller Launch Gate, Restart Restoration & Exhaustive Runtime Protocol-59 Fence**:
   - Persists `session_swarm_identity:<member_session_id>` containing the full `SwarmLaunchPolicy` BEFORE registering the member session.
   - `startup_restore.rs` invokes `hub.restore_swarm_identities()` alongside `hub.restore_subagent_identities()` on boot, restoring `SessionMeta.{swarm_id, swarm_coordinator_id, swarm_member_id, swarm_member_name, swarm_policy}` **strictly on worker sessions** (Coordinators NEVER carry these fields in `SessionMeta`).
   - **Fail-closed missing-policy check**: `supervisor.rs` (initial launch, resume, and recovery) checks persisted `session_swarm_identity:<sid>` / `meta.swarm_member_id.is_some()`: if a Swarm worker session lacks a valid `SwarmLaunchPolicy`, Controller **refuses launch** (never launches with `swarm_policy: None`).
   - **Exhaustive `src/remote_runtime.rs` protocol-59 gate**: Extract an exhaustive helper `command_start_session(command: &CoreCommand) -> Option<&StartSession>` matching ALL `CoreCommand` variants carrying `StartSession` — **`CoreCommand::EnsureSession`, `CoreCommand::RecoverExecutionSession`, and `CoreCommand::ReadmitAccountSession`** (matching `src/remote_runtime.rs:2044-2048` with no wildcard bypass on launch variants!) — and refuse any launch where `session.swarm_policy.is_some() && machine_protocol < SWARM_LAUNCH_POLICY_PROTOCOL_VERSION (59)`. Because `StartSession` is forward-compatible without `deny_unknown_fields`, this Controller gate guarantees a protocol-58 Machine NEVER receives (and silently drops) `swarm_policy` on start, reconnect, or recovery!
   - Include `launch.swarm_policy != session.swarm_policy` in `remote_runtime.rs` retained-worker drift comparison so a worker with stale/missing policy is never reused.
3. **Machine Broker & Worker (`components/machine/`, `src/worker_execution/`)**:
   - `worker_launch.rs` verifies `ensure_worker_accepts_swarm_policy(&worker)` before spawning and passes `--swarm-policy <json>` to `matrix-acp-worker`.
   - `matrix-acp-worker` validates and embeds `"swarm_policy"` into the 0600 execution `descriptor`.
   - **Read-only Rust Gate**: When `swarm_policy.enable_write_tools == false`, `src/worker_execution.rs` enforces the exact same `read_only_gate::check_read_only_unit_request` as Stage 2 (refusing all mutating `fs/*`, `process/write`, and arbitrary `process/start`, while permitting `SearchFiles` `rg` and the exact readiness probe).
   - **Extension Broker Allowlist (`src/worker_execution/extension_broker.rs` + `read_only_gate.rs`)**:
     - Always connects the `cowboy` MCP server for Swarm workers (required for board communication even when `enable_mcp_tools == false`; `agent_mcp.rs` `resources/list` / `resources/read` serves only the static `cowboy://sdk/v1` SDK doc with zero cross-session state), while skipping folder/user MCP bindings and Zion memory when `enable_mcp_tools == false`.
     - On Controller, `mcp_bindings/defaults.rs` (`defaults::apply` and `defaults::execution_machine`) AND `execution/sessions.rs:495` (`skip_mcp_defaults`) skip folder MCP defaults whenever **`meta.swarm_member_id.is_some()`** AND `!meta.swarm_policy.as_ref().map(|p| p.enable_mcp_tools).unwrap_or(false)` (fail-closed if policy missing; never affects Coordinators!).
     - Enforces `is_swarm_worker_allowed_extension_tool(depth, server, original_tool, arguments, is_memory)` on BOTH `list()` and `call_guarded()`:
       - `server == "cowboy"`: allows ONLY `matrix_status`, `matrix_read`, `matrix_receipt`, and `matrix_execute` **iff** `arguments["action"]` is a string in the static allowlist:
         - `depth == 1`: `swarm.post`, `swarm.read`, `swarm.status`, `swarm.models`, `swarm.add`, `swarm.kill`, `swarm.model`, `swarm.claim`, `swarm.complete_task`
         - `depth == 2`: `swarm.post`, `swarm.read`, `swarm.status`, `swarm.models`, `swarm.claim`, `swarm.complete_task`
       - `server == "zion"` / memory: read-only (`memory_search`, `memory_get`) only when `enable_mcp_tools == true`.
       - User/folder MCP servers: allowed only when `enable_mcp_tools == true`.
       - Strips `backgroundCommands`, `orchestratorAccepted`, `durableSubagents`, `subagentWorktrees`, and `experimental` flags from `list()` capabilities on Swarm workers.

### 5.2 Controller-Side Authoritative Gates (`server-agent-api`, `server-auth`, `server-accounts` & `server-runtime`)

Defense in depth: even if a worker process were compromised, Controller enforces every boundary independently:

- **`agent_api/actions.rs` (worker-only predicate = `meta.swarm_member_id.is_some()`)**:
  - Sessions with `meta.swarm_member_id.is_some()` are **strictly limited** to the exact depth-scoped `swarm.*` action allowlist above + `receipts.get` (for `domain == "swarm"`) + read-only `code.post_edit` (only when `enable_write_tools == true`). All other actions (`subagents.*`, `commands.*`, `calls.*`, `review.*`, `control.apply`, `sessions.*`, `accounts.*`, `superagent.*`) return `swarm_worker_action_forbidden`.
  - Every `swarm.*` action resolves `swarm_id`, `member_id`, and `actor_name` authoritatively from `meta` (never from caller-supplied arguments!).
- **`matrix_read` Scope**:
  - For sessions with `meta.swarm_member_id.is_some()`, `matrix_read` permits ONLY `cowboy.swarm.*` and `matrix.status` — refusing `sessions.*`, `drafts.*`, `calls.*`, `subagents.*`, `commands.*`, and cross-session inspection.
- **Unified Orchestrated-Child External Prompt, Lifecycle & Broadcast Gate**:
  - Introduce **one canonical predicate**: `Hub::is_orchestrated_child(&self, session_id)` / `SessionMeta::is_orchestrated_child(&self)` (`subagent_parent_id.is_some() || swarm_member_id.is_some()`, plus `is_managed_child` where applicable) and enforce it across EVERY existing child gate site PLUS new sites:
    1. `components/server-runtime/src/server/client_commands.rs` (`Send`, `RetryTurn`, `MoveDraft`, `ActivateDraft`, `Steer`, `Drain`, `Requeue`, `ClearConversation`, `SetConfigOption`, scheduled-draft delivery)
    2. `components/server-runtime/src/server/send_delivery.rs` (`:450`, `:581` HTTP prompt & `current_turn` delivery)
    3. `components/server-runtime/src/server/session_api.rs` (`reject_prompt_target`, prompt/fork/duplicate)
    4. `components/server-runtime/src/server/execution/sessions.rs:799` (`delete` refuses orchestrated children, blocking `session_trash.rs:256 delete_now` from closing a worker's worktree outside swarm control)
    5. `components/server-runtime/src/server/execution/sessions.rs:495` (`skip_mcp_defaults` caller)
    6. `src/core/session_broadcast.rs:60` (server-side `for_client` list filter hiding orchestrated children from client and API session lists)
    7. `components/server-runtime/src/server/subagents.rs:235` (Tier B parent eligibility refuses orchestrated children)
    8. `components/server-runtime/src/server/peer_notices.rs`
    9. `src/supervisor.rs:553` (wrap-up steering)
    10. `src/core/session_trash.rs:78,150` (single and bulk Trash)
    11. `src/core/hub_wrap_up.rs:168,213,325,451,529` (ALL wrap-up and front-submit gates)
    12. `components/server-agent-api/src/server/agent_api/control.rs:739` (another session's `control.apply` targeting an orchestrated child)
    13. `components/server-agent-api/src/server/agent_api/command_actions.rs`
    14. *(New gate)* `components/server-runtime/src/server/external_intake.rs` (webhooks / external triggers refuse orchestrated children)
  - Add a **grep-based ratchet test** forbidding raw `subagent_parent_id` or `is_subagent_child` checks outside `is_orchestrated_child` and Stage 2 `subagents*` modules so future child gates can never drift!
  - Prompts enter a Swarm worker ONLY via Controller's internal Swarm Turn-1 bootstrap or `NoticeKind::Swarm` wakeup dispatcher. Humans steer a Swarm via Coordinator chat OR `POST /api/sessions/:coordinator_id/swarm/messages` (`sender_kind = 'owner'`).
- **HTTP Route Authorization (`components/server-auth/src/server/http_policy.rs`)**:
  - `authorize_session_route` enforces `principal.can_see(owner)` on `GET /api/sessions/:id/swarm*` and `principal.can_mutate(owner)` on `POST /api/sessions/:id/swarm*`, and rejects Swarm REST routes when `:id` is an orchestrated child rather than a coordinator session (except read-only observed transcript inspection).
- **Non-Destructive Stop/Plan-Mode (`write_fence` + `held`) vs Destructive Teardown & Account Revocation**:
  - **Plan Mode (`swarms.write_fence`)**: When `ConfigOptions` watcher observes Coordinator entering a restricted/plan mode, it **first commits `swarms.write_fence = true` in DB**, then sweeps all writable (`enable_write_tools == true`) workers in `starting` or `working`: withdraws any unstamped enqueued `swarm_notices` (`reason = 'write_fenced'`, `dispatch_started_at_ms IS NULL` -> CAS `working -> waiting`) AND sends `AgentCommand::Cancel` to any live working worker (keeping worktree/branch intact); any `starting` worker sees `write_fence == true` on its conditional `starting -> working` CAS (§6.2) and parks in `waiting` with its brief preserved on the board. When Coordinator confirms unrestricted mode, the watcher sets `swarms.write_fence = false` and calls `drain_deferred_swarm_wakes`.
  - **Owner Non-Destructive Stop & Resume (`swarm_members.held`)**: `POST /api/sessions/:id/swarm/members/:member_id/stop` sets `swarm_members.held = true` in DB (covering `starting`, `working`, and `waiting` members), withdraws any unstamped enqueued `swarm_notices` (`reason = 'owner_stopped'`, `working -> waiting`), and sends `AgentCommand::Cancel` if live (preserving worktree/branch). Because `held == true`, the `starting -> working` CAS (§6.2), `TurnEnd`, and `drain_deferred_swarm_wakes` will NOT start or re-wake the worker until Owner clicks Resume (`POST .../members/:member_id/resume`) OR posts an Owner board message explicitly mentioning that member!
  - **Destructive Teardown (`state = 'stopping'`)**: Triggered ONLY by explicit `Swarm(action: "kill")`, Owner UI `POST .../members/:member_id/kill`, `Swarm(action: "close")`, Coordinator Clear, Coordinator Delete/Trash (`components/server-runtime/src/server/execution/sessions.rs:871-878` + `components/server-runtime/src/server/session_trash.rs:85`), or Provider Account Revocation.
  - **Account Revocation Serialization (`components/server-accounts/src/server/provider_accounts/revocation/pass.rs` & `revocation.rs`)**: adds a `stop_account_swarms` barrier alongside `stop_account_subagents` (`swarms_stopped` gate on revocation completion), querying `active_or_unconfirmed_swarm_members_for_account(account_id)` (backed by `swarm_members_account_active_idx`) so account revocation NEVER finishes while any Swarm member is active or unconfirmed; admission rejects new `add`/`wake` under disabled, suspended, or revoking accounts.
- **Memory & Capacity Reclaim (`session_reclaim.rs` & `memory_reclaim.rs`)**:
  - `session_reclaim::candidates_in` sets `candidate.subagent = meta.is_orchestrated_child()`, so BOTH capacity reclaim and cgroup memory pressure reclaim prioritize hibernating idle Swarm workers ahead of ordinary user sessions.

---

## 6. Durable Storage Schema & Lifecycle Fences

### 6.1 Migrations (`0106_swarms.sql` & `sqlite/0081_swarms.sql`)

All foreign keys to `sessions(id)` use `ON DELETE CASCADE` for rollback compatibility (`set_ignore_missing(true)`), while **retention hard-delete safety** is enforced in purge SQL. Soft-delete checks use backend-specific columns (`sessions.deleted_at` on PostgreSQL, `sessions.deleted_at_ms` on SQLite, matching `subagents/queries.rs:1141,1149`).

1. **`swarms`**:
   - `swarm_id TEXT PRIMARY KEY`
   - `coordinator_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE`
   - `owner_user_id TEXT NOT NULL`, `provider_account_id TEXT NOT NULL`, `runtime_machine_id TEXT NOT NULL`, `target_machine_id TEXT NOT NULL`
   - `title TEXT NOT NULL DEFAULT ''`
   - `state TEXT NOT NULL CHECK (state IN ('active', 'closing', 'closed'))`
   - `write_fence BOOLEAN NOT NULL DEFAULT FALSE`
   - `plan_json TEXT NOT NULL DEFAULT '{}'`
   - `next_message_seq BIGINT NOT NULL DEFAULT 0`
   - `coordinator_last_post_seq BIGINT NOT NULL DEFAULT 0`
   - `coordinator_wake_generation BIGINT NOT NULL DEFAULT 0`
   - `coordinator_last_wake_dispatched_at_ms BIGINT`
   - `total_wakeups BIGINT NOT NULL DEFAULT 0`
   - `max_total_wakeups BIGINT NOT NULL DEFAULT 200`
   - `max_turns_per_member BIGINT NOT NULL DEFAULT 30`
   - `budget_notified_at_ms BIGINT`
   - `budget_alert_override_used_at_ms BIGINT`
   - `last_all_mention_at_ms BIGINT`
   - `last_activity_at_ms BIGINT NOT NULL`
   - `last_stall_notified_seq BIGINT NOT NULL DEFAULT 0`
   - `clear_generation BIGINT NOT NULL DEFAULT 0`
   - `created_at_ms BIGINT NOT NULL`, `updated_at_ms BIGINT NOT NULL`, `closed_at_ms BIGINT`
   - Partial unique index: `CREATE UNIQUE INDEX swarms_active_coordinator_idx ON swarms (coordinator_session_id) WHERE state <> 'closed';`
2. **`swarm_members`**:
   - `member_id TEXT PRIMARY KEY` (`swm-m-<32hex>`)
   - `swarm_id TEXT NOT NULL REFERENCES swarms(swarm_id) ON DELETE CASCADE`
   - `name TEXT NOT NULL`
   - `session_id TEXT NOT NULL UNIQUE`
   - `owner_user_id TEXT NOT NULL`, `provider_account_id TEXT NOT NULL`, `runtime_machine_id TEXT NOT NULL`, `target_machine_id TEXT NOT NULL`
   - `operation_id TEXT NOT NULL`, `shard_index INT NOT NULL DEFAULT 0`, `args_hash TEXT NOT NULL`
   - `spawned_by_id TEXT NOT NULL`, `spawned_by_name TEXT NOT NULL`, `depth SMALLINT NOT NULL CHECK (depth IN (1, 2))`
   - `workspace_mode TEXT NOT NULL CHECK (workspace_mode IN ('inherit', 'share', 'branch'))`
   - `workspace_path TEXT NOT NULL DEFAULT ''`, `branch_name TEXT`
   - `model TEXT`, `enable_write_tools BOOLEAN NOT NULL DEFAULT FALSE`, `enable_mcp_tools BOOLEAN NOT NULL DEFAULT FALSE`
   - `forked_from_participant_id TEXT`, `forked_from_session_id TEXT`, `forked_before_seq BIGINT`, `fork_mode TEXT`
   - `channels_json TEXT NOT NULL DEFAULT '["main"]'`
   - `state TEXT NOT NULL CHECK (state IN ('starting', 'working', 'waiting', 'stopping', 'failed', 'killed'))`
   - `cleanup_state TEXT NOT NULL CHECK (cleanup_state IN ('unconfirmed', 'confirmed'))`
   - `held BOOLEAN NOT NULL DEFAULT FALSE`
   - `turn_count BIGINT NOT NULL DEFAULT 1`, `active_turn_seq BIGINT NOT NULL DEFAULT 1`, `turn_start_post_seq BIGINT NOT NULL DEFAULT 0`, `wake_generation BIGINT NOT NULL DEFAULT 0`
   - `last_post_seq BIGINT NOT NULL DEFAULT 0`, `last_post_at_ms BIGINT`, `last_wake_dispatched_at_ms BIGINT`, `budget_notified_at_ms BIGINT`
   - `clear_generation BIGINT NOT NULL DEFAULT 0`
   - `last_error TEXT`
   - `created_at_ms BIGINT NOT NULL`, `updated_at_ms BIGINT NOT NULL`, `killed_at_ms BIGINT`
   - Active/unconfirmed unique name index: `CREATE UNIQUE INDEX swarm_members_active_name_idx ON swarm_members (swarm_id, name) WHERE NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed');`
   - Idempotency constraint: `UNIQUE (swarm_id, operation_id, shard_index)`
   - Machine capacity & cleanup index: `CREATE INDEX swarm_members_runtime_machine_active_idx ON swarm_members (runtime_machine_id, state) WHERE NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed');`
   - Account revocation index: `CREATE INDEX swarm_members_account_active_idx ON swarm_members (provider_account_id) WHERE NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed');`
3. **`swarm_read_cursors`**:
   - `swarm_id TEXT NOT NULL REFERENCES swarms(swarm_id) ON DELETE CASCADE`
   - `participant_id TEXT NOT NULL` (`"coordinator"` or immutable `member_id`)
   - `channel TEXT NOT NULL`
   - `last_read_seq BIGINT NOT NULL DEFAULT 0`
   - `delivered_seq BIGINT NOT NULL DEFAULT 0`
   - `pending_wake_seq BIGINT NOT NULL DEFAULT 0`
   - `updated_at_ms BIGINT NOT NULL`
   - `PRIMARY KEY (swarm_id, participant_id, channel)`
   - Undelivered scan index: `CREATE INDEX swarm_read_cursors_undelivered_idx ON swarm_read_cursors (swarm_id, participant_id) WHERE pending_wake_seq > last_read_seq AND pending_wake_seq > delivered_seq;`
4. **`swarm_messages`**:
   - `swarm_id TEXT NOT NULL REFERENCES swarms(swarm_id) ON DELETE CASCADE`
   - `seq BIGINT NOT NULL`
   - `channel TEXT NOT NULL DEFAULT 'main'`
   - `sender_participant_id TEXT NOT NULL`, `sender_name TEXT NOT NULL`
   - `sender_kind TEXT NOT NULL CHECK (sender_kind IN ('coordinator', 'worker', 'owner', 'system'))`
   - `body TEXT NOT NULL`
   - `mentions_json TEXT NOT NULL DEFAULT '[]'`
   - `screenshot_json TEXT`
   - `operation_id TEXT`
   - `created_at_ms BIGINT NOT NULL`
   - `PRIMARY KEY (swarm_id, seq)`
   - Idempotency index (keyed on immutable `sender_participant_id`): `CREATE UNIQUE INDEX swarm_messages_op_idx ON swarm_messages (swarm_id, sender_participant_id, operation_id) WHERE operation_id IS NOT NULL;`
   - Channel read index: `CREATE INDEX swarm_messages_channel_seq_idx ON swarm_messages (swarm_id, channel, seq ASC);`
5. **`swarm_tasks`**:
   - `swarm_id TEXT NOT NULL REFERENCES swarms(swarm_id) ON DELETE CASCADE`
   - `task_id TEXT NOT NULL`
   - `channel TEXT NOT NULL DEFAULT 'main'`
   - `title TEXT NOT NULL`, `body TEXT NOT NULL DEFAULT ''`
   - `status TEXT NOT NULL CHECK (status IN ('pending', 'in_progress', 'completed', 'cancelled'))`
   - `claimed_by_id TEXT`, `claimed_by_name TEXT`, `result_summary TEXT`
   - `created_at_ms BIGINT NOT NULL`, `updated_at_ms BIGINT NOT NULL`
   - `PRIMARY KEY (swarm_id, task_id)`
   - Claim index: `CREATE INDEX swarm_tasks_pending_idx ON swarm_tasks (swarm_id, status, created_at_ms ASC, task_id ASC) WHERE status = 'pending';`
   - Active-claim recovery index: `CREATE INDEX swarm_tasks_claimed_idx ON swarm_tasks (swarm_id, claimed_by_id) WHERE status = 'in_progress';`
6. **`swarm_notices`**:
   - **Exact shared `notice_delivery.rs` column contract** (`components/store/src/store/managed_calls/notice_delivery.rs:209-215,807-995`):
     - `completion_id TEXT PRIMARY KEY` (`swarm-notice:<swarm_id>:<target_participant_id>:<wake_generation>`)
     - `swarm_id TEXT NOT NULL REFERENCES swarms(swarm_id) ON DELETE CASCADE`
     - `parent_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE` *(holds the woken session ID — coordinator or worker — so every shared `WHERE parent_session_id = $1 AND completion_id = $2` CAS works verbatim)*
     - `target_participant_id TEXT NOT NULL` *(aliased `AS call_id` in `notice_select_cols`)*
     - `target_seq BIGINT NOT NULL`
     - `covered_cursors_json TEXT NOT NULL DEFAULT '{}'` *(immutable per-channel last-included seq from the oldest-first contiguous digest prefix; advances `swarm_read_cursors.delivered_seq` ONLY on `state = 'consumed'` with `reason = 'turn_completed'`)*
     - `clear_generation BIGINT NOT NULL`
     - `state TEXT NOT NULL CHECK (state IN ('enqueued', 'accepted', 'consumed', 'unknown'))`
     - `dispatch_started_at_ms BIGINT`, `dispatch_command_id TEXT`, `dispatch_worker_epoch TEXT`, `echo_seq BIGINT`, `reason TEXT`, `last_undelivered_key TEXT`
     - `notice_text TEXT NOT NULL`
     - `created_at_ms BIGINT NOT NULL`, `updated_at_ms BIGINT NOT NULL`
   - At most one active (`enqueued` or `accepted`) notice per immutable participant: `CREATE UNIQUE INDEX swarm_notices_one_active_idx ON swarm_notices (swarm_id, target_participant_id) WHERE state IN ('enqueued', 'accepted');`
   - Unsettled recovery index matching `subagent_notices_unsettled_idx` (`0105_subagents.sql:106-109`).
   - Echo index on `events` (`payload ->> 'cmid' LIKE 'swarm-notice:%'`).

### 6.2 Clear, Delete, Retention Purge & Non-Circular Cleanup

- **Coordinator Clear (`order_session_clear`)**:
  - Performs **DB-only CAS** inside the Clear transaction: transitions active `swarms.state -> 'closing'`, bumps `swarms.clear_generation`, marks all non-killed `swarm_members.state -> 'stopping'`, requeues any `in_progress` tasks, and withdraws all unstamped `enqueued` `swarm_notices` (`consumed`, `reason = 'session_cleared'`). **Zero remote RPCs** inside the Clear lock!
- **Coordinator Delete / Trash (`components/server-runtime/src/server/execution/sessions.rs:871-878` & `components/server-runtime/src/server/session_trash.rs:85`)**:
  - Calls `mark_swarm_closing_for_coordinator(&state, &session_id)` directly alongside `mark_all_subagents_stopping_for_parent` (both on Trash commit in `server/session_trash.rs:85` and on permanent delete in `execution/sessions.rs:871-878`), marking active `swarms.state -> 'closing'` and all non-killed `swarm_members.state -> 'stopping'`; reconciler drives cleanup.
- **Non-Circular Confirmed Cleanup**:
  - Reconciler (`swarms/reconcile.rs`) processes `stopping`, `failed`, and unconfirmed `killed` members identically to Stage 2:
    1. Stop active worker process on runtime Machine (if live).
    2. Call `Action::Close` (or `Action::AbandonPreparation` if still preparing) on Target Machine and await receipt (`closed` or `not_found`).
    3. Soft-delete `member.session_id` (`sessions.deleted_at` on Postgres / `sessions.deleted_at_ms` on SQLite).
    4. Only after steps 1–3 succeed: commit `state = 'killed'` (or preserve `'failed'`), `cleanup_state = 'confirmed'`, and call `drain_deferred_swarm_wakes(runtime_machine_id)`.
  - When a `closing` Swarm has zero remaining members with `NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')`, reconciler transitions `swarms.state -> 'closed', closed_at_ms = now`.
- **Both-Sides Retention Hard-Delete Guard**:
  - Retention purge SQL excludes any session `S` where:
    ```sql
    NOT EXISTS (
      SELECT 1 FROM swarms sw
      LEFT JOIN swarm_members sm ON sm.swarm_id = sw.swarm_id
      WHERE (sw.coordinator_session_id = S.id OR sm.session_id = S.id)
        AND (
          sw.state <> 'closed'
          OR (sm.member_id IS NOT NULL AND NOT (sm.state IN ('killed', 'failed') AND sm.cleanup_state = 'confirmed'))
        )
    )
    ```
- **Start Lease & Conditional `starting -> working` Fence**: `hub.acquire_swarm_start_lease(&member_session_id)` shields each shard across `PreparationV1` -> `Action::Prepare` -> `starting -> working` CAS -> Turn-1 brief dispatch from premature reconciler failure/cleanup. The `starting -> working` CAS is **conditional on `(!member.enable_write_tools || !swarms.write_fence) AND !member.held`**: if a Plan-Mode fence or Owner Stop arrived while `Action::Prepare` was in flight, Controller instead records `workspace_path`/`branch_name`, transitions `member.state: 'starting' -> 'waiting'`, appends the Turn-1 brief as a `system` board message targeting `member.member_id` (setting `swarm_read_cursors.pending_wake_seq`), and releases `start_lease` WITHOUT submitting Turn 1 so `drain_deferred_swarm_wakes` / Resume dispatches it cleanly once unfenced/unheld!

---

## 7. Antigravity ACP Facade & Tool Budget

### 7.1 Compact 2-Tool Surface (`facade-tools.mjs` + `swarm-durable.mjs`)

To preserve ample headroom inside `AGY_MCP_TOOL_BUDGET_BYTES = 52_000` (`applyAgyToolBudget`), Stage 3 adds only **two** Priority-1 MCP tools (~2.2 KiB combined serialized schema) — exposed **only** when `swarm.enabled === true` (coordinator) or `descriptor.swarm_policy` is present (workers):

1. **`Swarm`** (exposed to Coordinator and `depth == 1` workers; hidden from `depth == 2` helpers and Tier B subagents):
   - `action`: `"status" | "models" | "add" | "model" | "kill" | "title" | "plan" | "close"`
   - Optional fields: `name`, `brief`, `model`, `fork`, `workspace` (`"inherit" | "share" | "branch"`), `read_only`, `enable_mcp_tools`, `n` (`2..6`), `tasks` (`string[]`, max 6), `all`, `reason`, `title`, `plan`, `resume`.
   - Deterministic `operation_id`: derived from `(turnNonce, callId, action, canonicalArgs)` (same Stage 2 `requireInvocationKey` contract so retries replay safely).
2. **`SwarmBoard`** (exposed to Coordinator, `depth == 1` workers, and `depth == 2` helpers):
   - `action`: `"read" | "post" | "claim_next" | "complete_task" | "status"`
   - Optional fields: `since` (`>= 0`, defaults to cursor), `limit` (`1..100`), `channel`, `message`, `mentions`, `task_id`, `summary`, `screenshot` (`{ path, caption }`).
   - Explicitly instructs: *"Do not poll or wait in a loop; after posting, end your turn and Matrix will wake you automatically when mentioned."*

### 7.2 Routing Projection & Hook Updates (`projection.mjs`, `hook.mjs`, `launch.mjs`)

- **`launch.mjs`**: Parses `descriptor.swarm_policy` strictly fail-closed before `initialize` (rejects malformed JSON or coexistence with `subagent_policy`). Sets worker facade mode (`rootReadOnly = !enable_write_tools`, `swarmRole = { swarmId, memberId, memberName, depth, allowMcp: enable_mcp_tools }`), hiding `Subagent*` tools and exposing `SwarmBoard` (+ `Swarm` if `depth == 1`).
- **`projection.mjs`**:
  - On Coordinator when `swarm.enabled === true`: drops `swarm` from `UNAVAILABLE_SKILLS_NOTE` (keeping `schedule`, `browser`, `run-workflow`, `learn` unavailable) and adds a 2-line Swarm routing note directing `/swarm` and multi-agent board coordination to `mcp_matrix_Swarm` + `mcp_matrix_SwarmBoard`, emphasizing turn-end async wakeup (no `swarm_wait`).
  - On Swarm workers (`swarmRole` present): injects a concise `<cowboy_swarm_member>` block naming `member_name`, `depth`, `spawned_by`, `workspace_path`, `branch`, and the board/turn-end wakeup contract (omitting `ROOT_DELEGATION`).
- **`hook.mjs`**: Updates `DELEGATION_REASON` for native `swarm`, `post_message`, `read_board`, `swarm_wait`, `claim_next` to point directly to `mcp_matrix_Swarm` and `mcp_matrix_SwarmBoard` (explaining that `swarm_wait` is replaced by ending the turn for automatic Controller wakeup).

---

## 8. Web & Desktop UI Integration

Stage 3 extends Matrix's existing Tasks pane (`DesktopTasksView` / `MobileTasksSheet`) and session sidebar cleanly:

- **Sidebar & Session-List Filtering**: `SessionMeta::for_client()` adds worker-only `swarm_id`, `swarm_coordinator_id`, `swarm_member_id`, and `swarm_member_name` (never set on Coordinator). Server-side `session_broadcast.rs:60` and Web/iOS sidebar filter out `is_orchestrated_child` (`subagent_parent_id != null || swarm_member_id != null`).
- **REST & Live Update Contract** (all authorized via `http_policy.rs::authorize_session_route`, member mutations keyed strictly on immutable `member_id`):
  - `GET /api/sessions/:id/swarm` -> `{ swarm, members, tasks, recent_messages }` (authoritative snapshot on open/reconnect).
  - `GET /api/sessions/:id/swarm/messages?since=<seq>&channel=<ch>&limit=<n>` -> paginated board log.
  - `POST /api/sessions/:id/swarm/messages` -> Owner board post (`sender_kind = 'owner'`, `sender_participant_id = 'owner'`; clears `held` on explicitly mentioned members), triggering standard `@mention` wakeup.
  - `POST /api/sessions/:id/swarm/members/:member_id/stop` -> **non-destructive** hold (`held = true`) + unstamped notice withdrawal + `AgentCommand::Cancel` (keeps worktree & branch intact).
  - `POST /api/sessions/:id/swarm/members/:member_id/resume` -> clears `held = false` and triggers `drain_deferred_swarm_wakes`.
  - `POST /api/sessions/:id/swarm/members/:member_id/kill` -> **destructive** teardown (`stopping` -> `Action::Close` -> `killed`/`confirmed`).
  - `POST /api/sessions/:id/swarm/close` -> Owner Swarm close (tears down all members cleanly).
  - Lightweight WS broadcast event (`Outbound::SwarmUpdated { session_id, swarm_id, latest_seq, revision }`) triggers debounced UI refresh without bloating the main conversation event stream.
- **Swarm View inside Tasks Pane**:
  - **Overview header**: Swarm title, state chip (`active`/`closing`/`closed`), `write_fence` / budget indicators, goal + threads from `plan_json`, and screenshot timeline cards (loaded through existing authenticated session-file read endpoint scoped to the member's worktree).
  - **Roster list**: Member cards showing `name`, `depth`/`spawned_by`, `model`, `workspace` mode & branch, `state`/`held` chip, turn count, plus **View Transcript** (reusing `SubagentDetail`), **Stop/Resume** (non-destructive, by `member_id`), and **Kill** (destructive with confirm, by `member_id`).
  - **Board tab**: Channel filter pills (`All`, `main`, custom channels), chronological `#seq` messages with highlighted `@mentions`, and an **Owner Compose** input to steer `@coordinator` or any `@member`.

---

## 9. Compatibility, Rollout & Verification Plan

### 9.1 Staged Zero-Downtime Rollout

1. **Step 1 — Plugin (`antigravity-acp`)**: Ship backward-compatible `Swarm` / `SwarmBoard` facade (hidden until `capabilities.experimental.cowboySwarm.enabled` / `matrix_status.swarm.enabled` is true) + `descriptor.swarm_policy` reader. Older Controllers/Machines see zero behavior change.
2. **Step 2 — Controller (`cowboy-server`)**: Deploy additive migrations `0106_swarms.sql` / `0081_swarms.sql`, shared `child_capacity.rs` helper (with unified global lock order), Swarm coordinator/reconciler/watchdog, `NoticeKind::Swarm`, `swarm.*` Agent API, REST/WS endpoints, and Web UI. `agent_api::status.swarm.enabled` stays `false` until runtime Machine reaches protocol 59!
3. **Step 3 — `cowboy-workers` Pin Promotion & Machine Rollout (Protocol 59)**:
   - Verify `executorDigest` mechanical equality gate (`old_pin` vs `new_pin`) and `just execution-keeper-conformance` (12/12) — `matrix-execution-host` is untouched.
   - Advance `inputs.cowboy-workers`, deploy Workshop (`matrix-machine-writer-host-release`) and Studio (`tools/ovh-machine-host-release.sh --workers`) so runtime Machine reaches protocol 59 and workers support `--swarm-policy` + Swarm extension allowlist.
   - `swarm.enabled` flips to `true` automatically with zero manual feature-flag toggles.
4. **Step 4 — Live Studio + Workshop Acceptance**: End-to-end production acceptance on real `antigravity` session (see §9.2).

### 9.2 Verification Matrix

| Layer | Automated & Live Verification Required |
|---|---|
| **Store, Migrations & Shared Machine Cap (`0106`/`0081`, `child_capacity.rs`, `copy.rs`)** | `just test-postgres` + SQLite contract tests: `0106`/`0081` schema parity (`swarm_read_cursors` with `delivered_seq`, `swarm_notices.parent_session_id` + `covered_cursors_json`, `swarms.write_fence`/`budget_notified_at_ms`/`budget_alert_override_used_at_ms`, `swarm_members.held`/`budget_notified_at_ms`, PG `deleted_at` vs SQLite `deleted_at_ms`), `copy.rs` round-trip, killed-name reuse without inheriting `spawned_by_id`/`claimed_by_id`/notice slots, `(swarm_id, operation_id, shard_index)` idempotency, concurrent PG Tier B + Swarm admission proving global lock order (`pg_advisory_xact_lock -> registry -> rows`) never deadlocks and enforces unified 8-active / 32-total cap, `admit_swarm_wake_tx` cap/budget/`write_fence`/`held` enforcement & FIFO drain skipping blocked candidates, `projection.rs::NOTICE_TABLES` advancing `delivered_seq` **strictly on `consumed(reason='turn_completed')`** (NOT on `accepted`, withdrawal, or cancel), oldest-first contiguous prefix digest test with `> 12` pending mentions, default `read` UPSERT paging past `limit` with an absent cursor row, real claim-safe withdrawal (`pending_commit_lock` + `clear_all_notice_claims` + `withdraw_queued_by_cmid`), `claim_next` single-winner concurrency, task requeue on kill/fail, both-sides retention hard-delete guard. |
| **Trusted Launch Policy, Protocol 59 & Worker Security** | Rust tests proving: `StartSession` rejects dual `subagent_policy` + `swarm_policy`; `remote_runtime.rs` gates `EnsureSession`, `RecoverExecutionSession`, and `ReadmitAccountSession` on protocol `>= 59` (never fail-open on protocol 58); persisted swarm identity never launches with `swarm_policy: None`; Coordinator `SessionMeta` never carries `swarm_id`/`swarm_member_id`/`swarm_policy`; `ensure_worker_accepts_swarm_policy` rejects older worker binaries; `read_only_gate` blocks `fs/writeFile` and arbitrary `process/start` for `inherit`/`read_only` swarm workers; `extension_broker.rs` allows ONLY depth-scoped `swarm.*` `matrix_execute` actions on workers and blocks `calls.*`/`subagents.*`/`commands.*`/`control.apply`/`memory_put`. |
| **Controller Coordinator, Wakeup, Budgets, Watchdog & All Gate Sites** | Integration tests proving: completed-turn digest advances `delivered_seq` so Coordinator/worker never self-wakes in a loop even without calling `SwarmBoard(read)`, while Stop->Resume and Plan-Mode fence->clear DO re-wake on withdrawn/cancelled digests; post-commit event-batch `TurnEnd` hook re-wakes immediately without racing `swarm_notices_one_active_idx`; conditional `starting -> working` CAS parks a preparing worker into `waiting` with board brief if `write_fence` or `held` arrived mid-`Action::Prepare`; Coordinator wakeups obey 2 s cooldown, `total_wakeups` budget, and exact one-shot persisted `budget_alert_override_used_at_ms`; `read(since > cursor)` leaves `last_read_seq`/`delivered_seq` unchanged while posting never advances either; `TurnEnd` silent-turn note targets `spawned_by_id` directly (falling back to coordinator if killed); `is_orchestrated_child` blocks all 14 gate sites (including `execution/sessions.rs:799` `delete_now`, `session_broadcast.rs:60`, `subagents.rs:235`, `hub_wrap_up.rs:168,213,325,451,529`, `external_intake.rs`) + grep-ratchet test; `execution::sessions::delete` (`sessions.rs:871-878`) and `server/session_trash.rs:85` close active swarms; `revocation/pass.rs` `stop_account_swarms` blocks revocation completion until all swarm members are confirmed cleaned up; DB-only Clear CAS + non-circular `Action::Close` cleanup confirmation. |
| **Antigravity ACP Proxy & Tool Budget** | Node tests proving: `Swarm`/`SwarmBoard` hidden until `swarm.enabled === true`; `applyAgyToolBudget` keeps Priority-1 tools well under 52 KiB even with 128 user MCP tools; `descriptor.swarm_policy` fails closed on malformed input and hides `Subagent*` on workers; `hook.mjs` denies native `swarm`/`post_message`/`read_board`/`swarm_wait`/`claim_next` with updated guidance; `projection.mjs` switches cleanly between coordinator and worker projections. |
| **Web UI** | Web typecheck, lint, and unit/component tests proving: `swarm_member_id != null` hidden from sidebar/session lists; Swarm Overview/Roster/Board rendering, channel filtering, Owner compose, non-destructive Stop/Resume and destructive Kill keyed on `member_id`. |
| **Live Production Acceptance (Studio + Workshop)** | Real Antigravity session creating a 2-worker Swarm (1 `share` writer + 1 `inherit` read-only reader) + 1 `depth=2` helper: verify isolated worktree write, read-only enforcement on `inherit`, peer `@mention` board handoff waking target across turns without self-wake loop, Coordinator idle wakeup on worker completion, `model` switch on idle worker, `fork: "coordinator"` (`transcript_snapshot`), Coordinator `git diff`/merge of worker branch, and `Swarm(action: "close")` confirming `cleanup_state = 'confirmed'`, soft-delete committed, and zero leaked Workshop keepers. |
