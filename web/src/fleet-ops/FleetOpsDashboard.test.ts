import { test } from "bun:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { FleetOpsDashboardView } from "./FleetOpsDashboard";
import { detectFleetTruncation, type FleetStateSnapshot } from "./fleetOpsApi";
import {
  FLEET_OPS_TABS,
  fleetRepos,
  projectChangesView,
  projectFleetOpsTabCounts,
  projectFleetView,
  projectIncidentsView,
  projectReleasesView,
  projectTrainView,
  projectWorkersView,
  type FleetOpsTab,
} from "./fleetOpsModel";
import { sampleFleetSnapshot } from "./fleetOpsModel.test";
import type { FleetOpsController } from "./useFleetOpsDashboard";

const MUTATION_PATTERN =
  /<form\b|contenteditable="true"|type="submit"|type="checkbox"|>\s*(Merge|Retry|Restart|Cancel|Approve|Withdraw|Reject|Delete|Reset|Trigger|Deploy|Promote|Revise)\s*</i;

function assertStrictlyReadOnly(html: string, label: string): void {
  assert.doesNotMatch(html, MUTATION_PATTERN, `mutation control leaked in ${label}`);
}

function makeController(
  snapshot: FleetStateSnapshot | null,
  overrides: Partial<FleetOpsController> = {},
): FleetOpsController {
  const repo = overrides.repo ?? null;
  const search = overrides.search ?? "";
  const changeState = overrides.changeState ?? "all";
  const riskTier = overrides.riskTier ?? "all";
  const filter = { repo, search, changeState, riskTier };
  const truncation = snapshot
    ? detectFleetTruncation(snapshot)
    : { truncated: false, sections: [], limit: 500 };

  return {
    tab: "changes",
    setTab: () => {},
    repo,
    setRepo: () => {},
    knownRepos: snapshot ? fleetRepos(snapshot) : [],
    search,
    setSearch: () => {},
    changeState,
    setChangeState: () => {},
    riskTier,
    setRiskTier: () => {},
    selectedChangeId: null,
    toggleChangeDetail: () => {},
    read: snapshot
      ? {
          status: "ready",
          data: snapshot,
          truncation,
          fetchedAtMs: Date.UTC(2026, 11, 13, 10, 35, 0),
        }
      : { status: "unavailable" },
    snapshot,
    truncation,
    fetchedAtMs: snapshot ? Date.UTC(2026, 11, 13, 10, 35, 0) : null,
    projections: snapshot
      ? {
          tabCounts: projectFleetOpsTabCounts(snapshot, filter),
          changes: projectChangesView(snapshot, filter),
          train: projectTrainView(snapshot, filter),
          workers: projectWorkersView(snapshot, filter),
          releases: projectReleasesView(snapshot, filter),
          fleet: projectFleetView(snapshot, filter),
          incidents: projectIncidentsView(snapshot, filter),
        }
      : null,
    cliClipboard: { copy: () => {}, feedback: null },
    refresh: () => {},
    ...overrides,
  };
}

test("all 6 Fleet CI/CD Ops views render high-density projections and remain strictly read-only", () => {
  const snapshot = sampleFleetSnapshot();

  const expectedByTab: Record<FleetOpsTab, string[]> = {
    changes: [
      "Read-Only Projection",
      "chg-001",
      "chg-002",
      "Critical",
      "Holding",
      "depends_on: 1",
      "Cardea approval required",
      "1111111111222222222233333333334444444444",
      "matrix change status chg-001",
    ],
    train: [
      "Speculative job chains",
      "speculates on job-root",
      "Holding isolation: 1",
      "job-spec-1",
      "matrix fleet state --repo matrix",
    ],
    workers: [
      "wrk-hawk-1",
      "wrk-falcon-1",
      "wrk-ovh-edge",
      "runtime_only · builds excluded",
      "x86_64-linux",
      "16 cores",
    ],
    releases: [
      "chg-004",
      "aa49054bc3f96a20535da79b82668692de290b7b",
      "job-columbus-build",
      "matrix fleet state --repo matrix",
      "matrix fleet state --repo columbus",
    ],
    fleet: [
      "hawk",
      "falcon",
      "ovh",
      "Build-capable host",
      "runtime_only · CI builds excluded",
      "Min CPU free",
      "35%",
      "32 GiB",
    ],
    incidents: [
      "Pending Cardea HITL approvals",
      "Holding &amp; Blocked changes",
      "Failed &amp; reason-coded CI jobs",
      "Cardea HITL required",
      "GateFailed",
      "chg-002",
      "chg-003",
    ],
  };

  for (const { value: tab } of FLEET_OPS_TABS) {
    const html = renderToStaticMarkup(
      createElement(FleetOpsDashboardView, {
        controller: makeController(snapshot, {
          tab,
          selectedChangeId: tab === "changes" ? "chg-001" : null,
        }),
        compact: tab === "fleet" || tab === "incidents",
      }),
    );
    assert.ok(html.includes(`data-fleet-ops-tab="${tab}"`), tab);
    for (const expected of expectedByTab[tab]) {
      assert.ok(html.includes(expected), `tab ${tab} missing "${expected}"`);
    }
    assertStrictlyReadOnly(html, tab);
  }
});

test("truncation notice, empty state CLI hint, and unavailable/forbidden errors render cleanly without network fetches", () => {
  const originalFetch = globalThis.fetch;
  let fetchCalls = 0;
  globalThis.fetch = () => {
    fetchCalls += 1;
    throw new Error("pure view render must never call fetch");
  };

  try {
    const truncatedHtml = renderToStaticMarkup(
      createElement(FleetOpsDashboardView, {
        controller: makeController(sampleFleetSnapshot(4), { tab: "changes" }),
      }),
    );
    assert.ok(truncatedHtml.includes("Truncated fleet state projection"));
    assert.ok(truncatedHtml.includes("changes, jobs, train"));
    assertStrictlyReadOnly(truncatedHtml, "truncated");

    const emptySnapshot: FleetStateSnapshot = {
      changes: [],
      jobs: [],
      workers: [],
      hosts: [],
      train: [],
      limit: 500,
    };
    const emptyHtml = renderToStaticMarkup(
      createElement(FleetOpsDashboardView, {
        controller: makeController(emptySnapshot, { tab: "changes" }),
      }),
    );
    assert.ok(emptyHtml.includes("No changes match the active projection filters"));
    assert.ok(emptyHtml.includes("matrix fleet state"));
    assertStrictlyReadOnly(emptyHtml, "empty");

    const forbiddenHtml = renderToStaticMarkup(
      createElement(FleetOpsDashboardView, {
        controller: makeController(null, { read: { status: "forbidden" } }),
      }),
    );
    assert.ok(forbiddenHtml.includes("Operators only"));
    assertStrictlyReadOnly(forbiddenHtml, "forbidden");

    const unavailableHtml = renderToStaticMarkup(
      createElement(FleetOpsDashboardView, {
        controller: makeController(null, { read: { status: "unavailable" } }),
      }),
    );
    assert.ok(unavailableHtml.includes("Fleet CI/CD projection unavailable"));
    assert.ok(unavailableHtml.includes("matrix fleet state"));
    assertStrictlyReadOnly(unavailableHtml, "unavailable");

    assert.equal(fetchCalls, 0);
  } finally {
    globalThis.fetch = originalFetch;
  }
});
