import { test } from "bun:test";
import { assert, assertEquals, assertStrictEquals } from "../../tools/test-assert.ts";
import {
  attentionCount,
  deriveSyncPhase,
  deriveSyncStatus,
  ordinal,
  mobileReconnectPending,
  presentedSyncPhase,
  relativeAge,
  SYNC_OFFLINE_NOTICE_MS,
  SYNC_OUTAGE_NOTICE_FAILURES,
  SYNC_OUTAGE_NOTICE_MS,
  SYNC_PRESENTATION_DEBOUNCE_MS,
  SYNC_RECOVERED_FLASH_MS,
  syncNoticeDelay,
  syncStatusDetail,
  syncStatusLabel,
  type SyncStatusInput,
  syncStatusTone,
  withHeld,
} from "./syncStatus.ts";

const base: SyncStatusInput = {
  connected: true,
  socket: "open",
  online: true,
  attempts: 0,
  pausedForAuth: false,
  fenced: false,
  silenceMs: 0,
  outbox: { pending: 0, held: 0, sessions: [] },
  updateReady: false,
};

test("deriveSyncPhase orders fences, auth, liveness, capacity and outages", () => {
  assertEquals(deriveSyncPhase(base), "live");
  assertEquals(deriveSyncPhase({ ...base, silenceMs: 31_000 }), "degraded");
  assertEquals(deriveSyncPhase({ ...base, fenced: true }), "fenced");
  assertEquals(deriveSyncPhase({ ...base, pausedForAuth: true }), "auth_required");
  assertEquals(
    deriveSyncPhase({ ...base, connected: false, socket: "connecting", attempts: 1 }),
    "connecting",
  );
  assertEquals(
    deriveSyncPhase({ ...base, connected: false, socket: "none", attempts: 2 }),
    "unreachable",
  );
  assertEquals(
    deriveSyncPhase({ ...base, connected: false, socket: "none", online: false }),
    "offline",
  );
  assertEquals(
    deriveSyncPhase({ ...base, connected: false, socket: "none", capacity: "waiting" }),
    "waiting",
  );
  // An admitted socket outranks a stale capacity notice.
  assertEquals(deriveSyncPhase({ ...base, capacity: "waiting" }), "live");
});

test("deriveSyncStatus keeps `since` across same-phase updates and preserves identity", () => {
  const first = deriveSyncStatus({ ...base, connected: false, socket: "connecting", attempts: 1 }, undefined, 1000);
  assertEquals(first.phase, "connecting");
  assertEquals(first.since, 1000);
  const second = deriveSyncStatus(
    { ...base, connected: false, socket: "connecting", attempts: 1 },
    first,
    5000,
  );
  assertStrictEquals(second, first);
  const withRetry = deriveSyncStatus(
    { ...base, connected: false, socket: "none", attempts: 1, retryAt: 9000 },
    second,
    6000,
  );
  assertEquals(withRetry.since, 1000);
  assertEquals(withRetry.retryAt, 9000);
  const live = deriveSyncStatus(base, withRetry, 7000);
  assertEquals(live.phase, "live");
  assertEquals(live.since, 7000);
  assertEquals(live.retryAt, undefined);
});

test("labels are compact and count what matters", () => {
  const now = 10_000;
  const offline = deriveSyncStatus(
    { ...base, connected: false, socket: "none", online: false, outbox: { pending: 2, held: 0, sessions: ["a"] } },
    undefined,
    now,
  );
  assertEquals(syncStatusLabel(offline, now), "Offline · 2 queued");
  const waiting = deriveSyncStatus(
    { ...base, connected: false, socket: "none", capacity: "waiting", position: 2 },
    undefined,
    now,
  );
  assertEquals(syncStatusLabel(waiting, now), "Waiting for a seat (2nd)");
  const retry = deriveSyncStatus(
    { ...base, connected: false, socket: "none", attempts: 1, retryAt: now + 4_200 },
    undefined,
    now,
  );
  assertEquals(syncStatusLabel(retry, now), "Reconnecting in 5 s");
  const attention = deriveSyncStatus(
    { ...base, outbox: { pending: 1, held: 1, sessions: ["a"] } },
    undefined,
    now,
  );
  assertEquals(syncStatusLabel(attention, now), "1 message needs attention");
  assertEquals(syncStatusLabel(deriveSyncStatus(base, undefined, now), now), null);
  assertEquals(ordinal(1), "1st");
  assertEquals(ordinal(12), "12th");
  assertEquals(ordinal(23), "23rd");
  assertEquals(relativeAge(now - 10_000, now), "just now");
  assertEquals(relativeAge(now - 180_000, now), "3 min ago");
  assertEquals(relativeAge(now - 3_600_000, now), "1 hour ago");
  assertEquals(relativeAge(undefined, now), null);
});

test("an outage earns a notice only after repeated failed reconnects, then stays until recovery", () => {
  const start = 1000;
  const down = { ...base, connected: false, socket: "none" } as const;
  const lost = deriveSyncStatus({ ...down, attempts: 1 }, deriveSyncStatus(base, undefined, 0), start);
  // A phase change inside one outage does not restart its clock.
  const retried = deriveSyncStatus({ ...down, attempts: 2 }, lost, start + 3000);
  assertEquals(retried.phase, "unreachable");
  assertEquals(retried.since, start + 3000);
  assertEquals(retried.outageSince, start);
  // Time alone is not enough: a page resumed after a long sleep retries first.
  assertEquals(syncNoticeDelay(retried, start + 600_000), null);
  assertEquals(presentedSyncPhase(retried, null, undefined, start + 600_000), null);
  // Failures alone are not enough: a Controller restart refuses several dials.
  const failed = deriveSyncStatus({ ...down, attempts: SYNC_OUTAGE_NOTICE_FAILURES }, retried, start + 7000);
  assertEquals(syncNoticeDelay(failed, start + 7000), SYNC_OUTAGE_NOTICE_MS - 7000);
  assertEquals(presentedSyncPhase(failed, null, undefined, start + SYNC_OUTAGE_NOTICE_MS - 1), null);
  assertEquals(
    presentedSyncPhase(failed, null, undefined, start + SYNC_OUTAGE_NOTICE_MS),
    "unreachable",
  );
  // Once shown, any later phase of the same outage keeps it.
  const offline = deriveSyncStatus({ ...down, online: false, attempts: 4 }, failed, start + 30_000);
  assertEquals(presentedSyncPhase(offline, "unreachable", undefined, start + 30_000), "offline");
  const recoveredAt = start + 31_000;
  const live = deriveSyncStatus(base, offline, recoveredAt);
  assertEquals(live.failures, 0);
  assertEquals(presentedSyncPhase(live, "offline", recoveredAt, recoveredAt + 100), "recovered");
  assertEquals(
    presentedSyncPhase(live, "offline", recoveredAt, recoveredAt + SYNC_RECOVERED_FLASH_MS),
    null,
  );
  // The next outage starts its own clock.
  assertEquals(
    deriveSyncStatus({ ...down, attempts: 1 }, live, recoveredAt + 5000).outageSince,
    recoveredAt + 5000,
  );
  const held = deriveSyncStatus({ ...base, outbox: { pending: 0, held: 1, sessions: ["a"] } }, live, start + 90_000);
  assertEquals(presentedSyncPhase(held, null, undefined, start + 90_000), "live");
  assertEquals(presentedSyncPhase(lost, "live", undefined, start), null);
});

test("settled states are presented without waiting for reconnect attempts", () => {
  const down = { ...base, connected: false, socket: "none" } as const;
  const delay = (input: Partial<SyncStatusInput>) =>
    syncNoticeDelay(deriveSyncStatus({ ...down, ...input }, undefined, 0), 0);
  assertEquals(delay({ pausedForAuth: true }), SYNC_PRESENTATION_DEBOUNCE_MS);
  assertEquals(delay({ fenced: true }), SYNC_PRESENTATION_DEBOUNCE_MS);
  assertEquals(delay({ capacity: "waiting" }), SYNC_PRESENTATION_DEBOUNCE_MS);
  assertEquals(delay({ online: false }), SYNC_OFFLINE_NOTICE_MS);
  // A silent but open socket has not failed; its duration decides.
  assertEquals(delay({ connected: true, socket: "open", silenceMs: 31_000 }), SYNC_OUTAGE_NOTICE_MS);
  assertEquals(syncNoticeDelay(deriveSyncStatus(base, undefined, 0), 60_000), null);
});

test("a service whose own state is old is told soon, a slow answer is not", () => {
  const at = (behindMs: number) => deriveSyncStatus({ ...base, behindMs }, undefined, 0);
  assertEquals(at(11_000).phase, "live");
  assertEquals(at(13_000).phase, "degraded");
  assertEquals(syncNoticeDelay(at(13_000), 0), SYNC_PRESENTATION_DEBOUNCE_MS);
});

test("attention counts held rows outside the opened session that were not dismissed", () => {
  const sessions = [
    { id: "a", ids: ["m1", "m2"] },
    { id: "b", ids: ["m3"] },
  ];
  assertEquals(attentionCount(sessions, "a", new Set()), 1);
  assertEquals(attentionCount(sessions, "c", new Set()), 3);
  assertEquals(attentionCount(sessions, null, new Set(["m1", "m3"])), 1);
  assertEquals(attentionCount(sessions, "b", new Set(["m1", "m2"])), 0);
  assertEquals(attentionCount([], "a", new Set()), 0);
});

test("withHeld keeps identity when the held count is unchanged", () => {
  const status = deriveSyncStatus(base, undefined, 1_000);
  assertStrictEquals(withHeld(status, status.outbox.held), status);
  const adjusted = withHeld(status, 2);
  assertEquals(adjusted.outbox.held, 2);
  assertEquals(adjusted.phase, status.phase);
});

test("an unanswered server is named apart from a device without network", () => {
  const now = 10_000;
  const unreachable = deriveSyncStatus(
    {
      ...base,
      connected: false,
      socket: "none",
      attempts: 3,
      retryAt: now + 4_000,
      outbox: { pending: 1, held: 0, sessions: ["a"] },
    },
    undefined,
    now,
  );
  assertEquals(unreachable.phase, "unreachable");
  // The countdown survives so the surface can say when the next try is.
  assertEquals(unreachable.retryAt, now + 4_000);
  assertEquals(syncStatusLabel(unreachable, now), "Can't reach Matrix · 1 queued");
  assert(syncStatusDetail(unreachable, now).includes("server is not answering"));
  assertEquals(syncStatusTone("unreachable"), "warning");

  // No network outranks attempt counting: the device is the thing to check.
  const offline = deriveSyncStatus(
    { ...base, connected: false, socket: "none", online: false, attempts: 5 },
    undefined,
    now,
  );
  assertEquals(offline.phase, "offline");
  assert(syncStatusDetail(offline, now).includes("check its network"));
});

test("a lost phone route shows reconnect progress between handoff and outage", () => {
  const down = deriveSyncStatus(
    { ...base, connected: false, socket: "none", attempts: 3, lastLiveAt: 90 },
    undefined,
    100,
  );
  assertEquals(mobileReconnectPending(down, 5099), false);
  assertEquals(mobileReconnectPending(down, 5100), true);
  assertEquals(mobileReconnectPending(down, 20100), false);
  assertEquals(mobileReconnectPending({ ...down, failures: 1 }, 9000), false);
  assertEquals(mobileReconnectPending({ ...down, phase: "auth_required" }, 9000), false);
  assertEquals(mobileReconnectPending({ ...down, phase: "live" }, 9000), false);
});

test("a broken connection blocking a send earns early phone feedback", () => {
  const down = deriveSyncStatus(
    { ...base, connected: false, socket: "none", attempts: 1, lastLiveAt: 90,
      outbox: { pending: 1, held: 0, sessions: ["a"] } },
    undefined,
    100,
  );
  assertEquals(mobileReconnectPending(down, 399), false);
  assertEquals(mobileReconnectPending(down, 400), true);
  assertEquals(mobileReconnectPending({ ...down, phase: "offline" }, 400), true);
  assertEquals(mobileReconnectPending({ ...down, failures: 0 }, 1500), false);
  assertEquals(mobileReconnectPending({ ...down, phase: "waiting" }, 1500), false);
  assertEquals(mobileReconnectPending({ ...down, phase: "auth_required" }, 1500), false);
  assertEquals(mobileReconnectPending({ ...down, outbox: { pending: 0, held: 1, sessions: ["a"] } }, 1500), false);
});
