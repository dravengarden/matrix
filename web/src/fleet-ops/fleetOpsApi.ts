// Read-only HTTP projection for GET /api/ci/fleet/state.
// Never performs mutations; strictly observes durable SQLite CI state.
import { apiFetch, apiFetchJson } from "../api/httpClient";

export type RiskTier = "Routine" | "High" | "Critical";

export type ChangeState =
  | "Draft"
  | "Submitted"
  | "Holding"
  | "Queued"
  | "Testing"
  | "Integrated"
  | "Blocked"
  | "Withdrawn";

export type JobKind = "gate_slice" | "nix_build" | "bisect" | (string & {});
export type JobWeight = "light" | "heavy" | (string & {});
export type JobState =
  | "queued"
  | "leased"
  | "succeeded"
  | "failed"
  | "cancelled_superseded"
  | (string & {});

export interface ChangeRecord {
  change_id: string;
  repo: string;
  target_branch: string;
  intent: string;
  current_revision: number;
  revision_oid: string;
  depends_on: string[];
  vasco_spec: string | null;
  risk_tier: RiskTier;
  approved: boolean;
  state: ChangeState;
  owner_session_id: string | null;
}

export interface CiJob {
  job_id: string;
  repo: string;
  candidate_oid: string;
  target_branch: string;
  kind: JobKind;
  required_arch: string;
  required_capabilities: string[];
  weight: JobWeight;
  priority: number;
  speculation_parent_job_id: string | null;
  state: JobState;
  worker_id: string | null;
  lease_expires_at_ms: number | null;
  reason_code: string | null;
}

export interface WorkerRegistration {
  worker_id: string;
  host_id: string;
  arch: string;
  capabilities: string[];
  max_nix_jobs: number;
  max_nix_cores: number;
  runtime_only: boolean;
}

export interface HeadroomPolicy {
  min_cpu_free_ratio: number;
  min_mem_available_gib: number;
  max_io_psi_avg10: number;
  max_concurrent_heavy_jobs: number;
}

export interface HostEntry {
  host_id: string;
  policy: HeadroomPolicy | null;
  runtime_only: boolean;
  max_nix_jobs: number;
  max_nix_cores: number;
}

export interface TrainBucket {
  repo: string;
  target_branch: string;
  state: JobState;
  count: number;
}

export interface FleetStateSnapshot {
  changes: ChangeRecord[];
  jobs: CiJob[];
  workers: WorkerRegistration[];
  hosts: HostEntry[];
  train: TrainBucket[];
  limit: number;
}

export type FleetSectionKey = "changes" | "jobs" | "workers" | "hosts" | "train";

export interface FleetTruncation {
  truncated: boolean;
  sections: FleetSectionKey[];
  limit: number;
}

export type FleetStateRead =
  | {
      status: "ready";
      data: FleetStateSnapshot;
      truncation: FleetTruncation;
      fetchedAtMs: number;
    }
  | { status: "forbidden" | "unavailable" }
  | { status: "error"; message: string };

type RawRecord = Record<string, unknown>;

const RISK_TIERS: readonly RiskTier[] = ["Routine", "High", "Critical"];
const CHANGE_STATES: readonly ChangeState[] = [
  "Draft",
  "Submitted",
  "Holding",
  "Queued",
  "Testing",
  "Integrated",
  "Blocked",
  "Withdrawn",
];

function isRecord(value: unknown): value is RawRecord {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function asString(value: unknown, fallback = ""): string {
  return typeof value === "string" ? value : fallback;
}

function asNullableString(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function asFiniteNumber(value: unknown, fallback = 0): number {
  return typeof value === "number" && Number.isFinite(value) ? value : fallback;
}

function asNullableNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function asBoolean(value: unknown, fallback = false): boolean {
  if (typeof value === "boolean") return value;
  if (value === 1 || value === "true") return true;
  if (value === 0 || value === "false") return false;
  return fallback;
}

function asStringArray(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return value.filter((item): item is string => typeof item === "string" && item.length > 0);
}

function normalizeRiskTier(value: unknown): RiskTier {
  if (typeof value === "string") {
    const match = RISK_TIERS.find((tier) => tier.toLowerCase() === value.toLowerCase());
    if (match) return match;
  }
  return "Routine";
}

function normalizeChangeState(value: unknown): ChangeState {
  if (typeof value === "string") {
    const match = CHANGE_STATES.find((state) => state.toLowerCase() === value.toLowerCase());
    if (match) return match;
  }
  return "Draft";
}

function normalizeSnakeToken(value: unknown, fallback: string): string {
  if (typeof value !== "string" || value.trim().length === 0) return fallback;
  return value
    .trim()
    .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .toLowerCase();
}

function normalizeChange(raw: unknown): ChangeRecord | null {
  if (!isRecord(raw)) return null;
  const changeId = asString(raw.change_id).trim();
  const repo = asString(raw.repo).trim();
  if (!changeId || !repo) return null;
  return {
    change_id: changeId,
    repo,
    target_branch: asString(raw.target_branch, "main"),
    intent: asString(raw.intent),
    current_revision: Math.max(0, Math.trunc(asFiniteNumber(raw.current_revision, 0))),
    revision_oid: asString(raw.revision_oid),
    depends_on: asStringArray(raw.depends_on),
    vasco_spec: asNullableString(raw.vasco_spec),
    risk_tier: normalizeRiskTier(raw.risk_tier),
    approved: asBoolean(raw.approved, false),
    state: normalizeChangeState(raw.state),
    owner_session_id: asNullableString(raw.owner_session_id),
  };
}

function normalizeJob(raw: unknown): CiJob | null {
  if (!isRecord(raw)) return null;
  const jobId = asString(raw.job_id).trim();
  const repo = asString(raw.repo).trim();
  if (!jobId || !repo) return null;
  return {
    job_id: jobId,
    repo,
    candidate_oid: asString(raw.candidate_oid),
    target_branch: asString(raw.target_branch, "main"),
    kind: normalizeSnakeToken(raw.kind, "gate_slice"),
    required_arch: asString(raw.required_arch),
    required_capabilities: asStringArray(raw.required_capabilities),
    weight: normalizeSnakeToken(raw.weight, "light"),
    priority: Math.trunc(asFiniteNumber(raw.priority, 0)),
    speculation_parent_job_id: asNullableString(raw.speculation_parent_job_id),
    state: normalizeSnakeToken(raw.state, "queued"),
    worker_id: asNullableString(raw.worker_id),
    lease_expires_at_ms: asNullableNumber(raw.lease_expires_at_ms),
    reason_code: asNullableString(raw.reason_code),
  };
}

function normalizeWorker(raw: unknown): WorkerRegistration | null {
  if (!isRecord(raw)) return null;
  const workerId = asString(raw.worker_id).trim();
  const hostId = asString(raw.host_id).trim();
  if (!workerId || !hostId) return null;
  return {
    worker_id: workerId,
    host_id: hostId,
    arch: asString(raw.arch),
    capabilities: asStringArray(raw.capabilities),
    max_nix_jobs: Math.max(0, Math.trunc(asFiniteNumber(raw.max_nix_jobs, 0))),
    max_nix_cores: Math.max(0, Math.trunc(asFiniteNumber(raw.max_nix_cores, 0))),
    runtime_only: asBoolean(raw.runtime_only, false),
  };
}

function normalizeHeadroomPolicy(raw: unknown): HeadroomPolicy | null {
  if (!isRecord(raw)) return null;
  if (
    typeof raw.min_cpu_free_ratio !== "number" &&
    typeof raw.min_mem_available_gib !== "number" &&
    typeof raw.max_io_psi_avg10 !== "number" &&
    typeof raw.max_concurrent_heavy_jobs !== "number"
  ) {
    return null;
  }
  return {
    min_cpu_free_ratio: asFiniteNumber(raw.min_cpu_free_ratio, 0),
    min_mem_available_gib: asFiniteNumber(raw.min_mem_available_gib, 0),
    max_io_psi_avg10: asFiniteNumber(raw.max_io_psi_avg10, 0),
    max_concurrent_heavy_jobs: Math.max(
      0,
      Math.trunc(asFiniteNumber(raw.max_concurrent_heavy_jobs, 0)),
    ),
  };
}

function normalizeHost(raw: unknown): HostEntry | null {
  if (!isRecord(raw)) return null;
  const hostId = asString(raw.host_id).trim();
  if (!hostId) return null;
  return {
    host_id: hostId,
    policy: normalizeHeadroomPolicy(raw.policy),
    runtime_only: asBoolean(raw.runtime_only, false),
    max_nix_jobs: Math.max(0, Math.trunc(asFiniteNumber(raw.max_nix_jobs, 0))),
    max_nix_cores: Math.max(0, Math.trunc(asFiniteNumber(raw.max_nix_cores, 0))),
  };
}

function normalizeTrainBucket(raw: unknown): TrainBucket | null {
  if (!isRecord(raw)) return null;
  const repo = asString(raw.repo).trim();
  if (!repo) return null;
  return {
    repo,
    target_branch: asString(raw.target_branch, "main"),
    state: normalizeSnakeToken(raw.state, "queued"),
    count: Math.max(0, Math.trunc(asFiniteNumber(raw.count, 0))),
  };
}

function mapNormalized<T>(items: unknown[], parse: (item: unknown) => T | null): T[] {
  const out: T[] = [];
  for (const item of items) {
    const parsed = parse(item);
    if (parsed !== null) out.push(parsed);
  }
  return out;
}

export function normalizeFleetState(raw: unknown): FleetStateSnapshot | null {
  if (!isRecord(raw)) return null;
  if (
    !Array.isArray(raw.changes) ||
    !Array.isArray(raw.jobs) ||
    !Array.isArray(raw.workers) ||
    !Array.isArray(raw.hosts) ||
    !Array.isArray(raw.train)
  ) {
    return null;
  }
  const limit =
    typeof raw.limit === "number" && Number.isFinite(raw.limit) && raw.limit > 0
      ? Math.trunc(raw.limit)
      : null;
  if (limit === null) return null;
  return {
    changes: mapNormalized(raw.changes, normalizeChange),
    jobs: mapNormalized(raw.jobs, normalizeJob),
    workers: mapNormalized(raw.workers, normalizeWorker),
    hosts: mapNormalized(raw.hosts, normalizeHost),
    train: mapNormalized(raw.train, normalizeTrainBucket),
    limit,
  };
}

export function detectFleetTruncation(snapshot: FleetStateSnapshot): FleetTruncation {
  const sections: FleetSectionKey[] = [];
  if (snapshot.limit > 0) {
    if (snapshot.changes.length >= snapshot.limit) sections.push("changes");
    if (snapshot.jobs.length >= snapshot.limit) sections.push("jobs");
    if (snapshot.workers.length >= snapshot.limit) sections.push("workers");
    if (snapshot.hosts.length >= snapshot.limit) sections.push("hosts");
    if (snapshot.train.length >= snapshot.limit) sections.push("train");
  }
  return {
    truncated: sections.length > 0,
    sections,
    limit: snapshot.limit,
  };
}

export function buildFleetStateUrl(repo?: string | null): string {
  const trimmed = repo?.trim() ?? "";
  if (!trimmed) return "/api/ci/fleet/state";
  const params = new URLSearchParams({ repo: trimmed });
  return `/api/ci/fleet/state?${params.toString()}`;
}

export async function fetchFleetState(
  options: { repo?: string | null; signal?: AbortSignal } = {},
): Promise<FleetStateRead> {
  const { repo, signal } = options;
  const url = buildFleetStateUrl(repo);
  try {
    const response = await apiFetch(url, {
      method: "GET",
      cache: "no-store",
      expectedStatuses: [404, 501, 503],
      ...(signal === undefined ? {} : { signal }),
    });
    if (response.status === 403) return { status: "forbidden" };
    if (response.status === 404 || response.status === 501 || response.status === 503) {
      return { status: "unavailable" };
    }
    if (response.status !== 200) {
      return {
        status: "error",
        message: `Fleet CI/CD projection unavailable (HTTP ${response.status}).`,
      };
    }
    let payload: unknown;
    try {
      payload = await apiFetchJson(response);
    } catch (error) {
      if (signal?.aborted || (error instanceof Error && error.name === "AbortError")) {
        throw error;
      }
      if (error instanceof SyntaxError) return { status: "unavailable" };
      throw error;
    }
    const normalized = normalizeFleetState(payload);
    if (!normalized) {
      return {
        status: "error",
        message: "Unsupported or incomplete fleet state payload from Controller.",
      };
    }
    return {
      status: "ready",
      data: normalized,
      truncation: detectFleetTruncation(normalized),
      fetchedAtMs: Date.now(),
    };
  } catch (error) {
    if (signal?.aborted || (error instanceof Error && error.name === "AbortError")) {
      throw error;
    }
    return {
      status: "error",
      message: "Could not read fleet CI/CD state. Try Refresh.",
    };
  }
}
