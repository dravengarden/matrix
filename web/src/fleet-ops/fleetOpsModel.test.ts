import { test } from "bun:test";
import assert from "node:assert/strict";
import {
  buildFleetStateUrl,
  detectFleetTruncation,
  fetchFleetState,
  normalizeFleetState,
  type FleetStateSnapshot,
} from "./fleetOpsApi";
import {
  buildChangeStatusCli,
  buildFleetStateCli,
  fleetRepos,
  projectChangesView,
  projectFleetOpsTabCounts,
  projectFleetView,
  projectIncidentsView,
  projectReleasesView,
  projectTrainView,
  projectWorkersView,
} from "./fleetOpsModel";

export function sampleFleetSnapshot(limit = 500): FleetStateSnapshot {
  return {
    limit,
    changes: [
      {
        change_id: "chg-001",
        repo: "matrix",
        target_branch: "main",
        intent: "Add read-only fleet ops GUI",
        current_revision: 2,
        revision_oid: "1111111111222222222233333333334444444444",
        depends_on: ["chg-000"],
        vasco_spec: "chg-hd4wfa",
        risk_tier: "Routine",
        approved: false,
        state: "Testing",
        owner_session_id: "sess-alpha",
      },
      {
        change_id: "chg-002",
        repo: "columbus",
        target_branch: "main",
        intent: "Rotate Hawk NixOS firewall policy",
        current_revision: 1,
        revision_oid: "aaaaaaaabbbbbbbbccccccccddddddddeeeeeeee",
        depends_on: [],
        vasco_spec: "chg-fw01",
        risk_tier: "Critical",
        approved: false,
        state: "Holding",
        owner_session_id: "sess-beta",
      },
      {
        change_id: "chg-003",
        repo: "matrix",
        target_branch: "main",
        intent: "Adjust SQLite CI deletion guard",
        current_revision: 3,
        revision_oid: "9999999988888888777777776666666655555555",
        depends_on: ["chg-001"],
        vasco_spec: null,
        risk_tier: "High",
        approved: false,
        state: "Blocked",
        owner_session_id: "sess-gamma",
      },
      {
        change_id: "chg-004",
        repo: "matrix",
        target_branch: "main",
        intent: "Expose CI fleet state endpoint",
        current_revision: 1,
        revision_oid: "aa49054bc3f96a20535da79b82668692de290b7b",
        depends_on: [],
        vasco_spec: "chg-hd4wfa",
        risk_tier: "Routine",
        approved: true,
        state: "Integrated",
        owner_session_id: "sess-delta",
      },
    ],
    jobs: [
      {
        job_id: "job-root",
        repo: "matrix",
        candidate_oid: "1111111111222222222233333333334444444444",
        target_branch: "main",
        kind: "gate_slice",
        required_arch: "x86_64-linux",
        required_capabilities: ["nix", "rust"],
        weight: "heavy",
        priority: 10,
        speculation_parent_job_id: null,
        state: "leased",
        worker_id: "wrk-hawk-1",
        lease_expires_at_ms: Date.UTC(2026, 11, 13, 11, 0, 0),
        reason_code: null,
      },
      {
        job_id: "job-spec-1",
        repo: "matrix",
        candidate_oid: "9999999988888888777777776666666655555555",
        target_branch: "main",
        kind: "nix_build",
        required_arch: "x86_64-linux",
        required_capabilities: ["nix"],
        weight: "light",
        priority: 5,
        speculation_parent_job_id: "job-root",
        state: "failed",
        worker_id: "wrk-falcon-1",
        lease_expires_at_ms: null,
        reason_code: "GateFailed",
      },
      {
        job_id: "job-rel-1",
        repo: "matrix",
        candidate_oid: "aa49054bc3f96a20535da79b82668692de290b7b",
        target_branch: "main",
        kind: "nix_build",
        required_arch: "x86_64-linux",
        required_capabilities: ["nix"],
        weight: "heavy",
        priority: 10,
        speculation_parent_job_id: null,
        state: "succeeded",
        worker_id: "wrk-hawk-1",
        lease_expires_at_ms: null,
        reason_code: null,
      },
      {
        job_id: "job-columbus-build",
        repo: "columbus",
        candidate_oid: "fedcba9876543210fedcba9876543210fedcba98",
        target_branch: "main",
        kind: "nix_build",
        required_arch: "x86_64-linux",
        required_capabilities: ["nix"],
        weight: "heavy",
        priority: 1,
        speculation_parent_job_id: null,
        state: "succeeded",
        worker_id: "wrk-falcon-1",
        lease_expires_at_ms: null,
        reason_code: null,
      },
    ],
    workers: [
      {
        worker_id: "wrk-hawk-1",
        host_id: "hawk",
        arch: "x86_64-linux",
        capabilities: ["nix", "rust", "bun"],
        max_nix_jobs: 4,
        max_nix_cores: 16,
        runtime_only: false,
      },
      {
        worker_id: "wrk-falcon-1",
        host_id: "falcon",
        arch: "x86_64-linux",
        capabilities: ["nix", "android"],
        max_nix_jobs: 2,
        max_nix_cores: 8,
        runtime_only: false,
      },
      {
        worker_id: "wrk-ovh-edge",
        host_id: "ovh",
        arch: "x86_64-linux",
        capabilities: ["runtime"],
        max_nix_jobs: 0,
        max_nix_cores: 0,
        runtime_only: true,
      },
    ],
    hosts: [
      {
        host_id: "hawk",
        policy: {
          min_cpu_free_ratio: 0.35,
          min_mem_available_gib: 32,
          max_io_psi_avg10: 5,
          max_concurrent_heavy_jobs: 2,
        },
        runtime_only: false,
        max_nix_jobs: 4,
        max_nix_cores: 16,
      },
      {
        host_id: "falcon",
        policy: {
          min_cpu_free_ratio: 0.25,
          min_mem_available_gib: 16,
          max_io_psi_avg10: 8,
          max_concurrent_heavy_jobs: 1,
        },
        runtime_only: false,
        max_nix_jobs: 2,
        max_nix_cores: 8,
      },
      {
        host_id: "ovh",
        policy: null,
        runtime_only: true,
        max_nix_jobs: 0,
        max_nix_cores: 0,
      },
    ],
    train: [
      { repo: "matrix", target_branch: "main", state: "leased", count: 1 },
      { repo: "matrix", target_branch: "main", state: "failed", count: 1 },
      { repo: "matrix", target_branch: "main", state: "succeeded", count: 1 },
      { repo: "columbus", target_branch: "main", state: "succeeded", count: 1 },
    ],
  };
}

test("fetchFleetState sends GET with no-store, optional repo query, abort signal, and handles status codes", async () => {
  const originalFetch = globalThis.fetch;
  const requests: string[] = [];
  const signal = new AbortController().signal;
  const snapshot = sampleFleetSnapshot();

  globalThis.fetch = (input, init) => {
    requests.push(String(input));
    assert.equal(init?.method, "GET");
    assert.equal(init?.cache, "no-store");
    assert.equal(init?.signal, signal);
    return Promise.resolve(Response.json(snapshot));
  };

  try {
    const allResult = await fetchFleetState({ signal });
    assert.equal(allResult.status, "ready");
    if (allResult.status === "ready") {
      assert.equal(allResult.data.changes.length, 4);
      assert.equal(allResult.truncation.truncated, false);
    }

    const repoResult = await fetchFleetState({ repo: "matrix", signal });
    assert.equal(repoResult.status, "ready");
    assert.deepEqual(requests, ["/api/ci/fleet/state", "/api/ci/fleet/state?repo=matrix"]);
    assert.equal(buildFleetStateUrl("  "), "/api/ci/fleet/state");

    globalThis.fetch = () => Promise.resolve(new Response("denied", { status: 403 }));
    assert.deepEqual(await fetchFleetState(), { status: "forbidden" });

    globalThis.fetch = () => Promise.resolve(new Response("unavailable", { status: 503 }));
    assert.deepEqual(await fetchFleetState(), { status: "unavailable" });

    globalThis.fetch = () => Promise.resolve(Response.json({ changes: [] }));
    const malformed = await fetchFleetState();
    assert.equal(malformed.status, "error");
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("normalizeFleetState fails closed on malformed root and detects truncation at >= limit", () => {
  assert.equal(normalizeFleetState(null), null);
  assert.equal(
    normalizeFleetState({ changes: [], jobs: [], workers: [], hosts: [], train: [] }),
    null,
  );

  const truncatedSnapshot = sampleFleetSnapshot(4);
  const truncation = detectFleetTruncation(truncatedSnapshot);
  assert.equal(truncation.truncated, true);
  assert.deepEqual(truncation.sections, ["changes", "jobs", "train"]);
  assert.equal(truncation.limit, 4);
});

test("projectChangesView filters by repo, state, risk tier, and search while computing approval flags", () => {
  const snapshot = sampleFleetSnapshot();
  assert.deepEqual(fleetRepos(snapshot), ["columbus", "matrix"]);

  const all = projectChangesView(snapshot, { repo: null, search: "" });
  assert.equal(all.counts.total, 4);
  assert.equal(all.counts.holding, 1);
  assert.equal(all.counts.blocked, 1);
  assert.equal(all.counts.integrated, 1);
  assert.equal(all.counts.pendingApproval, 2);

  const matrixOnly = projectChangesView(snapshot, {
    repo: "matrix",
    search: "chg-003",
    riskTier: "High",
  });
  assert.equal(matrixOnly.items.length, 1);
  assert.equal(matrixOnly.items[0]!.change.change_id, "chg-003");
  assert.equal(matrixOnly.items[0]!.dependsOnCount, 1);
  assert.equal(matrixOnly.items[0]!.needsCardeaApproval, true);
  assert.equal(matrixOnly.items[0]!.linkedJobs.length, 1);
  assert.equal(matrixOnly.items[0]!.cliStatusCommand, buildChangeStatusCli("chg-003"));
});

test("projectTrainView groups lanes by (repo, target_branch), builds speculative chains, and counts Holding isolation", () => {
  const snapshot = sampleFleetSnapshot();
  const train = projectTrainView(snapshot, { repo: null, search: "" });
  assert.equal(train.totals.lanes, 2);
  assert.equal(train.totals.activeJobs, 1);
  assert.equal(train.totals.holdingChanges, 1);
  assert.equal(train.totals.speculativeJobs, 1);

  const matrixLane = train.lanes.find((lane) => lane.repo === "matrix");
  assert.ok(matrixLane);
  assert.equal(matrixLane.activeDepth, 1);
  assert.equal(matrixLane.blockedCount, 1);
  assert.equal(matrixLane.speculativeChains.length, 2);
  const rootChain = matrixLane.speculativeChains.find((node) => node.job.job_id === "job-root");
  assert.ok(rootChain);
  assert.equal(rootChain.children.length, 1);
  assert.equal(rootChain.children[0]!.job.job_id, "job-spec-1");
  assert.equal(rootChain.children[0]!.depth, 1);

  const columbusLane = train.lanes.find((lane) => lane.repo === "columbus");
  assert.ok(columbusLane);
  assert.equal(columbusLane.holdingCount, 1);
});

test("projectWorkersView and projectFleetView preserve OVH runtime_only exclusion and host capacity rollups", () => {
  const snapshot = sampleFleetSnapshot();
  const workers = projectWorkersView(snapshot, { repo: null, search: "" });
  assert.equal(workers.totals.total, 3);
  assert.equal(workers.totals.buildCapable, 2);
  assert.equal(workers.totals.runtimeOnly, 1);
  assert.equal(workers.totals.maxNixJobs, 6);
  assert.equal(workers.totals.maxNixCores, 24);
  assert.equal(workers.totals.activeLeases, 1);

  const hawkWorker = workers.items.find((w) => w.worker.worker_id === "wrk-hawk-1");
  assert.ok(hawkWorker);
  assert.equal(hawkWorker.leasedCount, 1);
  assert.equal(hawkWorker.heavyLeasedCount, 1);

  const fleet = projectFleetView(snapshot, { repo: null, search: "" });
  assert.equal(fleet.totals.totalHosts, 3);
  assert.equal(fleet.totals.buildHosts, 2);
  assert.equal(fleet.totals.runtimeOnlyHosts, 1);
  const ovh = fleet.hosts.find((h) => h.hostId === "ovh");
  assert.ok(ovh);
  assert.equal(ovh.runtimeOnly, true);
  assert.equal(ovh.posture, "runtime_only");
});

test("projectReleasesView surfaces Integrated changes and standalone succeeded jobs with CLI verify hints", () => {
  const snapshot = sampleFleetSnapshot();
  const releases = projectReleasesView(snapshot, { repo: null, search: "" });
  assert.equal(releases.totals.integratedChanges, 1);
  assert.equal(releases.totals.completedBuildJobs, 2);
  assert.equal(releases.totals.reposRepresented, 2);
  assert.equal(releases.items.length, 2);

  const integrated = releases.items.find((item) => item.id === "chg-004");
  assert.ok(integrated);
  assert.equal(integrated.kind, "integrated_change");
  assert.equal(integrated.relatedJobs.length, 1);
  assert.equal(integrated.cliVerifyCommand, buildFleetStateCli("matrix"));

  const standalone = releases.items.find((item) => item.id === "job-columbus-build");
  assert.ok(standalone);
  assert.equal(standalone.kind, "completed_job");
  assert.equal(standalone.cliVerifyCommand, buildFleetStateCli("columbus"));
});

test("projectIncidentsView prioritizes Critical/High Cardea HITL approvals, Holding/Blocked changes, and reason-coded jobs", () => {
  const snapshot = sampleFleetSnapshot();
  const incidents = projectIncidentsView(snapshot, { repo: null, search: "" });
  assert.equal(incidents.counts.pendingApprovals, 2);
  assert.equal(incidents.pendingApprovals[0]!.change.risk_tier, "Critical");
  assert.equal(incidents.pendingApprovals[1]!.change.risk_tier, "High");
  assert.equal(incidents.counts.isolatedChanges, 2);
  assert.equal(incidents.counts.failedJobs, 1);
  assert.equal(incidents.failedJobs[0]!.job.reason_code, "GateFailed");
  assert.equal(incidents.counts.total, 3);

  const tabCounts = projectFleetOpsTabCounts(snapshot, { repo: null, search: "" });
  assert.deepEqual(tabCounts, {
    changes: 4,
    train: 2,
    workers: 3,
    releases: 2,
    fleet: 3,
    incidents: 3,
  });

  const empty: FleetStateSnapshot = {
    changes: [],
    jobs: [],
    workers: [],
    hosts: [],
    train: [],
    limit: 500,
  };
  assert.deepEqual(projectFleetOpsTabCounts(empty, { repo: null, search: "" }), {
    changes: 0,
    train: 0,
    workers: 0,
    releases: 0,
    fleet: 0,
    incidents: 0,
  });
});
