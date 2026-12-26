import { test } from "bun:test";
import { readFileSync } from "node:fs";
import { assert, assertEquals, assertThrows } from "../../../tools/test-assert.ts";
import {
  buildSessionSupervisorPack,
  packPath,
} from "../../../tools/build-session-supervisor-pack.ts";
import { ActorSdkValidationError, ActorTestHarness } from "../index.ts";
import {
  DELEGATED_QUOTA_WAIT_MS,
  proposeSupervision,
  SUPERVISOR_COMPONENT_ID,
  type QuotaHoldFact,
  type SupervisionSnapshot,
  type SupervisorState,
} from "./supervisor.ts";

const NOW = 1_700_000_000_000;
const RESET = NOW + 3_600_000;

const NO_HOLD: QuotaHoldFact = {
  status: "none",
  accountId: null,
  providerId: null,
  quotaGroup: null,
  causeId: null,
  causeEpoch: null,
  reason: null,
  resetAtMs: null,
  observedAtMs: NOW,
};

const CONFIRMED_HOLD: QuotaHoldFact = {
  status: "confirmed",
  accountId: "acct-alpha",
  providerId: "antigravity",
  quotaGroup: "gemini",
  causeId: "acct:acct-alpha:gemini",
  causeEpoch: `until:${RESET}`,
  reason: "Gemini quota hold active",
  resetAtMs: RESET,
  observedAtMs: NOW,
};

function makeSnapshot(overrides: Partial<SupervisionSnapshot> = {}): SupervisionSnapshot {
  return {
    type: "observe",
    sessionId: "sess-1",
    incarnation: 1_699_999_000_000,
    clearGen: 0,
    sessionRev: 1,
    accountControlRev: 1,
    nowMs: NOW,
    isReplay: false,
    hasWaitingWork: false,
    quotaHold: NO_HOLD,
    watchedChildren: [],
    usableAgents: [
      {
        agentId: "agent-codex",
        name: "Codex Main",
        providerId: "codex",
        accountId: "acct-codex",
      },
    ],
    ...overrides,
  };
}

function makeHarness(sessionId = "sess-1") {
  return new ActorTestHarness<SupervisorState | null>({
    actorId: `supervisor:${sessionId}`,
    initialState: null,
    dailyCapMinor: 0,
  });
}

test("Case 1: confirmed quota hold with waiting work surfaces notice and proposes one notification", () => {
  const home = makeHarness();
  const first = proposeSupervision(
    home.snapshot,
    "obs-1",
    makeSnapshot({ hasWaitingWork: true, quotaHold: CONFIRMED_HOLD }),
  );
  home.commit(first);
  assertEquals(home.effects, []);
  assertEquals(first.messages, []);
  assertEquals(home.wakes, []);
  assertEquals(home.snapshot.state?.notice?.caseKind, "session_quota_hold");
  assertEquals(home.snapshot.state?.notice?.resetAtMs, RESET);
  assertEquals(home.snapshot.state?.notice?.usableAgents.length, 1);
  assertEquals(home.snapshot.state?.pendingNotifications.length, 1);
  assertEquals(home.snapshot.state?.pendingNotifications[0]?.causeId, CONFIRMED_HOLD.causeId);

  // Repeated observation for the same cause does not re-notify.
  const second = proposeSupervision(
    home.snapshot,
    "obs-2",
    makeSnapshot({ sessionRev: 2, hasWaitingWork: true, quotaHold: CONFIRMED_HOLD }),
  );
  home.commit(second);
  assertEquals(home.snapshot.state?.notice?.caseKind, "session_quota_hold");
  assertEquals(home.snapshot.state?.pendingNotifications, []);

  // Ending the hold clears the notice and emits nothing.
  const ended = proposeSupervision(
    home.snapshot,
    "obs-3",
    makeSnapshot({ sessionRev: 3, accountControlRev: 2, hasWaitingWork: true, quotaHold: NO_HOLD }),
  );
  home.commit(ended);
  assertEquals(home.snapshot.state?.notice === null, true);
  assertEquals(home.snapshot.state?.pendingNotifications, []);
});

test("idle session, unknown facts, and expired holds stay inert", () => {
  const home = makeHarness();
  home.commit(
    proposeSupervision(
      home.snapshot,
      "idle",
      makeSnapshot({ hasWaitingWork: false, quotaHold: CONFIRMED_HOLD }),
    ),
  );
  assertEquals(home.snapshot.state?.notice === null, true);
  assertEquals(home.snapshot.state?.pendingNotifications, []);

  home.commit(
    proposeSupervision(
      home.snapshot,
      "unknown",
      makeSnapshot({
        sessionRev: 2,
        hasWaitingWork: true,
        quotaHold: { ...CONFIRMED_HOLD, status: "unknown" },
      }),
    ),
  );
  assertEquals(home.snapshot.state?.notice === null, true);
  assertEquals(home.snapshot.state?.pendingNotifications, []);

  home.commit(
    proposeSupervision(
      home.snapshot,
      "expired",
      makeSnapshot({
        sessionRev: 3,
        hasWaitingWork: true,
        quotaHold: { ...CONFIRMED_HOLD, resetAtMs: NOW },
      }),
    ),
  );
  assertEquals(home.snapshot.state?.notice === null, true);
  assertEquals(home.snapshot.state?.pendingNotifications, []);
});

test("Case 2: delegated child waiting >= 10m on confirmed quota hold notifies parent once", () => {
  const home = makeHarness();
  const childWatch = {
    childSessionId: "child-1",
    childTitle: "Worker A",
    promptId: "q-1",
    taskId: "task-a",
    startedAtMs: NOW - (DELEGATED_QUOTA_WAIT_MS - 1_000),
    promptStillQueued: true,
    quotaHold: CONFIRMED_HOLD,
  };

  // Below 10 minutes: stays quiet.
  home.commit(
    proposeSupervision(
      home.snapshot,
      "before-10m",
      makeSnapshot({ watchedChildren: [childWatch] }),
    ),
  );
  assertEquals(home.snapshot.state?.notice === null, true);
  assertEquals(home.snapshot.state?.pendingNotifications, []);

  // At 10 minutes: fires Case 2 once.
  home.commit(
    proposeSupervision(
      home.snapshot,
      "at-10m",
      makeSnapshot({
        sessionRev: 2,
        watchedChildren: [{ ...childWatch, startedAtMs: NOW - DELEGATED_QUOTA_WAIT_MS }],
      }),
    ),
  );
  assertEquals(home.snapshot.state?.notice?.caseKind, "delegated_quota_hold");
  assertEquals(home.snapshot.state?.notice?.delegatedChildren.length, 1);
  assertEquals(home.snapshot.state?.pendingNotifications.length, 1);

  // Prompt no longer queued or invalid future startedAtMs clears notice.
  home.commit(
    proposeSupervision(
      home.snapshot,
      "future-ts",
      makeSnapshot({
        sessionRev: 3,
        watchedChildren: [{ ...childWatch, startedAtMs: NOW + 5_000 }],
      }),
    ),
  );
  assertEquals(home.snapshot.state?.notice === null, true);
  assertEquals(home.snapshot.state?.pendingNotifications, []);
});

test("replay, stale revisions, wrong sessionId, and clearGen are handled safely", () => {
  const home = makeHarness();
  // Replay records notice and cause without emitting a notification.
  home.commit(
    proposeSupervision(
      home.snapshot,
      "replay-1",
      makeSnapshot({ isReplay: true, hasWaitingWork: true, quotaHold: CONFIRMED_HOLD }),
    ),
  );
  assertEquals(home.snapshot.state?.notice?.caseKind, "session_quota_hold");
  assertEquals(home.snapshot.state?.pendingNotifications, []);

  // Subsequent non-replay for same cause still suppresses duplicate notification.
  home.commit(
    proposeSupervision(
      home.snapshot,
      "live-2",
      makeSnapshot({
        sessionRev: 2,
        isReplay: false,
        hasWaitingWork: true,
        quotaHold: CONFIRMED_HOLD,
      }),
    ),
  );
  assertEquals(home.snapshot.state?.pendingNotifications, []);

  // Stale revision is ignored without losing state.
  home.commit(
    proposeSupervision(
      home.snapshot,
      "stale-rev",
      makeSnapshot({ sessionRev: 1, hasWaitingWork: false, quotaHold: NO_HOLD }),
    ),
  );
  assertEquals(home.snapshot.state?.lastSessionRev, 2);
  assertEquals(home.snapshot.state?.notice?.caseKind, "session_quota_hold");

  // Clear bumps clearGen and resets open notice even if sessionRev restarts at 1.
  home.commit(
    proposeSupervision(
      home.snapshot,
      "cleared",
      makeSnapshot({ clearGen: 1, sessionRev: 1, hasWaitingWork: false, quotaHold: NO_HOLD }),
    ),
  );
  assertEquals(home.snapshot.state?.clearGen, 1);
  assertEquals(home.snapshot.state?.notice === null, true);

  // Stale pre-clear snapshot is ignored.
  home.commit(
    proposeSupervision(
      home.snapshot,
      "pre-clear-stale",
      makeSnapshot({
        clearGen: 0,
        sessionRev: 99,
        hasWaitingWork: true,
        quotaHold: CONFIRMED_HOLD,
      }),
    ),
  );
  assertEquals(home.snapshot.state?.clearGen, 1);
  assertEquals(home.snapshot.state?.notice === null, true);

  // Wrong sessionId is refused.
  assertThrows(
    () => proposeSupervision(home.snapshot, "wrong-id", makeSnapshot({ sessionId: "sess-other" })),
    ActorSdkValidationError,
  );
});

test("Finding 1: switching session account with lower accountControlRev applies and stale rev flags unapplied", () => {
  const home = makeHarness();
  home.commit(
    proposeSupervision(
      home.snapshot,
      "acct-a-turn",
      makeSnapshot({
        accountId: "acct-alpha",
        sessionRev: 1,
        accountControlRev: 10,
        hasWaitingWork: true,
        quotaHold: CONFIRMED_HOLD,
      }),
    ),
  );
  assertEquals(home.snapshot.state?.lastAccountId, "acct-alpha");
  assertEquals(home.snapshot.state?.lastObservationApplied, true);

  // Switching to another account whose accountControlRev is lower (1 < 10) MUST apply.
  const betaHold: QuotaHoldFact = {
    ...CONFIRMED_HOLD,
    accountId: "acct-beta",
    causeId: "outage:antigravity:acct-beta:gemini",
  };
  home.commit(
    proposeSupervision(
      home.snapshot,
      "acct-b-turn",
      makeSnapshot({
        accountId: "acct-beta",
        sessionRev: 2,
        accountControlRev: 1,
        hasWaitingWork: true,
        quotaHold: betaHold,
      }),
    ),
  );
  assertEquals(home.snapshot.state?.lastSessionRev, 2);
  assertEquals(home.snapshot.state?.lastAccountId, "acct-beta");
  assertEquals(home.snapshot.state?.lastAccountControlRev, 1);
  assertEquals(home.snapshot.state?.notice?.accountId, "acct-beta");
  assertEquals(home.snapshot.state?.lastObservationApplied, true);

  // Stale revision on same account marks lastObservationApplied = false so Rust never caches it.
  home.commit(
    proposeSupervision(
      home.snapshot,
      "stale-after-b",
      makeSnapshot({
        accountId: "acct-beta",
        sessionRev: 1,
        accountControlRev: 1,
        hasWaitingWork: false,
        quotaHold: NO_HOLD,
      }),
    ),
  );
  assertEquals(home.snapshot.state?.lastObservationApplied, false);
});

test("committed session-supervisor Pack artifact matches source build", async () => {
  const built = await buildSessionSupervisorPack();
  const parsed: unknown = JSON.parse(built);
  assert(
    parsed !== null &&
      typeof parsed === "object" &&
      "component_id" in parsed &&
      "capabilities" in parsed &&
      "generation_id" in parsed,
  );
  assertEquals(parsed.component_id, SUPERVISOR_COMPONENT_ID);
  assertEquals(parsed.capabilities, ["read"]);
  assert(typeof parsed.generation_id === "string" && parsed.generation_id.length === 64);
  assertEquals(readFileSync(packPath, "utf8"), built);
});
