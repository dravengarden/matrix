# Phase S3: Session-owned work view, admission locks, durable approvals and notice ledgers

Parent architecture: `chg-y04py9` (Session agents and session-owned work, shipping order **S1 → S3 → S2**).

## Goal

Unify how every session-owned work kind governs Trash, hard purge, prompt-dispatch purge and startup restore pins, and bring peer-watch notices (including waves, reminders and signal digests) and managed-call approvals under the same durable at-most-once notice and admission-serialization contracts used by calls, background commands, subagents, swarms and workflows. S3 ships directly on top of S1 (`c17608487`) with strictly additive schema and rollback-safe dual-path cutover to S1.

## Scope & Architecture

### 1. Single store view: `session_work`

Create one identical SQL view `session_work` in PostgreSQL (`migrations/0135_session_owned_work.sql`) and SQLite (`migrations/sqlite/0108_session_owned_work.sql`) with columns:

`(session_id TEXT, work_kind TEXT, work_id TEXT, role TEXT, stage TEXT, blocks_trash INT, blocks_purge INT, pins_restore INT)`

- `role`: `'owner'` or `'participant'`.
- `stage`: `'active' | 'cleanup' | 'pre_admission' | 'notice'`.
- Flags use integer `0`/`1` on both backends so shared SQL predicates (`WHERE blocks_trash = 1`, `WHERE blocks_purge = 1`, `WHERE pins_restore = 1`) are identical across PostgreSQL and SQLite.

**Notice state classification** (shared across all 7 notice ledgers: `managed_call_notices`, `background_command_notices`, `subagent_notices`, `swarm_notices`, `workflow_notices`, `peer_notices`, `approval_notices`):
- **Active deliverable notice**: `state IN ('enqueued', 'accepted', 'pending_sync')` (`pending_sync` on `workflow_notices` only).
- **Promotable unknown notice**: `state = 'unknown' AND ((reason IN ('worker_stopped', 'turn_unconfirmed') AND echo_seq IS NOT NULL) OR reason = 'dispatch_unconfirmed')`.
- **Irrecoverable retirement**: When notice recovery inspects a `dispatch_unconfirmed` row and finds no matching `persisted_in_flight_prompts` entry AND its `dispatch_worker_epoch` is no longer live (or the recipient session is soft-deleted), recovery transitions it to terminal `reason = 'dispatch_irrecoverable'` (or `'parent_deleted'`), stopping unbounded retries and releasing `pins_restore`.

| `work_kind` | Source table | Session column (`role`) | Row filter | `stage` | `blocks_trash` | `blocks_purge` | `pins_restore` |
|---|---|---|---|---|---|---|---|
| `managed_call` | `managed_agent_calls` | `parent_session_id` (`owner`), `child_session_id` (`participant`, `IS NOT NULL`) | `state NOT IN ('completed','failed','cancelled')` | `'active'` | `1` | `1` | `1` |
| `background_command` | `background_commands` | `session_id` (`owner`) | `state IN ('starting','running','stopping') OR cleanup_state <> 'confirmed'` | `'active'` if active else `'cleanup'` | `1` if active else `0` | `1` | `1` |
| `subagent` | `subagent_sessions` | `parent_session_id` (`owner`) | `NOT (state IN ('killed','failed') AND cleanup_state = 'confirmed')` | `'active'` if `state IN ('starting','running','stopping')` else `'cleanup'` | `1` if `state IN ('starting','running','stopping')` else `0` | `1` | `1` |
| `subagent` | `subagent_sessions` | `child_session_id` (`participant`) | `NOT (state IN ('killed','failed') AND cleanup_state = 'confirmed')` | `'active'` if `state IN ('starting','running','stopping')` else `'cleanup'` | `1` | `1` | `1` |
| `swarm` | `swarms` (+ `swarm_members`, `swarm_notices`) | `coordinator_session_id` (`owner`) | `state <> 'closed'` OR live/unconfirmed member OR live-recipient unsettled `swarm_notices` (`sn.swarm_id = sw.swarm_id` and recipient `sessions.deleted_at[_ms] IS NULL`) | `'active'` if open, `'cleanup'` if unconfirmed member, else `'notice'` | `1` if open or live/unconfirmed member else `0` | `1` | `1` |
| `swarm` | `swarm_members` JOIN `swarms` | `sm.session_id` (`participant`) | `sw.state <> 'closed' OR NOT (sm.state IN ('killed','failed') AND sm.cleanup_state = 'confirmed')` | `'active'` if live else `'cleanup'` | `1` | `1` | `1` |
| `workflow` | `workflows` | `parent_session_id` (`owner`) | `state IN ('starting','running','cancelling') OR cleanup_state <> 'confirmed'` | `'active'` if active else `'cleanup'` | `1` | `1` | `1` |
| `workflow` | `workflow_agents` | `parent_session_id` (`owner`), `session_id` (`participant`) | `NOT (state IN ('killed','failed') AND cleanup_state = 'confirmed')` | `'active'` if live else `'cleanup'` | `1` | `1` | `1` |
| `peer_watch` | `peer_watches` | `sender` (`owner`) | all rows | `'active'` if `terminal IS NULL` else `'notice'` | `1` | `1` | `1` |
| `peer_watch` | `peer_watches` | `target` (`participant`) | all rows | `'active'` if `terminal IS NULL` else `'notice'` | `1` if `terminal IS NULL` and `EXISTS (SELECT 1 FROM sessions s WHERE s.id = peer_watches.target AND s.status <> 'crashed')` else `0` | `1` | `1` |
| `pending_approval` | `managed_call_approvals` | `parent_session_id` (`owner`) | `state = 'waiting' OR (state = 'decided' AND deferred_dispatch_state = 'pending')` | `'active'` if `'waiting'` else `'pre_admission'` | `1` | `1` | `1` |
| `scheduled_wakeup` | `scheduled_wakeups` | `session_id` (`owner`) | all rows | `'active'` | `1` | `1` | `1` |
| `automation_run` | `automation_runs` | `session_id` (`owner`, `IS NOT NULL`) | `state IN ('preflight_running','session_starting','running','awaiting_input','stopping','settling')` | `'active'` | `1` | `1` | `1` |
| `automation_run` | `automation_run_descendants` | `child_session_id` (`participant`) | `cleanup_state <> 'confirmed'` | `'cleanup'` | `1` | `1` | `1` |
| Own notices (7 ledgers) | `managed_call_notices`, `background_command_notices`, `subagent_notices`, `swarm_notices`, `workflow_notices`, `peer_notices`, `approval_notices` | `parent_session_id` (`owner`; `'participant'` for non-coordinator `swarm_notices`) | Active deliverable OR promotable unknown notice | `'notice'` | `1` if active deliverable else `0` | `0` | `1` if recipient `deleted_at[_ms] IS NULL` else `0` |

Why own notices have `blocks_purge = 0` and promotable `unknown` notices have `blocks_trash = 0`:
- A soft-deleted session (`deleted_at[_ms] IS NOT NULL`) is permanently deleted and can never consume notices; purging it cascades its own notice rows (preserving `managed_calls/notice_delivery/tests.rs:1265-1275`). By contrast, a closed swarm's coordinator retains `blocks_purge = 1` while any **live** member still holds an unsettled `swarm_notices` row, preventing coordinator purge from cascading `swarms → swarm_notices` out from under a live member.
- A promotable `unknown` notice is recovery-fenced (never auto-resent); setting `blocks_trash = 0` prevents an irrecoverable `dispatch_unconfirmed` row from permanently vetoing Trash on a live session, while `pins_restore = 1` keeps it hydrated for recovery until promoted or retired to `dispatch_irrecoverable`.
- `peer_watches.target` sets `blocks_trash = 0` when the target is `crashed` so `reap_startup_failures` still auto-trashes superseded failed launches while keeping `blocks_purge = 1` and `pins_restore = 1`. Idle subagents keep `blocks_trash = 0` on the owner while blocking hard purge and pinning restore.

**Single-predicate consumers & atomic purge snapshot:**
1. `session_trash::trash_idle_sessions`: locks `sessions` in sorted ascending `id` order FIRST, then expires `managed_call_approvals` for those locked sessions (`state = 'waiting' AND expires_at_ms <= $now`), then checks `EXISTS (SELECT 1 FROM session_work WHERE session_id = $1 AND blocks_trash = 1)`.
2. `session_lineage::{pg,sqlite}::purge_deleted_*` & `Store::purge_deleted`: locks expired candidate `sessions` in sorted ascending `id` order (`ORDER BY id FOR UPDATE` on PG, `BEGIN IMMEDIATE` on SQLite) FIRST, expires elapsed `waiting` approvals for those locked sessions, rechecks `AND NOT EXISTS (SELECT 1 FROM session_work AS work WHERE work.session_id = sessions.id AND work.blocks_purge = 1)` alongside `plugin_uninstall_operations`, executes `DELETE FROM sessions ... RETURNING id`, and deletes `prompt_dispatches` for the exact `actually_purged` session IDs **inside the same transaction** (eliminating cross-statement snapshot drift in `eval_sources/pre_delete.rs`). Direct calls to `purge_prompt_dispatches_for_expired_sessions` also use the identical `session_work.blocks_purge = 1` + `plugin_uninstall_operations` guard.
3. `restore::pins::load_restore_recovery_pins`: expires elapsed `waiting` approvals under canonical lock order, then runs `SELECT DISTINCT session_id FROM session_work WHERE pins_restore = 1`.

### 2. Canonical lock order & admission locks serializing with Trash

Global lock order across every Trash, purge, sweep, approval and work-admission transaction:
`sessions` (sorted ascending by `id`, `FOR UPDATE` on PG / `BEGIN IMMEDIATE` on SQLite) → `managed_call_approval_revisions` → `managed_call_approvals` → `approval_notices` (and existing `sessions → swarms → swarm_members` order).

Every admission transaction checks `trashed_at_ms IS NULL AND deleted_at[_ms] IS NULL` on `sessions` under that lock:
- **Peer watches (`admit_peer_watch`)**: Locks `[sender, target]` in ascending `id` order, verifies `sender` is neither trashed nor deleted and `target` is not deleted (and not trashed for live admissions), binds exact `sender_created_at_ms` / `target_created_at_ms`, and returns a typed refusal when unavailable.
- **Pending approvals (`record_pending_approval` / `decide_approval_batch` / expiry sweep)**: Locks `parent_session_id` (or sorted candidate parent IDs for sweeps) FIRST before mutating `managed_call_approval_revisions` or `managed_call_approvals`, rechecking eligibility under lock and refusing admission when trashed or deleted.
- **Swarms (`ensure_active_swarm` and `admit_swarm_add`)**: Both lock `coordinator_session_id` `FOR UPDATE` BEFORE `swarms` and require `trashed_at_ms IS NULL AND deleted_at[_ms] IS NULL`.
- **Scheduled wakeups (`upsert_wakeup` + live scheduler)**: `upsert_wakeup` locks `session_id` `FOR UPDATE` with `trashed_at_ms IS NULL AND deleted_at[_ms] IS NULL`, returning `Ok(false)` (non-poisoning) when trashed or deleted. `Hub::schedule_wakeup` attaches a monotonic per-session `wakeup_generation` and arms the live scheduler timer **only** when durable admission acknowledges `Ok(true)` for the session's current generation (in-memory mode with `store == None` arms immediately). A Trash-refused wakeup never leaves a live timer armed.

### 3. Durable pending approvals, input-bound identity & pre-admission deferred calls

Add `managed_call_approval_revisions (parent_session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE, prompt_revision BIGINT NOT NULL DEFAULT 0)` and `managed_call_approvals`:

- **Identity & input binding**:
  - `approval_id TEXT PRIMARY KEY` (`apr-<24 hex>`), immutable per approval instance.
  - Partial unique index on `(parent_session_id, request_id, scope_kind, scope_value) WHERE state IN ('waiting', 'decided')`.
  - `request_fingerprint TEXT NOT NULL`: canonical SHA-256 over authorization-relevant call inputs (`requested_agent`, `purpose`, `access`, `preset`, `instruction`, `context`, `conversation`, `routing`, normalized `output` format/schema preserving only the existing internal Auto-review normalization, and `labels` excluding transient `notify`). Every lookup (`refused`, `refused_preset`, `check_preset`, `admitted`) verifies `request_fingerprint` matches; a different fingerprint under the same live key is refused with `approval_request_conflict` (`not_submitted`) and never inherits or overwrites the earlier decision. `admitted` consumes only the matching `(approval_id, request_fingerprint)` instance.
- **Columns**: `parent_session_id` (FK CASCADE), `request_id`, `scope_kind` (`'policy'|'preset'`), `scope_value`, `request_fingerprint`, `agent`, `purpose_json`, `summary`, `reason`, `preset`, `state` (`'waiting'|'decided'|'admitted'|'expired'|'discarded'`), `decision` (`'once'|'session'|'decline'`), `policy_apply_state` (`NULL|'pending'|'applied'`), `deferred_call_json`, `deferred_dispatch_state` (`NULL|'pending'|'dispatched'|'notified'|'discarded'`), `deferred_call_id`, `seen_at_ms`, `expires_at_ms`, `decided_at_ms`, `created_at_ms`, `updated_at_ms`.
- **`Decision::Session` durability**: `decide_approval_batch` sets `policy_apply_state = 'pending'` in the decision transaction for decided `scope_kind = 'policy'` rows (never preset rows). Applying `allow_session` widens only those presented policy agents idempotently and marks `policy_apply_state = 'applied'`. Startup recovery replays any `policy_apply_state = 'pending'` rows before rehydrating prompts so a crash between decision and settings persistence never loses session-wide authorization.
- **Pre-admission deferred calls & expiry exemption**:
  - `Decision::Once | Decision::Session` on a row with `deferred_call_json` atomically transitions `state = 'decided', deferred_dispatch_state = 'pending'`.
  - **Exempt from `DECIDED_TTL` expiry**: The expiry sweep expires ONLY `state = 'waiting' AND expires_at_ms <= now_ms` and `state = 'decided' AND deferred_dispatch_state IS NULL AND expires_at_ms <= now_ms`. A `deferred_dispatch_state = 'pending'` row retains its `session_work` pin and authorization across arbitrary downtime until launched or durably settled.
  - Boot rehydrates ALL non-expired `waiting` rows, ALL non-expired `decided` rows, AND ALL `deferred_dispatch_state = 'pending'` rows (restoring exact `check_preset` authorization before launching).
  - Live and recovered deferred launchers drive `pending` rows idempotently through `dispatch_calls_with_options` (deduplicated on `(parent_session_id, request_id)` in `managed_agent_calls`): on call start → `state = 'admitted', deferred_dispatch_state = 'dispatched', deferred_call_id`; on terminal start error → atomically insert `approval_notices` (`approval-notice:<approval_id>:failed`) + `deferred_dispatch_state = 'notified'`; if parent missing/closing/trashed → `deferred_dispatch_state = 'discarded'`.
  - `Decision::Decline` on a deferred row atomically inserts `approval_notices` (`approval-notice:<approval_id>:declined`) and sets `deferred_dispatch_state = 'notified'` in the decision transaction.

### 4. Durable peer and approval notice ledgers & rollback-safe cutover

Extend `NoticeKind` in `components/store/src/agent_model.rs` with:
- `NoticeKind::Peer` (`PEER_NOTICE_PREFIX = "session-notice:"`), backed by `peer_notices` and partial echo index `events_peer_notice_echo_idx`.
- `NoticeKind::Approval` (`APPROVAL_NOTICE_PREFIX = "approval-notice:"`), backed by `approval_notices` and partial echo index `events_approval_notice_echo_idx`.

Both tables share the standard durable notice ledger columns (`completion_id TEXT PRIMARY KEY`, `parent_session_id`, `clear_generation`, `state`, `dispatch_started_at_ms`, `dispatch_command_id`, `dispatch_worker_epoch`, `echo_seq`, `reason`, `last_undelivered_key`, `notice_text`, `created_at_ms`, `updated_at_ms`) plus an optional `delivery_cmid TEXT` (default `NULL`; when non-`NULL`, claim, queue, dispatch and echo tracking use `COALESCE(delivery_cmid, completion_id)` while preserving the original logical `completion_id` identity), and join `managed_calls/notice_delivery.rs`, `projection.rs`, `remote_runtime/notice_recovery.rs`, and `is_reserved_call_notice_cmid` (blocking client forgery on S3).

- **`peer_notices` kinds (waves, singles, reminders, legacy waves, signal digests)**:
  - `notice_kind CHECK (notice_kind IN ('single', 'wave', 'reminder', 'legacy_wave', 'signal_digest'))`, `membership_available INT NOT NULL DEFAULT 1`, `member_keys_json TEXT NOT NULL DEFAULT '[]'`, and optional `startup_failure_json TEXT`. No 1:1 unique constraint on `(target, prompt)`.
  - Distinct `completion_id`s: `session-notice:<target>:<prompt>`, `session-notice:<target>:<prompt>:restart`, `session-notice:wave:<24hex>`, `session-notice:<target>:<prompt>:r<1..3>`, and `session-notice:signal-digest:<uuid>`.
  - `signal_digest` emits `session-notice:signal-digest:<uuid>` as `notice_kind = 'signal_digest'`, `membership_available = 0`, using the same durable ledger + queue path.
  - **Reminder withdrawal & startup repair**: Unclaimed `reminder` rows (`state = 'enqueued' AND dispatch_started_at_ms IS NULL AND echo_seq IS NULL`) may be withdrawn live or during `startup_restore::withdraw_restored_peer_reminders`, atomically retiring the ledger row (`state = 'unknown', reason = 'withdrawn'`) together with removing the queue copy. Claimed, `accepted`, or echoed reminders are never withdrawn and go through normal reconciliation.
- **`approval_notices`**:
  - Distinct `completion_id`: `approval-notice:<approval_id>:declined` and `approval-notice:<approval_id>:failed`, with `approval_id TEXT NOT NULL UNIQUE REFERENCES managed_call_approvals(approval_id) ON DELETE CASCADE` and `outcome CHECK (outcome IN ('declined', 'failed'))`.
- **Trusted-origin legacy adoption & rollback-safe dual-path cutover (S1 ↔ S3)**:
  - **Trusted provenance gate**: Because S1 did not reserve `session-notice:` or `approval-notice:` and `prompt_origin.rs` inferred `Cowboy("session_notice")` from the `cmid` prefix when dispatch provenance was absent, legacy adoption from `sessions.queue` and echo settlement from `events` NEVER trust `cmid` prefix or prefix-derived `events.promptOrigin` alone. Queue adoption requires `QueuedMessage.origin == DeliveryOrigin::Cowboy { source }` (`"session_notice"` for `Peer`, `"managed_call"` / `"approval_notice"` for `Approval`). Legacy echo settlement requires an independently authoritative `prompt_dispatches(session_id, cmid)` row with `origin == DeliveryOrigin::Cowboy { source }` matching the notice kind, and rejects any echo lacking that authoritative Cowboy dispatch record or carrying a conflicting origin. Unrelated client-authored messages carrying those prefixes under S1 are never adopted and never suppress genuine Controller notices.
  - **S1 → S3 upgrade**: Partially tagged S1 wave rows in `peer_watches` are grouped by `wave::recover_batches` before individual watches and committed atomically as `notice_kind = 'wave'`. Fully retired S1 queued waves (where S1 deleted `peer_watches`) adopt with `notice_kind = 'legacy_wave'`, `membership_available = 0`, preserving original `completion_id` and `notice_text`; queued `signal-digest` rows adopt as `notice_kind = 'signal_digest'`. Pre-upgrade `call-approval-declined:*` / `call-approval-failed:*` rows drain normally as legacy automatic messages.
  - **S3 → S1 → S3 rollback & roll-forward**: S3 writes every `peer_notices` and `approval_notices` entry into `sessions.queue` before retiring `peer_watches`. On rollback, S1 drains `sessions.queue` without stamping the new ledgers, moving items into `persisted_in_flight_prompts:<session>` and `prompt_dispatches` before sending to a worker (and S1 `startup_restore` may strip queued reminders, or S1 parking may mark `prompt_dispatches.undelivered_retired = TRUE`). On roll-forward to S3, recovery reconciles any unstamped `enqueued` row absent from `sessions.queue` in strict order (using `effective_cmid = COALESCE(delivery_cmid, completion_id)`): (1) trusted `events` echo backed by an authoritative matching Cowboy `prompt_dispatches` row → settle `consumed`/`accepted`; (2) `notice_kind = 'reminder'` absent from queue, `persisted_in_flight_prompts` and matching Cowboy `prompt_dispatches` → retire `withdrawn` (never resurrect S1-pruned reminders); (3) present in `persisted_in_flight_prompts:<session>` with matching Cowboy origin → defer to in-flight reconciliation without rebuilding; (4) present in `prompt_dispatches` with **matching Cowboy origin** and `undelivered_retired = TRUE` → treat as terminal (`state = 'unknown', reason = 'undelivered_retired'`), preserving any parked draft and never re-enqueueing the permanently retired `cmid`; (5) present in `prompt_dispatches` with **matching Cowboy origin** and `undelivered_retired = FALSE` → fail closed to `state = 'unknown', reason = 'dispatch_unconfirmed'` (never resend an ambiguous S1 handoff); (6) if a pre-S3 **non-Cowboy** `prompt_dispatches` row already occupies `(parent_session_id, effective_cmid)`, leave that client dispatch untouched, atomically bind a fresh reserved `delivery_cmid` (`session-notice:rebind:<uuid>` / `approval-notice:rebind:<uuid>`) on the ledger row while retaining the original `completion_id`, and enqueue once under `delivery_cmid`; (7) otherwise (no `events` echo, no in-flight entry, and no `prompt_dispatches` row) → re-enqueue once.

### 5. Copy and restore coverage

- Add `managed_call_approval_revisions`, `managed_call_approvals`, `approval_notices`, and `peer_notices` to `TABLES` in `components/store/src/store/copy.rs` in FK DAG order (after `sessions` and `peer_watches`). `session_work` is a SQL view, not a base table, so `copy_contract_covers_the_complete_migrated_schema` passes on both backends.
- Startup restore uses `session_work WHERE pins_restore = 1` for eager hydration and recovers pending `Decision::Session` policy applications, waiting/decided/pre-admission-deferred approvals, and unsettled `peer_notices` / `approval_notices`.

### Disposition of `chg-y04py9` carried S3 findings

| Carried finding | Disposition in `chg-0hf36e` |
|---|---|
| 1. View roles for participants, unconfirmed cleanup and unsettled notices | Closed by §1 `session_work` view (owner/participant roles, separate `blocks_trash`/`blocks_purge`/`pins_restore`, coordinator live-member notice purge guard, irrecoverable notice retirement) |
| 2. Purge of prompt dispatches | Closed by §1 consumer #2 (atomic `prompt_dispatches` deletion for `actually_purged` inside the `purge_deleted_*` transaction, plus `session_work.blocks_purge = 1` guard) |
| 3. Admission locks for peer watches, approvals, swarms and scheduled wakeups | Closed by §2 (canonical sorted `sessions` lock order on all four admission paths and sweeps + post-ACK wakeup timer arming) |
| 4. Approval request identity and pre-admission deferred calls | Closed by §3 (`approval_id`, `request_fingerprint` input binding, `policy_apply_state`, `deferred_dispatch_state = 'pending'` exempt from `DECIDED_TTL` expiry) |
| 5. Wave batches vs one-notice-per-command | Closed by §4 (`peer_notices` supporting `single`, `wave`, `legacy_wave`, `reminder`, `signal_digest` with atomic wave settlement) |
| 6. Approval notice identities | Closed by §4 (`approval-notice:<approval_id>:<declined|failed>`, `NoticeKind::Approval`, `approval_id UNIQUE`) |
| 7. Dual-path notice cutover without duplicates or stranding | Closed by §4 (trusted-origin legacy adoption, S1 in-flight/`prompt_dispatches` fencing on S3→S1→S3 roll-forward, reminder startup retirement) |
| 8. Copy and restore coverage of new tables | Closed by §5 (`copy.rs` DAG registration + `session_work` restore pins + startup recovery) |

## Delta

### ADDED req-s3wk01: One `session_work` view decides Trash, hard purge, prompt-dispatch purge and restore pins

PostgreSQL and SQLite define the `session_work` view covering managed calls, peer watches, pending approvals (including pre-admission deferred calls), background commands, subagents, swarms (including coordinator purge protection for live members' unsettled `swarm_notices`), workflows, scheduled wakeups, automation runs (including unconfirmed descendants) and all seven durable notice ledgers. Each row identifies `(session_id, work_kind, work_id, role, stage, blocks_trash, blocks_purge, pins_restore)`. Own notices block Trash only while active deliverable (`enqueued`/`accepted`/`pending_sync`), never veto hard purge of an already soft-deleted recipient, and retire irrecoverable `dispatch_unconfirmed` rows once no in-flight prompt or live worker epoch remains. Trash, hard purge, prompt-dispatch purge (deleted for `actually_purged` inside the same purge transaction) and restore pins use `session_work` as their sole work predicate, while non-work guards such as unfinished Plugin uninstalls stay in force.

- Verified-by: manual:planned for S3 — test:components/store/src/store/session_work.rs::view_matches_per_kind_trash_and_purge_rules
- Verified-by: manual:planned for S3 — test:components/store/src/store/session_work.rs::closed_swarm_coordinator_purge_waits_for_live_member_notice
- Verified-by: manual:planned for S3 — test:components/store/src/store/prompt_dispatches.rs::expired_dispatch_purge_is_atomic_with_session_purge

### ADDED req-s3wk02: Admission locks serialize peer watches, approvals, swarms and scheduled wakeups with Trash

All Trash, purge, expiry-sweep and work-admission transactions follow canonical sorted `sessions` lock order (`FOR UPDATE` on PostgreSQL, `BEGIN IMMEDIATE` on SQLite) before mutating approval, revision, swarm, watch or wakeup rows, and work admissions require `trashed_at_ms IS NULL` and not soft-deleted. Peer-watch admission locks `[sender, target]` in ascending session-id order matching Trash. Scheduled wakeup timers arm only after durable admission succeeds for the session's current generation, so a Trash-refused wakeup never fires on later restore.

- Verified-by: manual:planned for S3 — test:components/store/src/store/storage_contract_tests/trash_cascade.rs::peer_watch_admission_serializes_with_trash
- Verified-by: manual:planned for S3 — test:components/store/src/store/storage_contract_tests/trash_cascade.rs::approval_swarm_and_wakeup_admission_serialize_with_trash
- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/session_trash.rs::refused_wakeup_never_arms_live_scheduler_across_restore

### ADDED req-s3wk03: Pending approvals and pre-admission deferred calls are durable and input-bound

Managed-call policy and restricted-preset approvals persist in `managed_call_approvals` with monotonic `prompt_revision` in `managed_call_approval_revisions`, stable `approval_id`, a live uniqueness constraint over `(parent_session_id, request_id, scope_kind, scope_value)`, and a canonical `request_fingerprint` binding authorization-relevant call inputs (including normalized `output` format and schema) so conflicting retries are rejected (`approval_request_conflict`). `Decision::Session` persists `policy_apply_state = 'pending'` in the decision transaction and recovers across restart. Approved deferred MCP calls persist `deferred_dispatch_state = 'pending'` and recover idempotently across restarts. Expiry bars new admission, including deferred launches. A matching call admitted before expiry still settles. Retain terminal approvals past seven days and count those kept at startup.

- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/managed_calls/approval.rs::pending_approval_survives_restart
- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/managed_calls/approval.rs::approval_fingerprint_rejects_mutated_retry_and_recovers_session_policy
- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/managed_calls/approval.rs::pre_admission_deferred_call_recovers_idempotently_before_ttl
- Verified-by: `test:components/server-runtime/src/server/managed_calls/approval.rs::pause_auto_delete_expired_launch_and_seven_day_history`

### ADDED req-s3wk04: Peer and approval notices use the durable notice contract with rollback-safe cutover

`NoticeKind::Peer` (`session-notice:`) and `NoticeKind::Approval` (`approval-notice:`) join the shared durable claim, dispatch, echo-projection and recovery contract backed by `peer_notices` and `approval_notices`. `peer_notices` supports `single`, `wave`, `legacy_wave`, `signal_digest`, and withdrawable unclaimed `reminder` notices (including atomic retirement during startup restore) with distinct `completion_id`s; `approval_notices` records at most one durable `declined` or `failed` outcome notice per `approval_id`. Legacy queue adoption requires trusted Cowboy `QueuedMessage.origin`, and legacy echo or dispatch-based settlement requires an independently authoritative matching Cowboy `prompt_dispatches` row (never prefix-derived `events.promptOrigin` or non-Cowboy dispatches), so pre-upgrade client-authored messages using those prefixes are never adopted and never suppress Controller notices (a legacy non-Cowboy `cmid` collision rebinds delivery to a fresh reserved `delivery_cmid` while preserving the ledger's `completion_id` and leaving the client dispatch untouched). S3 → S1 → S3 roll-forward reconciles `events`, `persisted_in_flight_prompts`, and matching Cowboy `prompt_dispatches` so queued notices deliver once, S1-pruned reminders stay retired, S1 `undelivered_retired = TRUE` dispatches settle as terminal `undelivered_retired` without reusing retired `cmid`s, and ambiguous S1 worker handoffs fence to `dispatch_unconfirmed` instead of duplicating.

- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/peer_notices.rs::peer_notice_and_reminders_are_delivered_once_after_restart
- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/peer_notices.rs::peer_wave_legacy_signal_digest_and_rollback_cutover
- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/managed_calls/approval.rs::approval_outcome_notice_is_durable

### ADDED req-s3wk05: Durable-store copy and restore cover all S3 tables

`managed_call_approval_revisions`, `managed_call_approvals`, `approval_notices` and `peer_notices` are included in `components/store/src/store/copy.rs` in FK DAG order, and PostgreSQL-to-SQLite store copy preserves their rows without treating the `session_work` view as a base table. Startup restore pins every session exposed by `session_work WHERE pins_restore = 1`.

- Verified-by: test:components/store/src/store/copy.rs::copy_contract_covers_the_complete_migrated_schema
- Verified-by: manual:planned for S3 — test:components/store/src/store/session_work.rs::restore_pins_match_session_work_view

### MODIFIED req-6d2x7f @ sha256:214c2eb85bf4: Retention never deletes early

Retention is the owner's `trash.retention_days`: 1–365, default 30. A missing or malformed value uses the default. A deadline is `trashed_at + retention`.

- The sweep starts 2 minutes after boot so Machines can confirm stops, then runs every 60 s.
- An owner whose preference read fails is skipped, never swept with the default.
- Soft-deleted rows are hard-purged after 3 days (`PURGE_RETENTION_DAYS`), unless an explicit recorded absolute purge deadline governs the row (e.g. Plugin uninstall) or `session_work` marks `blocks_purge = 1` for that session; never earlier than that deadline. Soft deletion itself never queues native purge work.
- `prompt_dispatches` rows for hard-purged sessions are deleted inside the same purge transaction for the exact locked, revalidated purge set.
- Hard purge cascades event rows; content-addressed event artifacts are reclaimed only after a reference scan of retained events and the race-avoidance age interval. Shared references survive.

- Verified-by: `test:components/store/src/store/native_conversation_purges/tests.rs::h1_soft_delete_retains_conversation_until_hard_purge_and_uninstall_completes`
- Verified-by: `test:components/store/src/store/plugin_operations/tests.rs::sqlite_plugin_uninstall_transaction_contract`
- Verified-by: `test:components/store/src/store/storage_contract_tests.rs::sqlite_purge_prunes_only_unreferenced_aged_artifacts`
- Verified-by: manual:planned for S3 — test:components/store/src/store/prompt_dispatches.rs::expired_dispatch_purge_is_atomic_with_session_purge

### MODIFIED req-e1000e @ sha256:3b070b0b59f0: Durable completion notice delivery

Every durable completion or outcome notice (managed calls, background commands, subagents, swarms, workflows, peer watches, signal digests and approval outcomes) has lifecycle evidence separate from its work item. On restart, recover notices before send; fence uncertain post-send delivery instead of resending, and retire irrecoverable `dispatch_unconfirmed` attempts once no in-flight record or live worker epoch remains. Owner withdrawal is durable (and unclaimed peer-reminder withdrawal retires the ledger row atomically with queue removal). Reading a terminal managed-call result consumes and withdraws its queued notice; result relay reservation and notice claim are mutually exclusive.

Source: `components/server-runtime/src/server/managed_calls/notice_delivery.rs`, `components/store/src/store/managed_calls/notice_delivery.rs`, `src/remote_runtime/notice_recovery.rs`.

- Verified-by: `test:components/server-runtime/src/server/managed_calls/notice_delivery/tests.rs::restart_recovery_replays_pre_send_fences_post_send_and_respects_owner_withdrawal`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/notice_delivery/tests.rs::reading_terminal_result_marks_consumed_and_withdraws_queued_notice`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/notice_delivery/tests.rs::result_relay_reservation_and_notice_claim_are_mutually_exclusive`
- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/peer_notices.rs::peer_notice_and_reminders_are_delivered_once_after_restart
- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/managed_calls/approval.rs::approval_outcome_notice_is_durable

## Verification

- Verified-by: check:check-compact
