---
description: Read before changing startup session index, tail admission, residency, client list projection or eviction.
---

# Session residency

### req-ydt3st: Startup metadata shells do not load cold history

Durable Store startup reads compact restore/index inputs without decoding
every retained transcript. Event count and next sequence are distinct;
last activity follows the latest qualifying event sequence, not arbitrary
replay or maximum timestamp. Context/user-message and startup-failure
evidence must remain correct before the tail is opened. Use the indexed
proof for eligible workerless Provider repins, not a forced hydration.

Current Phase 1 retains Hub Session shells and global pending queue/Draft ID
repair. Read bounded canonical tails at startup only for live rows and
explicit durable recovery pins: running/busy/starting, queued/scheduled
work, pending watches, unresolved authentication or handoff/operation
recovery. A settled receipt alone is not a live pin. Cold idle historical
rows, Trash and descendants do not load their tail simply because they
exist. Preserve global deterministic pending-ID dedup/repair at startup,
not on order-dependent first open. Memory-only deployments remain resident;
no eviction is promised by this phase.

Source: `components/store/src/store/restore.rs`,
`components/server-runtime/src/server/startup_restore/residency.rs`,
`src/core/session_residency.rs`.

- Verified-by: `test:components/store/src/store/restore.rs::selective_restore_loads_only_live_and_explicitly_pinned_tails`
- Verified-by: `test:components/store/src/store/restore.rs::durable_projection_proves_context_and_startup_without_cold_tail`
- Verified-by: `test:components/server-runtime/src/server/startup_restore/residency.rs::settled_receipts_do_not_pin_historical_sessions`
- Verified-by: `test:src/core/session_residency.rs::cold_drafts_still_take_part_in_global_id_repair`

### req-69cxxv: Full-state ingress hydrates one fenced canonical tail

Authorize the session and then acquire `ensure_resident` before access that
requires its tail/reducer, including runtime mutation, dispatch, context/fork
and snapshot paths. An empty loaded log is not the unloaded marker.
Concurrent requests share one per-session/generation flight; do not hold
the global Hub lock over a Store await. Failed or cancelled reads remain
retryable, and no uninitialized mutable history is published. Install only
if the original identity/flight, event count, sequence and status still
match; deletion, Clear, Trash or changed lifecycle must not be undone by a
late load. Initialize canonical reducer and dispatch/owner-turn evidence
before releasing waiters.

First focused bootstrap is equivalent to the eager bounded snapshot;
subscribe before snapshot with sequence fencing. Legacy explicit all-history
snapshots can read disposable bounded Store tails with watermark rechecks,
without making every row resident. A user prompt's grouped attachment
chunks stay coherent at that soft tail boundary.

Source: `src/core/session_residency.rs`,
`components/server-runtime/src/server/client_commands/residency.rs`.

- Verified-by: `test:src/core/session_residency.rs::cold_first_touch_matches_eager_and_shares_one_read`
- Verified-by: `test:src/core/session_residency.rs::failed_or_cancelled_hydration_can_retry_and_delete_fences_install`
- Verified-by: `test:src/core/session_residency.rs::cold_admission_does_not_override_trash_or_allow_clear`
- Verified-by: `test:src/core/session_residency.rs::cold_mutations_are_refused_without_panics_or_binding_writes`
- Verified-by: `test:components/server-runtime/src/server/startup_restore/residency.rs::legacy_bootstrap_reads_cold_history_without_resident_sweep`
- Verified-by: `test:components/server-runtime/src/server/startup_restore/residency.rs::startup_cold_shell_hydrates_same_snapshot_as_eager_restore`

### req-9z05jr: Residency follows work, not retained history (owner target)

The intended product invariant is a compact index for all retained
non-deleted sessions and full resident state only for live/use-pinned or
bounded recently used sessions. Keep Store the durable authority and Hub the
single arbiter of mutation/order; the index is a coherent metadata
projection, not another state writer. Existence, ownership, visibility,
list, usage and metrics use compact current evidence, not loaded logs.
Retain durable queue/config/draft/owner-turn identities independently of
resident objects; pin unresolved work conservatively, including native
background tasks, scheduled drafts, active watches, calls, handoffs and
unknown effects. Trash or child classification alone cannot discard a pin.

For full residency separation (not yet implemented in Phase 1), bound the
idle cache by age and count/bytes. Eviction must serialize with lease
acquisition and wait for acknowledged durability of all mutations, including
pending/config/event writes; a failed write or recovery/edit/dispatch
reservation retains the resident. Never evict the only copy. Normalize or
maintain globally unique durable pending IDs before removing the eager
repair pass.

Default client lists must not replicate all retained child/Trash metadata.
Page children and Trash on authorized cursor reads; counts and pages share
visibility, detached placement and stable ordering rules. Selected child
lookup is independent. Version the list projection/stream; rebuild rather
than mix old full-dataset replicas. Preserve restore, offline selection and
reconnect; a negotiated old-client projection must not make the full index
resident. Neither this draft nor Phase 1 asserts the split index, LRU or
paged replica migration is already shipped.

- Verified-by: `test:components/store/src/store/restore.rs::selective_restore_loads_only_live_and_explicitly_pinned_tails`
- Verified-by: `manual:Before enabling later residency phases, prove durable eviction and authorized count/page/replica equivalence; no current evidence claims those exits.`

### req-4rnzs5: Residency changes require equivalence and bounded-work evidence

On an isolated migrated production-sized or synthetic 1,000-session Store,
record revision, workload/cache conditions, startup phases, peak and steady
RSS, resident/live pins, actual tail reads and hydration latency/errors,
joins, compatibility reads, and Web Sessions encoded bytes. Use bounded
reason labels, not session IDs. Target process start to listener under two
seconds on the current migrated production-sized fixture; separate one-time
migration cost. Release evidence must compare isolated and actual receipts
rather than equate a synthetic query benchmark to production improvement.

Acceptance includes eager/cold-first equivalence, SQLite/PostgreSQL,
visibility and first snapshot, event sequence gaps, pending ID repair,
failed/retried/cancelled loads, mutations/delete/Clear/Trash races and busy
or detached recovery without user opening. Later eviction and paged list
cutovers additionally require dirty/leased/failure, rollback reader,
reconnect/offline and authorized-page equivalence. Migrations are additive;
rollback must retain queue/history and known/uncertain outcome guards.

- Verified-by: `test:components/store/src/store/restore.rs::selective_restore_loads_only_live_and_explicitly_pinned_tails`
- Verified-by: `test:src/core/session_residency.rs::cold_first_touch_matches_eager_and_shares_one_read`
- Verified-by: `manual:tools/execution_session_conformance.py runtime_reboot and execution_boot_recovery; compare isolated 1000-session restore fixture, benchmark and qualification receipts for each changed phase.`
