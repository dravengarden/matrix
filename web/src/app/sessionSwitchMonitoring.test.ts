import { afterEach, expect, test } from "bun:test";
import { createPerformanceMonitor, noopPerformanceMonitor } from "../services/performanceMonitor";
import { beginSessionSwitch, recordSessionSwitchCommit } from "./useSessionSwitchMonitoring";

test("one operation records each committed milestone only for the accepted target", () => {
  let now = 0;
  const monitor = createPerformanceMonitor(() => now);
  const pick = beginSessionSwitch(monitor, "mobile", "a", "b")!;
  now = 5;
  recordSessionSwitchCommit(monitor, "b", true);
  pick.accept();
  now = 10;
  recordSessionSwitchCommit(monitor, "a", true);
  recordSessionSwitchCommit(monitor, "b", false);
  expect(beginSessionSwitch(monitor, "mobile", "b", "b")).toBeUndefined();
  now = 35;
  recordSessionSwitchCommit(monitor, "b", true);
  recordSessionSwitchCommit(monitor, "b", true);
  expect(monitor.drain()).toEqual({
    samples: [{
      version: 1,
      operation: "session.switch",
      surface: "mobile",
      outcome: "completed",
      durationMs: 35,
      milestones: { transcript_shell_committed: 10, history_committed: 35 },
    }],
    dropped: 0,
  });
});

test("superseded and rejected picks cannot complete via stale callbacks", () => {
  const monitor = createPerformanceMonitor();
  const first = beginSessionSwitch(monitor, "desktop", "a", "b")!;
  const second = beginSessionSwitch(monitor, "desktop", "a", "c")!;
  first.accept();
  first.fail();
  recordSessionSwitchCommit(monitor, "b", true);
  second.fail();
  recordSessionSwitchCommit(monitor, "c", true);
  expect(monitor.drain().samples.map(({ outcome }) => outcome)).toEqual(["superseded", "failed"]);
});

test("disabled, current-session and Draft picks emit no sample", () => {
  const monitor = createPerformanceMonitor();
  expect(beginSessionSwitch(noopPerformanceMonitor, "desktop", "a", "b")).toBeUndefined();
  expect(beginSessionSwitch(monitor, "desktop", "a", "a")).toBeUndefined();
  expect(beginSessionSwitch(monitor, "desktop", "a", "draft:b")).toBeUndefined();
  expect(monitor.drain()).toEqual({ samples: [], dropped: 0 });
});

test("completed samples are bounded and discarded samples are counted", () => {
  const monitor = createPerformanceMonitor();
  for (let i = 0; i < 130; i++) {
    const handle = monitor.begin("session.switch", "tablet")!;
    monitor.end(handle, "completed");
  }
  const batch = monitor.drain();
  expect(batch.samples).toHaveLength(32);
  expect(batch.dropped).toBe(98);
  expect(monitor.drain()).toEqual({ samples: [], dropped: 0 });
});

const nativeFrames = {
  requestAnimationFrame: globalThis.requestAnimationFrame,
  cancelAnimationFrame: globalThis.cancelAnimationFrame,
  document: globalThis.document,
};
afterEach(() => { Object.assign(globalThis, nativeFrames); });

function frameFixture() {
  let now = 0;
  let id = 0;
  const frames = new Map<number, () => void>();
  const page = { visibilityState: "visible" };
  Object.assign(globalThis, {
    document: page,
    requestAnimationFrame: (callback: () => void) => { frames.set(++id, callback); return id; },
    cancelAnimationFrame: (key: number) => frames.delete(key),
  });
  return {
    frames, page, now: () => now, at(ms: number) { now = ms; },
    frame(ms: number) {
      now = ms;
      const queued = [...frames.values()];
      frames.clear();
      for (const callback of queued) callback();
    },
  };
}

test("an aggregating monitor adds the paint opportunity two frames after the unchanged end", () => {
  const f = frameFixture();
  const monitor = createPerformanceMonitor(f.now, { aggregated: true });
  const pick = beginSessionSwitch(monitor, "desktop", "a", "b")!;
  pick.accept();
  f.at(70);
  recordSessionSwitchCommit(monitor, "b", true, "live");
  expect(monitor.coverage("session.switch")).toMatchObject({ begun: 1, ended: 1 });
  f.frame(140);
  expect(f.frames.size).toBe(1);
  f.frame(210);
  expect(f.frames.size).toBe(0);
  const rows = monitor.take("session.switch", 16).histograms;
  expect(rows.map(({ milestone, source, outcome, count, sum }) =>
    [milestone, source, outcome, count, Math.round(sum * 1000)])).toEqual([
    ["end", "network", "completed", 1, 70],
    ["shell", "network", "completed", 1, 70],
    ["history", "network", "completed", 1, 70],
    ["paint", "network", "completed", 1, 210],
  ]);
  expect(monitor.coverage("session.switch")).toEqual({
    begun: 1, ended: 1, droppedActive: 0, droppedBuffer: 0, pending: 0,
  });
});

test("paint is neither armed for an older Controller nor recorded hidden or after sign-out", () => {
  const f = frameFixture();
  const complete = (monitor: ReturnType<typeof createPerformanceMonitor>) => {
    const pick = beginSessionSwitch(monitor, "desktop", "a", "b")!;
    pick.accept();
    recordSessionSwitchCommit(monitor, "b", true);
  };
  const queued = createPerformanceMonitor(f.now);
  complete(queued);
  expect(f.frames.size).toBe(0);
  expect(queued.drain().samples[0]!.milestones).toEqual({
    transcript_shell_committed: 0, history_committed: 0,
  });

  const milestones = (monitor: ReturnType<typeof createPerformanceMonitor>) =>
    monitor.take("session.switch", 16).histograms.map(({ milestone }) => milestone);
  const hidden = createPerformanceMonitor(f.now, { aggregated: true });
  complete(hidden);
  f.page.visibilityState = "hidden";
  f.frame(16);
  f.frame(32);
  expect(milestones(hidden)).toEqual(["end", "shell", "history"]);
  f.page.visibilityState = "visible";

  const signedOut = createPerformanceMonitor(f.now, { aggregated: true });
  complete(signedOut);
  signedOut.reset();
  f.frame(48);
  f.frame(64);
  expect(milestones(signedOut)).toEqual([]);
});
