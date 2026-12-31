import { apiFetch, apiFetchJson, apiFetchStatus } from "./api/httpClient";
import { expectHttpOk } from "./httpResponse";

export type ExperimentLayer =
  | "cowboy_mcp"
  | "matrix_mcp"
  | "prompt"
  | "cache_policy"
  | "mcp_plugin";

export type ExperimentState =
  | "draft"
  | "running"
  | "paused"
  | "halted_safety"
  | "concluded"
  | "archived";

export type ProposalAction =
  | "start"
  | "resume"
  | "set_weights"
  | "conclude"
  | "clear_safety_fence";

export type ProposalState =
  | "pending"
  | "approved"
  | "rejected"
  | "expired"
  | "committed";

export type AssignmentSource =
  | "randomized"
  | "debug_pin"
  | "ineligible"
  | "fork_inherited";

export type ExposureState =
  | "assigned_pending"
  | "exposed"
  | "assigned_unexposed"
  | "fenced";

export interface ExperimentArmSpec {
  id: string;
  role: "control" | "treatment";
  weight_bps: number;
  overrides: {
    cowboy_mcp?: { profile: string; features?: Record<string, boolean>; min_shim_version?: string | null };
    matrix_mcp?: { surface_id: string; attested_instance_id?: string | null };
    prompt?: { call_profile_id: string; guidance_digest: string };
    cache_policy?: { profile: string; shadow_only?: boolean };
    mcp_plugin?: { plugin_id: string; attested_instance_id: string; surface_id: string };
  };
}

export interface ExperimentSpec {
  schema: number;
  id: string;
  name: string;
  description: string;
  layer: ExperimentLayer;
  seed: string;
  allocation_mode: string;
  targeting: {
    providers: string[];
    models: string[];
    provider_accounts: string[];
    machines: string[];
    workspace_ids: string[];
    folder_ids: string[];
    origins: string[];
    exclude_system_sessions: boolean;
    fork_policy: string;
    continuation_policy: string;
  };
  preregistration: {
    primary_metric: string;
    primary_direction: string;
    min_relative_gain: number;
    planned_cells: Array<{ provider: string; model: string }>;
    horizon_days: number;
    min_sessions_per_arm: number;
    min_sessions_per_cell_arm: number;
    non_inferiority_margin: number;
    monitoring_mode: string;
  };
  arms: ExperimentArmSpec[];
  guardrails: {
    rolling_window_minutes: number;
    min_distinct_sessions_per_arm: number;
    min_calls_per_arm: number;
    max_discovery_failure_rate: number;
    max_error_rate_delta_pp: number;
    max_p95_latency_ratio: number;
    min_p95_latency_abs_delta_ms: number;
    persistence_windows: number;
  };
}

export interface ExperimentRecord {
  id: string;
  owner_user_id: string;
  name: string;
  description: string;
  layer: ExperimentLayer;
  state: ExperimentState;
  revision: number;
  spec_sha256: string;
  spec_json: string;
  safety_fenced: boolean;
  fenced_capability_json: string | null;
  winner_arm: string | null;
  halt_reason: string | null;
  created_at_ms: number;
  started_at_ms: number | null;
  updated_at_ms: number;
  concluded_at_ms: number | null;
}

export interface ExperimentListItem {
  experiment: ExperimentRecord;
  spec: ExperimentSpec | null;
  pending_proposals: number;
  randomized_assigned: number;
  randomized_exposed: number;
}

export interface ExperimentPolicyView {
  enabled: boolean;
  ai_control_policy: string;
  max_active_experiments: number;
  hard_min_sessions_per_arm: number;
  hard_min_days: number;
  hard_srm_alpha: number;
}

export interface ExperimentsListResponse {
  experiments: ExperimentListItem[];
  next_cursor: string | null;
  pending_proposals_total: number;
  policy: ExperimentPolicyView;
}

export interface ExperimentProposal {
  proposal_id: string;
  experiment_id: string;
  owner_user_id: string;
  expected_revision: number;
  spec_sha256: string;
  transition_action: ProposalAction;
  payload_json: string;
  proposer_kind: string;
  proposer_session_id: string | null;
  origin_principal_json: string;
  state: ProposalState;
  approver_kind: string | null;
  operation_id: string | null;
  receipt_json: string | null;
  created_at_ms: number;
  resolved_at_ms: number | null;
}

export interface ExperimentAuditEntry {
  id: number;
  experiment_id: string;
  actor_kind: string;
  actor_session_id: string | null;
  origin_principal_json: string;
  operation_id: string | null;
  before_revision: number | null;
  after_revision: number;
  action: string;
  change_summary_json: string;
  reason: string;
  ts_ms: number;
}

export interface ExperimentDetailResponse {
  experiment: ExperimentRecord;
  spec: ExperimentSpec | null;
  proposals: ExperimentProposal[];
  audit_log: ExperimentAuditEntry[];
  decision_snapshots: Array<{
    snapshot_id: string;
    experiment_revision: number;
    verdict: string;
    created_at_ms: number;
  }>;
}

export interface ExperimentArmMetrics {
  role?: string;
  weight_bps?: number;
  assigned_total?: number;
  exposed?: number;
  assigned_unexposed?: number;
  zero_calls?: number;
  usage_telemetry_complete?: number;
  total_calls?: number;
  error_rate?: number | null;
  repeat_help_rate?: number | null;
  calls_result_pagination_rate?: number | null;
  tokens_per_turn?: number | null;
  p95_latency_ms?: number | null;
}

export interface ExperimentMetricsReport {
  experiment_id: string;
  revision: number;
  state: ExperimentState;
  mode: "preregistered" | "exploratory";
  analysis_version: string;
  cutoff_ms: number;
  elapsed_days: number;
  safety_fenced: boolean;
  confirmed_safety_breaches: number;
  telemetry_coverage: number;
  facts_loss_detected: boolean;
  decision: {
    decision?: string;
    reasons?: string[];
    srm?: {
      min_p_value?: number | null;
      threshold?: number;
      detected?: boolean;
      failed_revisions?: number[];
    } | null;
    cell_verdicts?: Record<string, string>;
  };
  arms: Record<string, ExperimentArmMetrics>;
  cells: Array<Record<string, unknown>>;
  subagent_summary: {
    total_calls?: number;
    error_calls?: number;
  };
  guardrail: {
    powered: boolean;
    tripped: boolean;
    reasons: string[];
    summary?: Record<string, unknown>;
  };
}

export interface SessionExperimentAssignment {
  session_id: string;
  session_created_at_ms: number;
  experiment_id: string;
  experiment_revision: number;
  layer: ExperimentLayer;
  arm_id: string | null;
  assignment_prob_bps: number | null;
  assignment_source: AssignmentSource;
  exposure_state: ExposureState;
  ineligible_reason: string | null;
  resolved_target_json: string;
  assigned_at_ms: number;
}

export interface SessionExperimentsResponse {
  session_id: string;
  assignments: SessionExperimentAssignment[];
}

export function experimentsListUrl(params?: {
  state?: ExperimentState;
  layer?: ExperimentLayer;
}): string {
  const qs = new URLSearchParams();
  if (params?.state) qs.set("state", params.state);
  if (params?.layer) qs.set("layer", params.layer);
  const query = qs.toString();
  return query ? `/api/experiments?${query}` : "/api/experiments";
}

export function experimentDetailUrl(id: string, revision?: number): string {
  const base = `/api/experiments/${encodeURIComponent(id)}`;
  return revision === undefined ? base : `${base}?revision=${revision}`;
}

export function experimentMetricsUrl(
  id: string,
  options?: { mode?: "preregistered" | "exploratory"; provider?: string | null },
): string {
  const qs = new URLSearchParams();
  qs.set("mode", options?.mode ?? "preregistered");
  if (options?.provider) qs.set("provider", options.provider);
  return `/api/experiments/${encodeURIComponent(id)}/metrics?${qs.toString()}`;
}

export function sessionExperimentsUrl(sessionId: string): string {
  return `/api/sessions/${encodeURIComponent(sessionId)}/experiments`;
}

export async function fetchExperiments(
  signal?: AbortSignal,
): Promise<ExperimentsListResponse> {
  const response = await apiFetch(experimentsListUrl(), (signal ? { signal } : {}));
  await expectHttpOk(response, "Could not load experiments");
  return (await apiFetchJson(response)) as ExperimentsListResponse;
}

export async function fetchExperimentDetail(
  id: string,
  signal?: AbortSignal,
): Promise<ExperimentDetailResponse> {
  const response = await apiFetch(experimentDetailUrl(id), (signal ? { signal } : {}));
  await expectHttpOk(response, "Could not load experiment details");
  return (await apiFetchJson(response)) as ExperimentDetailResponse;
}

export async function fetchExperimentMetrics(
  id: string,
  options?: { mode?: "preregistered" | "exploratory"; provider?: string | null },
  signal?: AbortSignal,
): Promise<ExperimentMetricsReport> {
  const response = await apiFetch(experimentMetricsUrl(id, options), (signal ? { signal } : {}));
  await expectHttpOk(response, "Could not load experiment metrics");
  return (await apiFetchJson(response)) as ExperimentMetricsReport;
}

export async function fetchSessionExperiments(
  sessionId: string,
  signal?: AbortSignal,
): Promise<SessionExperimentsResponse> {
  const response = await apiFetch(sessionExperimentsUrl(sessionId), (signal ? { signal } : {}));
  await expectHttpOk(response, "Could not load session experiment assignments");
  return (await apiFetchJson(response)) as SessionExperimentsResponse;
}

export async function approveExperimentProposal(
  proposalId: string,
  reason = "Approved via Matrix Control Center",
): Promise<void> {
  const response = await apiFetchStatus(
    `/api/experiments/proposals/${encodeURIComponent(proposalId)}/approve`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        operation_id: `ui-approve-${proposalId}`,
        reason,
      }),
    },
  );
  await expectHttpOk(response, "Could not approve experiment proposal");
}

export async function rejectExperimentProposal(
  proposalId: string,
  reason = "Rejected via Matrix Control Center",
): Promise<void> {
  const response = await apiFetchStatus(
    `/api/experiments/proposals/${encodeURIComponent(proposalId)}/reject`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ reason }),
    },
  );
  await expectHttpOk(response, "Could not reject experiment proposal");
}

export async function pauseExperiment(
  experimentId: string,
  reason = "Paused via Matrix Control Center",
): Promise<void> {
  const response = await apiFetchStatus(
    `/api/experiments/${encodeURIComponent(experimentId)}/pause`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ reason }),
    },
  );
  await expectHttpOk(response, "Could not pause experiment");
}

export async function fenceExperiment(
  experimentId: string,
  reason = "Emergency safety fence activated via Matrix Control Center",
): Promise<void> {
  const response = await apiFetchStatus(
    `/api/experiments/${encodeURIComponent(experimentId)}/fence`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ reason }),
    },
  );
  await expectHttpOk(response, "Could not activate safety fence");
}

export interface ExperimentGroup {
  key: string;
  label: string;
  items: ExperimentListItem[];
}

export function groupExperimentsByStatus(
  items: ExperimentListItem[],
): ExperimentGroup[] {
  const running = items.filter((i) => i.experiment.state === "running");
  const halted = items.filter((i) => i.experiment.state === "halted_safety");
  const draftPending = items.filter(
    (i) => i.experiment.state === "draft" || i.pending_proposals > 0 && i.experiment.state !== "running" && i.experiment.state !== "halted_safety",
  );
  const draftIds = new Set(draftPending.map((i) => i.experiment.id));
  const other = items.filter(
    (i) =>
      i.experiment.state !== "running" &&
      i.experiment.state !== "halted_safety" &&
      !draftIds.has(i.experiment.id),
  );
  return [
    { key: "halted_safety", label: "Halted (Safety)", items: halted },
    { key: "running", label: "Running", items: running },
    { key: "draft_pending", label: "Draft & Pending Approval", items: draftPending },
    { key: "other", label: "Paused & Concluded", items: other },
  ].filter((group) => group.items.length > 0);
}

export function verdictBadgeMeta(
  verdict: string | undefined,
  safetyFenced: boolean,
): { label: string; color: "success" | "error" | "warning" | "info" | "default" } {
  if (safetyFenced || verdict === "halted_safety") {
    return { label: "Halted (Safety)", color: "error" };
  }
  switch (verdict) {
    case "go":
      return { label: "Go", color: "success" };
    case "no_go":
      return { label: "No-Go", color: "error" };
    case "redesign":
      return { label: "Redesign", color: "warning" };
    case "inconclusive":
      return { label: "Inconclusive", color: "default" };
    case "diagnostic":
    default:
      return { label: "Diagnostic", color: "info" };
  }
}

export function formatPercent(ratio: number | null | undefined, digits = 1): string {
  if (ratio === null || ratio === undefined || !Number.isFinite(ratio)) return "—";
  return `${(ratio * 100).toFixed(digits)}%`;
}

export function formatMetricNumber(value: number | null | undefined, digits = 2): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  return value.toFixed(digits);
}

export function formatArmOverrideSummary(arm: ExperimentArmSpec): string {
  const ov = arm.overrides;
  if (ov.cowboy_mcp) return `cowboy_mcp:${ov.cowboy_mcp.profile}`;
  if (ov.matrix_mcp) return `matrix_mcp:${ov.matrix_mcp.surface_id}`;
  if (ov.prompt) return `prompt:${ov.prompt.call_profile_id}`;
  if (ov.cache_policy) return `cache:${ov.cache_policy.profile}`;
  if (ov.mcp_plugin) return `${ov.mcp_plugin.plugin_id}:${ov.mcp_plugin.surface_id}`;
  return "baseline";
}

export function formatSessionAssignmentBadge(
  assignment: SessionExperimentAssignment,
): string {
  let target = "";
  try {
    const parsed = JSON.parse(assignment.resolved_target_json) as Record<string, unknown>;
    if (typeof parsed.cowboy_mcp_profile === "string") {
      target = parsed.cowboy_mcp_profile;
    } else if (typeof parsed.surface_id === "string") {
      target = parsed.surface_id;
    } else if (typeof parsed.profile === "string") {
      target = parsed.profile;
    }
  } catch {
    target = "";
  }
  const armPart = assignment.arm_id ?? "baseline";
  const targetPart = target ? ` (${target})` : "";
  const fencePart = assignment.exposure_state === "fenced" ? " · FENCED" : "";
  return `${assignment.experiment_id}: ${armPart}${targetPart} · ${assignment.assignment_source}${fencePart}`;
}
