---
description: Read before adding a migration, changing SQLite/PostgreSQL storage, load-time tolerance or a revision-guarded write in the Controller store.
---

# Durable store and migration policy

The Controller persists through one `Store` with two backends: PostgreSQL
(`migrations/`) and SQLite (`migrations/sqlite/`). Both are embedded with
`sqlx::migrate!`. Deletion state that lives on a Machine is covered in
[Session deletion lifecycle](session-deletion-lifecycle.md).

### req-6d2w4a: Published migrations are byte-immutable

Every `.sql` file under `migrations/` and `migrations/sqlite/` is registered
with its SHA-256 in `src/migration_policy.rs`. This is a test gate, not a
runtime check.

| Case | Gate result |
|---|---|
| New file without a registered digest | fails: register it before deploy |
| Registered file whose bytes changed (comments and whitespace included) | fails: published migration was modified |
| Registered file that is missing | fails |

- A schema change is always a new migration. Never edit an applied file or
  alter stored `_sqlx_migrations` checksums. If startup reports a modified
  migration, restore its exact historical bytes first.
- Paired PostgreSQL/SQLite migrations that must stay textually equivalent
  are asserted equal after mapping `BIGINT` to `INTEGER`.

- Verified-by: `test:tools/source-scans/migration_policy.rs::published_postgres_migrations_are_immutable`
- Verified-by: `test:tools/source-scans/migration_policy.rs::published_sqlite_migrations_are_immutable`
- Verified-by: `test:tools/source-scans/migration_policy.rs::doc_translation_cache_and_session_active_spec_migrations_have_backend_parity`

### req-6d2w4b: Startup migration tolerates rollback, not tampering

Both backends call `set_ignore_missing(true)`. A predecessor binary restored
by a component rollback must start against a database that already holds an
additive migration from the failed candidate. SQLx still verifies the
checksum of every migration the running binary knows.

- Migrations must therefore be additive and safe for the previous release
  to run against. Destructive changes need their own compatibility window.
- No repository test exercises the refusal of a modified known migration or
  the tolerance of an unknown newer one at a start. Both rely on SQLx semantics.
- `machine-enroll` and `machine-revoke` can run beside the server. They migrate and
  settle nothing, open only the existing main database, and refuse a known step that
  is missing, failed or different.
- Verified-by: `test:components/store/src/store/read_only.rs::a_command_beside_the_server_wants_the_schema_of_its_release`
- Verified-by: `test:components/cli/src/cli/machine_tests.rs::the_machine_commands_leave_an_open_creation_to_the_server`

### req-6d2w4c: Consolidated baseline and legacy ledger

The baseline is PostgreSQL version 34 (`0034_baseline.sql`) and SQLite
version 8 (`sqlite/0008_baseline.sql`). Older history was squashed into it
(`components/store/src/migration_compat.rs`).

| Ledger state before migrate | Action |
|---|---|
| Empty (fresh database) | Run the baseline. Its SQL inserts the legacy ledger rows (PostgreSQL 33, SQLite 7) so an immediate binary rollback still validates |
| Baseline already recorded | Nothing extra |
| Complete legacy ledger: every pre-baseline version present, successful, checksum-exact | Insert the baseline marker without re-applying its schema |
| Partial, unknown, failed or modified legacy history | Startup fails closed |

- Verified-by: `test:components/store/src/migration_compat.rs::only_a_complete_verified_legacy_ledger_needs_a_marker`
- Verified-by: `test:components/store/src/migration_compat.rs::partial_or_modified_history_fails_closed`
- Verified-by: `test:components/store/src/store/sqlite.rs::complete_legacy_ledger_is_marked_without_reapplying_schema`
- Verified-by: `test:tools/source-scans/migration_policy.rs::baselines_preserve_predecessor_rollback_ledgers`

### req-6d2w4d: Data-preserving migrations carry a fixture

A SQLite migration that rebuilds a table, narrows a constraint or rewrites
retired values must be proven against a populated pre-migration database.
Existing rows survive, and the new constraints are enforced afterwards.

- Verified-by: `test:src/migration_policy.rs::sqlite_generic_provider_actions_migration_preserves_rows_and_accepts_plugin_ids`
- Verified-by: `test:src/migration_policy.rs::sqlite_passkey_frequency_migration_tightens_retired_values`
- Verified-by: `test:src/migration_policy.rs::sqlite_session_auth_method_migration_preserves_legacy_sessions`
- Verified-by: `test:src/migration_policy.rs::sqlite_pinned_doc_plugin_resource_migration_preserves_rows_and_enforces_constraint`

### req-6d2w4e: SQLite is the only database

Storage behaviour is specified once, as a shared `*_contract(store)` function
run by a `sqlite_*` test.

- PostgreSQL is not supported. No gate runs it, and what is left of it in the
  code is being removed.
- A schema change needs a SQLite migration only.

- Verified-by: `test:components/store/src/store/storage_contract_tests.rs::sqlite_implements_storage_contract`
- Verified-by: `test:components/store/src/store/storage_contract_tests.rs::sqlite_execution_environment_binding_survives_restore`
- Verified-by: `test:components/store/src/store/session_pinned_docs/tests.rs::sqlite_pinned_docs_pending_feedback`

### req-6d2w4f: Stored text drops NUL instead of the write

PostgreSQL `jsonb` and `text` reject U+0000, and a failed write-behind intent
loses the whole event or queue mutation. NUL code points (including inside
JSON object keys) are stripped before binding, on both backends.

- A metadata batch row whose `agent_session_id` contains NUL is skipped with
  a warning and does not affect the other rows.

- Verified-by: `test:components/store/src/store/sqlite/session_metadata.rs::sqlite_session_metadata_batch_skips_nul_agent_session_id_without_affecting_peers`
- Verified-by: `test:src/store_hub_tests/subagent_events.rs::sqlite_observed_transcripts_follow_their_storage_contract`
- Verified-by: `test:components/store/src/store/background_commands/tests.rs::sqlite_background_commands_conformance`

### req-6d2w4g: One bad row never blocks startup

`load_all` skips a single undecodable event, session or queue/draft entry
with a warning instead of failing. A failed startup is a blank UI for every
session. A skipped event leaves a sequence gap, which clients tolerate.
Sessions with an invalid Provider account identity are skipped the same way.

- No repository test injects a corrupt row; this is enforced by review of
  `Store::load_all` and the SQLite startup path.

### req-6d2w4h: Concurrent writers use revision CAS

Mutable documents shared between devices and agents use optimistic
concurrency. The write carries the expected revision in its `WHERE` clause.
A mismatch returns a conflict with the current state and never silently
overwrites it.

| Dataset | Guard |
|---|---|
| Draft documents and their Trash metadata | `revision`. Of two racing writers exactly one applies; a stale purge is refused |
| Colocated execution binding | `generation`. Concurrent CAS keeps the first result; unprepared rows are refused |
| Session widgets | `revision` on open, uncleared widgets |
| Machines and Plugin operations | `connection_epoch` fence |

- Verified-by: `test:components/store/src/store/draft_documents/tests.rs::sqlite_documents_preserve_conflicts_replay_and_ownership`
- Verified-by: `test:components/store/src/store/draft_documents/tests.rs::draft_trash_purge_optimistic_checks_reject_stale_or_live_drafts`
- Verified-by: `test:components/store/src/store/colocated_binding/tests.rs::sqlite_colocated_binding_cas`

### req-6d2w4j: Machine durable-state report is content-free

`src/durable_state.rs` is the Controller's closed decoder for a Machine's
diagnostic report on its deletion journal, Session incarnations and cleanup
continuations. It grants nothing and is not a cross-dataset snapshot.

- The report holds counts and writer flags only, never a Session ID, lineage
  value, path or record. An absent dataset means the Machine does not hold it.
- Unknown fields, `schema != 1`, negative counts and counts above 1,000,000
  are refused.
- It stays outside the Machine protocol and runtime wire files, which
  host-only Machine releases compare byte for byte with the retained workers.

- Verified-by: `test:src/durable_state.rs::a_complete_and_a_partial_report_round_trip`
- Verified-by: `test:src/durable_state.rs::unknown_fields_other_schemas_and_hostile_counts_are_refused`

### req-v8rdhq: SQLite reserves bounded committed-read admission

A file-backed Controller Store reserves two separate one-connection
read-only pools (control and foreground content) out of its existing
twelve connection limit (ten main, one each reserved). Both are the same
WAL database, not caches or replicas. Reader options cannot create the
database, perform a write or run writer-only setup PRAGMAs, including on
physical connection replacement. No writer, transaction upgrade,
migration, background scan or unrelated caller consumes these pools.
Existing Store APIs use the main pool; explicit finite read-only ports
select the reserve only for Product HTTP/WS initial and continuation
credential/user/freshness reads (cookie/token/device, including the
secure-transport inbound cookie/device binding SELECT before proof
consumption and dispatch), Machine WebSocket
connect inventory and exact handshake/liveness epoch checks (under their
existing fences), and focused Session HTTP bootstrap/lookup content reads
(tail hydration, anchor and exact-owner acknowledgement SELECTs). Keep
control and content independent and preserve the Session single-flight;
a previously owned background flight remains joined. No SQL predicates,
credential/visibility/recheck rules or result semantics change. A missing
legacy backfill marker still requires writer admission. Reads use normal
committed SQLite statement snapshots and require neither a main handle
nor a WAL write lock to open/acquire. Never see uncommitted writes,
retain cross-request snapshots or supply alternate authority. A lane
failure fails closed without fallback. Ordinary memory/explicit read-only Stores retain their
single connection; PostgreSQL unchanged; total budget and timeouts do not
increase. The smaller main-pool capacity can shift main queue waits and
timeouts and must be measured, not hidden.

All pools have independent local observer identities and lifetimes;
main-only legacy saturation and per-lane observation/acquisition evidence
obey req-y10001 and req-y10002. Whole-Store shutdown closes all. Shared
detail/retention bounds stay in force. No schema change, named Provider
account transaction SQL/fence change, worker generation, Machine or wire
change.

Source: `components/store/src/store/sqlite.rs`,
`components/store/src/store/sqlite/startup.rs`,
`components/store/src/store/read_only.rs`,
`components/store/src/store/transcript_anchors.rs`,
`components/store/src/store/task_notifications.rs`,
`components/store/src/store/session_metadata.rs`,
`components/store/src/store/browser_devices.rs`,
`components/server-auth/src/server/secure_transport.rs`,
`components/server-auth/src/server/product_continuation.rs`,
`components/server-auth/src/server/product_auth_api.rs`,
`components/server-runtime/src/server/session_api/bootstrap.rs`,
`src/core/session_residency.rs`, `src/logs/sqlite_metrics.rs`.

- Verified-by: `test:components/store/src/store/read_reservations/tests.rs::sqlite_read_reservation_progress_before_writer_release`
- Verified-by: `test:components/store/src/store/read_reservations/tests.rs::sqlite_read_reservation_open_recycle_and_independent_admission`
- Verified-by: `test:components/store/src/store/read_reservations/tests.rs::sqlite_read_reservation_freshness_and_failure_are_not_fallbacks`
- Verified-by: `test:components/store/src/store/read_reservations/tests.rs::sqlite_read_reservation_missing_marker_uses_original_locked_recheck`
- Verified-by: `test:components/store/src/store/read_reservations/tests.rs::sqlite_read_reservation_memory_and_explicit_read_only_keep_one_handle`
- Verified-by: `test:components/server-auth/src/server/product_continuation/tests.rs::sqlite_reserved_product_credentials_progress_and_revalidate_under_writer_contention`
- Verified-by: `test:components/server-auth/src/server/secure_transport/reserved_tests.rs::sqlite_reserved_browser_binding_progress_before_writer_release`
- Verified-by: `test:components/server-auth/src/server/secure_transport/reserved_tests.rs::sqlite_reserved_browser_binding_unavailable_fails_before_dispatch`
- Verified-by: `test:components/server-auth/src/server/secure_transport/reserved_tests.rs::sqlite_reserved_browser_binding_issuance_still_uses_main_writer`
- Verified-by: `test:components/store/src/store/browser_devices.rs::sqlite_binding_is_immutable_scoped_and_expires`
- Verified-by: `test:components/server-runtime/src/server/background_tasks_tests.rs::sqlite_reserved_focused_bootstrap_and_lookup_progress_under_writer_contention`
- Verified-by: `test:src/core/session_residency.rs::bootstrap_joins_an_already_owned_background_flight`
- Verified-by: `test:components/server-runtime/src/server/machine_connection/picker_hidden/tests.rs::picker_hidden_summary_is_republished_after_service_reload`
- Verified-by: `check:check-compact`

### req-rs7tq2: Measured SQLite persistence work has isolated execution custody

A serving Controller with writable file-backed SQLite runs its existing
sequential StoreWrite pump and at most one pure native-conversation
purge claim on one fixed, bounded persistence execution domain separate
from request/Machine I/O polling. The claim slot is owned by that
domain from admission through actual task reaping, not by its
observer. The original Store SQL, lease, queue and ACK owners remain
authoritative. Preserve original bounds, error attribution,
main/read-reserve budgets and PostgreSQL/unselected operation paths.
Do not move account admission actions, reference/external dispatch
effects or unrelated Store work.

The Controller's outer persistence-lifetime guard and the
non-Tokio domain owner share exclusive service-lock custody through
normal shutdown, every post-startup failure and async cancellation.
The owner retains the lock until actual termination, and retains
health, ACK and task custody including the main-scheduled GC's
reap handle. The Runtime is constructed/destroyed outside async
workers. Close admission before teardown; stop/join the native GC and
its independently tracked claim before the existing writer drain.
Keep the 10 s drain deadline; an unexpected writer exit or timeout
closes the original queue, records degraded persistence and not-alive
health, fails outstanding ACK waiters and explicitly aborts/reaps
the writer. Never detach the timed-out handle, acknowledge
uncommitted writes, or claim successful teardown if a task is lost.
Unreapable work is fatal to the Controller under the existing process
stop boundary. A lost claim result is distinct from durable settlement;
preserve its original identity/lease for recovery (req-6d2x7p).
Verify actual lock release and an independent competing writer's
progress while primary runtime polling is blocked, plus startup
failure, cancellation, reaping and existing durable contracts.

Retain bounded, static call-site attribution and runtime/artifact/
Machine-stage evidence under req-y10001, req-y10002 and req-v10003.
Preserve all SQL, authorization, owner-lock, runtime order and ACK
decisions. Remaining reader/admission/liveness delay is evidence to
investigate, not a claimed pass; no duplicate mutation authority or
active transport cutover.

- Verified-by: `test:components/server-runtime/src/server/persistence_lifetime/wal_tests.rs::sqlite_wal_event_writer_releases_lock_during_primary_stall`
- Verified-by: `test:components/server-runtime/src/server/persistence_lifetime/wal_tests.rs::sqlite_wal_purge_claim_releases_lock_during_primary_stall`
- Verified-by: `test:components/server/src/server/persistence_tests.rs::sqlite_persistence_post_open_startup_error_drains_before_unlock`
- Verified-by: `test:components/server-runtime/src/server/persistence_lifetime/tests.rs::sqlite_persistence_writer_deadline_signals_watch_closes_queue_and_reaps`
- Verified-by: `test:components/server-runtime/src/server/persistence_lifetime/tests.rs::sqlite_persistence_fatal_overrides_success_and_retains_lock_until_reap`
- Verified-by: `test:components/server/src/main.rs::fatal_persistence_exit_does_not_wait_for_primary_runtime_drop`
- Verified-by: `check:check-compact`

### req-rf4st1: Reader schema preserves existing owner data

For `specs/domains/durable-store.md`, additive per-Account metadata,
Agents, immutable revisions, ordered Routes, binding snapshots and automation
revision bindings are readable on PostgreSQL and SQLite with equivalent
keys, owner isolation and lossless store copy. No registry rewrite or
automatic population occurs. Existing closed records remain decodable
by the predecessor.

- Verified-by: test:components/store/src/store/copy.rs::copy_contract_covers_the_complete_migrated_schema
- Verified-by: test:components/store/src/store/copy.rs::reader_floor_preserves_binding_rows

### req-kymd04: Durable Cardea replay and effect admission

In durable store, isolate v4 records from legacy operations on both backends.
Atomically reject repeated login request IDs or receipt jtis and repeated
holder proof tuples (audience, X, jti) across restarts. Retain proof records
through max(exp, iat + 60) + 10 seconds. Journal request ID, unique receipt
jti, expected revision, intent ID and plan binding before signed
`/v4/review/{id}/consume`. Persist confirmed admission and deadline before
claiming a single effect start with current authorization and resource
version. Reuse the downstream idempotency key. Recover lost consumption
responses only through signed matching journal status. Reconcile ambiguous
starts against the effect ledger. Withhold execution on inconclusive status,
expired authority or unavailable storage.

- Verified-by: manual: Race concurrent consumers on SQLite and PostgreSQL and restart after prepare, consume and effect start to verify at most one dispatch.
- Verified-by: `test:components/store/src/store/cardea_v4.rs::sqlite_cardea_v4_restart_and_single_effect`
- Verified-by: `test:tools/source-scans/migration_policy.rs::cardea_v4_migrations_have_backend_parity`
