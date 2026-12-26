namespace SignalViews;
alias Time = Int<0, 9007199254740991>;
alias Facts = List<Fact, 4096>;
model Command { nowMs: Time; facts: Facts; }
model Contract { command: Command; }
alias Label = Text<512>;
alias Maybe = Nullable<Label>;
alias Labels = List<Label, 512>;
alias Flag = Bool;
alias OptionalTime = Nullable<Time>;
alias Counts = Map<Time, 4096>;

alias DigestTag = "digest";
enum Notice { unread, pending, queued }
enum Disposition { fix, budget, other }
enum State { open, acknowledged, closed, fixed_pending_confirm }
model Status {
  state: State; count?: Time; fixed_at_build?: Label; deployed_at?: Time; locked_by?: Labels;
}
alias MaybeStatus = Nullable<Status>;
model Policy { code: Label; assigned_to: Label; disposition: Disposition; budget: OptionalTime; }
alias Policies = List<Policy, 4096>;
model Entry { key: Label; code: Label; submitted_code: Maybe; status: Status; reopened: Flag; }
alias Entries = List<Entry, 4096>;
model Signal {
  key: Label; code: Label; submitted_code: Maybe; source: Label; path: Label;
  count: Time; failures: Time; lost: Time;
}
alias Signals = List<Signal, 3072>;
model Source { source: Label; complete: Flag; traffic: Time; issues: Labels; }
alias Sources = List<Source, 512>;
model Day {
  day: Time; rows: Signals; coverage: Sources; settled_at_ms: OptionalTime;
  expected_sources: Labels; notice: Notice;
}
alias Days = List<Day, 45>;
model Builds { controller: Maybe; web: Maybe; }
model Digest {
  tag: DigestTag; days: Days; triage: Entries; policies: Policies; builds: Builds;
  scoped: Flag; day?: Time; limit?: Time; offset?: Time;
}
model Finding {
  key: Label; code: Label; submitted_code: Maybe; assigned_to: Label;
  count: Time; failures: Time; previous_7d: OptionalTime; flags: Labels; triage: MaybeStatus;
}
alias Findings = List<Finding, 50>;
enum DigestStatus { no_digest, observed, incomplete_evidence }
model DigestValue {
  schema: Label; status: DigestStatus; coverage_complete: Flag; findings: Findings;
  day?: Time; from_ms?: Time; to_ms?: Time; coverage?: Sources; unknown_code?: Time;
  client_dropped_records?: Time; client_dropped_total?: Time; client_drop_causes?: Counts;
  notice?: Notice; retained_days?: Time; builds?: Builds; finding_count?: Time; next_offset?: OptionalTime;
}
model DigestAnswer { tag: DigestTag; value: DigestValue; }


alias CatalogTag = "catalog";
enum Family { operational, frontend_latency, sqlite, client_resource, server_resource }
model Providers {
  controller_logs: Flag; frontend_latency: Flag; frontend_pilot_scope: Label; ui_anomalies: Flag; incidents: Flag;
}
model Catalog { tag: CatalogTag; population: Family; source: Label; metric_ids: Labels; providers: Providers; }
model Instrument {
  id: Label; population: Family; source: Label; revision: Label; kind: Label; unit: Label;
  projection_unit?: Label; clock: Label; available: Flag; operations: Labels; dimensions: Labels; stats?: Labels;
}
alias Instruments = List<Instrument, 9>;
model CatalogFacts {
  controller_logs: Flag; frontend_latency: Flag; frontend_pilot_scope: Label; ui_anomalies: Flag;
  incidents: Flag; remote_read: Label; source_clock_alignment: Label;
}
model CatalogValue { kind: CatalogTag; rows: Instruments; facts: CatalogFacts; }
model CatalogAnswer { tag: CatalogTag; value: CatalogValue; }

alias TraceTag = "spans";
model Span {
  observed_ms: Time; start_ns: Maybe; end_ns: Maybe; duration_ns: Maybe; duration_basis: Label;
  clock: Label; trace_id: Label; span_id: Label; parent_span_id: Maybe; stage: Label;
  role: Label; outcome: Label; machine: Maybe; session_id: Maybe; agent_no: OptionalTime;
  scope: Label; group: Time; evidence_ref: Label;
}
alias Spans = List<Span, 512>;
model Scoped { row: Span; binding: Maybe; }
alias ScopedRows = List<Scoped, 512>;
model Trace { tag: TraceTag; spans: ScopedRows; }
model TraceAnswer { tag: TraceTag; value: Spans; }

alias IncidentsTag = "incidents";
model Incident {
  occurred_at_ms: Time; classification: Label; severity: Label; state: Label; summary: Label;
  session_id: Maybe; trace_id: Maybe;
}
alias IncidentRows = List<Incident, 201>;
model Incidents {
  tag: IncidentsTag; from_ms: Time; to_ms: Time; floor_inside_window: Flag; rows: IncidentRows;
}
model IncidentValue {
  runtime_incidents: IncidentRows; runtime_incidents_truncated: Flag; omitted_runtime_incidents: Time;
}
model IncidentAnswer { tag: IncidentsTag; value: IncidentValue; }

alias UiTag = "ui";
enum Level { warning, error, critical }
model Rollup { domain: Label; code: Label; level: Level; count: Time; latest_ms: Time; }
alias Rollups = List<Rollup, 4096>;
model Ui { tag: UiTag; rows: Rollups; }
model UiValue { anomaly_rollups: Rollups; omitted_anomaly_rollups: Time; }
model UiAnswer { tag: UiTag; value: UiValue; }

alias FindTag = "find";
model Anomaly {
  ts_ms: Time; code: Label; domain: Label; level: Level; surface: Label; build: Label; trace_id?: Label;
}
alias Anomalies = List<Anomaly, 50>;
model Find {
  tag: FindTag; items: Anomalies; omitted_items: Time; issues: Labels;
  oldest_record_ms: OptionalTime; truncated: Flag; retention_limited: Flag;
}
model Hit {
  type: Label; code: Label; level: Label; at_ms: Time; evidence_ref: Label;
  domain?: Label; surface?: Label; build?: Label; trace_id?: Maybe; session_id?: Maybe;
}
alias Hits = List<Hit, 201>;
model Coverage {
  scan: Label; population: Label; clock: Label; retained_from_ms: OptionalTime; retained_to_ms: OptionalTime; issues: Labels;
}
model Results { rows: Hits; coverage: Coverage; omitted: Time; can_continue: Flag; }
model FindAnswer { tag: FindTag; value: Results; }
alias JournalTag = "journal";
model JournalRow { at_ms: Time; code: Label; severity: Label; session_id: Maybe; }
alias JournalRows = List<JournalRow, 201>;
model Journal { tag: JournalTag; rows: JournalRows; from_ms: Time; to_ms: Time; code: Maybe; floor_inside_window: Flag; }
model JournalAnswer { tag: JournalTag; value: Results; }


alias Ratio = Finite;
alias Measure = Nullable<Ratio>;
alias OverviewTag = "overview";
enum Verdict { pass, warn, breach, insufficient_samples, incomplete, observed }
enum Quality { valid, incomplete, no_data, unverified }
model Filters { surface: Labels; engine: Labels; operation: Labels; build: Labels; milestone: Labels; budget_status: Labels; }
model Dimensions {
  operation: Label; milestone: Label; platform: Label; surface: Label; engine: Label;
  build: Label; source: Label; outcome: Label; kind?: Label; trigger?: Label;
  interaction?: Label; mounted?: Label; ws_messages?: Label; react_commits?: Label;
  stream?: Label; visibility?: Label; detector?: Label;
}
alias Counter = Int<0, 1000000>;
model Batch {
  page: Time; sequence: Counter; begun: Counter; begun_before: Counter; ended: Counter;
  dropped_active: Counter; dropped_active_before: Counter; dropped_buffer: Counter;
  dropped_buffer_before: Counter; pending: Counter; pending_before: Counter;
}
alias Buckets = List<Counter, 22>;
model Point { at: Time; labels: Dimensions; buckets: Buckets; delivery?: Batch; }
alias Points = List<Point, 4096>;
alias OperationIssues = Map<Labels, 16>;
model Window {
  from_ms: Time; to_ms: Time; points: Points; issues: Labels; operation_issues: OperationIssues;
  truncated: Flag;
}
model UiCoverage { oldest_record_ms: OptionalTime; retention_limited: Flag; truncated: Flag; issues: Labels; }
model OverviewSections {
  anomalies: Rollups; ui_anomalies: UiCoverage; incidents: IncidentRows; floor_inside_window: Flag;
  reserved_bytes: Time;
}
model Overview {
  tag: OverviewTag; filters: Filters; window: Window; bucket_ms: Time; include_trends: Flag; sections?: OverviewSections;
}
model Delivery {
  observed_begun: Time; delivered_ends: Time; dropped_active: Time; dropped_buffer: Time;
  missing_samples: Time; pending_after: Time; sequence_gaps: Time;
}
model TrendPoint { start_ms: Time; count: Time; p95_upper_ms: OptionalTime; }
alias Trend = List<TrendPoint, 512>;
model Slo {
  labels: Dimensions; sample_count: Time; delivery_ratio: Measure; delivery?: Delivery;
  coverage_status: Quality; budget_status: Verdict; certain_breach?: Flag;
  budget_id?: Label; budget_target_ms?: Time; budget_breach_ms?: Time; over_budget_samples?: Time;
  p50_upper_ms: OptionalTime; p95_upper_ms: OptionalTime; p99_upper_ms: OptionalTime;
  p95_overflow?: Flag; trend?: Trend;
}
alias Slos = List<Slo, 24>;
model Change { over_ms: Time; samples: Time; previous_samples: Time; p_value: Ratio; }
alias Changes = List<Change, 3>;
model Regression {
  labels: Dimensions; coverage_status: Quality; delivery_ratio: Measure; sample_count: Time;
  previous_builds: Time; previous_sample_count: Time; slower: Changes;
}
alias Regressions = List<Regression, 6>;
model Summary { from_ms: Time; regression: Time; no_change_detected: Time; insufficient_evidence: Time; }
model Performance {
  coverage_status: Quality; local_query_complete: Flag; issues: Labels; status_counts: Counts;
  matched_slo_rows: Time; omitted_slo_rows: Time; response_budget_exhausted: Flag;
  truncated: Flag; slo_rows: Slos; build_comparison: Summary; build_regressions: Regressions;
  omitted_build_regressions: Time; unobserved_page_tail: Label; next_hint?: Label;
  anomaly_rollups: Rollups; omitted_anomaly_rollups: Time; ui_anomalies?: UiCoverage;
  runtime_incidents: IncidentRows; runtime_incidents_truncated: Flag; omitted_runtime_incidents: Time;
}
model OverviewAnswer { tag: OverviewTag; value: Performance; }

alias QueryTag = "latency";
enum Operation { top, series, compare, find }
enum Stat { count, p95, sum }
model Query {
  tag: QueryTag; kind: Operation; stat: Stat; current: Window; baseline?: Window;
  baseline_build?: Label; step_ms?: Time; pilot: Flag; budget_status?: Verdict;
  metrics: Labels; filters: Filters; platform?: Labels; oldest_ms?: Time; newest_ms?: Time;
}
model Observation {
  metric: Label; labels: Dimensions; from_ms: Time; to_ms: Time; sample_count: Time;
  p95_upper_ms: OptionalTime; delivery_ratio: Measure; coverage: Quality; verdict: Verdict;
  value?: Measure; rank?: OptionalTime; type?: Label; at_ms?: Time; evidence_ref?: Label;
}
alias Observations = List<Observation, 4096>;
alias MaybeObservation = Nullable<Observation>;
model Delta { current: MaybeObservation; baseline: MaybeObservation; change: Measure; coverage: Quality; }
alias Deltas = List<Delta, 4096>;
model Sample { from_ms: Time; to_ms: Time; value: Measure; sample_count: Time; coverage: Quality; }
alias Samples = List<Sample, 48>;
model Series { metric: Label; cohort: Dimensions; unit: Label; points: Samples; }
alias SeriesRows = List<Series, 48>;
model Latency {
  kind: Label; rows?: Observations; comparisons?: Deltas; series?: SeriesRows;
  coverage: Coverage; omitted: Time; can_continue: Flag;
}
model QueryAnswer { tag: QueryTag; value: Latency; }

alias LockTag = "locks";
model LockGroup { pool: Label; fingerprint: Label; count: Time; sum_ns: Time; }
alias LockGroups = List<LockGroup, 256>;
model Locks { tag: LockTag; metric: Label; stat: Stat; groups: LockGroups; complete: Flag; }
model Rank { metric: Label; pool: Label; fingerprint: Label; sample_count: Time; value: Ratio; unit: Label; rank: OptionalTime; coverage: Quality; }
alias Ranks = List<Rank, 256>;
model LocksAnswer { tag: LockTag; value: Ranks; }


alias PageTag = "anomaly_page";
alias MaybeLabels = Nullable<Labels>;
model UiFilters {
  domain: MaybeLabels; code: Maybe; code_prefix: Maybe; level: MaybeLabels;
  surface: MaybeLabels; build: MaybeLabels; trace_id: Maybe;
}
model Range { from_ms: Time; to_ms: Time; duration_ms: Time; bucket_ms: Time; source: Label; window: Label; canonical: Label; }
model Resolved { window: Range; filters: UiFilters; limit: Time; }
model Item {
  ts_ms: Time; code: Label; domain: Label; level: Level; surface: Label;
  build: Label; trace_id?: Label; summary: Label;
}
alias Items = List<Item, 100>;
model Page {
  tag: PageTag; resolved_query: Resolved; items: Items; cursors: Labels; oldest_record_ms: OptionalTime;
  issues: Labels; truncated: Flag; omitted_items: Time;
}
model PageValue {
  schema: Label; window: Label; from_ms: Time; to_ms: Time; resolved_query: Resolved; items: Items;
  oldest_record_ms: OptionalTime; retention_limited: Flag; truncated: Flag; issues: Labels;
  omitted_items: Time; next_cursor: Maybe; next_hint?: Label;
}
model PageAnswer { tag: PageTag; value: PageValue; }

alias TargetTag = "targets";
model Targets {
  tag: TargetTag; machines: Labels; known: Labels; connected: Labels; inventory: Flag;
  catalog: Flag; population: Family; scan: Label; reason: Maybe; can_continue: Flag;
}
model Target { id: Label; availability: Label; scan: Label; reason?: Label; }
alias TargetRows = List<Target, 8>;
model Provider { population: Family; acquisition: Label; generation: Maybe; }
alias Resources = List<Provider, 2>;
model TargetValue {
  targets: TargetRows; omitted_targets: Time; providers: Resources;
  coverage?: Coverage; allow_cursor: Flag;
}
model TargetAnswer { tag: TargetTag; value: TargetValue; }

union Fact { Digest, Overview, Catalog, Trace, Incidents, Ui, Find, Journal, Query, Locks, Page, Targets }
union Answer { DigestAnswer, OverviewAnswer, CatalogAnswer, TraceAnswer, IncidentAnswer, UiAnswer, FindAnswer, JournalAnswer, QueryAnswer, LocksAnswer, PageAnswer, TargetAnswer }
