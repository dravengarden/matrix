# Stage 4: Target-Hosted `run_workflow` for Antigravity (Design — Revision 4)

Status: **Design (Revision 4 — Ready for Implementation; All Round 1/2/3 Design Review Findings Resolved)**
Target release: **Component Release `3.179.0`** (`provider-runtime 1.3.54`, `antigravity 0.2.59`, `cowboy-antigravity-acp 1.0.47`), **Machine Protocol 60** (`WORKFLOWS_PROTOCOL_VERSION = 60`), migrations `0107_workflows.sql` (PostgreSQL) and `0082_workflows.sql` (SQLite).
Baseline: `origin/main` at `a3c41f41f`, building directly on Stage 1 (`docs/antigravity-d3-background-commands.md`, Protocol 57), Stage 2 (`docs/antigravity-m3-complete-subagents.md`, Protocol 58), and Stage 3 (`docs/antigravity-stage3-swarm-design.md`, Protocol 59).

**In scope**: Full Target-hosted dynamic Python workflows matching Antigravity's native `run-workflow` skill (`Script` / `ScriptPath`, `Args`, `Cwd`, `Description`, `WaitMsBeforeAsync`, top-level `await`, `log`, `phase`, `agent` single-shot & multi-turn with strict JSON Schema `Finish` enforcement, `parallel` with fail-fast sibling cancellation, `pipeline`, `trajectory`, and `call_tool`), durable Controller-owned persistence and completion notices (`NoticeKind::Workflow`), unified runtime-Machine capacity accounting, trusted fail-closed `WorkflowAgentLaunchPolicy`, Antigravity ACP facade (`RunWorkflow`, `StopWorkflow`, `Finish`), and Web Tasks Pane visualization.

**Out of scope**:
- Saved library-workflow package registries (`import <library>`) across arbitrary global host directories (scripts may import standard library and environment packages, and read files under `Cwd`/target paths; untrusted library loading is deferred).
- Running arbitrary Python workflows while the parent session is in **Plan mode** (denied fail-closed; see §1.2).
- Native `agy` `session/fork` or nested workflows spawned from inside workflow child agents (workflow child agents cannot call `RunWorkflow`, `Subagent`, or `Swarm`).

---

## 1. Architectural Ownership & Core Invariants

In Antigravity's split-execution architecture (`agy` runs in a confined Studio account unit while the workspace lives on a Target Machine such as Workshop or Attic), native `run_workflow` cannot execute inside the Studio unit because the repository files, `ScriptPath`, `Cwd`, `python3`, and workspace tools exist only on the Target Machine, and the Studio `agy` process is stopped when the session idles.

### 1.1 Component Authority Boundaries

1. **Controller (`cowboy-server`) — Single Durable Authority**:
   - Owns the canonical workflow ledger (`workflows`, `workflow_events`, `workflow_agents`, `workflow_rpc_receipts`, `workflow_notices`) in PostgreSQL and SQLite.
   - Enforces owner/session/account authorization, confirmed **non-Plan** mode admission + live mode-downgrade fencing, `clear_generation` CAS, deadlock-free Target/Runtime locking (`child_capacity.rs`), per-session/per-workflow budgets, authoritative JSON Schema validation of turn-authenticated `Finish` results, frozen `trajectory` snapshots, independent Runtime + Target child cleanup confirmation, lifecycle cancellation (`Stop`, `Cancel`, `Clear`, `Trash`/`Delete`, Account Stop/Revocation), reconciliation, and durable `[Matrix]` completion notice delivery (`NoticeKind::Workflow`).
2. **Target Machine (`cowboy-machine`, Protocol 60) — Contained Python Runner & RPC Relay**:
   - Runs each workflow's `python3` process inside its own transient systemd user service (`cowboy-wf-<workflow_id>.service`) placed in the existing true sibling **`cowboy-background.slice`** (`MemoryHigh=infinity`, hard `MemoryMax=20G`, `MemorySwapMax=2G`, `TasksMax=2048`, `OOMPolicy=kill`, mandatory delegated `task/` sub-cgroup, PID-1 init process-tree reaper, hard TTL deadline — extending Stage 1's `background_commands` containment so `cowboy-wf-*` enforces the exact same mandatory `task/` cgroup and host-side pre-exec verification with zero fallback).
   - Serves a private per-workflow Unix domain socket at a **short path** under `/run/user/<uid>/cw/<wf_short>/s` (<= 45 bytes, well below Linux's 107-byte `sun_path` limit). Inside PID-1 init, the supervisor opens `O_PATH` directory fds for the inputs dir, bridge dir, and lease dir **before** applying Stage 1's `/run/user/<uid>` and `state_dir` masks, and bind-mounts ALL THREE **read-only (`MS_RDONLY | MS_NOSUID | MS_NODEV | MS_NOEXEC`)** inside the runner's private `/tmp/cowboy-wf/{inputs,bridge,lease}`. Because `connect()` to an `AF_UNIX` socket succeeds on an `MS_RDONLY` bind mount (exempt from `EROFS`), user script code CANNOT write to `/run/user/<uid>` tmpfs, fill host RAM, or plant symlinks next to `s`, while a re-bound socket after `cowboy-machine` restart stays immediately reachable! `manifest.json` and `result.json` stay outside the runner's visible filesystem (writable solely by the trusted host supervisor).
   - **Zero Controller credentials, bearer tokens, or network listeners** ever enter the workflow process environment. All Controller RPCs (`log`, `phase`, `agent_*`, `cancel_rpc`, `trajectory`, `matrix_read`) bridge over `/tmp/cowboy-wf/bridge/s` -> `cowboy-machine` -> existing authenticated Machine <-> Controller WebSocket (`MachineEvent::WorkflowRpc` / `MachineCommand::Workflow { RpcReply }`).
   - **Namespace-preserving `call_tool`**: Workspace tools (`ReadFile`, `ListDirectory`, `SearchFiles`, `WriteFile`, `EditFile`, `RunCommand`) run **inside the workflow's own confined mount/PID namespace and delegated `task/` cgroup** (never inside resident `cowboy-machine` outside Stage 1's state/socket masks).
   - Survives `cowboy-machine` restarts: on startup recovery, `cowboy-machine` verifies `lstat` before unlinking/re-binding `/run/user/<uid>/cw/<wf_short>/s` inside the same directory inode for every non-terminal manifest using its supervisor-private `rpc_token`; reconnects verify `SO_PEERCRED` (matching UID + live runner cgroup/PID lineage) and `rpc_token`, and replay in-flight RPCs idempotently under the original `rpc_id`.
3. **Runtime Machine (`cowboy-machine` + `matrix-acp-worker`, Protocol 60) — Trusted Workflow Child Agents**:
   - Launches each workflow child agent (`agent(...)`) as an orchestrated durable child session carrying a trusted `StartSession::workflow_agent_policy: Option<WorkflowAgentLaunchPolicy>` (mutually exclusive with `subagent_policy` and `swarm_policy`, fail-closed across Controller, Machine, worker CLI `--workflow-agent-policy`, and `antigravity-acp/launch.mjs`).
   - Pre-persists `session_workflow_agent_identity` and `session_workflow_agent_policy` before launch, attaches them atomically in `Hub::project_new_session`, **and** restores/verifies them against the authoritative `workflow_agents` row across Controller restart, session metadata reload, and Machine worker adoption/drift checks.
   - Enforces `SessionMeta::is_orchestrated_child()` across all 14+ orchestration gate sites.
4. **Antigravity ACP Proxy (`antigravity-acp`, `0.2.59`, `cowboy-antigravity-acp 1.0.47`) — Compact Facade**:
   - On ordinary root sessions when `matrix_status.workflows.enabled === true`, exposes two Priority-1 MCP tools (`RunWorkflow` and `StopWorkflow`, ~1.6 KiB combined inside `AGY_MCP_TOOL_BUDGET_BYTES = 52_000`), drops `run-workflow` from `UNAVAILABLE_SKILLS_NOTE`, and directs native `run_workflow` attempts in `hook.mjs` to `mcp_matrix_RunWorkflow`.
   - On workflow child sessions (`descriptor.workflow_agent_policy` present), exposes **one** Priority-1 `Finish` tool (`mcp_matrix_Finish`), hides `Subagent*`, `Swarm*`, `RunWorkflow`, and `StopWorkflow`, and enforces `enable_write_tools` / `enable_mcp_tools` fail-closed.

### 1.2 Hardened Security & Failure-Mode Invariants

1. **Plan Mode Denies Admission, Mode Downgrade Stops Live Workflows & In-Unit Relative Lease Self-Fences Even When `cowboy-machine` Is Down**:
   - `workflows.start` requires confirmed `mode == "default"` (Antigravity root sessions only; `plan` or unconfirmed/switching mode returns `permission_mode_denied`).
   - Each admitted workflow records `admitted_mode_rev`. Whenever the parent transitions from `"default"` to `"plan"` (or an unconfirmed/uncertain mode), Controller immediately transitions active workflows for that parent to `cancelling`, sets `plan_fence_pending = true` (surfaced in REST/WS/UI until `target_cleanup_confirmed == true`), fences all new child dispatches/turns, and dispatches Target `Stop` + child `Close`.
   - **Clock-skew-free, in-unit relative heartbeat lease (`WORKFLOW_LEASE_TTL_MS = 180_000`)**:
     - Both `Start` and periodic `HeartbeatLease` (sent every `45 s`) carry a **relative** `lease_ttl_ms` (never a Controller wall-clock timestamp!).
     - Target Machine computes `local_lease_deadline` from its **own** local clock (`CLOCK_MONOTONIC` / local epoch) and atomically updates `<wf_private_dir>/lease/deadline` (bind-mounted `MS_RDONLY` at `/tmp/cowboy-wf/lease/deadline` inside the unit, and persisted in supervisor `manifest.json`).
     - **PID-1 init INSIDE `cowboy-wf-*` itself** checks `/tmp/cowboy-wf/lease/deadline` every 5 s: if Target's local clock exceeds `deadline` (whether because the Controller link partitioned OR because `cowboy-machine` itself crashed/wedged!), **PID-1 init kills `task/` cgroup itself** (`status = 'interrupted'`, `reason = 'controller_lease_expired'`), guaranteeing the 180 s fence bound even when `cowboy-machine` is down!
     - **Permanently unreachable Target recovery**: Mirrors Stage 1's operator abandon contract — an explicit operator command (`matrix operator workflows abandon <workflow_id>`) may force-confirm cleanup for a decommissioned Target so revocation/purge can never wedge permanently, while ordinary automatic reconcilers never assume cleanup without Target confirmation.
2. **Scoped Capability Gate (Protocol 60 + Worker Flag + Signed Adapter Capability)**:
   - `matrix_status.workflows.enabled` is `true` **only** when ALL hold:
     1. Ordinary root Antigravity session (`provider == "antigravity"`, `!meta.system`, `!meta.closing`, `meta.trashed_at_ms.is_none()`, `!meta.is_orchestrated_child()`, not a managed call).
     2. Target Machine speaks Machine protocol `>= 60` AND reports `WorkflowCapability.ready == true` (passing the disposable `cowboy-wf-probe-*` containment probe).
     3. Runtime Machine speaks Machine protocol `>= 60` AND the session's pinned signed Antigravity Provider generation declares `workflow_agent_policy: true` in its signed contract (`antigravity >= 0.2.59`).
   - `remote_runtime.rs` gates `EnsureSession`, `RecoverExecutionSession`, and `ReadmitAccountSession` (including reconnect and rollback) on Runtime Machine protocol `>= 60` + worker `--workflow-agent-policy` + signed adapter `workflow_agent_policy` capability whenever `workflow_agent_id.is_some()`.
3. **Triple-Policy Mutual Exclusion & Authoritative Recovery**:
   - At most one of `subagent_policy`, `swarm_policy`, `workflow_agent_policy` may exist on a session, `StartSession`, worker CLI, or execution descriptor.
   - Across Controller startup/reload and Machine worker adoption, every session carrying any workflow identity or matching an active `workflow_agents` row is verified against `workflow_agents`; missing, malformed, or conflicting identity/policy across all three child kinds fails closed. Machine adoption includes `workflow_agent_policy` in drift comparisons.
4. **Workspace Isolation, Explicit `inherit` Divergence & Verified Commit SHA Handoff**:
   - **Intentional safety divergence from native `agy`** (explicitly documented in Appendix A and `RunWorkflow` tool description):
     - `workspace="inherit"` binds to the **parent's live workspace directory** with **`enable_write_tools = false`** enforced by `read_only_gate`. Requesting a writable custom `DefineSubagent` type with `workspace="inherit"` is rejected fail-closed with `invalid_workspace_policy`; if a `"self"` child under `workspace="inherit"` attempts a write tool, `antigravity-acp` returns a clear `read_only_inherit` hint.
     - `workspace="share"` and `workspace="branch"` provision isolated child worktrees/clones via Stage 2/3 worktree preparation and admit `enable_write_tools = true` for `"self"` and writable custom types.
     - **Guaranteed commit + `head_commit` SHA handoff for writers**: Before `mcp_matrix_Finish` accepts a writable (`share`/`branch`) child's result, `antigravity-acp` runs a fast read-only Git check on the child's Target worktree (`git status --porcelain` + `git rev-parse HEAD`):
       - If the worktree has uncommitted or untracked changes, `mcp_matrix_Finish` rejects in-turn with `uncommitted_changes` (prompting the child to `git add && git commit` before retrying `Finish`) so single-shot teardown NEVER silently discards dirty edits!
       - When clean, `mcp_matrix_Finish` passes the verified `head_commit` SHA to `workflows.agent_finish`, Controller persists `last_head_commit` on `workflow_agents`, and `AgentTurnOk` returns `{ result, agent_id, branch_name, head_commit }` so workflow scripts inspect/merge the exact immutable commit SHA (`git show <head_commit>:...`, `git diff`, `git merge <head_commit>`) without racing later multi-turn commits or touching masked `state_dir/worktrees/<child>` paths!
5. **Dedicated Trusted `Finish` Route & Strict Extension Broker Isolation**:
   - `extension_broker.rs` inspects the worker's trusted `WorkflowAgentLaunchPolicy` directly (never `SessionMeta`).
   - `enable_mcp_tools` is **always `false`** when `enable_write_tools == false`; custom types with `enable_mcp_tools: true` are allowed ONLY on writable `share`/`branch` children AND still obey the broker's child-safe allowlist (blocking `calls.*`, `review.*`, `subagents.*`, `swarm.*`, `commands.*`, `workflows.start`, `workflows.stop`, `control.apply`, `documents.*`, `preferences.*`, `accounts.*`, `memory_put`, and Matrix `/v1/observe` before discovery, startup, and invocation).
   - Regardless of `enable_mcp_tools`, `extension_broker.rs` exposes ONLY the single trusted `workflows.agent_finish` action on workflow child sessions and enforces `read_only_gate` on `fs/writeFile` and `process/start` whenever `enable_write_tools == false`.
6. **Authenticated RPC Authority & Lifecycle State Ordering**:
   - `workflows.start` persists `run_incarnation` BEFORE sending `WorkflowCommand::Start`.
   - Controller verifies `(workflow.target_machine_id == conn.machine_id && workflow.run_incarnation == msg.run_incarnation)` on every `WorkflowRpc` and `WorkflowTerminal`.
   - Controller accepts `WorkflowRpc` when `workflow.state IN ('starting', 'running')`, atomically transitioning `starting -> running` on whichever arrives first (`Start` ack or first authenticated `WorkflowRpc`). During `cancelling`, control-lane RPCs (`CancelRpc`, `AgentClose`, `Log`) remain accepted while new admissions (`AgentRun`, `AgentTurn`) are refused.
7. **Rollback-Compatible Retention Guards (`ON DELETE CASCADE` + Explicit Purge Guards)**:
   - `workflows(parent_session_id)` uses `REFERENCES sessions(id) ON DELETE CASCADE` (preserving rollback compatibility with older batched `DELETE FROM sessions WHERE id = ANY($1)`). `workflow_agents(workflow_id)` uses `REFERENCES workflows(workflow_id) ON DELETE CASCADE`; `workflow_agents(parent_session_id)` and `workflow_agents(session_id)` are plain indexed `TEXT NOT NULL` columns (matching `0105_subagents.sql` / `0106_swarms.sql`).
   - Both PostgreSQL (`session_lineage/pg.rs`) and SQLite (`session_lineage/sqlite.rs`) add `NOT EXISTS` guards to candidate selection AND final `DELETE` predicates blocking purge of any session `s` while any active or unconfirmed (`cleanup_state <> 'confirmed'`) `workflows` row (`parent_session_id = s.id`) or `workflow_agents` row (`parent_session_id = s.id OR session_id = s.id`) exists.

---

## 2. Persistence Schema, `copy.rs` Parity & Total Lock Order (`0107_workflows.sql` / `sqlite/0082_workflows.sql`)

All boolean columns use `BOOLEAN NOT NULL DEFAULT FALSE` on PostgreSQL and `INTEGER NOT NULL DEFAULT 0 CHECK (col IN (0, 1))` on SQLite; all text fields normalize NUL bytes via `sanitize_store_text`. All five tables are registered in `components/store/src/store/copy.rs` in strict FK order (`workflows` -> `workflow_events` -> `workflow_agents` -> `workflow_rpc_receipts` -> `workflow_notices`, after `sessions`) and verified by a populated PG-to-SQLite round-trip test.

### 2.1 `workflows`

Key columns: `workflow_id TEXT PRIMARY KEY`, `run_incarnation TEXT NOT NULL`, `parent_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE`, `owner_user_id`, `provider_account_id`, `runtime_machine_id`, `target_machine_id`, `operation_id`, `args_hash` (`UNIQUE (parent_session_id, operation_id)`), `description`, `cwd`, `script_path`, `admitted_mode_rev`, `plan_fence_pending`, `parent_cutoff_seq`, `trajectory_snapshot_json` (`<= 200` steps / `<= 1 MiB`), `definitions_json`, `clear_generation`, `sync_wait_reserved`, `sync_wait_owner`, `sync_wait_lease_until_ms`, `state` (`starting|running|cancelling|completed|failed|expired|stopped|interrupted`), `cleanup_state` (`unconfirmed|confirmed`), `target_cleanup_confirmed`, `current_phase`, `exit_code`, `error_line`, `error_message`, `output_tail`, `output_total_bytes`, `output_truncated`, `deadline_ms`, `created_at_ms`, `started_at_ms`, `finished_at_ms`, `updated_at_ms`.

### 2.2 `workflow_events`

`PRIMARY KEY (workflow_id, seq)`, `workflow_id REFERENCES workflows(workflow_id) ON DELETE CASCADE`, `kind IN ('phase', 'log')`, `phase_name TEXT`, `body TEXT NOT NULL` (`<= 16 KiB/event`, `<= 2,000` events / `512 KiB` per workflow), `created_at_ms BIGINT NOT NULL`.

### 2.3 `workflow_agents`

Key columns: `agent_id TEXT PRIMARY KEY`, `workflow_id TEXT NOT NULL REFERENCES workflows(workflow_id) ON DELETE CASCADE`, `parent_session_id TEXT NOT NULL`, `session_id TEXT NOT NULL UNIQUE`, `owner_user_id`, `provider_account_id`, `runtime_machine_id`, `target_machine_id`, `create_rpc_id` (`UNIQUE (workflow_id, create_rpc_id)`), `phase_name`, `role`, `type_name`, `workspace_mode`, `workspace_path`, `branch_name`, `last_head_commit TEXT`, `model TEXT NOT NULL`, `enable_write_tools`, `enable_mcp_tools`, `system_prompt`, `single_shot`, `state` (`starting|running|waiting|stopping|killed|failed`), `runtime_cleanup_confirmed`, `target_cleanup_confirmed`, `session_soft_deleted` (`sessions.deleted_at` on PG / `sessions.deleted_at_ms` on SQLite), `cleanup_state` (`unconfirmed|confirmed`), `turn_count`, `active_turn_seq`, `cancel_requested_turn_seq INTEGER`, `active_turn_token`, `active_rpc_id`, `active_schema_rev`, `active_schema_json`, `active_dispatch_command_id`, `active_dispatch_worker_epoch`, `active_prompt_echo_seq`, `turn_finish_seq`, `turn_finish_json` (canonical compact JSON `<= 240 KiB`), `last_error`, `created_at_ms`, `updated_at_ms`, `closed_at_ms`.

### 2.4 `workflow_rpc_receipts`

`PRIMARY KEY (workflow_id, rpc_id)`, `workflow_id REFERENCES workflows(workflow_id) ON DELETE CASCADE`, `kind IN ('log', 'phase', 'agent_run', 'agent_turn', 'agent_close', 'cancel_tombstone')`, `args_hash TEXT NOT NULL`, `state IN ('pending', 'completed', 'cancelled', 'failed')`, `response_json TEXT` (**embedded JSON value, max 264 KiB**), `agent_id TEXT`, `created_at_ms`, `updated_at_ms`.

- **Durable race-free `CancelRpc`**:
  - Locks in the total order `workflows -> workflow_rpc_receipts -> workflow_agents`.
  - If receipt absent: inserts `kind = 'cancel_tombstone', args_hash = 'cancel_tombstone', state = 'cancelled'`.
  - If receipt `state == 'pending'`: CAS updates `state = 'cancelled'`. If `agent_id` is already linked, inside the **same transaction**:
    - For `single_shot == true`: sets `workflow_agents.state = 'stopping'` (so reconciler durably finishes teardown on crash!).
    - For `single_shot == false` (multi-turn handle): sets `workflow_agents.cancel_requested_turn_seq = active_turn_seq` (cancelling ONLY the active turn while keeping the handle usable per `SKILL.md`; reconciler retries `AgentCommand::Cancel` on crash!).
  - Every `workflow_rpc_receipts` completion update is guarded by `WHERE state = 'pending'`, so TurnEnd settlement can NEVER overwrite `'cancelled'` with `'completed'`.
  - Replay checks `state == 'cancelled'` (including `kind == 'cancel_tombstone'`) BEFORE comparing `args_hash`, and child admission re-checks `receipt.state == 'pending' FOR UPDATE` inside the same transaction that inserts `workflow_agents`.

### 2.5 `workflow_notices`, `NoticeKind::Workflow` & Exact `WaitMsBeforeAsync` Arbitration

- `workflow_notices` has `CHECK (state IN ('enqueued', 'pending_sync', 'accepted', 'consumed', 'unknown'))`, `completion_id = 'wf-notice:' || workflow_id`, reserved `cmid` prefix `wf-notice-cmd-`.
- Wired across `agent_model.rs` (`NoticeKind::Workflow`, `is_tracked_notice_cmid`, `NoticeKind::from_cmid`), `notice_delivery.rs` (`claim` picks `enqueued` only; `Clear`/`session_deleted` terminalize `enqueued|pending_sync|accepted`), and `projection.rs::NOTICE_TABLES`.
- **Exact CAS & Lease-Bounded Sync Wait**:
  - `workflows.start` (when `wait_ms_before_async > 0`) stamps `sync_wait_reserved = true`, `sync_wait_owner = current_boot_id`, `sync_wait_lease_until_ms = now_ms + 15_000`.
  - Waiter deadline is strictly `min(sync_wait_lease_until_ms - 1000, wait_start + wait_ms_before_async)`.
  - On synchronous wakeup: executes `UPDATE workflow_notices SET state = 'consumed', reason = 'returned_synchronously' WHERE workflow_id = $1 AND state = 'pending_sync'` AND checks **`rows_affected == 1`**.
    - If `rows_affected == 1`: clears `sync_wait_reserved = false` in the same tx and returns the full terminal payload synchronously (if the HTTP/MCP response is lost mid-flight, `matrix_receipt(domain="workflows", operation)` replays the exact terminal payload keyed by the same `completion_id`).
    - If `rows_affected == 0` (already promoted to `enqueued` by lease expiry or terminalized by Clear): returns the async `"running"` / background shape so the result is NEVER delivered twice or returned after Clear!
  - **Notice-driven reconciler & startup recovery**: scans `workflow_notices WHERE state = 'pending_sync'` directly and promotes any row whose workflow is NOT `(sync_wait_reserved = true AND sync_wait_owner = current_boot_id AND sync_wait_lease_until_ms > now_ms)` to `state = 'enqueued'` while clearing `sync_wait_reserved = false`!

### 2.6 Total Lock Order & Deadlock-Free Capacity Budgets

- **Total lock order across ALL paths** (SQLite uses `BEGIN IMMEDIATE`):
  1. Optional advisory lock (ONLY acquired when holding zero row locks, NEVER nested, NEVER taken by `Clear`/`Trash`/`Revocation`/`Stop`):
     - `workflows.start`: `cowboy_target_workflow_cap:<target_machine_id>`
     - Child admission (`AgentRun`/`AgentTurn`): `cowboy_machine_child_cap:<runtime_machine_id>` (`child_capacity.rs`)
  2. Account lock: `provider_account_registries` -> `provider_account_controls FOR SHARE`
  3. Row locks in strict order: `sessions` -> `workflows` -> `workflow_rpc_receipts` -> `workflow_agents` -> `workflow_notices`.
- **Budgets & Bounded Capacity Wait**:
  - Workflow limits: `MAX_CONCURRENT_WORKFLOWS_PER_SESSION = 2`, `MAX_CONCURRENT_WORKFLOWS_PER_MACHINE = 4`.
  - Unified Runtime Machine caps (`child_capacity.rs`): active (`subagent_sessions starting/running` + `swarm_members starting/working` + `workflow_agents starting/running`) `<= 8`; total unconfirmed (`cleanup_state <> 'confirmed'` across all 3 tables) `<= 32`.
  - Per-workflow budgets: `MAX_ACTIVE_TURNS_PER_WORKFLOW = 6`, `MAX_RETAINED_HANDLES_PER_WORKFLOW = 12` (`starting|running|waiting`), `MAX_TOTAL_AGENTS_PER_WORKFLOW = 48`, `MAX_TURNS_PER_WORKFLOW_AGENT = 30`.
  - **Bounded wait (`MAX_CAPACITY_WAIT_MS = 120_000`, retryable) with cross-table progress check**:
    - Controller releases all SQL locks and RPC permits before waiting.
    - Immediately rejects (`retained_handle_limit_exceeded`) if `MAX_RETAINED_HANDLES_PER_WORKFLOW (12)` is full, OR if the unified 32-cap is full while **zero** children across all 3 tables on connected Runtime Machines are making progress (`starting`, `running`/`working`, or `stopping AND cleanup_state <> 'confirmed'`).
    - Otherwise waits up to `min(120_000 ms, workflow_deadline)` on the per-Machine capacity `Notify`, returning retryable `capacity_wait_timeout` if slots do not free in time.

---

## 3. Target Machine Protocol 60, Containment & Python Harness (`components/machine/src/workflows/`)

- **Bounds**: Inline `script <= 256 KiB`; `script_path <= 512 KiB`; `args_json <= 256 KiB`; `description <= 512 B`; per-RPC frame `<= 2 MiB`; max in-flight non-control RPCs per workflow `= 16`; dedicated 16-slot control lane for `Start`/`Stop`/`StopScope`/`Reconcile`/`Purge`/`HeartbeatLease`/`CancelRpc`/`AgentClose`/`RpcReply`.
- **Stop-before-Start fencing**: `Start`/`Stop`/`Reconcile` serialize per `workflow_id` via `id_locks`; `Stop` on an absent ID writes an atomic tombstone manifest BEFORE returning `cleanup_confirmed: true`.
- **Stage 1-compatible read-only mounts**: Open `O_PATH` fds for `inputs`, `bridge` (`/run/user/<uid>/cw/<wf_short>`), and `lease` dirs **before** applying Stage 1 masks, then bind-mount all three `MS_RDONLY | MS_NOSUID | MS_NODEV | MS_NOEXEC` at `/tmp/cowboy-wf/{inputs,bridge,lease}`.
- **Real Workflow Readiness Probe**: Disposable `cowboy-wf-probe-<uuid>.service` inside `cowboy-background.slice` proving mandatory `task/` cgroup, read-only `/tmp/cowboy-wf/{inputs,bridge,lease}` mounts + Stage 1 masks, `python3 >= 3.8` authenticated `SO_PEERCRED` + nonce handshake over `/tmp/cowboy-wf/bridge/s`, in-unit lease file visibility, and clean teardown.
- **Confined `call_tool`**: `ReadFile`/`ListDirectory`/`SearchFiles`/`WriteFile`/`EditFile`/`RunCommand` execute inside the workflow's own confined mount namespace and `task/` cgroup (with read-before-write SHA-256 optimistic concurrency + `flock` + atomic rename for writes); `matrix_read` forwards over `/tmp/cowboy-wf/bridge/s`; interactive/unsupported tools raise `ToolError(..., denied=True)`.

---

## 4. Workflow Child Agents, Turn-Authenticated `Finish`, Model Authorization & `TurnEnd` Anchor

- **Model authorization**: Resolved against fresh account-scoped options + Matrix's Orchestrator/quota admission gate (`session_configuration.rs`), awaiting child `config_option_update` confirming the concrete model before Turn 1.
- **Closed JSON Schema Draft-07 subset (`components/server-runtime/src/server/workflows/schema.rs`)**: Supports ONLY `type`, `enum`, `const`, `required`, `properties`, `additionalProperties`, `items` (single subschema only), `minItems`, `maxItems`, `minLength`, `maxLength`, `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, `anyOf`, `oneOf`, `allOf`, `nullable`, `title`, `description`, `default`; rejects unsupported keywords fail-closed at admission.
- **Canonical size budget**: Finish value is validated and measured on its canonical compact JSON serialization (`<= 240 KiB`), embedded directly as a JSON value (NOT a double-escaped string) inside `AgentTurnOk`, and asserted `len(serialized_receipt_envelope) <= 264 KiB` BEFORE accepting the Finish CAS!
- **Turn-authenticated immutable `Finish` + `TurnEnd` anchor**: Bound to `(active_turn_seq, active_turn_token, active_dispatch_worker_epoch, active_prompt_echo_seq)`, immutable on first valid Finish, settled via identical post-commit hook + 10 s reconciler CAS (`WHERE workflow_rpc_receipts.state = 'pending'`).

---

## 5. Parent Lifecycle, Independent Cleanup & Revocation Gates

1. **Parent Cancel**: Hooks BOTH `AgentCommand::Cancel` AND `send_delivery.rs:355–367` (even when parent is idle).
2. **Parent Clear (`session_metadata.rs`)**: Inside Clear tx (no advisory locks), advances `clear_generation`, sets active `workflows` to `cancelling`, withdraws `workflow_notices` (`enqueued|pending_sync|accepted -> unknown(clear_superseded)`).
3. **Parent Trash / Permanent Delete (`execution/sessions.rs` & `session_trash.rs:247–269`)**: Routes both paths through workflow teardown and preserves parent worktree until confirmed.
4. **Account Stop & Revocation (`controls/reconcile.rs:179–194`, `revocation/pass.rs:159–168`, `revocation.rs:278–309`, `revocation/completion.rs`)**: Gates both ordinary stops and revocation (before wiping grants, native logout, or sandbox removal) on confirmed workflow cleanup.
5. **Independent Child Cleanup Confirmation**:
   - In the transaction setting `workflow_agents.cleanup_state = 'confirmed'` (requiring `runtime_cleanup_confirmed AND target_cleanup_confirmed AND session_soft_deleted`), ALSO atomically transitions `state = 'killed'` whenever `state == 'stopping'` (preserving `'failed'`), so purge guards and capacity progress predicates stay 100% consistent!
   - `workflows.cleanup_state = 'confirmed'` ONLY when `workflows.target_cleanup_confirmed == true` AND zero `workflow_agents` with `cleanup_state <> 'confirmed'` remain.

---

## 6. Antigravity ACP Facade & Web Tasks Pane UI

- **ACP Facade**: Priority-1 `RunWorkflow` + `StopWorkflow` on root sessions (`workflows.enabled === true`), Priority-1 `Finish` on workflow child sessions (`descriptor.workflow_agent_policy`), dropping `run-workflow` from `UNAVAILABLE_SKILLS_NOTE`, updating `hook.mjs` denial, enforcing `read_only_inherit` hint + pre-Finish clean-commit check for `share`/`branch` writers.
- **Web UI (`WorkflowPanel.tsx`, `useWorkflows.ts`, `workflowApi.ts`)**: REST `GET /api/sessions/:id/workflows`, `GET /api/sessions/:id/workflows/:workflow_id`, `POST /api/sessions/:id/workflows/:workflow_id/stop`, WS `Outbound::WorkflowUpdated`, Tasks Pane integration (`DesktopTasksView` / `MobileTasksSheet`) with 0-tolerance `no-tsx-store` / `no-tsx-api` compliance.

---

## 7. Staged Zero-Downtime Rollout & Verification Matrix

1. **Plugin (`3.179.0`, `antigravity 0.2.59`, `provider-runtime 1.3.54`)**: Publish 7/7 plugins to `/var/lib/cowboy/plugins/catalog` and converge Workshop & Studio.
2. **Controller & Web**: Deploy additive `0107_workflows.sql` / `0082_workflows.sql`, `NoticeKind::Workflow`, `child_capacity.rs`, workflow coordinator/reconciler, Agent API, REST/WS, Web UI (`workflows.enabled` stays `false` until both Target and Runtime reach Protocol 60).
3. **Worker Pin & Protocol 60 Machine Rollout**: Verify `executorDigest` equality + `just execution-keeper-conformance` (12/12), advance `inputs.cowboy-workers`, roll out Workshop, Studio (`--workers`), and Attic; `workflows.enabled` flips to `true` automatically.
4. **Live Production Acceptance (Studio + Workshop on `antigravity 0.2.59`)**: Synchronous `WaitMsBeforeAsync` workflow, multi-phase background workflow (`phase`, `log`, frozen `trajectory`, `parallel` read-only `inherit` + writable `share` with commit SHA handoff, multi-turn `a = agent(...)` across 2 turns + `del a`, `[Matrix]` completion notice, `cleanup_state = 'confirmed'`), `StopWorkflow` cancellation, and Plan-mode refusal.

---

## Appendix A: Native `run-workflow/SKILL.md` API Parity Checklist

Verified against Studio's `builtin/skills/run-workflow/SKILL.md` (`agy 1.5.20`):

| Native `run_workflow` Contract | Stage 4 Mapping |
| --- | --- |
| `Script` XOR `ScriptPath`, `Args`, `Cwd`, `Description` | Supported identically (`Script <= 256 KiB`, `ScriptPath <= 512 KiB`, `Args <= 256 KiB`) |
| `WaitMsBeforeAsync` (`0..=10000` ms) | Crash-safe `sync_wait_owner`/`sync_wait_lease_until_ms` + exact `rows_affected == 1` `pending_sync` CAS + notice-driven reconciler |
| Top-level `await`, `async def`, trailing `repr`, `print`/`stderr` -> `Output:`, error line | AST-transforming `runtime.py` preserving exact `lineno`/`col_offset` |
| `CONVERSATION_ID`, `STEP_INDEX`, `WORKSPACES` | Parent `session_id`, `parent_cutoff_seq`, `(workspace_root,)` |
| `log(*args)`, `phase(name)` | Persisted in `workflow_events` (idempotent by `rpc_id`), streamed via `WorkflowUpdated` |
| `agent(prompt, schema, role, type_name="self", workspace="inherit", model=None)` | Lazy single-shot & multi-turn (`del a` closes), turn-authenticated `Finish`, closed Draft-07 schema (`<= 240 KiB` canonical JSON). **Intentional safety divergence**: `workspace="inherit"` is strictly read-only (`read_only_inherit` hint on write); writers MUST use `workspace="share"` or `workspace="branch"` and commit before `Finish` (returning `{ result, agent_id, branch_name, head_commit }` for Git-ref handoff). |
| `parallel(items, fn)` & `pipeline(items, fn)` | Concurrent with durable `CancelRpc` tombstones + control-lane sibling cancellation; sequential pipeline |
| `trajectory(last, types, tools, min_index, max_index)` | Frozen admission-time `trajectory_snapshot_json` (`<= 200` steps, `<= 1 MiB`), `Step(dict)` with attribute access |
| `call_tool(name, **args)` (`ToolError(.tool, .message, .denied)`) | Confined inside runner namespace/`task/` cgroup (`ReadFile`, `ListDirectory`, `SearchFiles`, `WriteFile`, `EditFile`, `RunCommand` with read-before-write SHA-256 conflict check) + `matrix_read` over `MS_RDONLY` `/tmp/cowboy-wf/bridge/s` |
| Parent Stop cancels running workflow agents | Wired across `AgentCommand::Cancel`, `send_delivery.rs`, Clear, Trash/Delete, Plan downgrade (+ 180 s in-unit lease self-fence), and Account Stop/Revocation |
| Saved library workflows (`import <library>`) & Plan-mode workflows | Explicitly out of scope for Stage 4 |
