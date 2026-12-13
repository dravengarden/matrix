# Phase S3: Session-owned work view, admission locks, durable approvals and notice ledgers

Parent architecture: `chg-y04py9` (Session agents and session-owned work, shipping order **S1 → S3 → S2**).

## Goal

Unify how every session-owned work kind governs Trash, hard purge, prompt-dispatch purge and startup restore pins, and bring peer-watch notices and managed-call approvals under the same durable at-most-once notice and admission-serialization contracts already used by calls, background commands, subagents, swarms and workflows. S3 ships directly on top of S1 (`c17608487`) with strictly additive schema and rollback-safe dual-path cutover to S1.

## Scope & Architecture

### 1. Single store view: `session_work`

Create one identical SQL view `session_work` in PostgreSQL (`migrations/0135_session_owned_work.sql`) and SQLite (`migrations/sqlite/0108_session_owned_work.sql`) with columns:

`(session_id TEXT, work_kind TEXT, work_id TEXT, role TEXT, stage TEXT, blocks_trash INT, blocks_purge INT, pins_restore INT)`

- `role`: `'owner'` or `'participant'`.
- `stage`: `'active' | 'cleanup' | 'pre_admission' | 'notice'`.
- Flags use integer `0`/`1` on both PostgreSQL and SQLite so shared SQL predicates (`WHERE blocks_trash = 1`, `WHERE blocks_purge = 1`, `WHERE pins_restore = 1`) are identical across backends.

| `work_kind` | Source table | Session column (`role`) | Row filter | `stage` | `blocks_trash` | `blocks_purge` | `pins_restore` |
|---|---|---|---|---|---|---|---|
| `managed_call` | `managed_agent_calls` | `parent_session_id` (`owner`), `child_session_id` (`participant`, `IS NOT NULL`) | `state NOT IN ('completed','failed','cancelled')` | `'active'` | `1` | `1` | `1` |
| `background_command` | `background_commands` | `session_id` (`owner`) | `state IN ('starting','running','stopping') OR cleanup_state <> 'confirmed'` | `'active'` if active else `'cleanup'` | `1` if active else `0` | `1` | `1` |
| `subagent` | `subagent_sessions` | `parent_session_id` (`owner`) | `NOT (state IN ('killed','failed') AND cleanup_state = 'confirmed')` | `'active'` if `state IN ('starting','running','stopping')` else `'cleanup'` | `1` if `state IN ('starting','running','stopping')` else `0` | `1` | `1` |
| `subagent` | `subagent_sessions` | `child_session_id` (`participant`) | `NOT (state IN ('killed','failed') AND cleanup_state = 'confirmed')` | `'active'` if `state IN ('starting','running','stopping')` else `'cleanup'` | `1` | `1` | `1` |
| `swarm` | `swarms` (+ `swarm_members`) | `coordinator_session_id` (`owner`) | `state <> 'closed' OR EXISTS (unconfirmed/live member)` | `'active'` if `state <> 'closed'` else `'cleanup'` | `1` | `1` | `1` |
| `swarm` | `swarm_members` JOIN `swarms` | `sm.session_id` (`participant`) | `sw.state <> 'closed' OR NOT (sm.state IN ('killed','failed') AND sm.cleanup_state = 'confirmed')` | `'active'` if live else `'cleanup'` | `1` | `1` | `1` |
| `workflow` | `workflows` | `parent_session_id` (`owner`) | `state IN ('starting','running','cancelling') OR cleanup_state <> 'confirmed'` | `'active'` if active else `'cleanup'` | `1` | `1` | `1` |
| `workflow` | `workflow_agents` | `parent_session_id` (`owner`), `session_id` (`participant`) | `NOT (state IN ('killed','failed') AND cleanup_state = 'confirmed')` | `'active'` if live else `'cleanup'` | `1` | `1` | `1` |
| `peer_watch` | `peer_watches` | `sender` (`owner`) | all rows | `'active'` if `terminal IS NULL` else `'notice'` | `1` | `1` | `1` |
| `peer_watch` | `peer_watches` | `target` (`participant`) | all rows | `'active'` if `terminal IS NULL` else `'notice'` | `1` if `terminal IS NULL` and `EXISTS (SELECT 1 FROM sessions s WHERE s.id = peer_watches.target AND s.status <> 'crashed')` else `0` | `1` | `1` |
| `pending_approval` | `managed_call_approvals` | `parent_session_id` (`owner`) | `state = 'waiting' OR (state = 'decided' AND deferred_dispatch_state = 'pending')` | `'active'` if `'waiting'` else `'pre_admission'` | `1` | `1` | `1` |
| `scheduled_wakeup` | `scheduled_wakeups` | `session_id` (`owner`) | all rows | `'active'` | `1` | `1` | `1` |
| `automation_run` | `automation_runs` | `session_id` (`owner`, `IS NOT NULL`) | `state IN ('preflight_running','session_starting','running','awaiting_input','stopping','settling')` | `'active'` | `1` | `1` | `1` |
| `automation_run` | `automation_run_descendants` | `child_session_id` (`participant`) | `cleanup_state <> 'confirmed'` | `'cleanup'` | `1` | `1` | `1` |
| Unsettled notices (7 ledgers) | `managed_call_notices`, `background_command_notices`, `subagent_notices`, `swarm_notices`, `workflow_notices`, `peer_notices`, `approval_notices` | `parent_session_id` (`owner`; `'participant'` for non-coordinator `swarm_notices`) | `state IN ('enqueued','accepted'[,'pending_sync']) OR (state = 'unknown' AND ((reason IN ('worker_stopped','turn_unconfirmed') AND echo_seq IS NOT NULL) OR reason = 'dispatch_unconfirmed'))` | `'notice'` | `1` | `1` | `1` |

`peer_watches.target` sets `blocks_trash = 0` when the target is `crashed` so `reap_startup_failures` still auto-trashes superseded failed launches while keeping `blocks_purge = 1` and `pins_restore = 1`. Idle subagents keep `blocks_trash = 0` on the owner (preserving reversible Trash of a parent with an idle child worktree) while blocking hard purge and pinning restore.

**Single-predicate consumers:**
1. `session_trash::trash_idle_sessions` expires `managed_call_approvals` rows with `state = 'waiting' AND expires_at_ms <= $now` inside the Trash transaction, then checks `EXISTS (SELECT 1 FROM session_work WHERE session_id = $1 AND blocks_trash = 1)`.
2. `session_lineage::{pg,sqlite}::purge_deleted_*` expires elapsed `waiting` approvals (`expires_at_ms <= now_ms`) inside the purge transaction and replaces all per-table work `NOT EXISTS` guards with `AND NOT EXISTS (SELECT 1 FROM session_work AS work WHERE work.session_id = sessions.id AND work.blocks_purge = 1)`. Non-work guards (`plugin_uninstall_operations`) remain unchanged.
3. `prompt_dispatches::purge_prompt_dispatches_for_expired_sessions` uses the exact same `session_work.blocks_purge = 1` guard alongside `plugin_uninstall_operations`, preventing premature deletion of `prompt_dispatches` for sessions retained by any work kind.
4. `restore::pins::load_restore_recovery_pins` runs `SELECT DISTINCT session_id FROM session_work WHERE pins_restore = 1` after expiring elapsed `waiting` approvals.

### 2. Admission locks serializing with Trash

Every work admission transaction uses PostgreSQL `BEGIN` + `FOR UPDATE` on `sessions` and SQLite `BEGIN IMMEDIATE`, checking `trashed_at_ms IS NULL AND deleted_at[_ms] IS NULL` before inserting:

- **Peer watches (`admit_peer_watch`)**: Locks `[sender, target]` in ascending `id` order (matching `trash_idle_sessions` lock order to prevent deadlocks), verifies `sender` is neither trashed nor deleted and `target` is not deleted (and not trashed for live admissions), records exact `sender_created_at_ms` / `target_created_at_ms` in the same transaction, and returns a typed refusal when unavailable instead of silently succeeding.
- **Pending approvals (`record_pending_approval` / `decide_approval_batch`)**: Locks `parent_session_id` `FOR UPDATE`, refusing admission when `parent_session_id` is trashed or deleted.
- **Swarms (`ensure_active_swarm` and `admit_swarm_add`)**: Both lock `coordinator_session_id` `FOR UPDATE` BEFORE locking/inserting `swarms` (preserving global lock order `sessions -> swarms`) and require `trashed_at_ms IS NULL AND deleted_at[_ms] IS NULL`.
- **Scheduled wakeups (`upsert_wakeup`)**: Runs inside a transaction locking `session_id` `FOR UPDATE` with `trashed_at_ms IS NULL AND deleted_at[_ms] IS NULL`. When the session is trashed or deleted, commits no row and returns `Ok(false)` so the write-behind queue never poisons on a Trash race.

### 3. Durable pending approvals and pre-admission deferred calls

Add `managed_call_approval_revisions (parent_session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE, prompt_revision BIGINT NOT NULL DEFAULT 0)` and `managed_call_approvals`:

- Primary key: `approval_id TEXT PRIMARY KEY` (`apr-<24 hex>`), immutable per approval request instance.
- Partial unique index on `(parent_session_id, request_id, scope_kind, scope_value) WHERE state IN ('waiting', 'decided')` so at most one actionable row exists per `(parent, request_id, scope)` while consumed/expired requests mint fresh `approval_id`s.
- Columns: `parent_session_id` (FK CASCADE), `request_id`, `scope_kind` (`'policy'|'preset'`), `scope_value`, `agent`, `purpose_json`, `summary`, `reason`, `preset`, `state` (`'waiting'|'decided'|'admitted'|'expired'|'discarded'`), `decision` (`'once'|'session'|'decline'`), `deferred_call_json`, `deferred_dispatch_state` (`'pending'|'dispatched'|'notified'|'discarded'`), `deferred_call_id`, `seen_at_ms`, `expires_at_ms`, `decided_at_ms`, `created_at_ms`, `updated_at_ms`.
- `prompt_revision` increments monotonically in `managed_call_approval_revisions` on every waiting-set mutation (insert, decide, admit, expire), preserving T10 `presented` binding across restarts.
- **Pre-admission deferred calls**:
  - `Decision::Once | Decision::Session` on a row with `deferred_call_json` atomically transitions `state = 'decided', deferred_dispatch_state = 'pending'`. Until settled, `session_work` exposes it (`stage = 'pre_admission'`, `blocks_trash = 1, blocks_purge = 1, pins_restore = 1`).
  - Live execution and startup recovery drive `deferred_dispatch_state = 'pending'` rows idempotently through `dispatch_calls_with_options` (which deduplicates on `(parent_session_id, request_id)` in `managed_agent_calls`). On call start, updates `state = 'admitted', deferred_dispatch_state = 'dispatched', deferred_call_id`. On terminal refusal/error, atomically inserts `approval_notices` (`approval-notice:<approval_id>:failed`) and sets `deferred_dispatch_state = 'notified'`. If parent is missing/closing/trashed, marks `deferred_dispatch_state = 'discarded'`.
  - `Decision::Decline` on a deferred row atomically updates `state = 'decided', decision = 'decline', deferred_dispatch_state = 'notified'` AND inserts `approval_notices` (`approval-notice:<approval_id>:declined`) in one SQL transaction.
- **Startup & expiry**: Boot rehydrates non-expired `waiting` rows (re-broadcasting overlays and recording approval occurrences) and recovers all `deferred_dispatch_state = 'pending'` rows. Periodic sweep expires elapsed rows (`WAITING_TTL` 15s, `MCP_WAITING_TTL` 15m, `DECIDED_TTL` 30m) and prunes terminal rows older than 7 days with no unsettled `approval_notices`.

### 4. Durable peer and approval notice ledgers & rollback-safe cutover

Extend `NoticeKind` in `components/store/src/agent_model.rs` with:
- `NoticeKind::Peer` (`PEER_NOTICE_PREFIX = "session-notice:"`), backed by `peer_notices` and partial echo index `events_peer_notice_echo_idx`.
- `NoticeKind::Approval` (`APPROVAL_NOTICE_PREFIX = "approval-notice:"`), backed by `approval_notices` and partial echo index `events_approval_notice_echo_idx`.

Both tables share the exact durable notice ledger columns (`completion_id TEXT PRIMARY KEY`, `parent_session_id`, `clear_generation`, `state`, `dispatch_started_at_ms`, `dispatch_command_id`, `dispatch_worker_epoch`, `echo_seq`, `reason`, `last_undelivered_key`, `notice_text`, `created_at_ms`, `updated_at_ms`) and join `managed_calls/notice_delivery.rs`, `projection.rs` and `remote_runtime/notice_recovery.rs`.

- **Wave batches vs single/reminder peer notices (`peer_notices`)**:
  - `peer_notices` carries `notice_kind CHECK (notice_kind IN ('single', 'wave', 'reminder'))`, `member_keys_json TEXT NOT NULL DEFAULT '[]'` (1 member for `single`/`reminder`, N members for `wave`), and optional `startup_failure_json TEXT` so `reap_startup_failures` remains intact across restart. No 1:1 unique constraint on `(target, prompt)`.
  - Distinct `completion_id`s: `session-notice:<target>:<prompt>`, `session-notice:<target>:<prompt>:restart`, `session-notice:wave:<24hex>`, and `session-notice:<target>:<prompt>:r<1..3>`.
  - Single/wave emission commits `peer_notices` (`state = 'enqueued'`) and deletes settled `peer_watches` rows only after checking `events_peer_notice_echo_idx` (if echoed already, inserts directly as `consumed`/`accepted` without re-enqueueing).
  - Unclaimed `reminder` notices (`state = 'enqueued' AND dispatch_started_at_ms IS NULL AND echo_seq IS NULL`) may still be withdrawn when the condition clears or the watch ends (`state = 'unknown', reason = 'withdrawn'`), removing the queued row; once dispatched or echoed, withdrawal is a no-op.
- **Approval outcome notices (`approval_notices`)**:
  - Distinct `completion_id`: `approval-notice:<approval_id>:declined` and `approval-notice:<approval_id>:failed`, with `approval_id TEXT NOT NULL UNIQUE REFERENCES managed_call_approvals(approval_id) ON DELETE CASCADE` and `outcome CHECK (outcome IN ('declined', 'failed'))`.
  - Replaces ad-hoc `call-approval-declined:*` / `call-approval-failed:*` `submit_automatic` writes; `is_reserved_call_notice_cmid` blocks client forgery of both `session-notice:` and `approval-notice:`.
- **Dual-path cutover and S3 → S1 rollback safety**:
  - **S1 → S3 upgrade**: Pre-upgrade `peer_watches` rows (including S1 tagged wave batches) are migrated by `peer_notices::recover` into `peer_notices` after inspecting `events_peer_notice_echo_idx` so already-echoed notices never duplicate. Pre-upgrade `session-notice:` items already in `sessions.queue` (where S1 deleted `peer_watches`) are adopted atomically on dispatch (`LegacyAdoptionOutcome`), settling from echo evidence or claiming into `peer_notices`. Pre-upgrade `call-approval-declined:*` / `call-approval-failed:*` items already in `sessions.queue` drain normally as legacy automatic messages.
  - **S3 → S1 rollback**: All S3 schema objects are strictly additive. S3 persists every `peer_notices` and `approval_notices` entry into `sessions.queue` before retiring `peer_watches` (so S1 drains queued items and records their `cmid` echo in `events`). On subsequent roll-forward to S3, notice recovery reconciles `peer_notices` and `approval_notices` against `events`, settling S1-delivered notices without duplication or stranding.

### 5. Copy and restore coverage

- Add `managed_call_approval_revisions`, `managed_call_approvals`, `approval_notices`, and `peer_notices` to `TABLES` in `components/store/src/store/copy.rs` in FK DAG order (after `sessions` and `peer_watches`). `session_work` is a SQL view, not a base table, so `copy_contract_covers_the_complete_migrated_schema` passes on both PostgreSQL and SQLite.
- Restore uses `session_work WHERE pins_restore = 1` for eager hydration and recovers durable approvals, pre-admission deferred calls, and unsettled `peer_notices` / `approval_notices`.

### Disposition of `chg-y04py9` carried S3 findings

| Carried finding | Disposition in `chg-0hf36e` |
|---|---|
| 1. View roles for participants, unconfirmed cleanup and unsettled notices | Closed by §1 `session_work` view (`role`, `stage`, separate `blocks_trash`/`blocks_purge`/`pins_restore` flags across all 9 kinds + 7 notice ledgers) |
| 2. Purge of prompt dispatches | Closed by §1 consumer #3 (`purge_prompt_dispatches_for_expired_sessions` gated by `session_work.blocks_purge = 1`) |
| 3. Admission locks for peer watches, approvals, swarms and scheduled wakeups | Closed by §2 (`FOR UPDATE` / `BEGIN IMMEDIATE` + `trashed_at_ms IS NULL` on all four admission paths, ascending lock order for `[sender, target]`) |
| 4. Approval request identity and pre-admission deferred calls | Closed by §3 (`managed_call_approvals` keyed by `approval_id`, live partial unique key, `deferred_dispatch_state = 'pending'` durable recovery + `session_work` visibility) |
| 5. Wave batches vs one-notice-per-command | Closed by §4 (`peer_notices` keyed by `completion_id` with `notice_kind` + `member_keys_json`, atomic batch settlement) |
| 6. Approval notice identities | Closed by §4 (`approval-notice:<approval_id>:<declined|failed>`, `NoticeKind::Approval`, `approval_id UNIQUE`) |
| 7. Dual-path notice cutover without duplicates or stranding | Closed by §4 (`LegacyAdoptionOutcome` + echo check on S1→S3; queue-before-retire + echo reconciliation on S3→S1→S3) |
| 8. Copy and restore coverage of new tables | Closed by §5 (`copy.rs` DAG registration + `session_work` restore pins + startup recovery) |

## Delta

### ADDED req-s3wk01: One `session_work` view decides Trash, hard purge, prompt-dispatch purge and restore pins

PostgreSQL and SQLite define the `session_work` view covering managed calls, peer watches, pending approvals (including pre-admission deferred calls), background commands, subagents, swarms, workflows, scheduled wakeups, automation runs (including unconfirmed descendants) and all seven durable notice ledgers. Each row identifies `(session_id, work_kind, work_id, role, stage, blocks_trash, blocks_purge, pins_restore)`. Trash (`trash_idle_sessions`), hard purge (`purge_deleted_*`), expired prompt-dispatch purge (`purge_prompt_dispatches_for_expired_sessions`) and restore pins (`load_restore_recovery_pins`) use `session_work` as their sole work predicate, while non-work guards such as unfinished Plugin uninstalls stay in force.

- Verified-by: manual:planned for S3 — test:components/store/src/store/session_work.rs::view_matches_per_kind_trash_and_purge_rules
- Verified-by: manual:planned for S3 — test:components/store/src/store/prompt_dispatches.rs::expired_dispatch_purge_respects_session_work_purge_guards

### ADDED req-s3wk02: Admission locks serialize peer watches, approvals, swarms and scheduled wakeups with Trash

Admitting a peer watch, recording or deciding a pending approval, ensuring or adding to a swarm, and upserting a scheduled wakeup each lock the owner `sessions` row (`FOR UPDATE` on PostgreSQL, `BEGIN IMMEDIATE` on SQLite) and require `trashed_at_ms IS NULL` and not soft-deleted. Peer-watch admission locks `[sender, target]` in ascending session-id order matching Trash. Concurrent Trash and work admission never both succeed, and a refused wakeup write returns a non-poisoning false outcome.

- Verified-by: manual:planned for S3 — test:components/store/src/store/storage_contract_tests/trash_cascade.rs::peer_watch_admission_serializes_with_trash
- Verified-by: manual:planned for S3 — test:components/store/src/store/storage_contract_tests/trash_cascade.rs::approval_swarm_and_wakeup_admission_serialize_with_trash

### ADDED req-s3wk03: Pending approvals and pre-admission deferred calls are durable

Managed-call policy and restricted-preset approvals persist in `managed_call_approvals` with monotonic `prompt_revision` in `managed_call_approval_revisions`, stable `approval_id`, and a live uniqueness constraint over `(parent_session_id, request_id, scope_kind, scope_value)`. Approved deferred MCP calls persist `deferred_dispatch_state = 'pending'` until idempotently launched into `managed_agent_calls` or settled via `approval_notices`, remain visible in `session_work` throughout, and survive Controller restart without losing pending prompts, `presented` revision bindings, or pre-admission launches.

- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/managed_calls/approval.rs::pending_approval_survives_restart
- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/managed_calls/approval.rs::pre_admission_deferred_call_recovers_idempotently_after_restart

### ADDED req-s3wk04: Peer and approval notices use the durable notice contract with rollback-safe cutover

`NoticeKind::Peer` (`session-notice:`) and `NoticeKind::Approval` (`approval-notice:`) join the shared durable claim, dispatch, echo-projection and recovery contract backed by `peer_notices` and `approval_notices`. `peer_notices` supports single, wave-batch and withdrawable unclaimed reminder notices with distinct `completion_id`s; `approval_notices` records at most one durable `declined` or `failed` outcome notice per `approval_id`. Pre-upgrade legacy watches and queued notices adopt without duplication, and S3 writes remain drainable and echo-reconcilable across S3 → S1 → S3 rollback and roll-forward.

- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/peer_notices.rs::peer_notice_and_reminders_are_delivered_once_after_restart
- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/peer_notices.rs::peer_wave_batch_and_legacy_cutover_deliver_once_across_restart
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
- Expired `prompt_dispatches` rows obey the exact same `session_work.blocks_purge = 1` and Plugin uninstall guards as session hard purge.
- Hard purge cascades event rows; content-addressed event artifacts are reclaimed only after a reference scan of retained events and the race-avoidance age interval. Shared references survive.

- Verified-by: `test:components/store/src/store/native_conversation_purges/tests.rs::h1_soft_delete_retains_conversation_until_hard_purge_and_uninstall_completes`
- Verified-by: `test:components/store/src/store/plugin_operations/tests.rs::sqlite_plugin_uninstall_transaction_contract`
- Verified-by: `test:components/store/src/store/storage_contract_tests.rs::sqlite_purge_prunes_only_unreferenced_aged_artifacts`
- Verified-by: manual:planned for S3 — test:components/store/src/store/prompt_dispatches.rs::expired_dispatch_purge_respects_session_work_purge_guards

### MODIFIED req-e1000e @ sha256:3b070b0b59f0: Durable completion notice delivery

Every durable completion or outcome notice (managed calls, background commands, subagents, swarms, workflows, peer watches and approval outcomes) has lifecycle evidence separate from its work item. On restart, recover notices before send; fence uncertain post-send delivery instead of resending. Owner withdrawal is durable (and unclaimed peer-reminder withdrawal retires the ledger row before dispatch). Reading a terminal managed-call result consumes and withdraws its queued notice; result relay reservation and notice claim are mutually exclusive.

Source: `components/server-runtime/src/server/managed_calls/notice_delivery.rs`, `components/store/src/store/managed_calls/notice_delivery.rs`, `src/remote_runtime/notice_recovery.rs`.

- Verified-by: `test:components/server-runtime/src/server/managed_calls/notice_delivery/tests.rs::restart_recovery_replays_pre_send_fences_post_send_and_respects_owner_withdrawal`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/notice_delivery/tests.rs::reading_terminal_result_marks_consumed_and_withdraws_queued_notice`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/notice_delivery/tests.rs::result_relay_reservation_and_notice_claim_are_mutually_exclusive`
- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/peer_notices.rs::peer_notice_and_reminders_are_delivered_once_after_restart
- Verified-by: manual:planned for S3 — test:components/server-runtime/src/server/managed_calls/approval.rs::approval_outcome_notice_is_durable

## Verification

- Verified-by: check:check-compact
- Verified-by: check:test-postgres
