---
description: Read before changing local diagnostic evidence, OTLP ingress and egress, telemetry binding lifecycle or analytical dashboard projections.
---

# Telemetry and diagnostic logs

### req-v10001: Local evidence independent of delivery

Diagnostic recording belongs to the observing host. Retain standard OTLP
protobuf records; query JSON is a projection, not OTLP JSON. Local sink
admission, local persistence and optional network delivery are distinct
outcomes. Diagnostics must not become the accounting or conversation store.

Source: `src/logs.rs`, `src/logs/storage.rs`, `src/observability.rs`.

- Verified-by: `test:src/logs/tests.rs::legacy_jsonl_and_standard_otlp_use_the_same_query_projection`
- Verified-by: `test:src/logs/tests.rs::original_batch_metric_context_and_opaque_log_trace_remain_queryable`
- Verified-by: `test:src/observability.rs::stuck_remote_does_not_block_files_or_durable_incidents`

### req-v10002: Private bounded segment retention

SQLite diagnostic retention expires by ingestion time, not source event
time. Defaults: 7 days retention, 1 day rotation, 8 MiB segment and 128 MiB
budget. Idle maintenance and capacity rotation reclaim disk space; neither
may remove unrelated files. Reject unsafe store paths and unknown schemas.

Source: `src/logs/storage.rs`.

- Verified-by: `test:src/logs/tests.rs::timer_expiry_cleans_idle_records_and_rotation_retains_only_owned_files`
- Verified-by: `test:src/logs/tests.rs::sqlite_capacity_rotates_under_flood_and_releases_actual_disk_space`
- Verified-by: `test:src/logs/tests.rs::symlinks_unknown_schemas_and_public_paths_fail_without_modifying_targets`
- Verified-by: `test:src/logs/tests.rs::concurrent_process_style_writers_keep_all_committed_events`

### req-v10003: Explicit diagnostic loss and safe failure evidence

The tracing sink retains failure evidence independently of the stderr
filter without capturing agent content or credential bodies. Queue overflow
reserves a failure lane; storage failures, queue loss and incomplete shutdown
flush degrade coverage, rather than claiming missing records were persisted.

The Controller's local Machine runtime-tunnel writer failure reports the
receiver pump's current processing phase and elapsed time, and at most one
recently ended slow phase (two-second threshold, thirty-second lifetime).
For a worker-event phase, report the current nested processing stage
and its elapsed time and at most one recently ended slow nested stage
under the same two-second/thirty-second bound. Use finite static
classes for advance gate, hydration, task/delivery observation,
projection admission/settlement and ACK without changing the top-level
phase history. No per-event log stream or parallel admission.
The phase and stage names carry no Session, command or frame content. A reader waiting
for a frame or not polled by its executor is not itself proof of a slow SQL
statement or a lost remote socket.

Source: `src/logs/capture.rs`, `src/logs/reason.rs`, `src/logs/storage.rs`,
`src/remote_runtime/pump_observation.rs`,
`components/server-runtime/src/server/machine_connection.rs`.

- Verified-by: `test:src/logs/tests.rs::tracing_evidence_survives_disabled_stderr_filter_and_excludes_bodies`
- Verified-by: `test:src/logs/tests.rs::telemetry_write_failure_kind_and_sink_are_queryable`
- Verified-by: `test:src/logs/tests.rs::queue_overflow_keeps_the_reserved_failure_lane_and_reports_lost_evidence`
- Verified-by: `test:src/logs/tests.rs::storage_failure_is_visible_after_recovery_without_claiming_durability`
- Verified-by: `test:src/logs/tests.rs::incomplete_shutdown_flush_is_explicit_in_coverage`
- Verified-by: `test:src/observability.rs::frontend_performance_write_failure_records_cause_and_last_error_code`
- Verified-by: `test:src/remote_runtime/pump_observation.rs::runtime_pump_progress_attributes_pending_and_recent_ended_stall`
- Verified-by: `test:src/remote_runtime/pump_observation.rs::runtime_worker_stage_keeps_independent_slow_history`
- Verified-by: `test:src/remote_runtime/highwaters.rs::runtime_worker_stage_reports_actual_pending_advance_gate`

### req-v10004: Bounded query and aggregate semantics

Query cursors bind the store, filter and original window; equal timestamps
must not skip records. Remote reads use the same bounded source protocol,
not recursive remote invocations. SQLite metrics aggregate retained
observations independently of query page size. Missing evidence is not
health; retain original metric points and distinguish event counts from
metric values.

Source: `src/logs/source.rs`, `src/logs/storage/aggregate.rs`,
`src/logs/analysis.rs`.

- Verified-by: `test:src/logs/tests.rs::pages_remain_stable_across_equal_timestamps_and_reject_foreign_cursors`
- Verified-by: `test:src/logs/tests.rs::bad_filters_and_recursive_remote_requests_fail_before_execution`
- Verified-by: `test:src/logs/tests.rs::missing_evidence_is_not_health_and_metrics_are_not_limited_to_a_log_page`
- Verified-by: `test:src/logs/tests.rs::standard_metric_points_and_scalar_legacy_attributes_remain_queryable`

### req-v10005: Browser OTLP admission and deduplication

The HTTP OTLP receiver accepts uncompressed protobuf; a successful reply
means bounded admission, not a durability or export receipt. Sanitize the
browser's resources and identities at ingress. Deduplicate scoped batch
IDs before delta aggregation; a full queue must not consume the identity or
delta baseline. Invalid batches must not partially advance counters.

Source: `src/otlp.rs`, `src/observability.rs`,
`components/server-runtime/src/server/observability_api.rs`.

- Verified-by: `test:src/otlp.rs::delta_clients_share_one_cumulative_counter_and_invalid_batches_are_atomic`
- Verified-by: `test:src/otlp.rs::w3c_parent_creates_a_controller_child_without_trusting_browser_resources`
- Verified-by: `test:src/observability.rs::otlp_dedup_precedes_delta_aggregation_and_files_need_no_exporter`
- Verified-by: `test:src/observability.rs::otlp_full_queue_does_not_consume_metric_delta_or_dedup_identity`
- Verified-by: `test:src/observability.rs::queue_and_identity_cache_have_hard_bounds`

### req-v10006: Finite metric egress

Local telemetry may contain richer diagnostic context; exported metrics
use finite resource and point-label vocabularies. Client histograms must
match the fixed bounds and bucket counts. Sensitive attributes and
untrusted identity values must not become metric series. Desktop frontend
performance histograms remain local delta observations even with an exporter.

Source: `src/metrics_egress.rs`, `src/metrics_egress/legacy.rs`,
`src/observability.rs`, `src/otlp/controller/frontend_performance.rs`.

- Verified-by: `test:src/observability.rs::metric_payload_has_bounded_low_cardinality_labels`
- Verified-by: `test:src/observability.rs::portable_metric_syntax_and_reserved_labels_are_enforced`
- Verified-by: `test:src/observability.rs::server_redacts_credentials_and_namespaces_untrusted_identities`
- Verified-by: `test:src/observability.rs::frontend_histograms_remain_local_and_delta_with_an_exporter`

### req-v10007: Telemetry Plugin binding and uncertain effects

Use the exact accepted release/target and policy; a changed binding must
not silently fall back to another identity. Managed binding coordination
closes legacy admission before persisting preparation, persists dispatch
state before the single Machine effect, and checks authority at each
boundary. Lost acknowledgement permits observation of the original step,
not replay. Unknown or mismatched evidence stays unresolved; recovery
cannot adopt a different service or renew the original authority.
Production resolution admission remains closed.

Source: `components/server-telemetry/src/server/telemetry_binding.rs`,
`components/server-telemetry/src/server/telemetry_binding/{recovery,resolution}.rs`,
`src/telemetry_plugin/controller_policy.rs`.

- Verified-by: `test:components/server-telemetry/src/server/telemetry_binding/tests.rs::lost_ack_queries_original_step_once_and_duplicates_never_dispatch`
- Verified-by: `test:components/server-telemetry/src/server/telemetry_binding/tests.rs::invalid_unknown_and_disconnected_receipts_remain_fenced`
- Verified-by: `test:components/server-telemetry/src/server/telemetry_binding/tests.rs::recovered_prepared_and_dispatching_do_not_issue_commands`
- Verified-by: `test:components/server-telemetry/src/server/telemetry_binding/tests.rs::authorization_ends_at_each_pre_dispatch_boundary_without_a_command`
- Verified-by: `test:components/server-telemetry/src/server/telemetry_binding/recovery/tests.rs::recovery_never_replays_or_changes_service_and_rechecks_history_authority`
- Verified-by: `test:components/server-telemetry/src/server/telemetry_binding/resolution/tests.rs::production_resolution_admission_stays_closed`
- Verified-by: `test:src/telemetry_plugin/controller_tests.rs::service_policy_and_inventory_never_fall_back_to_a_different_identity`

### req-v10008: UI anomaly evidence and scoped reads

High-detail UI diagnostics are separate bounded records in the Vela collector
of the Controller's host, which owns their retention. Matrix keeps no copy and
no queue: it acknowledges a batch only after Vela has accepted it, and
otherwise the browser keeps the batch. Backpressure must not induce
interaction-time retries, and loss is spooled within a bound or reported
(`req-fs5spn`), never silent. Without a collector the records are discarded,
and reads say that the source is unavailable. No part of a turn waits for
Vela.

Ingestion validates codes against the signal registry, retains unknown codes
as `signals.unknown_code` with `submitted_code`, and keeps only declared
fields. A retry of a batch does not add a record, and a batch with other
content under the same `batch_id` hides none. The server writes the owner
from the authenticated principal. Analytical overview/anomaly reads return
no-store responses, with Product scope limited to the authenticated owner
(all only for auth-off or authorized admin reads). A record of another owner
in an answer of Vela fails the read. Values enter SQL only through one quoting
function. Anomaly cursors skip and repeat no record; incomplete scans must not
issue a continuation cursor.

The daily digest counts records by the time at which Vela received them.

Source: `src/ui_logs.rs`, `src/vela.rs`,
`components/server-runtime/src/server/observability_api.rs`.

- Verified-by: `test:src/ui_logs/tests.rs::records_have_only_declared_fields_and_registry_levels`
- Verified-by: `test:src/ui_logs/tests.rs::vela_keeps_every_declared_field_unchanged`
- Verified-by: `test:src/ui_logs/tests.rs::a_batch_that_vela_does_not_take_goes_back_to_the_browser`
- Verified-by: `test:src/ui_logs/tests.rs::without_a_store_records_are_discarded_and_reads_say_so`
- Verified-by: `test:src/ui_logs/tests.rs::a_retry_is_one_record_and_a_different_batch_hides_none`
- Verified-by: `test:src/ui_logs/tests.rs::an_owner_sees_only_own_anomalies`
- Verified-by: `test:src/ui_logs/tests.rs::an_answer_with_a_foreign_record_is_refused`
- Verified-by: `test:src/ui_logs/tests.rs::pages_neither_skip_nor_repeat_equal_times`
- Verified-by: `test:src/ui_logs/tests.rs::queries_are_validated_and_an_incomplete_scan_has_no_cursor`
- Verified-by: `test:src/ui_logs/tests.rs::daily_signals_count_by_arrival_and_keep_owner_and_loss`
- Verified-by: `test:src/vela/sql/tests.rs::vela_reads_a_quoted_value_unchanged`

### req-v10009: Analytical budgets and completeness

Closed-hour analytical slices may be reused; live edges must be read
fresh. Concurrent reads coalesce shared computations, with bounded request
admission and scan budgets. Cohort filtering and response caps must not
alter the analytical population used for coverage. Incomplete/conflicting
observations suppress percentiles; production verdicts require adequate
coverage, samples and population.

Source: `src/observability_overview.rs`.

- Verified-by: `test:src/observability_overview/tests.rs::sqlite_hour_cache_reads_live_edges_and_reuses_closed_hours`
- Verified-by: `test:src/observability_overview/tests.rs::overview_cache_unfiltered_single_flight_refresh_scope_and_error_retry`
- Verified-by: `test:src/observability_overview/tests.rs::analytical_admission_burst_refill_scope_and_bounded_permit_wait`
- Verified-by: `test:src/observability_overview/tests.rs::analytical_population_counts_and_coverage_are_invariant_before_cohort_filters_and_caps`
- Verified-by: `test:src/observability_overview/tests.rs::conflicting_retry_and_incomplete_window_suppress_percentiles`
- Verified-by: `test:src/observability_overview/tests.rs::production_verdicts_are_coverage_sample_and_population_gated`

### req-v10010: Dashboard unknown is not a pass

The dashboard preserves server cohort states and coverage. A missing
p95, disabled/incomplete/truncated or retention-limited report cannot
yield a green SLO. The stall KPI is the largest reported active cohort
bound, not a merged percentile; gaps are not zero-filled. Storage shows
reported counters and caps, not editable policy or fabricated zeroes.

Source: `web/src/observability/dashboardModel.ts`,
`web/src/observability/StorageHealthPanel.tsx`.

- Verified-by: `test:web/src/observability/dashboardModel.test.ts::a truncated, incomplete, retention-limited or disabled overview never yields a green pass`
- Verified-by: `test:web/src/observability/dashboardModel.test.ts::a missing p95 bound cannot be a passing SLO`
- Verified-by: `test:web/src/observability/dashboardModel.test.ts::stall KPI is the highest reported active cohort bound, never a merged percentile or missing=zero`
- Verified-by: `test:web/src/observability/dashboardModel.test.ts::sparkline gaps keep isolated points and report missing buckets, not fabricated zeroes`
- Verified-by: `test:web/src/observability/observabilityViews.test.ts::storage panel shows actual cap and counter readings, not editable policy or unknown-as-zero`

### req-v10011: Service memory versus daemon memory

Keep daemon RSS distinct from total service cgroup memory (which includes
children). The cgroup-v2 peak falls back to current charge when unavailable;
the allocator's compiled policy and runtime override are separate evidence.
Do not interpret fallback counters as independently measured peaks.

Source: `src/memory_observability.rs`,
`components/server-runtime/src/server/observability_api.rs`.

### req-v10012: Legacy JSONL local sink has one writer

Unlike the multi-process SQLite sink, JSONL retains an exclusive directory
writer lock. Recover partial trailing records on restart, rotate by size
and UTC day, and expire individual old records even in a mixed current
segment. Refuse maintenance if the owned lock disappears or changes;
never remove unrelated files.

Source: `src/telemetry_file.rs`.

- Verified-by: `test:src/telemetry_file.rs::restart_repairs_partial_record_and_rejects_competing_writer`
- Verified-by: `test:src/telemetry_file.rs::idle_expiry_removes_old_rows_from_a_mixed_current_segment`
- Verified-by: `test:src/telemetry_file.rs::rotates_at_utc_day_and_rejects_unsafe_paths`
- Verified-by: `test:src/telemetry_file.rs::maintenance_refuses_a_missing_or_replaced_lock_and_preserves_both_writers`
