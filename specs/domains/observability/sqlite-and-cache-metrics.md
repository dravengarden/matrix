---
description: Read before changing SQLite lock observation, Clio histogram interpretation, request-cache rollups or turn-cache attribution.
---

# SQLite and prompt-cache evidence

### req-y10001: SQLite observation must preserve lock semantics

Observe SQLite's actual transaction state, not merely SQL intent. A deferred
read transaction owns no write holder; a completed/rolled-back write clears
its holder. Separate execution, busy wait, total hold and idle-in-transaction
time; action time is a subset of idle time. Attribute a waiter to the
observed holder, retaining origin and fingerprint. Do not emit a phantom
holder for an unfinished RETURNING statement.

The bounded used-connection observation marker preserves the largest
completed hold candidate available to each five-minute drain interval
before daily detail admission, with origin, fingerprint, sanitized summary
and SQL/idle/action breakdown. The local overview projects up to three of
these retained main-pool interval exemplars inside the requested
observed-time window, not holders beyond its boundary or a proved global
maximum. File-backed Store read reservations (req-v8rdhq) have stable,
separate namespace markers (database stem plus `::control_read` and
`::content_read`), each reporting its own sampled/observed seconds,
maximum used handles, saturation pool-seconds and missing intervals.
The legacy saturation total refers to the main pool alone for historical
comparisons. Only the main pool samples database/WAL sizes and freelist.
Missing expected markers, hook failures, dropped details or incomplete
scans remain incomplete coverage; historical windows do not claim
observations for lanes that did not yet exist. Shared outlier, fingerprint
and retention caps do not reopen.

For a completed long hold, the same bounded detail and peak marker may
retain the longest observed PROFILE-to-next-STMT gap with the two
sanitized fingerprints and compile-time source sites. The optional
next-dispatch measurement bounds the next execution's first poll through
its trace start only when that poll follows the previous PROFILE.
When a single observed execution has a generation-matched return before
that next poll, retain its PROFILE-to-return bound separately (zero if the
result returned before PROFILE). Multi-statement, unobserved or incomplete
executions do not fabricate a return boundary. Estimate the gap's end on
the local observation clock from the monotonic trace timestamp.
For each single-handle read reserve, retain the largest observed latest
PROFILE-to-return-hook interval before the ordinary SQLx return ping;
clear pending observations at checkout and physical replacement. The
existing main sampler also retains its maximum scheduled-tick lateness
and sampled global runtime queue depth. These maxima use the same bounded
used-connection marker and requested receipt window, not new streams or
proof of a specific scheduler cause.
Measure observer action-handoff setup separately from the action body;
both are subsets of idle time. These are wall-clock phase bounds, not
attribution of pure CPU, scheduling or application execution. Omit
unavailable endpoints (including close without another traced statement)
rather than inventing a duration or source. No new record stream or
writer-policy change.

Retain fixed call-site classes for portable-account holds under their
stable origin prefix, without changing SQL, authorization or owner fences.
Within the same bounded marker retain separate maxima/counts for
artifact global-lock acquisition wait, file/directory fsync and
synchronous metrics-drain wall time, and main-runtime worker busy/park
deltas over correctly baselined intervals. Carry only static classes,
not identifiers, names/paths or content. Missing/incomplete measurements
remain unknown; do not interpret wall time as pure CPU or claim a
particular blocking task from aggregate coincidence. Preserve the
existing marker, detail/fingerprint/coverage bounds and combined
6 MiB/day serialized-volume guard.

Source: `components/sqlite-observe/src/hooks.rs`, `components/sqlite-observe/src/holder.rs`,
`components/sqlite-observe/src/action.rs`, `src/logs/sqlite_metrics.rs`.

- Verified-by: `test:components/sqlite-observe/src/tests.rs::sqlite_observe_transaction_state_and_idle`
- Verified-by: `test:components/sqlite-observe/src/tests.rs::sqlite_observe_contention_and_snapshot`
- Verified-by: `test:components/sqlite-observe/src/tests.rs::sqlite_observe_returning_never_publishes_phantom_holder`
- Verified-by: `test:components/sqlite-observe/src/tests.rs::sqlite_observe_labeled_begin_reaches_holder`
- Verified-by: `test:components/sqlite-observe/src/tests.rs::sqlite_observe_action_guard_unwind_and_no_leak`
- Verified-by: `test:src/logs/sqlite_metrics.rs::sqlite_observe_peak_holder_survives_daily_detail_exhaustion`
- Verified-by: `test:src/logs/sqlite_metrics.rs::sqlite_observe_longest_interstatement_gap_identifies_actual_idle_boundary`
- Verified-by: `test:src/logs/sqlite_metrics.rs::sqlite_observe_previous_return_phase_distinguishes_caller_work`
- Verified-by: `test:components/sqlite-observe/src/tests.rs::sqlite_observe_reader_handoff_is_not_sql_or_a_previous_lease`
- Verified-by: `test:components/sqlite-observe/src/reader_handoff.rs::sqlite_observe_reader_late_profile_is_cleared_at_checkout`
- Verified-by: `test:components/sqlite-observe/src/completion.rs::sqlite_observe_stale_completion_cannot_overwrite_newer_statement`
- Verified-by: `test:src/logs/sqlite_metrics.rs::sqlite_observe_reserved_pool_markers_coverage_and_legacy_saturation`
- Verified-by: `test:src/logs/sqlite_metrics.rs::sqlite_observe_daily_caps`
- Verified-by: `test:components/store/src/store/read_reservations/tests.rs::sqlite_read_reservation_open_recycle_and_independent_admission`
- Verified-by: `test:components/store/src/store/read_reservations/tests.rs::sqlite_read_reservation_freshness_and_failure_are_not_fallbacks`
- Verified-by: `test:components/store/src/store/provider_accounts/portable.rs::portable_observation_call_sites_have_distinct_bounded_origins`
- Verified-by: `test:components/store/src/artifacts.rs::artifact_timing_counts_existing_locks_and_syncs_without_dynamic_labels`
- Verified-by: `test:components/sqlite-observe/src/execution_timing.rs::sqlite_execution_timing_preserves_intervals_and_peak_caller`

### req-y10002: Busy handling and separate process counters

Preserve SQLite's count-based busy retry schedule and configured total
wait. Do not replace the observer's handler with a store PRAGMA.
Handler timeouts are pool observations; driver BUSY without handler timeout
and BUSY_SNAPSHOT are process-wide observations, not drained by each pool.
Unknown classification must not double count a timeout.

Slow acquisition warnings from the Store's prepared queries and pool
transaction boundaries carry their source file and line, including when no
logical origin label has been assigned. Attribute acquisition waits and
terminal `PoolTimedOut` observations separately from SQLite lock/busy
timeouts, with the known main/control-read/content-read lane or explicit
unknown attribution; no SQL values. Observer-only attribution does not
change transaction policy. Moving two existing handle slots from the main
pool to reserved reads can change which queue a remaining writer waits on;
the before/after receipt must compare those main-pool costs and error
classes, not interpret a falling busy-error count as proof of success.

When the selected pure persistence operation executes on the isolated
domain (req-rs7tq2), preserve the original operation/acquisition label,
main lane and driver error classification. Scoped error counters and
lane attribution travel with the actual isolated execution, including
verification fixtures. Do not add a second timeout population or
reclassify executor loss as a SQLite busy/acquisition error.

Source: `components/sqlite-observe/src/{hooks,timeout,origin}.rs`,
`components/store/src/store/observed_sql.rs`, `src/logs/sqlite_metrics.rs`.

- Verified-by: `test:components/sqlite-observe/src/tests.rs::sqlite_observe_count_based_schedule`
- Verified-by: `test:components/sqlite-observe/src/tests.rs::sqlite_observe_matches_bundled_default_retry_count`
- Verified-by: `test:tools/source-scans/sqlite_observe.rs::sqlite_observe_no_store_pragma_can_replace_the_handler`
- Verified-by: `test:components/sqlite-observe/src/tests.rs::sqlite_observe_busy_without_handler_is_counted`
- Verified-by: `test:components/sqlite-observe/src/tests.rs::sqlite_observe_process_counters_are_not_drained_with_pools`
- Verified-by: `test:components/sqlite-observe/src/tests.rs::sqlite_observe_slow_acquire_carries_source_callsite`
- Verified-by: `test:components/store/src/store/observed_sql.rs::sqlite_observe_query_construction_retains_callsite_across_binds`
- Verified-by: `test:components/sqlite-observe/src/tests.rs::sqlite_observe_terminal_pool_timeouts_are_not_busy_and_keep_lane`
- Verified-by: `test:src/logs/sqlite_metrics.rs::sqlite_observe_pool_timeouts_are_separate_and_lane_attributed`
- Verified-by: `test:components/server-runtime/src/server/persistence_lifetime/tests.rs::sqlite_persistence_claim_keeps_scoped_main_timeout_classification`

### req-y10003: Histogram aggregation without duplicate populations

Clio lock distributions include their detail distributions. Exclude the
detail only when the corresponding global point is present; detail alone
is partial coverage. Use per-series cumulative deltas with reset handling,
not a sum of cumulative observations or a historical baseline outside the
window. Percentiles are upper-bound estimates; an overflow-bin percentile
is unknown, not the maximum finite bound.

Source: `src/logs/sqlite_metrics.rs`, `src/logs/storage/aggregate.rs`,
`src/logs/analysis.rs`.

- Verified-by: `test:src/logs/tests.rs::sqlite_observe_metric_histogram_aggregation`
- Verified-by: `test:src/logs/tests.rs::sqlite_observe_cumulative_histograms_use_series_deltas_and_resets`
- Verified-by: `test:src/logs/tests.rs::sqlite_observe_overflow_percentile_is_unknown`
- Verified-by: `test:src/logs/tests.rs::sqlite_observe_histogram_unknown_extrema_and_finite_bounds`

### req-y10004: Provider request evidence uses source semantics

For request diagnostics:
- Codex records use a positive source timestamp, then observed timestamp,
  then synthesized monotonic receive-order time. Synthetic timestamps do not
  cause valid later-arriving records to be discarded as stale. Distinguish
  request retry and completion; auxiliary/unpaired activity does not advance
  the parent start clock.
- Responses input includes cache reads; writes do not increase the input
  total. Messages input excludes reads and writes.
- Zero-defaulted native cache fields may be unknown measurements; preserve
  raw reported values separately, not as proven misses.
- A positive write total with absent/zero TTL splits leaves the
  unattributed remainder unknown-TTL; never infer a granted retention tier.
- Keep finite logical Provider and role labels; a shared gateway producer
  may represent DeepSeek Harness rather than Claude DeepSeek.

Source: `src/logs/wait_cache.rs`.

- Verified-by: `test:src/logs/wait_cache.rs::responses_read_is_a_subset_and_writes_do_not_change_input`
- Verified-by: `test:src/logs/wait_cache.rs::positive_messages_write_with_zero_split_remains_unknown`
- Verified-by: `test:src/logs/wait_cache.rs::partial_cache_write_split_only_counts_unattributed_remainder`
- Verified-by: `test:src/logs/wait_cache.rs::provider_and_gateway_provider_preserve_all_seven_first_party_providers`
- Verified-by: `test:src/logs/wait_cache.rs::gateway_provider_maps_deepseek_harness_and_keeps_other_producers`
- Verified-by: `test:src/worker/request_observation/tests.rs::codex_missing_timestamps_preserve_arrival_order_across_drains`
- Verified-by: `test:src/worker/request_observation/tests.rs::codex_captured_observed_timestamp_and_retry`

### req-y10005: Parent start clock and late correction

Parent idle gaps use request starts, not completion or ingestion time.
Keepalive/auxiliary traffic must not advance the parent clock; only
explicit gateway parent observations share an inferred start clock.
Late parent observations can correct the successor's idle cohort and
retained details; finalized fields survive clock pruning. Idle, compaction
and rollover flags are independent.

Source: `src/logs/storage/wait_cache_daily/parent_clock.rs`.

- Verified-by: `test:src/logs/storage/wait_cache_daily.rs::clock_uses_parent_starts_and_daily_rollups_survive_eviction_and_replay`
- Verified-by: `test:src/logs/storage/wait_cache_daily.rs::late_parent_start_corrects_the_successor_cohort_and_detail`
- Verified-by: `test:src/logs/storage/wait_cache_daily.rs::corrected_idle_fields_survive_clock_pruning_and_export_with_retained_detail`
- Verified-by: `test:src/logs/storage/wait_cache_daily.rs::only_explicit_gateway_parents_share_an_inferred_start_clock`

### req-y10006: Bounded revisable daily evidence

Daily UTC rollups retain finite cohorts and deduplication beyond raw
segment expiry, within a separate reservation of the configured total
budget. Client events cannot impersonate provider observations. Corrupt,
retired or incomplete cohorts must degrade coverage, not masquerade as
complete. Reconciliation is a revisable snapshot, not event counts:
a truncated/unavailable attempt cannot overwrite the last complete counts
or claim a new coverage cursor.

Source: `src/logs/storage/wait_cache_daily.rs`,
`src/logs/storage/wait_cache_daily/files.rs`.

- Verified-by: `test:src/logs/storage/wait_cache_daily.rs::clock_uses_parent_starts_and_daily_rollups_survive_eviction_and_replay`
- Verified-by: `test:src/logs/storage/wait_cache_daily.rs::a_client_event_with_a_reserved_name_stays_out_of_provider_rollups`
- Verified-by: `test:src/logs/storage/wait_cache_daily.rs::reconciliation_is_a_revisable_utc_snapshot_instead_of_event_counts`
- Verified-by: `test:src/logs/storage/wait_cache_daily.rs::truncated_reconciliation_keeps_complete_counts_and_has_no_coverage_cursor`
- Verified-by: `test:src/logs/storage/wait_cache_daily.rs::degradation_tracks_affected_days_and_suppresses_only_incomplete_cohorts`
- Verified-by: `test:src/logs/storage/wait_cache_daily.rs::detail_and_rollup_reservation_share_the_configured_budget`

### req-y10007: Cache break segments are estimates, not causes

Compute the estimated prefix layer from current normalized turn usage
(the sum over requests), not adjacent-turn token-count differences.
Exclude first turns, renewed turns, current/prior compaction, missing
usage/read values, input < 4096, negative cache reads, read share >= 70%,
or uncached input < 2048.

| Eligible cached read tokens | Estimated segment |
| --- | --- |
| < 512 | tools |
| 512–16383 | instructions |
| >= 16384 | history |

Count across the full matching session history even when recent-turn
detail is capped. Partition predecessor lookup by session incarnation;
apply the same owner, Provider and account scope as the metrics.
Never infer the exact reason for a cache miss from the estimate.

Source: `components/store/src/store/turn_cache_facts/{mod,break_segments}.rs`.

- Verified-by: `test:components/store/src/store/turn_cache_facts/tests.rs::break_segment_thresholds_and_boundaries`
- Verified-by: `test:components/store/src/store/turn_cache_facts/tests.rs::sqlite_break_segments_include_prior_outside_recent_limit`

### req-y10008: Cache metrics retain observation boundaries

Account and session cache metrics are private no-store reads with owner
visibility checks. Account windows are 24h, 7d (default), 30d or a valid
custom range of at most 90 days. Keepalive capability distinguishes
verified, mixed and unverified evidence; missing usage and unknown
protection must not produce invented certainty.

Source: `components/server-runtime/src/server/cache_metrics_api.rs`.

- Verified-by: `test:components/server-runtime/src/server/cache_metrics_api.rs::route_classification_and_no_store_header_protect_private_cache_metrics`
- Verified-by: `test:components/server-runtime/src/server/cache_metrics_api.rs::parse_window_validates_presets_and_bounded_custom_ranges`
- Verified-by: `test:components/server-runtime/src/server/cache_metrics_api.rs::resolve_capabilities_and_keepalive_combination_represent_verified_mixed_and_unverified`
- Verified-by: `test:components/server-runtime/src/server/cache_metrics_api.rs::account_and_session_cache_metrics_enforce_owner_visibility_and_unavailable_policy`
- Verified-by: `test:components/server-runtime/src/server/cache_metrics_api.rs::session_cache_metrics_reports_policy_flag_null_missing_usage_and_active_work`

### req-y10009: Planner heartbeat reports are observational

The owner-scoped heartbeat report defaults to 7 days (1–30 allowed);
session detail uses its owner's 7-day events. Separate request roles and
parent write totals; dispatch and notice handoff hooks enqueue evidence,
not instructions to wake a worker.

Source: `components/server-runtime/src/server/cache_metrics_api/heartbeat.rs`.

- Verified-by: `test:components/server-runtime/src/server/cache_metrics_api/heartbeat.rs::heartbeat_report_separates_request_roles_and_parent_write_totals`

### req-y10010: Daily metrics delivery is not queue admission

The optional exporter retries a UTC daily wait-cache report until delivery
is acknowledged, then stops retrying that day in the running exporter.
Refused metrics update metric failure and rejected-item health separately
from log failures.

Source: `src/observability.rs`, `src/logs/storage/wait_cache_daily/metrics.rs`.

- Verified-by: `test:src/observability.rs::wait_cache_daily_export_retries_until_metrics_delivered_then_stops_for_same_day`
- Verified-by: `test:src/observability.rs::wait_cache_metric_refusal_updates_existing_export_health`
