import { test } from "bun:test";
import { assert, assertEquals, assertAlmostEquals } from "../../../tools/test-assert.ts";
import { decodeAnswer, decodeCommand, Refusal, type T_Answer } from "../contract.generated.ts";
import { view } from "../rules.ts";
import worker from "../worker.ts";

function report(fact: unknown, nowMs = 0): T_Answer {
  const command = decodeCommand({ facts: [fact], nowMs });
  assert(!(command instanceof Refusal));
  const answer = view(command);
  assert(!(answer instanceof Refusal));
  return answer;
}

const base = {
  tag: "experiment",
  experiment_id: "trial",
  revision: 2,
  state: "running",
  mode: "preregistered",
  started_at_ms: 100,
  cutoff_ms: 43200100,
  provider_filter: null,
  facts_loss_detected: false,
  safety_fenced: false,
  confirmed_safety_breaches: 0,
  subagent_calls: 2,
  subagent_errors: 1,
  arms: [
    { id: "a", weight_bps: 5000, role: "control" },
    { id: "b", weight_bps: 5000, role: "treatment" },
  ],
  primary_treatment: "b",
  planned_cells: [{ provider: "*", model: "m" }],
};
const a = {
  arm_id: "a",
  randomized: true,
  exposure_state: "exposed",
  experiment_revision: 2,
  assignment_prob_bps: 4500,
  provider: "p",
};
const calls = {
  total_calls: 3,
  error_calls: 1,
  repeat_help_calls: 1,
  help_calls: 2,
  calls_result_calls: 1,
  paginated_calls: 1,
  durations_ms: [2, 50, 1],
  observed_model: "m",
};
// experiments/tests.rs, atomic_enrollment_lineage_matrix_and_fk_account_deletion.
// Inherited assignments are visible on the list but never count as randomized.
test("assignment sources, pending proposals and exposure are counted independently", () => {
  const r = report({
    tag: "index",
    page: [
      {
        experiment_id: "x",
        assignments: [
          { randomized: true, exposure_state: "assigned_pending" },
          { randomized: false, exposure_state: "exposed" },
        ],
      },
    ],
    pending_experiment_ids: ["x", "x", "y"],
  });
  assertEquals(r, {
    tag: "index",
    pending_proposals_total: 3,
    experiments: [
      { experiment_id: "x", randomized_assigned: 1, randomized_exposed: 0, pending_proposals: 2 },
    ],
  });
});
test("session-weighted arm and cell coverage use different exposure fallbacks", () => {
  const r = report({
    ...base,
    assignments: [
      { ...a, calls, turns: { total_tokens: 5, usage_observed_turns: 2, observed_model: null } },
      a,
      { ...a, arm_id: "b", experiment_revision: 1, assignment_prob_bps: null },
      { ...a, randomized: false },
      { ...a, arm_id: null },
    ],
  });
  assert(r.tag === "experiment");
  assertEquals(r.arms["a"], {
    role: "control",
    weight_bps: 5000,
    assigned_total: 2,
    exposed: 2,
    assigned_unexposed: 0,
    zero_calls: 1,
    usage_telemetry_complete: 1,
    total_calls: 3,
    error_rate: 1 / 3,
    repeat_help_rate: 0.5,
    calls_result_pagination_rate: 1,
    tokens_per_turn: 2.5,
    p95_latency_ms: 50,
  });
  assertEquals(r.arms["b"]?.p95_latency_ms, 0);
  assertEquals(r.elapsed_days, 0.5);
  assertEquals(r.telemetry_coverage, 2 / 3);
  assertEquals(
    r.cohort_counts.map((x) => [x.revision, x.weight_control_bps, x.observed_treatment]),
    [
      [1, 5000, 1],
      [2, 4500, 0],
    ],
  );
  assertEquals(r.cells[0]?.coverage_control, 1);
  assertEquals(r.cells[0]?.assigned_control, 1);
  assertEquals(r.subagent_summary, { total_calls: 2, error_calls: 1 });
  assert(!("decision" in r || "guardrail" in r));
});
test("filter forces exploratory display and turn model overrides call model", () => {
  const r = report({
    ...base,
    provider_filter: "p",
    assignments: [
      {
        ...a,
        calls,
        turns: { total_tokens: 1, usage_observed_turns: 1, observed_model: "different" },
      },
      { ...a, provider: "excluded" },
    ],
  });
  assert(r.tag === "experiment");
  assertEquals(r.mode, "exploratory");
  assertEquals(r.cells[0]?.assigned_control, 0);
  assertEquals(r.arms["a"]?.assigned_total, 1);
});

const row = {
  turn_end_seq: 1,
  occurred_at_ms: 1,
  model: null,
  stop_reason: "end_turn",
  prompt_origin: "user",
  idle_gap_ms: null,
  renewed: false,
  compacted: false,
  usage_observed: true,
  inclusive_input_tokens: 1000,
  cached_read_tokens: null,
  cache_write_tokens: 400,
  other_uncached_input_tokens: null,
  output_tokens: 100,
  reasoning_tokens: null,
  accounting_source: "turn_end",
};
const session = {
  tag: "session_cache",
  session_id: "s",
  provider: "p",
  provider_account_id: "a",
  backfill_complete: true,
  recent_turn_limit: 1,
};
test("sqlite_independent_cache_write_and_large_token_sums_never_overflow", () => {
  const r = report({ ...session, turns: [row] });
  assert(r.tag === "session_cache");
  assertEquals(r.totals.observed_cache_turns, 0);
  assertEquals(r.totals.observed_cache_write_turns, 1);
  assertEquals(r.totals.cache_write_tokens, 400);
  assertEquals(r.totals.other_uncached_input_tokens, null);
  assertEquals(r.totals.totals_saturated, false);
  const n = Number.MAX_SAFE_INTEGER - 1000;
  const large = report({
    ...session,
    turns: Array.from({ length: 1030 }, (_, i) => ({
      ...row,
      turn_end_seq: i + 1,
      inclusive_input_tokens: n,
      cached_read_tokens: Math.floor(n / 2),
      cache_write_tokens: null,
      output_tokens: 1000,
    })),
  });
  assert(large.tag === "session_cache");
  assertEquals(large.totals.total_turns, 1030);
  assert(large.totals.totals_saturated);
  assertEquals(large.totals.inclusive_input_tokens, Number.MAX_SAFE_INTEGER);
  assertAlmostEquals(large.totals.cached_input_share ?? 0, 0.5, 1e-9);
});
test("sqlite_break_segments_include_prior_outside_recent_limit", () => {
  const r = report({
    ...session,
    turns: [
      {
        ...row,
        turn_end_seq: 2,
        break_segment: "tools",
        resume_cause: "restart",
        cached_read_tokens: 200,
        other_uncached_input_tokens: 400,
      },
      row,
    ],
  });
  assert(r.tag === "session_cache");
  assertEquals(r.recent_turns.length, 1);
  assertEquals(r.recent_turns[0]?.uncached_input_tokens, 800);
  assertEquals(r.totals.other_uncached_input_tokens, null);
  assertEquals(r.break_segments, { tools: 1 });
  assertEquals(r.resume_causes, { restart: 1 });
  assertEquals(r.coverage.cache_coverage_ratio, 0.5);
  assertEquals(r.by_model[0]?.model, "unknown");
});
test("account window, coverage denominator and disjoint breakdown", () => {
  const r = report({
    tag: "account_cache",
    provider: "p",
    provider_account_id: "a",
    window: "custom",
    from_ms: 1,
    to_ms: 2,
    backfill_complete: false,
    turns: [
      { ...row, occurred_at_ms: 0 },
      { ...row, cached_read_tokens: 500, other_uncached_input_tokens: 100 },
      {
        ...row,
        occurred_at_ms: 2,
        usage_observed: false,
        stop_reason: "error",
        inclusive_input_tokens: null,
        cache_write_tokens: null,
      },
    ],
  });
  assert(r.tag === "account_cache");
  assertEquals(r.totals.other_uncached_input_tokens, 100);
  assertEquals(r.totals.total_turns, 2);
  assertEquals(r.totals.eligible_turns, 1);
  assertEquals(r.coverage.usage_coverage_ratio, 1);
  assertEquals(r.coverage.oldest_fact_ms, 1);
  assert(!("recent_turns" in r || "resume_causes" in r));
});

const event = {
  occurred_at_ms: 0,
  sequence: 1,
  machine_id: "machine",
  agent: "agent",
  model: "model",
  resolved_model: "billing",
  model_family: "family",
  model_revision: null,
  request_role: "main",
  status: 200,
  schema_version: 4,
  operation: "generate",
  protocol: "v1",
  client_protocol: "v1",
  upstream_protocol: "v1",
  translation_mode: "native",
  thinking_mode: "off",
  reasoning_effort: "low",
  session_attribution: "explicit",
  traffic_source: "user",
  gateway_build: null,
  cache_observation: "explicit",
  request_purpose: "interactive",
  lineage: 1,
  boot: 2,
  static_prefix: 3,
  request_prefix: 4,
  input_tokens: 8000,
  cache_hit_tokens: 7200,
  cache_miss_tokens: 800,
};
const activity = {
  tag: "activity",
  source: "fixture",
  fromMs: 0,
  toMs: 86400000,
  filters: { agents: [], modelFamilies: [] },
  producers: [],
};
test("provider_status_impact_separates_blockers_from_retryable_attempts", () => {
  const records = [400, 401, 402, 403, 404, 422, 408, 425, 429, 499, 500, 502, 503].map(
    (status) => ({ ...event, status }),
  );
  const r = report({ ...activity, records });
  assert(r.tag === "activity");
  assertEquals(r.summary.errors, 13);
  assertEquals(r.summary.blockingErrors, 6);
  assertEquals(r.summary.transientErrors, 7);
  assertEquals(r.summary.hotCacheRequests, 13);
  assertEquals(r.byAgentBillingModel["agent"]?.["billing"], r.summary);
  assertEquals(r.timeline, [{ startMs: 0, totals: r.summary }]);
});
test("low hit uses six hours of earlier lineage across families, with exact thresholds", () => {
  const miss = {
    ...event,
    occurred_at_ms: 21600000,
    cache_hit_tokens: 799,
    cache_miss_tokens: 7201,
  };
  const r = report({
    ...activity,
    fromMs: 21600000,
    filters: { agents: [], modelFamilies: ["family"] },
    records: [
      miss,
      { ...event, model_family: "old" },
      { ...miss, sequence: 2, cache_hit_tokens: 800, cache_miss_tokens: 7200 },
      { ...miss, lineage: 2 },
    ],
  });
  assert(r.tag === "activity");
  assertEquals(r.summary.requests, 3);
  assertEquals(r.lowHit.summary.requests, 2);
  assertEquals(r.lowHit.byCause["probable_cache_eviction"]?.requests, 1);
  assertEquals(r.lowHit.byCauseModel["first_session_observation"]?.["billing"]?.requests, 1);
  assertEquals(r.bucket, "hour");
});
test("summary uses UTC days, independent keepalive totals and a rolling last day", () => {
  const now = 1709164800000;
  const r = report(
    {
      tag: "summary",
      source: "fixture",
      windowDays: 3,
      retentionDays: 30,
      availableAgents: ["z", "a", "a"],
      producers: [],
      records: [
        { ...event, occurred_at_ms: now - 86400001, completed: false },
        {
          ...event,
          occurred_at_ms: now,
          request_purpose: "cache_keepalive",
          cache_keepalive_outcome: "hit",
          cache_keepalive_interval_ms: 200,
        },
      ],
    },
    now,
  );
  assert(r.tag === "summary");
  assertEquals(
    r.daily.map((d) => d.day),
    ["2024-02-27", "2024-02-29"],
  );
  assertEquals(r.availableAgents, ["a", "z"]);
  assertEquals(r.summary.completionObservations, 1);
  assertEquals(r.summary.completedRequests, 0);
  assertEquals(r.last24Hours.summary.requests, 0);
  assertEquals(r.last24Hours.summary.cacheKeepaliveHits, 1);
  assertEquals(r.last24Hours.summary.cacheKeepaliveIntervalMs, 200);
});
test("api_usage_projects_owner_scoped_passive_spend_preserving_zero_and_provenance", () => {
  const bucket = {
    account_id: "a",
    billing_mode: "external",
    charge_kind: "tool",
    latest_recorded_at_ms: 1,
    row_count: 1,
  };
  const r = report({
    tag: "spend",
    buckets: [
      { ...bucket, cost_provenance: "reported", total_cost_usd_micros: 0 },
      { ...bucket, account_id: "b", cost_provenance: "estimated", total_cost_usd_micros: 125000 },
      { ...bucket, account_id: "c", cost_provenance: "unknown", total_cost_usd_micros: 100 },
    ],
    accounts: { a: "First", b: "Second" },
    agents: {},
    providers: {},
    models: {},
    total_rows: 3,
    truncated: false,
  });
  assert(r.tag === "spend");
  assertEquals(
    r.spend_entries.map((e) => e.cost_usd_micros),
    [0, 125000, null],
  );
  assertEquals(r.spend_entries[0]?.account_label, "First");
  assertEquals(r.spend_entries[2]?.receipt_id, "agg:2");
  assert(!Object.hasOwn(r.spend_entries[2] ?? {}, "account_label"));
});
test("worker rejects unexpected fields, fractions in facts, mixed or missing snapshots", async () => {
  const fact = { ...session, turns: [row] };
  for (const facts of [
    [],
    [fact, fact],
    [{ ...fact, secret: "x" }],
    [{ ...fact, recent_turn_limit: 0.5 }],
    [{ ...fact, turns: [{ ...row, cached_input_share: 0.5 }] }],
  ]) {
    const result = await worker.fetch(
      new Request("https://example.invalid/view", {
        method: "POST",
        body: JSON.stringify({ nowMs: 1, facts }),
      }),
    );
    assertEquals(result.status, 422);
  }
  const result = await worker.fetch(
    new Request("https://example.invalid/view", {
      method: "POST",
      body: JSON.stringify({
        nowMs: 1,
        facts: [{ ...fact, turns: [{ ...row, cached_read_tokens: 250 }] }],
      }),
    }),
  );
  assertEquals(result.status, 200);
  const answer = decodeAnswer(await result.json());
  assert(!(answer instanceof Refusal) && answer.tag === "session_cache");
  assertEquals(answer.totals.cached_input_share, 0.25);
  assert(
    decodeAnswer({
      ...answer,
      totals: { ...answer.totals, cached_input_share: Infinity },
    }) instanceof Refusal,
  );
});

// storage_contract_tests.rs uses the two persisted events after Rust deduplicates a replay.
test("the usage summary and filtered activity agree on the two admitted rows", () => {
  const first = {
    ...event,
    input_tokens: 10,
    cache_hit_tokens: 7,
    cache_miss_tokens: 3,
    completed: true,
  };
  const records = [
    { ...first, search_requests: 2, fetch_requests: 1 },
    { ...first, sequence: 2, status: 401, completed: false },
  ];
  const r = report({
    tag: "summary",
    source: "fixture",
    windowDays: 1,
    retentionDays: 30,
    availableAgents: ["agent"],
    producers: [],
    records,
  });
  const filtered = report({
    ...activity,
    toMs: 60000,
    filters: { agents: ["agent"], modelFamilies: ["family"] },
    records,
  });
  assert(r.tag === "summary" && filtered.tag === "activity");
  assertEquals(filtered.summary, r.summary);
  assertEquals(filtered.source, "fixture");
  assertEquals(r.source, "fixture");
  assertEquals(Object.keys(r.summary).length, 49);
  assertEquals(r.summary.requests, 2);
  assertEquals(r.summary.errors, 1);
  assertEquals(r.summary.inputTokens, 20);
  assertEquals(r.summary.searchRequests, 2);
  assertEquals(r.summary.fetchRequests, 1);
  assertEquals(r.summary.cacheKeepaliveSourceAgeMs, 0);
  assertEquals(r.summary.cacheKeepaliveSourceAgeObservations, 0);
});

test("one admitted call across assignment sources, as in the enrollment lineage matrix", () => {
  const sample = {
    ...a,
    calls: {
      ...calls,
      total_calls: 1,
      durations_ms: [12],
      error_calls: 0,
      help_calls: 0,
      repeat_help_calls: 0,
      calls_result_calls: 0,
      paginated_calls: 0,
    },
  };
  const r = report({
    ...base,
    mode: "cumulative",
    assignments: [sample, { ...sample, randomized: false }],
  });
  assert(r.tag === "experiment");
  assertEquals(
    Object.values(r.arms).reduce((n, arm) => n + arm.total_calls, 0),
    1,
  );
});

test("invalid model keys, unsafe sums and oversized requests fail closed", async () => {
  for (const records of [
    [{ ...event, model: "__proto__" }],
    [{ ...event, input_tokens: Number.MAX_SAFE_INTEGER }, event],
  ]) {
    const command = decodeCommand({ nowMs: 0, facts: [{ ...activity, records }] });
    assert(!(command instanceof Refusal));
    assert(view(command) instanceof Refusal);
  }
  const response = await worker.fetch(
    new Request("https://example.invalid/view", { method: "POST", body: " ".repeat(1048577) }),
  );
  assertEquals(response.status, 413);
});
