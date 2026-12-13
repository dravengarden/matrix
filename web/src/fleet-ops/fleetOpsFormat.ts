// Pure formatting, CLI command builders, tone mappers, and search/filter
// predicates shared by the Fleet CI/CD Ops projections and read-only views.
import type {
  ChangeRecord,
  ChangeState,
  FleetStateSnapshot,
  JobState,
  RiskTier,
} from "./fleetOpsApi";

export type FleetOpsTone = "neutral" | "accent" | "success" | "warning" | "error";

export const FLEET_OPS_TABS = [
  { value: "changes", label: "Changes" },
  { value: "train", label: "Train" },
  { value: "workers", label: "Workers" },
  { value: "releases", label: "Releases" },
  { value: "fleet", label: "Fleet" },
  { value: "incidents", label: "Incidents & Approvals" },
] as const;

export type FleetOpsTab = (typeof FLEET_OPS_TABS)[number]["value"];

export interface FleetOpsFilter {
  repo: string | null;
  search: string;
  changeState?: ChangeState | "all";
  riskTier?: RiskTier | "all";
}

const SAFE_CLI_ARG_RE = /^[A-Za-z0-9._/@:-]+$/;

export function shellQuoteArg(value: string): string {
  if (SAFE_CLI_ARG_RE.test(value)) return value;
  return `'${value.replaceAll("'", "'\\''")}'`;
}

export function buildFleetStateCli(repo: string | null): string {
  const trimmed = repo?.trim() ?? "";
  return trimmed ? `matrix fleet state --repo ${shellQuoteArg(trimmed)}` : "matrix fleet state";
}

export function buildChangeStatusCli(changeId: string): string {
  return `matrix change status ${shellQuoteArg(changeId)}`;
}

export function buildChangeWaitCli(changeId: string): string {
  return `matrix change wait ${shellQuoteArg(changeId)}`;
}

export function shortOid(oid: string): string {
  const trimmed = oid.trim();
  if (!trimmed) return "—";
  return trimmed.length > 10 ? trimmed.slice(0, 10) : trimmed;
}

export function formatTimestamp(ms: number | null): string {
  if (ms === null || !Number.isFinite(ms)) return "—";
  return `${new Date(ms).toISOString().replace("T", " ").slice(0, 19)} UTC`;
}

export function formatLeaseExpiry(leaseExpiresAtMs: number | null, nowMs = Date.now()): string {
  if (leaseExpiresAtMs === null || !Number.isFinite(leaseExpiresAtMs)) return "No lease expiry";
  const deltaSec = Math.round((leaseExpiresAtMs - nowMs) / 1000);
  if (deltaSec <= 0) return `Expired ${Math.abs(deltaSec)}s ago`;
  if (deltaSec < 60) return `Expires in ${deltaSec}s`;
  const mins = Math.floor(deltaSec / 60);
  const secs = deltaSec % 60;
  return `Expires in ${mins}m ${secs}s`;
}

export function changeStateTone(state: ChangeState): FleetOpsTone {
  switch (state) {
    case "Integrated":
      return "success";
    case "Testing":
    case "Queued":
      return "accent";
    case "Holding":
      return "warning";
    case "Blocked":
      return "error";
    case "Draft":
    case "Submitted":
    case "Withdrawn":
      return "neutral";
  }
}

export function riskTierTone(tier: RiskTier): FleetOpsTone {
  switch (tier) {
    case "Critical":
      return "error";
    case "High":
      return "warning";
    case "Routine":
      return "neutral";
  }
}

export function jobStateTone(state: JobState): FleetOpsTone {
  switch (state) {
    case "succeeded":
      return "success";
    case "leased":
    case "queued":
      return "accent";
    case "failed":
      return "error";
    case "cancelled_superseded":
      return "warning";
    default:
      return "neutral";
  }
}

export function describeReasonCode(reasonCode: string | null): string {
  switch (reasonCode) {
    case "SourceUnavailable":
      return "Candidate Git revision or source archive could not be fetched.";
    case "MergeConflict":
      return "Speculative merge conflicted with target branch head.";
    case "GateFailed":
      return "Deterministic verification gate failed for this candidate.";
    case "WorkerLost":
      return "Leased worker disconnected or missed lease renewal.";
    case "InsufficientCapacity":
      return "No build-capable worker met Argus headroom and arch/capability constraints.";
    case "LaneSuperseded":
      return "Speculative lane head moved; job was superseded.";
    case "PolicyMismatch":
      return "Candidate violated risk tier, approval, or host placement policy.";
    case "RollbackIncompatible":
      return "Release artifact failed rollback-compatibility verification.";
    default:
      return reasonCode ? `CI scheduler reported ${reasonCode}.` : "Job exited in failed state.";
  }
}

export function fleetRepos(snapshot: FleetStateSnapshot): string[] {
  const repos = new Set<string>();
  for (const c of snapshot.changes) repos.add(c.repo);
  for (const j of snapshot.jobs) repos.add(j.repo);
  for (const b of snapshot.train) repos.add(b.repo);
  return [...repos].sort((a, b) => a.localeCompare(b));
}

export function normalizedSearchTerms(search: string): string[] {
  return search
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter((term) => term.length > 0);
}

export function matchesSearch(
  terms: readonly string[],
  values: readonly (string | null | undefined)[],
): boolean {
  if (terms.length === 0) return true;
  const haystack = values
    .filter((value): value is string => typeof value === "string" && value.length > 0)
    .join(" ")
    .toLowerCase();
  return terms.every((term) => haystack.includes(term));
}

export function matchesRepo(repo: string, selectedRepo: string | null): boolean {
  return !selectedRepo || repo === selectedRepo;
}

export function isPendingCardeaApproval(change: ChangeRecord): boolean {
  if (change.approved) return false;
  if (change.state === "Withdrawn" || change.state === "Integrated") return false;
  return change.risk_tier === "High" || change.risk_tier === "Critical";
}
