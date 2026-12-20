import { test } from "bun:test";
import { assert, assertEquals, assertThrows } from "../../../tools/test-assert.ts";
import {
  ActorSdkValidationError,
  ActorTestHarness,
  DEFAULT_RATE_LIMIT_MS,
  MAX_QUOTA_RESET_MS,
  ProviderPackError,
  evaluateDispatchEligibility,
  initialQuotaState,
  normalizeResetAtMs,
  onPostExpiryDispatchResult,
  proposeAccountWideLimit,
  proposeProviderDispatch,
  proposeRecordRateLimit,
  proposeSettleProbeAfterExpiry,
  recordAccountWideLimit,
  recordGroupRateLimit,
} from "../index.ts";

const accountId = "account";
const t1 = 100;
const t2 = 200;
const harness = () =>
  new ActorTestHarness({
    actorId: "quota",
    initialState: initialQuotaState(accountId),
    dailyCapMinor: 10,
  });

function dispatch(home: ReturnType<typeof harness>, group: string | null, nowMs: number) {
  const effectId = `send-${group}-${nowMs}`;
  return proposeProviderDispatch(
    home.snapshot,
    effectId,
    group,
    nowMs,
    { effectId, class: "idempotent", payload: { group } },
    3,
  );
}

function parked(
  home: ReturnType<typeof harness>,
  group: string | null,
  nowMs: number,
  untilMs: number,
) {
  const error = assertThrows(() => dispatch(home, group, nowMs), ProviderPackError);
  assertEquals([error.accountId, error.modelGroup, error.untilMs], [accountId, group, untilMs]);
}

test("req-a8k4mg separate deadlines admit C immediately, A at T1 and unknown models at T2", () => {
  const home = harness();
  const first = proposeRecordRateLimit(home.snapshot, "limit-A", "A", 0, t1);
  home.commit(first);
  home.commit(proposeRecordRateLimit(home.snapshot, "limit-B", "B", 0, t2));
  assert(home.commit(first).replay);
  assertEquals(home.snapshot.state, {
    accountId,
    holds: { A: t1, B: t2 },
    accountWideHoldUntilMs: null,
  });
  const a = { accountId, quotaGroup: "A", resetAtMs: t1 };
  const b = { accountId, quotaGroup: "B", resetAtMs: t2 };
  assertEquals(home.log[0].events, [{ event: "rate_limited", ...a }]);
  parked(home, "A", 0, t1);
  parked(home, "B", 0, t2);
  parked(home, null, 0, t2);
  assertEquals(home.effects, []);
  assertEquals(home.budget.reservedMinor, 0);

  const send = dispatch(home, "C", 0);
  home.commit(send);
  assert(home.commit(send).replay);
  assertEquals(home.effects.length, 1);
  assertEquals(home.budget.reservedMinor, 3);
  const generation = home.dispatchEffect("send-C-0", 0);
  assertEquals(home.settleEffect("send-C-0", generation, "applied", 2).refundMinor, 1);
  assertEquals(home.budget, { dailyCapMinor: 10, reservedMinor: 0, settledMinor: 2 });

  assertEquals(home.advanceClockAndFireWakes(t1 - 1), []);
  assertEquals(home.advanceClockAndFireWakes(t1), [{ atMs: t1, payload: a }]);
  home.commit(dispatch(home, "A", t1));
  parked(home, "B", t1, t2);
  parked(home, null, t1, t2);
  assertEquals(home.advanceClockAndFireWakes(t2), [{ atMs: t2, payload: b }]);
  home.commit(dispatch(home, null, t2));
  assertEquals(evaluateDispatchEligibility(home.snapshot.state, "B", t2), { eligible: true });
  assert(home.commit(first).replay);
  assertEquals(home.wakes, []);
});

test("an explicit account hold takes precedence, then group deadlines still apply", () => {
  const home = harness();
  home.commit(proposeRecordRateLimit(home.snapshot, "limit-B", "B", 0, t2));
  home.commit(proposeAccountWideLimit(home.snapshot, "all", 0, t1));
  for (const group of ["A", "B", "C", null]) parked(home, group, 0, t1);
  assertEquals(home.advanceClockAndFireWakes(t1), [
    { atMs: t1, payload: { accountId, quotaGroup: null, resetAtMs: t1 } },
  ]);
  home.commit(dispatch(home, "C", t1));
  home.commit(proposeSettleProbeAfterExpiry(home.snapshot, "clear", null, t1, false));
  assertEquals(home.snapshot.state.accountWideHoldUntilMs, null);
  parked(home, "B", t1, t2);
  parked(home, null, t1, t2);
});

test("resets default to one hour, accept exactly eight days and reject invalid clocks", () => {
  assertEquals(DEFAULT_RATE_LIMIT_MS, 3_600_000);
  assertEquals(MAX_QUOTA_RESET_MS, 8 * 86_400_000);
  const max = t1 + MAX_QUOTA_RESET_MS;
  assertEquals(normalizeResetAtMs(t1), t1 + DEFAULT_RATE_LIMIT_MS);
  assertEquals(normalizeResetAtMs(t1, null), t1 + DEFAULT_RATE_LIMIT_MS);
  assertEquals(normalizeResetAtMs(t1, max), max);
  assertEquals(normalizeResetAtMs(t1, max + 1), t1 + DEFAULT_RATE_LIMIT_MS);
  for (const reset of [0, t1 - 1, t1, NaN, t2 + 0.5])
    assertThrows(() => normalizeResetAtMs(t1, reset), ActorSdkValidationError);
  assertThrows(() => normalizeResetAtMs(Number.MAX_SAFE_INTEGER), ActorSdkValidationError);
});

test("holds only extend and arbitrary identifiers remain isolated by account and group", () => {
  const empty = initialQuotaState(accountId);
  assertThrows(() => recordGroupRateLimit(empty, "  ", 0), ActorSdkValidationError);
  for (const group of ["__proto__", "constructor", "custom/group"]) {
    const held = recordGroupRateLimit(empty, group, 0, t2);
    assertEquals(recordGroupRateLimit(held, group, 1, t1), held);
    assertEquals(evaluateDispatchEligibility(held, group, 1), { eligible: false, untilMs: t2 });
    assertEquals(evaluateDispatchEligibility(initialQuotaState("other"), group, 1), {
      eligible: true,
    });
    assertEquals(onPostExpiryDispatchResult(held, group, t2, false), empty);
  }
  assertEquals(empty.holds, {});
  const all = recordAccountWideLimit(empty, 0, t2);
  assertEquals(recordAccountWideLimit(all, 1, t1), all);
});

test("an exhausted probe extends its group and recovery clears only that group", () => {
  const home = harness();
  home.commit(proposeRecordRateLimit(home.snapshot, "limit", "A", 0, t1));
  home.commit(proposeRecordRateLimit(home.snapshot, "other", "B", 0, t2 + 1));
  home.advanceClockAndFireWakes(t1);
  home.commit(dispatch(home, "A", t1));
  const extend = proposeSettleProbeAfterExpiry(home.snapshot, "extend", "A", t1, true, t2);
  home.commit(extend);
  assert(home.commit(extend).replay);
  home.commit(proposeSettleProbeAfterExpiry(home.snapshot, "late", "A", t1, false));
  parked(home, "A", t1, t2);
  assertEquals(home.advanceClockAndFireWakes(t2), [
    { atMs: t2, payload: { accountId, quotaGroup: "A", resetAtMs: t2 } },
  ]);
  home.commit(dispatch(home, "A", t2));
  home.commit(proposeSettleProbeAfterExpiry(home.snapshot, "clear", "A", t2, false));
  assertEquals(home.snapshot.state.holds, { B: t2 + 1 });
  assertEquals(home.wakes.length, 1);
});

test("version conflicts and budget refusals cannot reserve a dispatch", () => {
  const home = harness();
  const stale = dispatch(home, "A", 0);
  home.commit(proposeRecordRateLimit(home.snapshot, "limit", "A", 0));
  assertThrows(() => home.commit(stale), ActorSdkValidationError, "expectedVersion");
  const expensive = proposeProviderDispatch(
    home.snapshot,
    "cost",
    "C",
    0,
    { effectId: "cost", class: "authoritative", payload: null },
    11,
  );
  assertThrows(() => home.commit(expensive), ActorSdkValidationError, "reservedMinor");
  assertEquals(home.log.length, 1);
  assertEquals(home.effects, []);
  assertEquals(home.budget.reservedMinor, 0);
});

test("an earlier wake cannot clear a renewed hold, and exhausted usage can omit its reset", () => {
  const home = harness();
  home.commit(proposeRecordRateLimit(home.snapshot, "first", "A", 0, t1));
  home.commit(proposeRecordRateLimit(home.snapshot, "renew", "A", 0, t2));
  assertEquals(home.advanceClockAndFireWakes(t1).length, 1);
  home.commit(proposeSettleProbeAfterExpiry(home.snapshot, "stale", "A", t1, false));
  parked(home, "A", t1, t2);
  home.advanceClockAndFireWakes(t2);
  home.commit(proposeSettleProbeAfterExpiry(home.snapshot, "extend", "A", t2, true));
  parked(home, null, t2, t2 + DEFAULT_RATE_LIMIT_MS);
  assertEquals(
    home.wakes.map((wake) => wake.atMs),
    [t2 + DEFAULT_RATE_LIMIT_MS],
  );
});
