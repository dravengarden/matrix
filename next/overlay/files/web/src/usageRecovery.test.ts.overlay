import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import { type ClientFailure, classifyReadFailure } from "./networkRecovery";
import {
  createUsageSync,
  receivedUsageFreshness,
  usageScheduleStatus,
} from "./usage/usageRecovery";
import { recoveryFixture } from "./usage/recoveryClock.fixture";
import { readUsage, readUsageExecutors, type UsageExecutionSettings } from "./usageApi";
import type { UsageSnapshot } from "./usageLimits";

const snapshotAt = (now: number): UsageSnapshot => ({
  providers: [
    {
      provider: "anthropic",
      source: "fixture",
      status: "available",
      observed_at_ms: now - 28 * 60_000,
      rate_limits: { remaining: 25 },
    },
  ],
  refreshed_at_ms: now - 28 * 60_000,
  refresh_interval_ms: 300_000,
  next_refresh_at_ms: now - 60_000,
});

test("the header uses Controller progress or a future schedule, never a perpetual 0m", () => {
  const now = 1_700_000_000_000;
  const snapshot = snapshotAt(now);
  const network = classifyReadFailure(new TypeError("Load failed"), "fallback");
  assertEquals(usageScheduleStatus(snapshot, false, [], now), "Refresh delayed");
  assertEquals(usageScheduleStatus(snapshot, true, [], now), "Refreshing…");
  assertEquals(usageScheduleStatus(snapshot, true, [network], now), "Waiting for connection");
  assertEquals(
    usageScheduleStatus({ ...snapshot, next_refresh_at_ms: now }, false, [], now),
    "Refresh delayed",
  );
  assertEquals(
    usageScheduleStatus({ ...snapshot, next_refresh_at_ms: now + 1 }, false, [], now),
    "Next refresh in 1m",
  );
  assertEquals(
    usageScheduleStatus({ ...snapshot, next_refresh_at_ms: now + 60_001 }, false, [], now),
    "Next refresh in 2m",
  );
  assertEquals(
    usageScheduleStatus({ ...snapshot, next_refresh_at_ms: 0 }, false, [], now),
    undefined,
  );
  assertEquals(usageScheduleStatus(null, false, [], now), undefined);
  assertEquals(
    usageScheduleStatus({ ...snapshot, next_refresh_at_ms: 9e18 }, false, [], now),
    undefined,
  );
});

test("a historical observation retains its age and data, not a stale refreshing flag", () => {
  const now = 1_700_000_000_000;
  const usage = snapshotAt(now).providers[0]!;
  const freshness = receivedUsageFreshness(usage, now, true, true);
  assertEquals(freshness?.label, "Cached · 28m ago");
  assertEquals(freshness?.tone, "stale");
  assertEquals(usage.rate_limits, { remaining: 25 });
  assertEquals(receivedUsageFreshness(usage, now, true, false)?.label, "Refreshing…");
  const recent = { ...usage, observed_at_ms: now - 1_000 };
  assertEquals(receivedUsageFreshness(recent, now, false, true)?.tone, "stale");
});

test("About resumes by GETting the shared snapshot and executors, retains data on failure and clears on recovery", async () => {
  const f = recoveryFixture();
  const original = globalThis.fetch;
  let offline = false;
  let current = snapshotAt(f.clock.now());
  let lastSnapshot: UsageSnapshot | undefined;
  let execution: UsageExecutionSettings | undefined;
  let snapshotIssue: ClientFailure | undefined;
  let executorsIssue: ClientFailure | undefined;
  const requests: string[] = [];
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input);
    const method = init?.method ?? "GET";
    requests.push(`${method} ${path}`);
    if (offline)
      throw new TypeError("FetchEvent.respondWith received an error: TypeError: Load failed");
    if (path === "/api/usage") return Response.json(current);
    if (path === "/api/usage/executors")
      return Response.json({
        providers: {},
        machines: [{ id: "machine", name: "Service Machine", status: "ready" }],
      });
    throw new Error("Unexpected request");
  }) as typeof fetch;
  const sync = createUsageSync({
    ...f,
    active: () => true,
    async readSnapshot() {
      lastSnapshot = await readUsage();
    },
    readExecutors: readUsageExecutors,
    acceptExecutors(value) {
      execution = value;
    },
    snapshotFailure(issue) {
      snapshotIssue = issue;
    },
    executorsFailure(issue) {
      executorsIssue = issue;
    },
  });
  const stop = sync.watch();
  try {
    await f.settle();
    assertEquals(requests, ["GET /api/usage", "GET /api/usage/executors"]);
    assertEquals(lastSnapshot, current);
    const before = lastSnapshot;
    offline = true;
    f.online(false);
    await sync.read();
    assertEquals(snapshotIssue?.kind, "network");
    assertEquals(executorsIssue?.kind, "network");
    assertEquals(lastSnapshot, before);
    assertEquals(execution?.machines[0]?.id, "machine");
    f.visibility(false);
    await f.advance(60_000);
    assertEquals(requests.length, 4);
    current = {
      ...current,
      next_refresh_at_ms: f.clock.now() + 300_000,
      refreshed_at_ms: f.clock.now(),
    };
    offline = false;
    f.visibility(true);
    f.page.dispatchEvent(new Event("pageshow"));
    f.online(true);
    f.recovery.hint("connection_ready");
    await f.settle();
    assertEquals(requests, [
      "GET /api/usage",
      "GET /api/usage/executors",
      "GET /api/usage",
      "GET /api/usage/executors",
      "GET /api/usage",
      "GET /api/usage/executors",
    ]);
    assertEquals(lastSnapshot, current);
    assertEquals([snapshotIssue, executorsIssue], [undefined, undefined]);
    assertEquals(
      usageScheduleStatus(lastSnapshot!, false, [], f.clock.now()),
      "Next refresh in 5m",
    );
  } finally {
    stop();
    globalThis.fetch = original;
  }
});

test("the first named account due supplies the missing global refresh time", () => {
  const now = 1_700_000_000_000;
  const accounts = [{}, { next_refresh_at_ms: now + 300_000 }, { next_refresh_at_ms: now + 90_000 }];
  const snapshot = { ...snapshotAt(now), next_refresh_at_ms: 0 };
  assertEquals(usageScheduleStatus(snapshot, false, [], now, accounts), "Next refresh in 2m");
  assertEquals(usageScheduleStatus(snapshot, true, [], now, accounts), "Refreshing…");
  assertEquals(usageScheduleStatus(snapshotAt(now), false, [], now, accounts), "Refresh delayed");
});
