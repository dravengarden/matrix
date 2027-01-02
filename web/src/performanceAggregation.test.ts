// The aggregated delivery form over the real owners, transport and wire bytes.
import { test } from "../../next/gui/fixture/time.ts";
import { strict as assert } from "node:assert";
import { captureFixture, okReceipt } from "../tests/fixtures/performanceDrainClock";
import { deliveredEnds, summarizeDelivery } from "../tests/fixtures/performanceDrainWire";
import type { PerformanceWireBatch } from "../tests/fixtures/performanceDrainWire";
import { authStatusFromJson, hasPerformanceAggregationCapability } from "./auth/authTypes";
import { rememberLiveFrontendPerformancePolicy } from "./frontendPerformancePolicy";
import { startMainThreadStallCapture } from "./mainThreadStalls";
import { SIGN_OUT_EVENT } from "./performanceDrain";
import { MAX_END_LABEL_SETS, MAX_LABEL_SETS } from "./services/performanceHistograms";
import {
  createPerformanceMonitor,
  type PerformanceMilestone,
  type PerformanceOperation,
  type PerformanceOperationDefinition,
  type PerformanceOutcome,
  performanceOperations,
} from "./services/performanceMonitor";
import { type StallContext, stallContextLabels } from "./stallContext";
import { setUiTelemetryBusy } from "./uiTelemetry";
import { uiResponseLabels } from "./uiResponseLabels";

const STALL = "main_thread_stall";
const CHECK = 30_000;
const complete = (n: number) => ({
  observed: n,
  delivered: n,
  droppedActive: 0,
  droppedBuffer: 0,
  pending: 0,
  missing: 0,
  gaps: 0,
});

function context(i: number): StallContext {
  const { interaction, ws_messages, react_commits } = stallContextLabels;
  return {
    interaction: interaction[i % 7]!,
    mounted: "200+",
    ws_messages: ws_messages[Math.floor(i / 7) % 4]!,
    react_commits: react_commits[Math.floor(i / 28) % 4]!,
    stream: "active",
    visibility: "visible",
    detector: "heartbeat",
  };
}

function milestoneCount(batches: PerformanceWireBatch[], milestone: string): number {
  return batches
    .flatMap((batch) => batch.points)
    .filter((point) => point.attrs.milestone === milestone)
    .reduce((sum, point) => sum + point.count, 0);
}

/** The closed limits of a Controller without performance_aggregation_v1. */
function admittedByOlderController(batch: PerformanceWireBatch): boolean {
  const definition: PerformanceOperationDefinition = performanceOperations[batch.operation];
  const known = new Set([
    "end",
    "coverage",
    ...Object.entries(definition.milestones)
      .filter(([mark]) => !definition.aggregatedOnly?.includes(mark))
      .map(([, milestone]) => milestone),
    ...Object.values(definition.intervalsToEnd ?? {}),
  ]);
  return (
    batch.snapshot.pending <= 64 &&
    batch.points.every((point) => point.count <= 16 && known.has(String(point.attrs.milestone)))
  );
}

for (const nativeIdle of [false, true]) {
  test(`a burst of 700 stalls between two ${nativeIdle ? "native" : "WebKit quiet"} drains loses nothing`, async () => {
    const f = captureFixture(nativeIdle, { aggregated: true, owners: "stall" });
    try {
      await f.clock.advance(12_000);
      const timers = f.clock.registrations.length;
      for (let i = 0; i < 700; i++) f.offerStall(context(i % 30));
      assert.equal(f.clock.registrations.length, timers, "no hot-path timer");
      assert.equal(f.serializations + f.requests.length, 0, "no hot-path upload work");
      assert.deepEqual(f.stallMonitor.coverage(STALL), {
        begun: 700,
        ended: 700,
        droppedActive: 0,
        droppedBuffer: 0,
        pending: 700,
      });
      await f.clock.advance(CHECK + 10_000);
      assert.deepEqual(summarizeDelivery(f.delivered, STALL), complete(700));
      // The first request already delivers every end, so the wire never
      // reports more pending samples than a reader accepts.
      assert.equal(deliveredEnds(f.delivered[0]!), 700);
      assert(f.delivered.every((batch) => batch.snapshot.pending === 0));
      assert(f.delivered.every((batch) => batch.points.length <= (nativeIdle ? 24 : 16)));
      assert(f.delivered.length <= 4, "four idle turns per check");
      await f.clock.advance(3 * CHECK);
      for (const milestone of ["active", "context", "observed"])
        assert.equal(milestoneCount(f.delivered, milestone), 700, milestone);
      assert.deepEqual(summarizeDelivery(f.delivered, STALL), complete(700));
      assert.equal(f.stallMonitor.pending, 0);
    } finally {
      await f.close();
    }
  });
}

test("the hard label-set bounds drop whole samples and count each one", async () => {
  const f = captureFixture(true, { aggregated: true });
  try {
    const outcomes: PerformanceOutcome[] = ["completed", "superseded", "cancelled", "timeout"];
    let offered = 0;
    for (const outcome of outcomes)
      for (const kind of uiResponseLabels.kind)
        for (const trigger of uiResponseLabels.trigger) {
          const handle = f.interactionMonitor.begin("ui.response", "desktop")!;
          f.interactionMonitor.attributeUiResponse?.(handle, { kind, trigger });
          f.interactionMonitor.end(handle, outcome, 60);
          offered++;
        }
    for (let i = 0; i < 112; i++) f.offerStall(context(i));
    const stalls = f.stallMonitor.coverage(STALL);
    assert(f.stallMonitor.pending <= MAX_LABEL_SETS);
    assert(stalls.droppedBuffer > 0);
    await f.clock.advance(6 * CHECK);
    assert.deepEqual(summarizeDelivery(f.delivered, "ui.response"), {
      ...complete(offered),
      delivered: MAX_END_LABEL_SETS,
      droppedBuffer: offered - MAX_END_LABEL_SETS,
    });
    assert.deepEqual(summarizeDelivery(f.delivered, STALL), {
      ...complete(112),
      delivered: 112 - stalls.droppedBuffer,
      droppedBuffer: stalls.droppedBuffer,
    });
    assert.equal(milestoneCount(f.delivered, "context"), 112 - stalls.droppedBuffer);
  } finally {
    await f.close();
  }
});

test("a retry repeats its immutable bytes while a burst accumulates behind it", async () => {
  const f = captureFixture(false, { aggregated: true, owners: "stall" });
  try {
    f.reply(() => (f.requests.length < 3 ? new Response(null, { status: 503 }) : okReceipt()));
    for (let i = 0; i < 100; i++) f.offerStall();
    await f.clock.advance(CHECK + 2_000);
    for (let i = 0; i < 300; i++) f.offerStall();
    await f.clock.advance(4 * CHECK);
    const [first, second, third, next] = f.requests;
    assert(first && second && third && next);
    for (const retry of [second, third]) {
      assert.equal(retry.url, first.url);
      assert.deepEqual(retry.body, first.body);
    }
    assert.notEqual(next.url, first.url);
    assert.deepEqual(
      [first, next].map(({ batch }) => [batch.snapshot.sequence, deliveredEnds(batch)]),
      [
        [1, 100],
        [2, 300],
      ],
    );
    assert.deepEqual(summarizeDelivery(f.delivered, STALL), complete(400));
  } finally {
    await f.close();
  }
});

test("aggregated checks wait four periods, but a busy page is asked again after one", async () => {
  const f = captureFixture(false, { aggregated: true, owners: "stall", productionCadence: true });
  try {
    f.offerStall();
    await f.clock.advance(4 * CHECK - 1);
    assert.equal(f.clock.reservedTurns, 0);
    setUiTelemetryBusy("scroll", true);
    await f.clock.advance(5 * CHECK - 1);
    assert.equal(f.clock.reservedTurns, 0);
    setUiTelemetryBusy("scroll", false);
    await f.clock.advance(5 * CHECK + 2_000);
    assert.deepEqual(summarizeDelivery(f.delivered, STALL), complete(1));
    f.offerStall();
    await f.clock.advance(9 * CHECK - 1);
    assert.equal(f.requests.length, 1);
    await f.clock.advance(9 * CHECK + 2_000);
    assert.deepEqual(summarizeDelivery(f.delivered, STALL), complete(2));
  } finally {
    await f.close();
  }
});

test("an older Controller receives every operation without a new milestone or a larger point", async () => {
  const f = captureFixture(true);
  try {
    f.reply((request) =>
      admittedByOlderController(request.batch) ? okReceipt() : new Response(null, { status: 400 }),
    );
    const operations = (Object.keys(performanceOperations) as PerformanceOperation[]).filter(
      (operation) => operation !== STALL,
    );
    for (const operation of operations)
      for (let i = 0; i < 20; i++) {
        const handle = f.interactionMonitor.begin(operation, "desktop")!;
        for (const mark of Object.keys(performanceOperations[operation].milestones))
          f.interactionMonitor.mark(handle, mark as PerformanceMilestone, 60);
        assert.equal(f.interactionMonitor.trail?.(handle, "paint"), undefined);
        f.interactionMonitor.observe?.("prompt.long_input", "desktop", "keydown", 1);
        f.interactionMonitor.end(handle, "completed", 60);
      }
    for (let i = 0; i < 20; i++) f.offerStall(context(i));
    await f.clock.advance(10 * CHECK);
    assert(f.requests.every(({ batch }) => admittedByOlderController(batch)));
    for (const operation of [...operations, STALL] as const)
      assert.deepEqual(summarizeDelivery(f.delivered, operation), complete(20));
  } finally {
    await f.close();
  }
});

function grant(capabilities: string[]) {
  rememberLiveFrontendPerformancePolicy(
    authStatusFromJson({
      registration: { enabled: false, mode: "disabled", accepts_registration: false },
      me: { account: "fixture", user_id: "fixture-user", role: "operator" },
      frontend_performance_scope: "all",
      frontend_performance_capabilities: capabilities,
    }),
  );
}

test("a Controller rolled back under the page returns the stall collector to the queued form", async () => {
  const f = captureFixture(true, { owners: "interaction" });
  grant([STALL_CAPABILITY, AGGREGATION]);
  let refused = 0;
  const capture = startMainThreadStallCapture({
    engine: "webkit",
    platform: "macos",
    admitted: () => true,
    onRefused: () => refused++,
    scheduleCheck(check) {
      const interval = setInterval(check, CHECK);
      return () => clearInterval(interval);
    },
  });
  const stalls = () => f.requests.filter(({ batch }) => batch.operation === STALL);
  const burst = (n: number) => {
    for (let i = 0; i < n; i++) capture.record(f.clock.now, 550);
  };
  try {
    f.reply(({ batch }) =>
      admittedByOlderController(batch) ? okReceipt() : new Response(null, { status: 400 }),
    );
    burst(40);
    await f.clock.advance(CHECK + 1_000);
    assert.equal(stalls().length, 1, "one refused aggregate");
    assert(!hasPerformanceAggregationCapability("fixture-user"));
    burst(20);
    await f.clock.advance(3 * CHECK);
    assert.equal(refused, 0, "the Controller still admits stalls");
    assert.deepEqual(summarizeDelivery(f.delivered, STALL), complete(20));

    // A newer Controller is used as soon as a live status announces it.
    f.reply(okReceipt);
    grant([STALL_CAPABILITY, AGGREGATION]);
    burst(200);
    await f.clock.advance(4 * CHECK + 1_000);
    assert.equal(deliveredEnds(stalls().at(-1)!.batch), 200);

    // Refusal of the queued form still ends local stall collection.
    grant([STALL_CAPABILITY]);
    f.reply(() => new Response(null, { status: 400 }));
    burst(1);
    await f.clock.advance(6 * CHECK);
    assert.equal(refused, 1);
  } finally {
    capture.stop();
    rememberLiveFrontendPerformancePolicy(authStatusFromJson(undefined));
    await f.close();
  }
});
const STALL_CAPABILITY = "main_thread_stall_v1";
const AGGREGATION = "performance_aggregation_v1";

test("a refused aggregated interaction request withdraws the capability from its owner", async () => {
  const f = captureFixture(true, { aggregated: true, owners: "interaction" });
  grant([STALL_CAPABILITY, AGGREGATION]);
  try {
    assert(hasPerformanceAggregationCapability("fixture-user"));
    assert(!hasPerformanceAggregationCapability("other"));
    f.reply(() => new Response(null, { status: 400 }));
    f.offer();
    await f.clock.advance(CHECK + 1_000);
    assert.equal(f.requests.length, 1);
    assert(!hasPerformanceAggregationCapability("fixture-user"));
  } finally {
    rememberLiveFrontendPerformancePolicy(authStatusFromJson(undefined));
    await f.close();
  }
});

test("sign-out seals the aggregate and discards label sets and late milestones", async () => {
  const f = captureFixture(true, { aggregated: true });
  try {
    const handle = f.interactionMonitor.begin("session.switch", "desktop")!;
    const paint = f.interactionMonitor.trail!(handle, "paint")!;
    f.interactionMonitor.end(handle, "completed", 50);
    f.offerStall();
    f.pageEvent(SIGN_OUT_EVENT);
    paint();
    f.offerStall();
    f.offer();
    f.interactionMonitor.observe!("prompt.long_input", "desktop", "keydown", 1);
    await f.clock.advance(4 * CHECK);
    assert.equal(f.stallMonitor.pending + f.interactionMonitor.pending, 0);
    assert.equal(f.requests.length, 0);
  } finally {
    await f.close();
  }
});

test("an invalid duration is missing evidence in both forms, never a pending or delivered end", () => {
  for (const aggregated of [false, true]) {
    const monitor = createPerformanceMonitor(undefined, { aggregated });
    monitor.end(monitor.begin("prompt.input", "desktop")!, "completed", Number.NaN);
    assert.deepEqual(monitor.take("prompt.input", 16).histograms, []);
    assert.deepEqual(monitor.coverage("prompt.input"), {
      begun: 1,
      ended: 1,
      droppedActive: 0,
      droppedBuffer: 0,
      pending: 0,
    });
  }
});
