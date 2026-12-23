import type {
  StoreHealth,
  ObservabilityOverview,
  ObservabilityWindow,
  RuntimeIncident,
  SloRow,
  UiAnomaly,
  UiAnomalyReport,
} from "../../api/observabilityApi";

export const OBSERVED_AT = 1_797_768_000_000;
const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const windowStart = (window: ObservabilityWindow) =>
  OBSERVED_AT - (window === "1h" ? HOUR : window === "24h" ? DAY : 7 * DAY);
const oldest = OBSERVED_AT - HOUR / 2;
const MIB = 1024 ** 2;

export function sloFixture(overrides: Partial<SloRow> = {}): SloRow {
  return {
    operation: "session.switch",
    milestone: "first_screen",
    platform: "web",
    surface: "desktop",
    engine: "blink",
    build: "cowboy-v1797768000",
    source: "memory",
    outcome: "completed",
    sample_count: 42,
    delivery_ratio: 0.97,
    coverage_status: "valid",
    budget_status: "pass",
    budget_id: "PERF-PROD-01",
    budget_target_ms: 100,
    budget_breach_ms: 150,
    p50_upper_ms: 50,
    p95_upper_ms: 100,
    p99_upper_ms: 150,
    trend: [
      [OBSERVED_AT - 4 * HOUR, 21, 75],
      [OBSERVED_AT - 2 * HOUR, 0, null],
      [OBSERVED_AT, 21, 100],
    ],
    ...overrides,
  };
}

export const warnRow = sloFixture({
  source: "replica",
  budget_status: "warn",
  p95_upper_ms: 125,
});
export const breachRow = sloFixture({
  operation: "main_thread_stall",
  milestone: "active",
  budget_id: "PERF-PROD-05",
  source: "unknown",
  budget_status: "breach",
  budget_target_ms: 500,
  budget_breach_ms: 500,
  p50_upper_ms: 200,
  p95_upper_ms: 750,
  p99_upper_ms: 1000,
  over_budget_samples: 3,
  trend: [
    [OBSERVED_AT - 4 * HOUR, 21, 500],
    [OBSERVED_AT - 2 * HOUR, 0, null],
    [OBSERVED_AT, 21, 750],
  ],
});
export const incompleteRow = sloFixture({
  operation: "transcript.scrollback",
  milestone: "end",
  source: "unknown",
  budget_status: "incomplete",
  coverage_status: "incomplete",
  delivery_ratio: 0.55,
  p50_upper_ms: null,
  p95_upper_ms: null,
  p99_upper_ms: null,
  trend: [[OBSERVED_AT, 42, null]],
});

export const anomalyFixture: UiAnomaly = {
  ts_ms: OBSERVED_AT - 1000,
  level: "warning",
  domain: "transcript",
  code: "transcript.viewport_restore.timeout",
  surface: "desktop",
  build: "cowboy-v1797768000",
  trace_id: "s:sess-fixture123",
  summary: "Viewport restore exceeded its deadline.",
};

export const secondAnomaly: UiAnomaly = {
  ts_ms: OBSERVED_AT - 2000,
  level: "error",
  domain: "network",
  code: "network.anomaly.reconnect",
  surface: "mobile",
  build: "cowboy-v1797768000",
  summary: "Connection retry timed out.",
};

export const incidentFixture: RuntimeIncident = {
  occurred_at_ms: OBSERVED_AT - 2500,
  classification: "worker_exit",
  severity: "critical",
  state: "active",
  summary: "Worker exited unexpectedly.",
  session_id: "sess-fixture123",
  trace_id: "s:sess-fixture123",
};

function storeFixture(overrides: Partial<StoreHealth> = {}): StoreHealth {
  return {
    available: true,
    bytes_used: 3 * MIB,
    segment_count: 4,
    policy: {
      schema: 1,
      retain_seconds: 30 * 86_400,
      rotate_seconds: 86_400,
      segment_bytes: MIB,
      max_bytes: 16 * MIB,
      forward_runtime: false,
    },
    oldest_record_ms: OBSERVED_AT - 8 * DAY,
    retention_limited: false,
    evictions: 2,
    expired_records: 17,
    maintained_ms: OBSERVED_AT - 60_000,
    health: {
      accepted: 120,
      refused: 3,
      dropped: 5,
      errors: 1,
      maintenance_runs: 6,
      maintenance_failures: 1,
    },
    ...overrides,
  };
}

export function overviewFixture(window: ObservabilityWindow = "24h"): ObservabilityOverview {
  const frontend = storeFixture();
  const {
    budget_id: _id,
    budget_target_ms: _target,
    budget_breach_ms: _breach,
    ...observed
  } = sloFixture({
    surface: "mobile",
    engine: "webkit",
    budget_status: "observed",
  });
  return {
    schema: "cowboy.observability.overview/v1",
    window,
    from_ms: windowStart(window),
    to_ms: OBSERVED_AT,
    pilot: { enabled: true, scope: "desktop-blink" },
    storage: {
      frontend_performance: frontend,
      ui_logs: {
        available: true,
        bytes_used: 8 * MIB,
        segment_count: 2,
        policy: {
          retain_seconds: 14 * 86_400,
          rotate_seconds: 86_400,
          segment_bytes: 8 * MIB,
          max_bytes: 512 * MIB,
        },
        oldest_record_ms: oldest,
        retention_limited: true,
        health: { accepted: 120, accepted_events: 780, refused: 3, dropped: 5, errors: 1 },
      },
      controller_logs: storeFixture({ bytes_used: 0, segment_count: 0, oldest_record_ms: null }),
      runtime: {
        db_bytes: 42 * MIB,
        daemon_rss_bytes: 160 * MIB,
        daemon_rss_peak_bytes: 190 * MIB,
        cgroup_memory_bytes: 250 * MIB,
        cgroup_memory_peak_bytes: null,
      },
    },
    coverage_status: "valid",
    local_query_complete: true,
    unobserved_page_tail: "unknown",
    slo_rows: [
      breachRow,
      warnRow,
      sloFixture(),
      sloFixture({
        build: "cowboy-v1797700000",
        sample_count: 10,
        budget_status: "insufficient_samples",
        p50_upper_ms: null,
        p95_upper_ms: null,
        p99_upper_ms: null,
        trend: [[OBSERVED_AT, 10, null]],
      }),
      observed,
    ],
    omitted_slo_rows: 0,
    anomaly_rollups: [
      {
        domain: "transcript",
        code: anomalyFixture.code,
        level: "warning",
        count: 4,
        latest_ms: anomalyFixture.ts_ms,
      },
      {
        domain: "network",
        code: secondAnomaly.code,
        level: "error",
        count: 3,
        latest_ms: secondAnomaly.ts_ms,
      },
      {
        domain: "richtext",
        code: "richtext.anomaly.caret",
        level: "warning",
        count: 1,
        latest_ms: OBSERVED_AT - 5000,
      },
      {
        domain: "draft",
        code: "draft.anomaly.persist",
        level: "error",
        count: 2,
        latest_ms: OBSERVED_AT - 5000,
      },
      {
        domain: "queue",
        code: "queue.anomaly.sync",
        level: "warning",
        count: 1,
        latest_ms: OBSERVED_AT - 5000,
      },
      {
        domain: "delivery",
        code: "delivery.anomaly.timeout",
        level: "error",
        count: 1,
        latest_ms: OBSERVED_AT - 5000,
      },
    ],
    omitted_anomaly_rollups: 0,
    ui_anomalies: {
      oldest_record_ms: oldest,
      retention_limited: true,
      truncated: false,
      issues: [],
    },
    runtime_incidents: [incidentFixture],
    truncated: false,
    issues: [],
  };
}

export function anomaliesFixture(window: ObservabilityWindow = "24h"): UiAnomalyReport {
  return {
    schema: "cowboy.observability.ui-anomalies/v1",
    window,
    from_ms: windowStart(window),
    to_ms: OBSERVED_AT,
    items: [anomalyFixture, secondAnomaly],
    oldest_record_ms: oldest,
    retention_limited: true,
    truncated: false,
    issues: [],
    omitted_items: 0,
  };
}
