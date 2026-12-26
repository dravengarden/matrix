---
description: Read before changing Session Trash, restore, retention, permanent deletion, or the Machine deletion journal, incarnation and writer admission.
---

# Session deletion lifecycle

Deletion has three layers that must not be collapsed:

1. Reversible Controller Trash.
2. One permanent-deletion path that stops execution, then soft-deletes the row.
3. Hard purge of soft-deleted storage.

Machine-side terminal state is a separate durable namespace with its own
writer admission. User-facing Trash behaviour is described in
`docs/sessions-folders.md#trash`. Store migration and CAS rules are in
[Durable store](durable-store.md).

### req-6d2x7a: Trash is reversible and accepts no work

Trash is Controller-only state. The row, transcript, queue, Drafts, worktree,
native thread and folder placement are kept.

- A trashed session never launches, resumes or reloads a worker, and never
  drains its queue. Prompt submission is refused with 409.
- Moving to Trash hibernates its idle worker. A known busy turn refuses the
  move. If the Machine was away and reports a busy worker after the move,
  cancel only the reported turn and wait for idle before hibernating. Send
  each action at most once per connection and worker epoch. A permission
  wait counts as busy. Restore or a restore hold prevents either action.
  Keep the text and show any unconfirmed stop in Trash.
- Only items already in Trash can be deleted permanently through purge. A
  live session can be deleted directly only as a single row.

- Verified-by: `test:components/server-runtime/src/server/session_trash/tests/returning_worker_tests.rs::trash_while_away_stops_the_returning_worker`
- Verified-by: `test:src/core/session_trash.rs::purge_waits_for_sessions_still_in_a_folder`
- Verified-by: `test:components/server-runtime/src/server/session_trash.rs::all_session_purge_paths_delete_only_the_remaining_original_batch`

### req-6d2x7b: The Trash move is atomic and idle-only

A working session refuses the move because hibernating it would lose work.
This covers a busy or in-flight turn, native background tasks, a pinned
colocated worker, or any running background command, subagent, managed call
or workflow. One working member refuses the whole batch.

- The write-behind barrier flushes first. One SQL transaction then rechecks
  every row (PostgreSQL `FOR UPDATE`, SQLite `BEGIN IMMEDIATE`). Any refusal
  returns before commit and changes nothing.
- Trash and task admission serialize: they never both succeed.
- A crashed system session may be trashed; a non-crashed system session or
  an orchestrated child may not.

- Verified-by: `test:src/core/session_trash.rs::a_working_session_refuses_the_whole_move`
- Verified-by: `test:src/core/session_trash.rs::crashed_system_session_can_move_to_trash_while_non_crashed_is_refused`
- Verified-by: `test:components/server-runtime/src/server/session_trash.rs::colocated_pinned_session_refuses_trash_exposes_worker_pinned_and_deletes_permanently`
- Verified-by: `test:components/server-runtime/src/server/session_trash.rs::unpinned_colocated_worker_clears_worker_pinned_and_moves_to_trash`
- Verified-by: `test:components/store/src/store/background_commands/tests.rs::sqlite_task_admission_racing_trash`
- Verified-by: `test:components/store/src/store/storage_contract_tests/trash_cascade.rs::sqlite_trash_cascade_membership_is_atomic`

### req-6d2x7c: Explicit Trash carries a recorded cascade

Explicitly trashing a session carries its sidebar descendants. Each member
records `session_trashed_with:<child>` (root plus Trash epoch) in the same
transaction.

- Excluded from the cascade: other owners, managed-call children,
  orchestrated children and Trigger runs.
- Replace retirement, startup-failure cleanup and automatic retirement move
  only the retired row.
- Membership requires a matching root, epoch and owner. Timestamps alone
  never establish it.
- Restoring a child alone clears its membership. A later independent Trash
  does not rejoin the old batch.
- Membership survives Hub restart.

- Verified-by: `test:src/core/session_trash.rs::explicit_session_cascade_refuses_busy_child_then_restores_the_whole_batch`
- Verified-by: `test:src/core/session_trash.rs::independent_restore_and_retrash_do_not_join_the_old_purge_batch`
- Verified-by: `test:src/core/session_trash.rs::cascade_respects_owner_managed_and_orchestrated_child_lifecycles`
- Verified-by: `test:components/server-runtime/src/server/session_trash.rs::session_trash_cascade_survives_hub_startup_and_child_restore`

### req-6d2x7r: A replaced session's work follows its continuation

A Replace leaves one session that owns the conversation's outstanding work.

- Watched sub-sessions, untaken completion notices and a scheduled wakeup move
  to the live accepted continuation, also across trashed, purged and again
  replaced sessions. Each notice is delivered once, and a replaced session
  never starts a turn for one.
- The original retires by itself once no work blocks it, also after a
  restart. Until then it stays listed and its receipt names that work. An
  original its owner restored or continues in is never retired automatically.
- Explicitly trashing a replaced session moves that work first and leaves the
  continuation's sub-sessions out of the cascade.
- A refused Trash names the work that blocks the session.

- Verified-by: `test:components/server-runtime/src/server/session_context/settlement/tests.rs::a_replace_takes_watches_notices_and_wakeup_along_and_leaves_one_session`
- Verified-by: `test:components/server-runtime/src/server/session_context/settlement/tests.rs::a_crash_between_the_relay_and_its_settlement_delivers_once`
- Verified-by: `test:components/server-runtime/src/server/session_context/settlement/tests.rs::work_that_cannot_move_keeps_the_original_until_it_ends`
- Verified-by: `test:components/server-runtime/src/server/session_context/settlement/tests.rs::continuing_here_or_an_older_receipt_is_never_retired`
- Verified-by: `test:components/server-runtime/src/server/session_context/settlement/tests.rs::trash_moves_replaced_work_first_and_names_what_blocks_other_sessions`
- Verified-by: `test:components/server-runtime/src/server/session_trash/blocking.rs::a_refusal_names_and_counts_only_blocking_work`

### req-6d2x7d: Restore places items in live ancestors

- A folder restores with everything below it.
- A root restores its remaining batch.
- An item whose parent is gone or still in Trash goes to the nearest live
  ancestor, or the top level.
- Restored sessions stay asleep until opened and sent work.
- Restore is refused while a permanent-deletion claim or a folder
  transaction holds the item. It never reports success for a session that
  is about to vanish.

- Verified-by: `test:src/core/session_trash.rs::a_folder_takes_its_subtree_and_restores_in_place`
- Verified-by: `test:src/core/session_trash.rs::a_session_restores_to_the_nearest_live_folder`
- Verified-by: `test:components/server-runtime/src/server/session_trash/tests/returning_worker_tests.rs::only_a_person_can_use_a_revocation_in_place_of_an_exit`
- Verified-by: `test:src/core/session_trash.rs::a_claimed_deletion_refuses_restore_and_a_stale_claim_is_skipped`
- Verified-by: `test:src/core/session_trash.rs::folder_only_trash_fence_and_exact_undo_preserve_unrelated_items`

### req-6d2x7e: Permanent deletion is one claimed lifecycle

All permanent deletion goes through one claim-then-delete path: explicit
purge, `delete_session`, retention and a trashed root's cascade.

- The claim is taken under the Hub lock and marks each member `closing`
  (children first, root last). It is valid only if the item is still in Trash
  at the exact `trashed_at_ms` it was judged by.
- The agent is stopped before Hub state is dropped. A remote session is
  deleted only after its execution environment confirms the stop; a failed
  stop keeps the session for retry. A Machine that is offline cannot confirm
  the end. Only explicit deletion by a person may use permanent Machine
  revocation in place of confirmation for a trashed local worker.
- Deletion is refused while a cancellable handoff still points back to the
  source. This is rechecked after claiming.
- The deletion writes the final status in the same update: a session that was
  starting, running or busy ends as `exited`. The purge sweep ends rows that
  still say otherwise. Neither starts or stops a process.

- Verified-by: `test:components/server-runtime/src/server/session_trash.rs::all_session_purge_paths_delete_only_the_remaining_original_batch`
- Verified-by: `test:components/server-runtime/src/server/session_trash/tests/returning_worker_tests.rs::only_a_person_can_use_a_revocation_in_place_of_an_exit`
- Verified-by: `test:src/core/session_trash.rs::a_claimed_deletion_refuses_restore_and_a_stale_claim_is_skipped`
- Verified-by: `test:components/store/src/store/eval_sources/pre_delete.rs::a_deleted_session_has_ended`

### req-6d2x7f: Retention never deletes early

Retention is the owner's `trash.retention_days`: 1–365, default 30. A missing
or malformed value uses the default. A deadline is
`trashed_at + retention`.

- The sweep starts 2 minutes after boot so Machines can confirm stops, then
  runs every 60 s.
- An owner whose preference read fails is skipped, never swept with the
  default.
- Soft-deleted rows are hard-purged after 3 days (`PURGE_RETENTION_DAYS`),
  unless an explicit recorded absolute purge deadline governs the row
  (e.g. Plugin uninstall); never earlier than that deadline.
  Soft deletion itself never queues native purge work.
- Hard purge cascades event rows; content-addressed event artifacts are
  reclaimed only after a reference scan of retained events and the
  race-avoidance age interval. Shared references survive.

- Verified-by: `test:components/store/src/store/native_conversation_purges/tests.rs::h1_soft_delete_retains_conversation_until_hard_purge_and_uninstall_completes`
- Verified-by: `test:components/store/src/store/plugin_operations/tests.rs::sqlite_plugin_uninstall_transaction_contract`
- Verified-by: `test:components/store/src/store/storage_contract_tests.rs::sqlite_purge_prunes_only_unreferenced_aged_artifacts`

### req-p7at4k: Retention requires evidence of a personal move to Trash

Only a recorded personal Trash action for this stay starts the retention
period. Keep entries placed there automatically or with unknown origin,
including older entries. Explicit delete, Clear and purge remain available.
An alert deadline or a failed start with a first prompt never triggers
automatic Trash. Report items retained by the pause at startup.
The proof stays in the main Store when a session moves to its actor or back,
and a lost proof counts as unknown origin.

Keep finished approval rows beyond seven days as history. Neither a
question that expired unanswered nor a retained decision authorizes a
new call. A deferred call approved in time keeps its original authorization
until it starts or reports that it could not start.

- Verified-by: `test:components/server-runtime/src/server/managed_calls/approval.rs::pause_auto_delete_retained_approvals_are_history_only`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/approval.rs::pre_admission_deferred_call_recovers_idempotently_beyond_ttl`

- Verified-by: `test:components/server-runtime/src/server/peer_notices/startup_failure_tests.rs::pause_auto_delete_survives_restart_and_keeps_unknown_trash_and_alerts`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/startup_failure_tests.rs::startup_failure_notice_waits_for_recipient_turn_and_survives_restart`
- Verified-by: `test:src/core/startup_failure.rs::a_failed_start_keeps_the_first_prompt_after_its_queue_moves`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/trash_marks.rs::only_the_mark_of_a_person_lets_time_delete_a_session_with_an_actor`

### req-6d2x7g: Caller scope for Trash and purge

- Viewers cannot trash, restore or delete.
- Every named item and purge target requires mutate permission on its owner.
  Folder subtrees are checked before anything is deleted.
- An agent caller cannot include its own session. Implicit cascade members
  must share the owner and stay on the caller's execution Machine unless that
  Machine is colocated.

- Verified-by: `test:components/server-runtime/src/server/session_trash.rs::agent_cascade_cannot_cross_its_execution_machine_or_trash_itself`

### req-6d2x7h: Machine deletion journal is a terminal fence

`deletions.json` is a closed schema-1 record owned by one Machine and
Service. Its only budget is 32 MiB, about 1.5 million IDs.

- `mark_deleted` requires an admitted writer, is idempotent and never evicts
  when the budget is full. Terminal IDs are never compacted: Session IDs have
  no order that a retained floor could stand for.
- Builds before this budget refuse to start on more than 4096 IDs (or 4096
  incarnations, req-6d2x7k). Once a Machine's record passes that size, such a
  build is not a valid rollback or recovery target for it.
- A reader-only build that opens a non-empty journal warns at startup that new
  deletions do not survive a restart.
- A committed ID refuses `EnsureSession` and worker reconnect.
- A storage failure poisons the journal and fences later writes. The outcome
  is never reported as committed. An acknowledged delete survives SIGKILL.
- A foreign owner, another schema, unknown fields, duplicates and corrupt
  records are never adopted.

- Verified-by: `test:components/machine/src/machine_broker/deletions.rs::committed_terminal_ids_survive_close_and_read_only_reopen`
- Verified-by: `test:components/machine/src/machine_broker/deletions.rs::another_owner_or_corrupt_record_cannot_be_adopted`
- Verified-by: `test:components/machine/src/machine_broker/deletions.rs::duplicate_ids_and_oversized_records_are_refused`
- Verified-by: `test:components/machine/src/machine_broker/deletions.rs::storage_failure_fences_further_writes_without_claiming_commit`
- Verified-by: `test:components/machine/src/machine_broker/deletions.rs::uncommitted_staging_is_never_replayed_and_byte_budget_never_evicts`
- Verified-by: `test:components/machine/src/machine_broker/deletions.rs::a_journal_filled_by_a_capped_build_keeps_every_id_and_grows_past_4096`
- Verified-by: `test:components/machine/src/machine_broker/tests/deletion_process.rs::sigkill_past_4096_records_never_loses_an_earlier_deletion`
- Verified-by: `test:components/machine/src/machine_broker/tests/deletion_process.rs::acknowledged_delete_survives_sigkill_and_a_second_reader_death`

### req-6d2x7j: Durable namespaces commit in fixed stages

The deletion, incarnation and cleanup namespaces share one mechanism.

| Rule | Detail |
|---|---|
| Links | `O_NOFOLLOW`. A linked or special-file input refuses before any lock or record change |
| Owner | One exclusive `.lock` per namespace. A replaced root or lock (dev/ino change) ends admission |
| Reads | Regular files only, size-bounded |
| Commit | Stage `.pending-*`, fsync, rename, fsync the directory. Staging is never read back or replayed |
| Failure | The result stays unconfirmed and is never rolled back |

- Verified-by: `test:components/machine/src/machine_broker/namespace.rs::commit_publishes_through_the_four_stages_in_order`
- Verified-by: `test:components/machine/src/machine_broker/namespace.rs::reads_are_bounded_regular_and_unlinked`
- Verified-by: `test:components/machine/src/machine_broker/namespace.rs::refusals_name_the_dataset_and_a_second_owner_is_refused`
- Verified-by: `test:components/machine/src/machine_broker/tests/deletion_process.rs::sigkill_at_each_write_boundary_reopens_without_replaying_staging`

### req-6d2x7k: Incarnations and cleanups defer to the journal

- Incarnations: `mint` is idempotent, `rotate` raises the epoch, `end`
  removes the record. Writes need the admitted writer. The deletion journal
  is authoritative over incarnation records. The record's only budget is
  32 MiB, about 290,000 live lineages.
- Cleanup continuations are advisory and carry no deletion authority. The
  first nomination is kept. They open only on an admitted deletion writer,
  and an open failure is non-fatal.
- Runtime cleanup replays only durably deleted IDs.

- Verified-by: `test:components/machine/src/machine_broker/incarnations.rs::writer_mints_once_rotates_with_a_higher_epoch_and_ends`
- Verified-by: `test:components/machine/src/machine_broker/incarnations.rs::a_reader_returns_existing_lineages_but_never_mutates`
- Verified-by: `test:components/machine/src/machine_broker/incarnations.rs::a_record_filled_by_a_capped_build_keeps_every_lineage_and_grows_past_4096`
- Verified-by: `test:components/machine/src/machine_broker/tests/incarnation_process.rs::sigkill_past_4096_lineages_never_loses_an_earlier_one`
- Verified-by: `test:components/machine/src/machine_broker/cleanups.rs::nominations_survive_reopen_and_retire_individually`
- Verified-by: `test:components/machine/src/machine_broker/deleted_session_cleanup.rs::execution_runtime_cleanup_replays_only_durably_deleted_ids`

### req-6d2x7m: Writer admission is compile-time and closed

A runtime variable can never enable a writer. The capability is selected only
at build time (`MATRIX_SESSION_DELETION_WRITER_BUILD=schema1`). A default
build is read-only, with no authority reads or namespace effects. A Machine
with an installed writer therefore takes a writer release for every
activation, including one that advances its workers.

- Admission requires a release `source.json` with:
  - component `cowboy`, lane `machine`, the exact repository and 40-hex
    revision;
  - not dirty, not a bootstrap build;
  - a reader-1/writer-1 journal declaration.
- The running executable must be the selected one, found beside the launcher
  the release resolves to. A release without it fails to build. Authority files must be
  root-owned and not group/world-writable. The floor must bind this Machine
  and this exact dataset path.
- The incarnation writer additionally requires the deletion writer.

- Verified-by: `test:src/session_deletion_admission/owner_writer.rs::default_build_stays_read_only_without_authority_or_namespace_effects`
- Verified-by: `test:src/session_deletion_admission/owner_writer.rs::source_requires_exact_clean_machine_writer_revision`
- Verified-by: `test:src/session_deletion_admission/owner_writer.rs::native_executable_follows_the_renamed_launcher`
- Verified-by: `test:src/session_deletion_admission/owner_writer.rs::floor_is_closed_and_binds_machine_and_exact_dataset`
- Verified-by: `test:src/session_deletion_admission/owner_writer.rs::incarnation_declaration_selects_each_writer_and_stays_closed`
- Verified-by: `test:src/session_deletion_admission/owner_writer.rs::authority_read_rejects_links_special_files_size_and_mutable_permissions`

### req-6d2x7n: Committed state blocks replacement and bootstrap

- Bootstrap and portable host selection refuse any committed `deletions.json`
  entry (file, directory or dangling link). An absent or staging-only
  namespace is read-only and allowed.
- The portable reader floor is monotonic. The first validated floor is
  retained and never overwritten, repaired, removed or advanced. Installation
  refuses if any floor entry exists.

- Verified-by: `test:src/session_deletion_admission.rs::absent_empty_and_staging_only_namespaces_are_read_only`
- Verified-by: `test:src/session_deletion_admission.rs::every_committed_entry_and_invalid_namespace_refuses_without_changes`
- Verified-by: `test:src/session_deletion_admission/reader_floor.rs::floor_is_closed_bounded_and_never_repaired`
- Verified-by: `test:src/session_deletion_admission/reader_floor.rs::first_floor_is_retained_and_absent_reads_create_nothing`
- Verified-by: `test:src/session_deletion_admission/reader_floor.rs::every_floor_entry_refuses_installation_without_writes`

### req-6d2x7p: Native conversation purge is a fenced outbox

Native conversations of hard-purged sessions are removed through a durable
outbox row whose `operation_id` is derived deterministically from Machine,
Provider, account, source session and native ID. Provider and account are
those of the session agent the native ID is attributed to, not the session's
current agent.

- A claim moves the row to `purging` only after rechecking every reference
  across every agent of every surviving session in the scope.
  Pinned rows wait in non-terminal `deferred`.
- A conversation is deleted only when its session is hard-purged or its owner
  cleared the session. A session that replaced it (context renewal, a resume
  that started anew) still keeps it, and so does a session in the Trash, even
  one cleared before. The claim decides this for every row, also for rows and
  `purging` claims from before the rule. Such a claim stays `purging`, and the
  Machine is not asked again.
- Deletion is held in the Controller code (`HELD` in `native_conversation_gc.rs`)
  until the owner decides on it: no row is claimed and no Machine is asked,
  after a restart and for `purging` rows too. No setting or API changes it. The
  outbox keeps recording, and `GET /api/observability/overview` shows the hold
  and the rows by class.
- An expired claim is reconciled under the same operation ID, never a new
  one.
- Settle, release and backoff compare `expected_attempts`, so a stale attempt
  cannot release a newer claim.
- A writer attaching a native ID that is already `purging` gets a terminal
  conflict.
- Completed rows are pruned after 7 days, and only once the source session is
  gone.
- For selected isolated SQLite execution (req-rs7tq2), the domain's one
  claim slot stays occupied through cancellation, task Drop and reaping;
  a lost execution/result is not a successful, deferred or definitive
  claim. It triggers no external dispatch, release or stale reschedule.
  Reread the durable row in the next sweep and recover any committed
  but unobserved claim under its original lease and attempt fences.
  Closing the domain stops sweep admission and joins both the GC task
  and its independently owned claim before persistence teardown; no
  later due row begins after stop is observed. A previously enqueued
  Machine operation retains the original uncertain-effect fence.

- Verified-by: `test:components/store/src/store/native_conversation_purges/tests.rs::h4_transactional_purging_claim_blocks_reference_writers_until_reconciled`
- Verified-by: `test:components/store/src/store/native_conversation_purges/tests.rs::sqlite_r4_f5_prune_retains_completed_row_while_source_session_survives`
- Verified-by: `test:components/store/src/store/native_conversation_purges/tests.rs::purge_scope_uses_each_agents_provider_and_account`
- Verified-by: `test:components/store/src/store/native_conversation_purges/tests.rs::replaced_conversations_are_kept_until_clear_or_hard_delete`
- Verified-by: `test:components/server-runtime/src/server/native_conversation_gc.rs::while_held_no_row_is_claimed_and_no_machine_is_asked`
- Verified-by: `test:components/store/src/store/native_conversation_purges/tests.rs::rows_queued_before_the_rule_are_judged_by_it`
- Verified-by: `test:components/server-runtime/src/server/persistence_lifetime/claim.rs::sqlite_claim_slot_remains_busy_until_cancelled_task_is_reaped`
- Verified-by: `test:components/server-runtime/src/server/persistence_lifetime/claim.rs::sqlite_claim_lost_commit_recovers_original_lease_and_attempt`
- Verified-by: `test:components/server-runtime/src/server/persistence_lifetime/tests.rs::sqlite_persistence_stop_reaps_real_gc_and_claim_before_writer_drain`

### req-v8h2sk: Permanent deletion reclaims only safe Session worktrees

- After permanent deletion through Trash purge or direct deletion, the Controller targets the execution
  Machine recorded for the Session, even when the runtime ran elsewhere. Reversible Trash, reset,
  hibernation and closing an execution environment alone never authorize source removal.
- The execution Machine uses the same cleanup path for colocated and split Sessions. Require a terminal
  deletion journal fence, the per-Session lifecycle gate, settled launches, confirmed owner exit and a
  validated Session-owned linked Git worktree. Revalidate the captured directory identity before removal.
  Preserve shared, caller-owned and in-place directories, and refuse paths that pass through a symlink or
  point to a replacement directory. A continuation only nominates a root. It cannot grant authority.
- Keep the existing marked build-artifact cleanup. Remove the worktree only when Git confirms no staged,
  unstaged or untracked changes outside those artifacts and HEAD is reachable from origin's default branch
  or the corresponding pushed branch on origin. A local branch or configured upstream alone is insufficient.
  Use non-forced Git worktree removal and preserve branch refs.
- On retention emit one structured event per decision with Session ID, path and reason. Use `dirty` for
  local changes, `unpushed` for an unpublished HEAD and `check_failed` when safety cannot be established. A
  failed Git or remote check preserves the worktree. Keep bounded cleanup retries for transient failures.
- At Controller startup and on the six-hour purge cadence, reconcile bounded pages of permanent deletions
  against worktrees still reported by connected execution Machines. Advance across pages so retained entries
  cannot starve later ones. Include pre-upgrade deletions with durable terminal evidence. Preserve
  outstanding cleanup evidence through row purge. A missing Session row, directory name or disconnected
  broker alone cannot establish permanent deletion. Neither can the deletion journal of a Machine: every
  plain stop writes it, also the one before a Plugin uninstall that is then given up. So a Session without a row counts as deleted
  only when the Controller's database has its deletion, purge note or worktree record. That database can be
  an older copy that never knew a living Session. While a Session has a mark of a move, or is held, its
  worktree stays.
- Reissue the same cleanup only for confirmed matches. Repeated delivery, a lost reply and an already absent
  worktree have no duplicate removal effect. Skip disconnected Machines. Negotiate support before sending
  new requests, log and skip older Machines and retry on later passes. Retain schema-one writer admission
  and previous-protocol connectivity.
- Verified-by: check:check-compact
- Verified-by: `test:components/machine/src/machine_cli/execution/worktree_cleanup.rs::deleted_session_worktree_split_reclaims_stopped_checkout_once`
- Verified-by: `test:components/server-runtime/src/server/session_trash/worktree_cleanup.rs::deleted_session_worktree_routes_to_execution_and_reconciles_after_hard_purge`
- Verified-by: `test:components/server-runtime/src/server/session_trash/worktree_cleanup.rs::deleted_session_worktree_skips_disconnected_and_old_peers`
- Verified-by: `test:components/store/src/session_workspace/reclaim.rs::deleted_session_worktree_retains_local_changes_and_unpublished_commits`
- Verified-by: `test:components/machine/src/machine_cli/execution/worktree_cleanup.rs::deleted_session_worktree_web_without_binding_requires_absent_marker`
- Verified-by: `test:components/machine/src/machine_cli/execution/worktree_cleanup.rs::deleted_session_worktree_split_refuses_symlinked_parent_before_effects`
- Verified-by: `test:components/server-runtime/src/server/session_trash/worktree_cleanup.rs::deleted_session_worktree_web_placement_survives_hard_purge`
- Verified-by: `test:components/server-runtime/src/server/session_trash/worktree_cleanup.rs::deleted_session_worktree_archived_delete_and_purge_exclude_clear`
- Verified-by: `test:components/server-runtime/src/server/session_trash/worktree_cleanup.rs::an_older_main_store_gives_no_worktree_away`
- Verified-by: `test:components/machine/src/machine_cli/execution/worktree_cleanup.rs::a_plain_stop_offers_the_worktree_as_deleted`
- Verified-by: `test:components/server-plugins/src/server/plugin_uninstall/tests.rs::an_uninstall_that_is_given_up_has_stopped_living_sessions_for_good`
- Verified-by: `test:components/server-runtime/src/server/session_trash/worktree_cleanup.rs::a_worktree_stays_while_its_session_has_a_mark`
