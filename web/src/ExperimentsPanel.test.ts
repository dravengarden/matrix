import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { test } from "bun:test";
import { assert } from "../../tools/test-assert.ts";
import { ExperimentsPanelView } from "./ExperimentsPanel.tsx";
import type {
  ExperimentDetailResponse,
  ExperimentMetricsReport,
  ExperimentsListResponse,
} from "./experimentsApi.ts";

const sampleSpec = {
  schema: 1,
  id: "cowboy-mcp-v2-compact",
  name: "Matrix MCP v2 Compact",
  description: "Reduce repeat help and pagination",
  layer: "cowboy_mcp" as const,
  seed: "seed-1",
  allocation_mode: "fixed",
  targeting: {
    providers: ["codex", "claude-code"],
    models: [],
    provider_accounts: [],
    machines: [],
    workspace_ids: [],
    folder_ids: [],
    origins: [],
    exclude_system_sessions: true,
    fork_policy: "baseline_unassigned",
    continuation_policy: "baseline_unassigned",
  },
  preregistration: {
    primary_metric: "mcp_calls_per_session",
    primary_direction: "lower_is_better",
    min_relative_gain: 0.1,
    planned_cells: [
      { provider: "codex", model: "*" },
      { provider: "claude-code", model: "*" },
    ],
    horizon_days: 7,
    min_sessions_per_arm: 25,
    min_sessions_per_cell_arm: 10,
    non_inferiority_margin: 0.05,
    monitoring_mode: "fixed_horizon",
  },
  arms: [
    {
      id: "control",
      role: "control" as const,
      weight_bps: 5000,
      overrides: { cowboy_mcp: { profile: "v1_current" } },
    },
    {
      id: "v2_compact",
      role: "treatment" as const,
      weight_bps: 5000,
      overrides: { cowboy_mcp: { profile: "v2_compact" } },
    },
  ],
  guardrails: {
    rolling_window_minutes: 60,
    min_distinct_sessions_per_arm: 5,
    min_calls_per_arm: 30,
    max_discovery_failure_rate: 0.02,
    max_error_rate_delta_pp: 15,
    max_p95_latency_ratio: 3,
    min_p95_latency_abs_delta_ms: 1500,
    persistence_windows: 2,
  },
};

const sampleExperiment = {
  id: "cowboy-mcp-v2-compact",
  owner_user_id: "owner-1",
  name: "Matrix MCP v2 Compact",
  description: "Reduce repeat help and pagination",
  layer: "cowboy_mcp" as const,
  state: "running" as const,
  revision: 2,
  spec_sha256: "deadbeef0123456789abcdef",
  spec_json: JSON.stringify(sampleSpec),
  safety_fenced: false,
  fenced_capability_json: null,
  winner_arm: null,
  halt_reason: null,
  created_at_ms: 1000,
  started_at_ms: 2000,
  updated_at_ms: 3000,
  concluded_at_ms: null,
};

const sampleList: ExperimentsListResponse = {
  experiments: [
    {
      experiment: sampleExperiment,
      spec: sampleSpec,
      pending_proposals: 1,
      randomized_assigned: 54,
      randomized_exposed: 48,
    },
  ],
  next_cursor: null,
  pending_proposals_total: 1,
  policy: {
    enabled: true,
    ai_control_policy: "draft_and_pause",
    max_active_experiments: 8,
    hard_min_sessions_per_arm: 20,
    hard_min_days: 3,
    hard_srm_alpha: 0.001,
  },
};

const sampleDetail: ExperimentDetailResponse = {
  experiment: sampleExperiment,
  spec: sampleSpec,
  proposals: [
    {
      proposal_id: "prop-1",
      experiment_id: sampleExperiment.id,
      owner_user_id: "owner-1",
      expected_revision: 2,
      spec_sha256: sampleExperiment.spec_sha256,
      transition_action: "conclude",
      payload_json: "{}",
      proposer_kind: "agent_mcp",
      proposer_session_id: "sess-proposer",
      origin_principal_json: "{}",
      state: "pending",
      approver_kind: null,
      operation_id: null,
      receipt_json: null,
      created_at_ms: 3500,
      resolved_at_ms: null,
    },
  ],
  audit_log: [],
  decision_snapshots: [],
};

const sampleMetrics: ExperimentMetricsReport = {
  experiment_id: sampleExperiment.id,
  revision: 2,
  state: "running",
  mode: "exploratory",
  analysis_version: "decision_rule_insitu_v1",
  cutoff_ms: 4000,
  elapsed_days: 4.5,
  safety_fenced: false,
  confirmed_safety_breaches: 0,
  telemetry_coverage: 0.985,
  facts_loss_detected: false,
  decision: {
    decision: "go",
    reasons: ["all_planned_cells_go"],
    srm: { min_p_value: 0.7123, threshold: 0.001, detected: false, failed_revisions: [] },
    cell_verdicts: { "codex::*": "go" },
  },
  arms: {
    control: {
      role: "control",
      weight_bps: 5000,
      assigned_total: 27,
      exposed: 24,
      total_calls: 190,
      error_rate: 0.14,
      repeat_help_rate: 0.58,
      calls_result_pagination_rate: 0.29,
      tokens_per_turn: 4200,
      p95_latency_ms: 320,
    },
    v2_compact: {
      role: "treatment",
      weight_bps: 5000,
      assigned_total: 27,
      exposed: 24,
      total_calls: 120,
      error_rate: 0.07,
      repeat_help_rate: 0.18,
      calls_result_pagination_rate: 0.11,
      tokens_per_turn: 3100,
      p95_latency_ms: 210,
    },
  },
  cells: [],
  subagent_summary: {
    total_calls: 18,
    error_calls: 1,
  },
  guardrail: {
    powered: true,
    tripped: false,
    reasons: [],
  },
};

test("ExperimentsPanelView renders empty state with CLI/MCP instructions", () => {
  const html = renderToStaticMarkup(
    createElement(ExperimentsPanelView, {
      data: { ...sampleList, experiments: [], pending_proposals_total: 0 },
      selectedId: null,
      detail: null,
      metrics: null,
      metricsLoading: false,
      providerFilter: null,
      loading: false,
      error: null,
      onSelect: () => {},
      onProviderFilterChange: () => {},
      onRefresh: () => {},
    }),
  );
  assert(html.includes("data-experiments-empty"));
  assert(html.includes("matrix experiments apply spec.toml"));
  assert(html.includes("control.experiments.create"));
});

test("ExperimentsPanelView renders read-only telemetry, pending proposal banner, and exploratory warning", () => {
  const html = renderToStaticMarkup(
    createElement(ExperimentsPanelView, {
      data: sampleList,
      selectedId: sampleExperiment.id,
      detail: sampleDetail,
      metrics: sampleMetrics,
      metricsLoading: false,
      providerFilter: "codex",
      loading: false,
      error: null,
      onSelect: () => {},
      onProviderFilterChange: () => {},
      onRefresh: () => {},
    }),
  );
  assert(html.includes("Matrix MCP v2 Compact"));
  assert(html.includes("data-experiment-pending-proposal=\"prop-1\""));
  assert(html.includes("Approve"));
  assert(html.includes("Reject"));
  assert(html.includes("Safety Fence"));
  assert(html.includes("Verdict: Go"));
  assert(html.includes("decision_rule_insitu_v1"));
  assert(html.includes("Exploratory — Non-Promotional"));
  assert(html.includes("deadbeef01234567"));
});
