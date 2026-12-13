// Infrastructure, worker, release timeline, and host headroom projections
// derived cleanly from FleetStateSnapshot.
import type {
  CiJob,
  FleetStateSnapshot,
  HeadroomPolicy,
  HostEntry,
  RiskTier,
  WorkerRegistration,
} from "./fleetOpsApi";
import {
  buildFleetStateCli,
  matchesRepo,
  matchesSearch,
  normalizedSearchTerms,
  shortOid,
  type FleetOpsFilter,
} from "./fleetOpsFormat";

export interface WorkerProjection {
  worker: WorkerRegistration;
  activeJobs: CiJob[];
  leasedCount: number;
  heavyLeasedCount: number;
  hostPolicy: HeadroomPolicy | null;
}

export interface WorkersViewProjection {
  items: WorkerProjection[];
  totals: {
    total: number;
    buildCapable: number;
    runtimeOnly: number;
    maxNixJobs: number;
    maxNixCores: number;
    activeLeases: number;
  };
}

export interface ReleaseEntryProjection {
  id: string;
  kind: "integrated_change" | "completed_job";
  repo: string;
  targetBranch: string;
  oid: string;
  shortOid: string;
  summary: string;
  riskTier: RiskTier | null;
  vascoSpec: string | null;
  revision: number | null;
  relatedJobs: CiJob[];
  cliVerifyCommand: string;
}

export interface ReleasesViewProjection {
  items: ReleaseEntryProjection[];
  totals: {
    integratedChanges: number;
    completedBuildJobs: number;
    reposRepresented: number;
  };
}

export interface HostPostureProjection {
  hostId: string;
  runtimeOnly: boolean;
  posture: "build_host" | "runtime_only" | "unregistered_host";
  maxNixJobs: number;
  maxNixCores: number;
  workerCount: number;
  buildWorkerCount: number;
  runtimeOnlyWorkerCount: number;
  workers: WorkerRegistration[];
  activeLeasedJobs: number;
  heavyLeasedJobs: number;
  policy: HeadroomPolicy | null;
}

export interface FleetViewProjection {
  hosts: HostPostureProjection[];
  totals: {
    totalHosts: number;
    buildHosts: number;
    runtimeOnlyHosts: number;
    totalNixJobs: number;
    totalNixCores: number;
    activeLeases: number;
  };
}

export function projectWorkersView(
  snapshot: FleetStateSnapshot,
  filter: FleetOpsFilter,
): WorkersViewProjection {
  const terms = normalizedSearchTerms(filter.search);
  const hostById = new Map<string, HostEntry>();
  for (const host of snapshot.hosts) hostById.set(host.host_id, host);

  const items: WorkerProjection[] = [];
  let buildCapable = 0;
  let runtimeOnly = 0;
  let maxNixJobs = 0;
  let maxNixCores = 0;
  let activeLeases = 0;

  for (const worker of snapshot.workers) {
    const activeJobs = snapshot.jobs.filter(
      (job) =>
        job.worker_id === worker.worker_id &&
        job.state === "leased" &&
        matchesRepo(job.repo, filter.repo),
    );
    if (
      !matchesSearch(terms, [
        worker.worker_id,
        worker.host_id,
        worker.arch,
        ...worker.capabilities,
        worker.runtime_only ? "runtime_only excluded" : "build worker",
        ...activeJobs.flatMap((j) => [j.job_id, j.repo, j.candidate_oid]),
      ])
    ) {
      continue;
    }
    const heavyLeasedCount = activeJobs.filter((j) => j.weight === "heavy").length;
    if (worker.runtime_only) {
      runtimeOnly += 1;
    } else {
      buildCapable += 1;
      maxNixJobs += worker.max_nix_jobs;
      maxNixCores += worker.max_nix_cores;
    }
    activeLeases += activeJobs.length;
    items.push({
      worker,
      activeJobs,
      leasedCount: activeJobs.length,
      heavyLeasedCount,
      hostPolicy: hostById.get(worker.host_id)?.policy ?? null,
    });
  }

  items.sort(
    (a, b) =>
      Number(a.worker.runtime_only) - Number(b.worker.runtime_only) ||
      b.leasedCount - a.leasedCount ||
      a.worker.host_id.localeCompare(b.worker.host_id) ||
      a.worker.worker_id.localeCompare(b.worker.worker_id),
  );

  return {
    items,
    totals: {
      total: items.length,
      buildCapable,
      runtimeOnly,
      maxNixJobs,
      maxNixCores,
      activeLeases,
    },
  };
}

export function projectReleasesView(
  snapshot: FleetStateSnapshot,
  filter: FleetOpsFilter,
): ReleasesViewProjection {
  const terms = normalizedSearchTerms(filter.search);
  const succeededJobs = snapshot.jobs.filter(
    (job) => job.state === "succeeded" && matchesRepo(job.repo, filter.repo),
  );
  const matchedJobIds = new Set<string>();
  const items: ReleaseEntryProjection[] = [];
  const repos = new Set<string>();

  for (const change of snapshot.changes) {
    if (change.state !== "Integrated" || !matchesRepo(change.repo, filter.repo)) continue;
    const relatedJobs = succeededJobs.filter(
      (job) =>
        job.repo === change.repo &&
        job.target_branch === change.target_branch &&
        job.candidate_oid === change.revision_oid,
    );
    for (const job of relatedJobs) matchedJobIds.add(job.job_id);
    if (
      !matchesSearch(terms, [
        change.change_id,
        change.repo,
        change.target_branch,
        change.revision_oid,
        change.intent,
        change.vasco_spec,
        ...relatedJobs.map((j) => j.job_id),
      ])
    ) {
      continue;
    }
    repos.add(change.repo);
    items.push({
      id: change.change_id,
      kind: "integrated_change",
      repo: change.repo,
      targetBranch: change.target_branch,
      oid: change.revision_oid,
      shortOid: shortOid(change.revision_oid),
      summary: change.intent || `Integrated ${change.change_id}`,
      riskTier: change.risk_tier,
      vascoSpec: change.vasco_spec,
      revision: change.current_revision,
      relatedJobs,
      cliVerifyCommand: buildFleetStateCli(change.repo),
    });
  }

  for (const job of succeededJobs) {
    if (matchedJobIds.has(job.job_id)) continue;
    if (
      !matchesSearch(terms, [
        job.job_id,
        job.repo,
        job.target_branch,
        job.candidate_oid,
        job.kind,
        job.required_arch,
      ])
    ) {
      continue;
    }
    repos.add(job.repo);
    items.push({
      id: job.job_id,
      kind: "completed_job",
      repo: job.repo,
      targetBranch: job.target_branch,
      oid: job.candidate_oid,
      shortOid: shortOid(job.candidate_oid),
      summary: `Completed ${job.kind} (${job.required_arch || "any arch"})`,
      riskTier: null,
      vascoSpec: null,
      revision: null,
      relatedJobs: [job],
      cliVerifyCommand: buildFleetStateCli(job.repo),
    });
  }

  return {
    items,
    totals: {
      integratedChanges: items.filter((item) => item.kind === "integrated_change").length,
      completedBuildJobs: succeededJobs.length,
      reposRepresented: repos.size,
    },
  };
}

export function projectFleetView(
  snapshot: FleetStateSnapshot,
  filter: FleetOpsFilter,
): FleetViewProjection {
  const terms = normalizedSearchTerms(filter.search);
  const hostMap = new Map<string, HostEntry>();
  for (const host of snapshot.hosts) hostMap.set(host.host_id, host);

  const workersByHost = new Map<string, WorkerRegistration[]>();
  for (const worker of snapshot.workers) {
    const list = workersByHost.get(worker.host_id) ?? [];
    list.push(worker);
    workersByHost.set(worker.host_id, list);
  }

  const allHostIds = new Set<string>([...hostMap.keys(), ...workersByHost.keys()]);
  const hosts: HostPostureProjection[] = [];
  let buildHosts = 0;
  let runtimeOnlyHosts = 0;
  let totalNixJobs = 0;
  let totalNixCores = 0;
  let activeLeases = 0;

  for (const hostId of allHostIds) {
    const hostEntry = hostMap.get(hostId) ?? null;
    const workers = workersByHost.get(hostId) ?? [];
    const workerIds = new Set(workers.map((w) => w.worker_id));
    const leasedJobs = snapshot.jobs.filter(
      (job) =>
        job.state === "leased" &&
        job.worker_id !== null &&
        workerIds.has(job.worker_id) &&
        matchesRepo(job.repo, filter.repo),
    );
    const buildWorkers = workers.filter((w) => !w.runtime_only);
    const runtimeOnlyWorkers = workers.filter((w) => w.runtime_only);
    const runtimeOnly =
      hostEntry?.runtime_only === true ||
      (workers.length > 0 && buildWorkers.length === 0 && runtimeOnlyWorkers.length > 0);
    const posture: HostPostureProjection["posture"] = runtimeOnly
      ? "runtime_only"
      : hostEntry
        ? "build_host"
        : "unregistered_host";
    const maxNixJobs =
      hostEntry?.max_nix_jobs ?? buildWorkers.reduce((sum, worker) => sum + worker.max_nix_jobs, 0);
    const maxNixCores =
      hostEntry?.max_nix_cores ??
      buildWorkers.reduce((sum, worker) => sum + worker.max_nix_cores, 0);

    if (
      !matchesSearch(terms, [
        hostId,
        posture,
        runtimeOnly ? "runtime_only ovh excluded" : "build host",
        ...workers.flatMap((w) => [w.worker_id, w.arch, ...w.capabilities]),
      ])
    ) {
      continue;
    }

    if (runtimeOnly) {
      runtimeOnlyHosts += 1;
    } else {
      buildHosts += 1;
      totalNixJobs += maxNixJobs;
      totalNixCores += maxNixCores;
    }
    activeLeases += leasedJobs.length;

    hosts.push({
      hostId,
      runtimeOnly,
      posture,
      maxNixJobs,
      maxNixCores,
      workerCount: workers.length,
      buildWorkerCount: buildWorkers.length,
      runtimeOnlyWorkerCount: runtimeOnlyWorkers.length,
      workers,
      activeLeasedJobs: leasedJobs.length,
      heavyLeasedJobs: leasedJobs.filter((j) => j.weight === "heavy").length,
      policy: hostEntry?.policy ?? null,
    });
  }

  hosts.sort(
    (a, b) => Number(a.runtimeOnly) - Number(b.runtimeOnly) || a.hostId.localeCompare(b.hostId),
  );

  return {
    hosts,
    totals: {
      totalHosts: hosts.length,
      buildHosts,
      runtimeOnlyHosts,
      totalNixJobs,
      totalNixCores,
      activeLeases,
    },
  };
}
