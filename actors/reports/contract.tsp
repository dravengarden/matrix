namespace Reports;
alias Time = Int<0, 9007199254740991>;
alias Facts = List<Fact, 4096>;
model Command { nowMs: Time; facts: Facts; }
model Contract { command: Command; }
union Fact { Experiment, Index, Summary, Activity, SessionCache, AccountCache, Spend }
union Answer { ExperimentReport, IndexReport, SummaryReport, ActivityReport, SessionReport, AccountReport, SpendReport }
alias Label = Text<200>;
alias Labels = List<Label, 4096>;
alias Name = Nullable<Label>;
alias Count = Nullable<Time>;
alias Flag = Bool;
alias Rate = Finite;
alias Ratio = Nullable<Rate>;
alias Counts = Map<Time, 4096>;

alias ExperimentTag = "experiment";
alias IndexTag = "index";
enum Role { control, treatment }
enum Exposure { exposed, assigned_pending, assigned_unexposed, fenced }
model Arm { id: Label; role: Role; weight_bps: Time; }
alias Arms = List<Arm, 128>;
alias Durations = List<Time, 4096>;
model Calls {
 total_calls: Time; error_calls: Time; repeat_help_calls: Time; help_calls: Time;
 calls_result_calls: Time; paginated_calls: Time; durations_ms: Durations; observed_model: Name;
}
model Turns { usage_observed_turns: Time; total_tokens: Time; observed_model: Name; }
model Assignment {
 randomized: Flag; arm_id: Name; exposure_state: Exposure; experiment_revision: Time;
 assignment_prob_bps: Count; provider: Name; calls?: Calls; turns?: Turns;
}
alias Assignments = List<Assignment, 4096>;
model Cell { provider: Label; `model`: Label; }
alias Cells = List<Cell, 128>;
model Experiment {
 tag: ExperimentTag; experiment_id: Label; revision: Time; state: Label; mode: Label;
 started_at_ms: Count; cutoff_ms: Time; provider_filter: Name; facts_loss_detected: Flag;
 safety_fenced: Flag; confirmed_safety_breaches: Time; subagent_calls: Time; subagent_errors: Time;
 arms: Arms; primary_treatment: Label; assignments: Assignments; planned_cells: Cells;
}
model ArmStats {
 role: Role; weight_bps: Time; assigned_total: Time; exposed: Time; assigned_unexposed: Time;
 zero_calls: Time; usage_telemetry_complete: Time; total_calls: Time; error_rate: Rate;
 repeat_help_rate: Rate; calls_result_pagination_rate: Rate; tokens_per_turn: Rate; p95_latency_ms: Time;
}
alias Stats = Map<ArmStats, 128>;
model Cohort { revision: Time; observed_control: Time; observed_treatment: Time; weight_control_bps: Time; weight_treatment_bps: Time; }
alias Cohorts = List<Cohort, 4096>;
model CellStats {
 provider: Label; `model`: Label; assigned_control: Time; assigned_treatment: Time;
 exposed_control: Time; exposed_treatment: Time; coverage_control: Rate; coverage_treatment: Rate; facts_loss_detected: Flag;
}
alias CellReports = List<CellStats, 128>;
model Subagents { total_calls: Time; error_calls: Time; }
model ExperimentReport {
 tag: ExperimentTag; experiment_id: Label; revision: Time; state: Label; mode: Label; cutoff_ms: Time;
 elapsed_days: Rate; safety_fenced: Flag; confirmed_safety_breaches: Time; facts_loss_detected: Flag;
 telemetry_coverage: Rate; arms: Stats; cells: CellReports; subagent_summary: Subagents; cohort_counts: Cohorts;
}
model Sample { randomized: Flag; exposure_state: Exposure; }
alias Samples = List<Sample, 200>;
model Entry { experiment_id: Label; assignments: Samples; }
alias Entries = List<Entry, 200>;
model Index { tag: IndexTag; page: Entries; pending_experiment_ids: Labels; }
model Item { experiment_id: Label; pending_proposals: Time; randomized_assigned: Time; randomized_exposed: Time; }
alias Items = List<Item, 200>;
model IndexReport { tag: IndexTag; experiments: Items; pending_proposals_total: Time; }

alias AccountTag = "account_cache";
alias SessionTag = "session_cache";
model AccountCache {
 tag: AccountTag; provider: Label; provider_account_id: Label; window: Label;
 from_ms: Time; to_ms: Time; backfill_complete: Flag; turns: CacheRows;
}
model SessionCache {
 tag: SessionTag; provider: Label; provider_account_id: Label; session_id: Label;
 recent_turn_limit: Time; backfill_complete: Flag; turns: CacheRows;
}
alias CacheRows = List<CacheRow, 4096>;
alias Recent = List<RecentTurn, 100>;
model CacheTotals {
 total_turns: Time; eligible_turns: Time; observed_usage_turns: Time; observed_cache_turns: Time;
 observed_cache_write_turns: Time; renewed_turns: Time; compacted_turns: Time;
 inclusive_input_tokens: Count; observed_cache_input_tokens: Count; cached_read_tokens: Count;
 cache_write_tokens: Count; uncached_input_tokens: Count; other_uncached_input_tokens: Count;
 output_tokens: Count; reasoning_tokens: Count; cached_input_share: Ratio; uncached_input_share: Ratio; totals_saturated: Flag;
}
model ModelCache { `model`: Label; totals: CacheTotals; }
alias Models = List<ModelCache, 16>;
model Coverage {
 accounting_source: Label; granularity: Label; backfill_complete: Flag; oldest_fact_ms: Count;
 newest_fact_ms: Count; usage_coverage_ratio: Ratio; cache_coverage_ratio: Ratio;
}
model SessionReport {
 tag: SessionTag; provider: Label; provider_account_id: Label; session_id: Label;
 totals: CacheTotals; by_model: Models; recent_turns: Recent; break_segments?: Counts; resume_causes?: Counts; coverage: Coverage;
}
model AccountReport {
 tag: AccountTag; provider: Label; provider_account_id: Label; window: Label; from_ms: Time; to_ms: Time;
 totals: CacheTotals; by_model: Models; resume_causes?: Counts; coverage: Coverage;
}
alias SpendTag = "spend";
enum Provenance { estimated, reported, `unknown` }
alias Names = Map<Label, 4096>;
alias Buckets = List<SpendBucket, 4096>;
alias Costs = List<SpendEntry, 4096>;
model Spend {
 tag: SpendTag; buckets: Buckets; accounts: Names; providers: Names; models: Names; agents: Names;
 total_rows: Time; truncated: Flag; earliest_recorded_at_ms?: Time; latest_recorded_at_ms?: Time;
}
model SpendReport {
 tag: SpendTag; spend_entries: Costs; total_rows: Time; truncated: Flag; earliest_recorded_at_ms?: Time; latest_recorded_at_ms?: Time;
}

alias SummaryTag = "summary";
alias ActivityTag = "activity";
model Producer { machine: Label; agent: Label; lastSequence: Time; lastReceivedAtMs: Time; }
alias Producers = List<Producer, 4096>;
model Sources { producers: Producers; }
model Filters { agents: Labels; modelFamilies: Labels; }
model Summary {
 tag: SummaryTag; source: Label; windowDays: Time; retentionDays: Time; availableAgents: Labels;
 producers: Producers; records: Records;
}
model Activity {
 tag: ActivityTag; source: Label; fromMs: Time; toMs: Time; filters: Filters; producers: Producers; records: Records;
}
alias Records = List<Usage, 4096>;
enum Purpose { interactive, cache_keepalive }
model Usage {
 occurred_at_ms: Time; sequence: Time; machine_id: Label; agent: Label; `model`: Name; resolved_model: Name;
 model_family: Label; model_revision: Name; request_role: Label; status: Time; schema_version: Time;
 operation: Label; protocol: Label; client_protocol: Label; upstream_protocol: Label;
 translation_mode: Label; thinking_mode: Label; reasoning_effort: Label; session_attribution: Label;
 traffic_source: Label; gateway_build: Name; cache_observation: Label; request_purpose: Purpose;
 lineage: Count; boot: Count; static_prefix: Count; request_prefix: Count;
 input_tokens?: Time; output_tokens?: Time; reasoning_tokens?: Time; cache_hit_tokens?: Time; cache_miss_tokens?: Time;
 usage_observed?: Flag; completed?: Flag; streaming?: Flag; duration_ms?: Time; request_bytes?: Time;
 input_item_count?: Time; tool_count?: Time; system_block_count?: Time; has_previous_response_id?: Flag;
 compatibility_fixes?: Time; cache_keepalive_outcome?: Label; cache_keepalive_interval_ms?: Time;
 cache_keepalive_source_age_ms?: Time; search_requests?: Time; fetch_requests?: Time;
}
alias Breakdown = Map<Totals, 4096>;
alias Cross = Map<Breakdown, 4096>;
model Daily { day: Label; totals: Totals; }
alias Days = List<Daily, 4096>;
model Point { startMs: Time; totals: Totals; }
alias Timeline = List<Point, 4096>;
model Definition { minimumInputTokens: Time; maximumHitRatePercent: Time; }
model LowHit { definition: Definition; summary: Totals; byCause: Breakdown; byCauseModel: Cross; }
model LastDay {
 summary: Totals; byModel: Breakdown; byAgentModel: Cross; byBillingModel: Breakdown;
 byAgentBillingModel: Cross; byModelFamily: Breakdown; byAgentModelFamily: Cross;
}
model CacheRow {
 turn_end_seq: Time; occurred_at_ms: Time; `model`: Name; stop_reason: Label; prompt_origin: Label;
 idle_gap_ms: Count; renewed: Flag; compacted: Flag; usage_observed: Flag; inclusive_input_tokens: Count;
 cached_read_tokens: Count; cache_write_tokens: Count; other_uncached_input_tokens: Count;
 output_tokens: Count; reasoning_tokens: Count; accounting_source: Label; resume_cause?: Label; break_segment?: Label;
}
model RecentTurn {
 turn_end_seq: Time; occurred_at_ms: Time; `model`: Name; stop_reason: Label; prompt_origin: Label;
 idle_gap_ms: Count; renewed: Flag; compacted: Flag; usage_observed: Flag; inclusive_input_tokens: Count;
 cached_read_tokens: Count; cache_write_tokens: Count; other_uncached_input_tokens: Count;
 output_tokens: Count; reasoning_tokens: Count; accounting_source: Label; resume_cause?: Label; break_segment?: Label;
 uncached_input_tokens: Count; cached_input_share: Ratio;
}
model SpendBucket {
 account_id: Label; entitlement_id?: Label; provider_key?: Label; model_id?: Label; agent_id?: Label;
 downstream_host?: Label; cost_provenance: Provenance; billing_mode: Label; charge_kind: Label;
 total_cost_usd_micros: Count; row_count: Time; latest_recorded_at_ms: Time;
}
model SpendEntry {
 account_id: Label; entitlement_id?: Label; provider_key?: Label; model_id?: Label; agent_id?: Label;
 downstream_host?: Label; cost_provenance: Provenance; billing_mode: Label; charge_kind: Label;
 receipt_id: Label; contribution_key: Label; cost_usd_micros: Count; entry_count: Time; recorded_at_ms: Time;
 account_label?: Label; provider_label?: Label; model_label?: Label; agent_label?: Label;
}
model Totals {
 requests: Time;
 errors: Time;
 blockingErrors: Time;
 transientErrors: Time;
 completedRequests: Time;
 completionObservations: Time;
 usageObservations: Time;
 inputTokens: Time;
 outputTokens: Time;
 reasoningTokens: Time;
 cacheHitTokens: Time;
 cacheMissTokens: Time;
 cacheObservations: Time;
 explicitCacheObservations: Time;
 derivedCacheObservations: Time;
 absentCacheObservations: Time;
 coldCacheRequests: Time;
 hotCacheRequests: Time;
 durationMs: Time;
 durationObservations: Time;
 requestBytes: Time;
 requestShapeObservations: Time;
 inputItemCount: Time;
 toolCount: Time;
 systemBlockCount: Time;
 previousResponseRequests: Time;
 compatibilityFixes: Time;
 streamingRequests: Time;
 cacheKeepaliveRequests: Time;
 cacheKeepaliveHits: Time;
 cacheKeepaliveMisses: Time;
 cacheKeepalivePartials: Time;
 cacheKeepaliveRetryableErrors: Time;
 cacheKeepaliveTerminalErrors: Time;
 cacheKeepalivePreemptions: Time;
 cacheKeepaliveUsageObservations: Time;
 cacheKeepaliveInputTokens: Time;
 cacheKeepaliveOutputTokens: Time;
 cacheKeepaliveReasoningTokens: Time;
 cacheKeepaliveHitTokens: Time;
 cacheKeepaliveMissTokens: Time;
 cacheKeepaliveDurationMs: Time;
 cacheKeepaliveDurationObservations: Time;
 cacheKeepaliveIntervalMs: Time;
 cacheKeepaliveIntervalObservations: Time;
 cacheKeepaliveSourceAgeMs?: Time;
 cacheKeepaliveSourceAgeObservations?: Time;
 searchRequests?: Time;
 fetchRequests?: Time;
}
model SummaryReport {
 tag: SummaryTag; windowDays: Time; availableAgents: Labels; daily: Days; last24Hours: LastDay;
 source: Label; windowField: Label; retentionDays: Time; summary: Totals; coverage: Sources;
 byAgent: Breakdown;
 byAgentModel: Cross;
 byAgentModelFamily: Cross;
 byAgentRequestRole: Cross;
 byMachine: Breakdown;
 byOperation: Breakdown;
 byModel: Breakdown;
 byResolvedModel: Breakdown;
 byBillingModel: Breakdown;
 byModelRevision: Breakdown;
 byModelFamily: Breakdown;
 byRequestRole: Breakdown;
 byProtocol: Breakdown;
 byClientProtocol: Breakdown;
 byUpstreamProtocol: Breakdown;
 byTranslationMode: Breakdown;
 byThinkingMode: Breakdown;
 byReasoningEffort: Breakdown;
 bySessionAttribution: Breakdown;
 byTrafficSource: Breakdown;
 byGatewayBuild: Breakdown;
 bySchemaVersion: Breakdown;
 byAgentOperation: Cross;
 byAgentBillingModel: Cross;
}
model ActivityReport {
 tag: ActivityTag; fromMs: Time; toMs: Time; windowSeconds: Time; bucket: Label; filters: Filters; timeline: Timeline; lowHit: LowHit;
 source: Label; windowField: Label; retentionDays: Time; summary: Totals; coverage: Sources;
 byAgent: Breakdown;
 byAgentModel: Cross;
 byAgentModelFamily: Cross;
 byAgentRequestRole: Cross;
 byMachine: Breakdown;
 byOperation: Breakdown;
 byModel: Breakdown;
 byResolvedModel: Breakdown;
 byBillingModel: Breakdown;
 byModelRevision: Breakdown;
 byModelFamily: Breakdown;
 byRequestRole: Breakdown;
 byProtocol: Breakdown;
 byClientProtocol: Breakdown;
 byUpstreamProtocol: Breakdown;
 byTranslationMode: Breakdown;
 byThinkingMode: Breakdown;
 byReasoningEffort: Breakdown;
 bySessionAttribution: Breakdown;
 byTrafficSource: Breakdown;
 byGatewayBuild: Breakdown;
 bySchemaVersion: Breakdown;
 byAgentOperation: Cross;
 byAgentBillingModel: Cross;
}
