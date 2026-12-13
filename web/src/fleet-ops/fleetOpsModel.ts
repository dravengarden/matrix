// Pure read-only projection selectors deriving all 6 Fleet CI/CD Ops views
// from a FleetStateSnapshot without side effects or mutations.
import type { ChangeRecord, ChangeState, CiJob, FleetStateSnapshot, RiskTier } from "./fleetOpsApi";
import {
  buildChangeStatusCli,
  buildChangeWaitCli,
  buildFleetStateCli,
  describeReasonCode,
  isPendingCardeaApproval,
  matchesRepo,
  matchesSearch,
  normalizedSearchTerms,
  shortOid,
  type FleetOpsFilter,
} from "./fleetOpsFormat";
import { projectFleetView, projectReleasesView, projectWorkersView } from "./fleetOpsInfraModel";

export {
  buildChangeStatusCli,
  buildChangeWaitCli,
  buildFleetStateCli,
  changeStateTone,
  describeReasonCode,
  FLEET_OPS_TABS,
  fleetRepos,
  formatLeaseExpiry,
  formatTimestamp,
  isPendingCardeaApproval,
  jobStateTone,
  riskTierTone,
  shellQuoteArg,
  shortOid,
  type FleetOpsFilter,
  type FleetOpsTab,
  type FleetOpsTone,
} from "./fleetOpsFormat";

export {
  projectFleetView,
  projectReleasesView,
  projectWorkersView,
  type FleetViewProjection,
  type HostPostureProjection,
  type ReleaseEntryProjection,
  type ReleasesViewProjection,
  type WorkerProjection,
  type WorkersViewProjection,
} from "./fleetOpsInfraModel";

export interface ChangeProjection {
  change: ChangeRecord;
  shortOid: string;
  dependsOnCount: number;
  needsCardeaApproval: boolean;
  linkedJobs: CiJob[];
  cliStatusCommand: string;
  cliWaitCommand: string;
}

export interface ChangesViewProjection {
  items: ChangeProjection[];
  counts: {
    total: number;
    active: number;
    holding: number;
    blocked: number;
    integrated: number;
    pendingApproval: number;
  };
}

export interface SpeculativeChainNode {
  job: CiJob;
  shortOid: string;
  depth: number;
  children: SpeculativeChainNode[];
}

export interface TrainLaneProjection {
  laneKey: string;
  repo: string;
  targetBranch: string;
  queuedCount: number;
  leasedCount: number;
  succeededCount: number;
  failedCount: number;
  cancelledCount: number;
  activeDepth: number;
  holdingCount: number;
  blockedCount: number;
  activeChanges: ChangeRecord[];
  speculativeChains: SpeculativeChainNode[];
  cliInspectCommand: string;
}

export interface TrainViewProjection {
  lanes: TrainLaneProjection[];
  totals: {
    lanes: number;
    activeJobs: number;
    holdingChanges: number;
    speculativeJobs: number;
  };
}

export interface PendingApprovalIncident {
  change: ChangeRecord;
  shortOid: string;
  cliStatusCommand: string;
}

export interface IsolatedChangeIncident {
  change: ChangeRecord;
  shortOid: string;
  needsCardeaApproval: boolean;
  cliStatusCommand: string;
}

export interface FailedJobIncident {
  job: CiJob;
  shortOid: string;
  reasonSummary: string;
  cliInspectCommand: string;
}

export interface IncidentsViewProjection {
  pendingApprovals: PendingApprovalIncident[];
  isolatedChanges: IsolatedChangeIncident[];
  failedJobs: FailedJobIncident[];
  counts: {
    pendingApprovals: number;
    isolatedChanges: number;
    failedJobs: number;
    total: number;
  };
}

export interface FleetOpsTabCounts {
  changes: number;
  train: number;
  workers: number;
  releases: number;
  fleet: number;
  incidents: number;
}

export function projectChangesView(
  snapshot: FleetStateSnapshot,
  filter: FleetOpsFilter,
): ChangesViewProjection {
  const terms = normalizedSearchTerms(filter.search);
  const stateFilter = filter.changeState ?? "all";
  const riskFilter = filter.riskTier ?? "all";

  const scopedChanges = snapshot.changes.filter((change) => matchesRepo(change.repo, filter.repo));
  const counts = {
    total: scopedChanges.length,
    active: 0,
    holding: 0,
    blocked: 0,
    integrated: 0,
    pendingApproval: 0,
  };
  for (const change of scopedChanges) {
    if (
      change.state === "Draft" ||
      change.state === "Submitted" ||
      change.state === "Queued" ||
      change.state === "Testing"
    ) {
      counts.active += 1;
    }
    if (change.state === "Holding") counts.holding += 1;
    if (change.state === "Blocked") counts.blocked += 1;
    if (change.state === "Integrated") counts.integrated += 1;
    if (isPendingCardeaApproval(change)) counts.pendingApproval += 1;
  }

  const items: ChangeProjection[] = [];
  for (const change of scopedChanges) {
    if (stateFilter !== "all" && change.state !== stateFilter) continue;
    if (riskFilter !== "all" && change.risk_tier !== riskFilter) continue;
    if (
      !matchesSearch(terms, [
        change.change_id,
        change.repo,
        change.target_branch,
        change.intent,
        change.revision_oid,
        change.vasco_spec,
        change.owner_session_id,
        change.state,
        change.risk_tier,
      ])
    ) {
      continue;
    }
    const linkedJobs = snapshot.jobs.filter(
      (job) =>
        job.repo === change.repo &&
        job.target_branch === change.target_branch &&
        job.candidate_oid === change.revision_oid,
    );
    items.push({
      change,
      shortOid: shortOid(change.revision_oid),
      dependsOnCount: change.depends_on.length,
      needsCardeaApproval: isPendingCardeaApproval(change),
      linkedJobs,
      cliStatusCommand: buildChangeStatusCli(change.change_id),
      cliWaitCommand: buildChangeWaitCli(change.change_id),
    });
  }

  return { items, counts };
}

function buildSpeculativeChains(laneJobs: readonly CiJob[]): SpeculativeChainNode[] {
  const byId = new Map<string, CiJob>();
  for (const job of laneJobs) byId.set(job.job_id, job);

  const childrenByParent = new Map<string, CiJob[]>();
  const roots: CiJob[] = [];
  for (const job of laneJobs) {
    const parentId = job.speculation_parent_job_id;
    if (parentId && parentId !== job.job_id && byId.has(parentId)) {
      const list = childrenByParent.get(parentId) ?? [];
      list.push(job);
      childrenByParent.set(parentId, list);
    } else {
      roots.push(job);
    }
  }

  const visited = new Set<string>();
  const buildNode = (job: CiJob, depth: number): SpeculativeChainNode => {
    visited.add(job.job_id);
    const childJobs = (childrenByParent.get(job.job_id) ?? []).filter(
      (child) => !visited.has(child.job_id),
    );
    return {
      job,
      shortOid: shortOid(job.candidate_oid),
      depth,
      children: childJobs.map((child) => buildNode(child, depth + 1)),
    };
  };

  return roots
    .sort((a, b) => b.priority - a.priority || a.job_id.localeCompare(b.job_id))
    .map((root) => buildNode(root, 0));
}

export function projectTrainView(
  snapshot: FleetStateSnapshot,
  filter: FleetOpsFilter,
): TrainViewProjection {
  const terms = normalizedSearchTerms(filter.search);
  const laneMeta = new Map<
    string,
    {
      repo: string;
      targetBranch: string;
      counts: Record<string, number>;
      hasBuckets: boolean;
      jobs: CiJob[];
      changes: ChangeRecord[];
    }
  >();

  const ensureLane = (repo: string, targetBranch: string) => {
    const key = `${repo}\0${targetBranch}`;
    let entry = laneMeta.get(key);
    if (!entry) {
      entry = { repo, targetBranch, counts: {}, hasBuckets: false, jobs: [], changes: [] };
      laneMeta.set(key, entry);
    }
    return entry;
  };

  for (const bucket of snapshot.train) {
    if (!matchesRepo(bucket.repo, filter.repo)) continue;
    const lane = ensureLane(bucket.repo, bucket.target_branch);
    lane.hasBuckets = true;
    lane.counts[bucket.state] = (lane.counts[bucket.state] ?? 0) + bucket.count;
  }
  for (const job of snapshot.jobs) {
    if (!matchesRepo(job.repo, filter.repo)) continue;
    ensureLane(job.repo, job.target_branch).jobs.push(job);
  }
  for (const change of snapshot.changes) {
    if (!matchesRepo(change.repo, filter.repo)) continue;
    if (
      change.state === "Queued" ||
      change.state === "Testing" ||
      change.state === "Holding" ||
      change.state === "Blocked"
    ) {
      ensureLane(change.repo, change.target_branch).changes.push(change);
    }
  }

  const lanes: TrainLaneProjection[] = [];
  let activeJobs = 0;
  let holdingChanges = 0;
  let speculativeJobs = 0;

  for (const entry of laneMeta.values()) {
    const counts = { ...entry.counts };
    if (!entry.hasBuckets) {
      for (const job of entry.jobs) counts[job.state] = (counts[job.state] ?? 0) + 1;
    }
    const queuedCount = counts.queued ?? 0;
    const leasedCount = counts.leased ?? 0;
    const succeededCount = counts.succeeded ?? 0;
    const failedCount = counts.failed ?? 0;
    const cancelledCount = counts.cancelled_superseded ?? 0;
    const activeDepth = queuedCount + leasedCount;
    const holdingCount = entry.changes.filter((c) => c.state === "Holding").length;
    const blockedCount = entry.changes.filter((c) => c.state === "Blocked").length;
    const activeChanges = entry.changes.filter(
      (c) => c.state === "Queued" || c.state === "Testing",
    );

    if (
      !matchesSearch(terms, [
        entry.repo,
        entry.targetBranch,
        ...entry.jobs.flatMap((j) => [j.job_id, j.candidate_oid, j.worker_id, j.reason_code]),
        ...entry.changes.flatMap((c) => [c.change_id, c.intent]),
      ])
    ) {
      continue;
    }

    activeJobs += activeDepth;
    holdingChanges += holdingCount;
    speculativeJobs += entry.jobs.filter((j) => j.speculation_parent_job_id !== null).length;

    lanes.push({
      laneKey: `${entry.repo}:${entry.targetBranch}`,
      repo: entry.repo,
      targetBranch: entry.targetBranch,
      queuedCount,
      leasedCount,
      succeededCount,
      failedCount,
      cancelledCount,
      activeDepth,
      holdingCount,
      blockedCount,
      activeChanges,
      speculativeChains: buildSpeculativeChains(entry.jobs),
      cliInspectCommand: buildFleetStateCli(entry.repo),
    });
  }

  lanes.sort(
    (a, b) =>
      b.activeDepth - a.activeDepth ||
      b.holdingCount - a.holdingCount ||
      a.repo.localeCompare(b.repo) ||
      a.targetBranch.localeCompare(b.targetBranch),
  );

  return {
    lanes,
    totals: { lanes: lanes.length, activeJobs, holdingChanges, speculativeJobs },
  };
}

export function projectIncidentsView(
  snapshot: FleetStateSnapshot,
  filter: FleetOpsFilter,
): IncidentsViewProjection {
  const terms = normalizedSearchTerms(filter.search);

  const pendingApprovals: PendingApprovalIncident[] = snapshot.changes
    .filter(
      (change) =>
        matchesRepo(change.repo, filter.repo) &&
        isPendingCardeaApproval(change) &&
        matchesSearch(terms, [
          change.change_id,
          change.repo,
          change.target_branch,
          change.intent,
          change.revision_oid,
          change.risk_tier,
          change.vasco_spec,
          "cardea approval",
        ]),
    )
    .sort((a, b) => {
      const rank = (tier: RiskTier) => (tier === "Critical" ? 0 : tier === "High" ? 1 : 2);
      return rank(a.risk_tier) - rank(b.risk_tier) || a.change_id.localeCompare(b.change_id);
    })
    .map((change) => ({
      change,
      shortOid: shortOid(change.revision_oid),
      cliStatusCommand: buildChangeStatusCli(change.change_id),
    }));

  const isolatedChanges: IsolatedChangeIncident[] = snapshot.changes
    .filter(
      (change) =>
        matchesRepo(change.repo, filter.repo) &&
        (change.state === "Holding" || change.state === "Blocked") &&
        matchesSearch(terms, [
          change.change_id,
          change.repo,
          change.target_branch,
          change.intent,
          change.revision_oid,
          change.state,
          change.risk_tier,
        ]),
    )
    .sort((a, b) => {
      const rank = (state: ChangeState) => (state === "Blocked" ? 0 : 1);
      return rank(a.state) - rank(b.state) || a.change_id.localeCompare(b.change_id);
    })
    .map((change) => ({
      change,
      shortOid: shortOid(change.revision_oid),
      needsCardeaApproval: isPendingCardeaApproval(change),
      cliStatusCommand: buildChangeStatusCli(change.change_id),
    }));

  const failedJobs: FailedJobIncident[] = snapshot.jobs
    .filter(
      (job) =>
        matchesRepo(job.repo, filter.repo) &&
        (job.state === "failed" || job.reason_code !== null) &&
        matchesSearch(terms, [
          job.job_id,
          job.repo,
          job.target_branch,
          job.candidate_oid,
          job.state,
          job.reason_code,
          job.worker_id,
        ]),
    )
    .map((job) => ({
      job,
      shortOid: shortOid(job.candidate_oid),
      reasonSummary: describeReasonCode(job.reason_code),
      cliInspectCommand: buildFleetStateCli(job.repo),
    }));

  const distinctIncidentChangeIds = new Set<string>([
    ...pendingApprovals.map((item) => item.change.change_id),
    ...isolatedChanges.map((item) => item.change.change_id),
  ]);

  return {
    pendingApprovals,
    isolatedChanges,
    failedJobs,
    counts: {
      pendingApprovals: pendingApprovals.length,
      isolatedChanges: isolatedChanges.length,
      failedJobs: failedJobs.length,
      total: distinctIncidentChangeIds.size + failedJobs.length,
    },
  };
}

export function projectFleetOpsTabCounts(
  snapshot: FleetStateSnapshot,
  filter: FleetOpsFilter,
): FleetOpsTabCounts {
  return {
    changes: projectChangesView(snapshot, filter).items.length,
    train: projectTrainView(snapshot, filter).lanes.length,
    workers: projectWorkersView(snapshot, filter).items.length,
    releases: projectReleasesView(snapshot, filter).items.length,
    fleet: projectFleetView(snapshot, filter).hosts.length,
    incidents: projectIncidentsView(snapshot, filter).counts.total,
  };
}
