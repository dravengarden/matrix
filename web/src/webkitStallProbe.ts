import {
  isUiResponsePending,
  countBucket,
  installStallActivity,
  noteObservedStall,
  mountedBucket,
  type StallContext,
  type StallInteraction,
} from "./stallContext";

export const HEARTBEAT_MS = 100;
const ACTIVITY_MS = 750;
const MIN_STALL_MS = 50;

interface ProbeClock {
  now(): number;
  visible(): boolean;
  timer(callback: () => void, delay: number): number;
  cancelTimer(id: number): void;
  frame(callback: () => void): number;
  cancelFrame(id: number): void;
}

/** Only one timer and one activity-driven frame callback may be outstanding.
 * Timer and frame observations overlap; keep the first observation of an
 * overlapping blocked interval, not two counts. Counts describe callbacks
 * since the preceding detector checkpoint, not causal attribution. */
export function createWebKitStallProbe(
  clock: ProbeClock,
  record: (start: number, duration: number, context: StallContext) => void,
) {
  let timer: number | undefined;
  let frame: number | undefined;
  let lastFrame = 0;
  let due = 0;
  let lastReportedEnd = -Infinity;
  let activityUntil = -Infinity;
  let streamUntil = -Infinity;
  let interaction: StallContext["interaction"] = "idle";
  let messages = 0;
  let commits = 0;
  let mounted: StallContext["mounted"] = "unknown";
  let stopped = false;
  const observe = (start: number, at: number, detector: StallContext["detector"]): void => {
    if (clock.visible() && at - start >= MIN_STALL_MS && start >= lastReportedEnd) {
      lastReportedEnd = at;
      record(start, at - start, {
        interaction: isUiResponsePending()
          ? "ui_response"
          : start <= activityUntil && interaction !== "ui_response"
            ? interaction
            : "idle",
        mounted,
        ws_messages: countBucket(messages),
        react_commits: countBucket(commits),
        stream: start <= streamUntil ? "active" : "inactive",
        visibility: "visible",
        detector,
      });
    }
    messages = 0;
    commits = 0;
  };
  const tick = (): void => {
    timer = undefined;
    if (stopped || !clock.visible()) return;
    const at = clock.now();
    observe(due, at, "heartbeat");
    due = at + HEARTBEAT_MS;
    timer = clock.timer(tick, HEARTBEAT_MS);
  };
  const animate = (): void => {
    frame = undefined;
    if (stopped || !clock.visible()) return;
    const at = clock.now();
    observe(lastFrame, at, "frame_gap");
    lastFrame = at;
    if (isUiResponsePending() || at < Math.max(activityUntil, streamUntil))
      frame = clock.frame(animate);
  };
  const armFrame = (at: number): void => {
    if (stopped || !clock.visible() || frame !== undefined) return;
    lastFrame = at;
    frame = clock.frame(animate);
  };
  const suspend = (): void => {
    if (timer !== undefined) clock.cancelTimer(timer);
    if (frame !== undefined) clock.cancelFrame(frame);
    timer = frame = undefined;
    activityUntil = streamUntil = lastReportedEnd = -Infinity;
    interaction = "idle";
    messages = commits = 0;
  };
  const resume = (): void => {
    suspend();
    if (stopped || !clock.visible()) return;
    due = clock.now() + HEARTBEAT_MS;
    timer = clock.timer(tick, HEARTBEAT_MS);
  };
  resume();
  return {
    busy() {
      return isUiResponsePending() || clock.now() < Math.max(activityUntil, streamUntil);
    },
    activity(kind: StallInteraction) {
      if (stopped || !clock.visible()) return;
      const at = clock.now();
      interaction = kind;
      activityUntil = at + ACTIVITY_MS;
      armFrame(at);
    },
    stream() {
      if (stopped || !clock.visible()) return;
      const at = clock.now();
      streamUntil = at + ACTIVITY_MS;
      armFrame(at);
    },
    message() {
      messages = Math.min(20, messages + 1);
    },
    commit(count: number) {
      commits = Math.min(20, commits + 1);
      mounted = mountedBucket(count);
    },
    suspend,
    resume,
    stop() {
      stopped = true;
      suspend();
    },
  };
}

export function startWebKitStallProbe(
  record: Parameters<typeof createWebKitStallProbe>[1],
): () => void {
  const probe = createWebKitStallProbe(
    {
      now: () => performance.now(),
      visible: () => document.visibilityState === "visible" && document.hasFocus?.() !== false,
      timer: (callback, delay) => window.setTimeout(callback, delay),
      cancelTimer: (id) => window.clearTimeout(id),
      frame: (callback) => requestAnimationFrame(callback),
      cancelFrame: (id) => cancelAnimationFrame(id),
    },
    (start, duration, context) => {
      noteObservedStall(start, duration);
      record(start, duration, context);
    },
  );
  const uninstall = installStallActivity(probe);
  const scroll = () => probe.activity("scroll");
  const input = (event: Event) => {
    if (
      !event.isTrusted ||
      !(event.target instanceof Element) ||
      !event.target.closest("[data-desktop-region='prompt.composer'], [data-mobile-editor-area]")
    )
      return;
    probe.activity(
      (event as InputEvent).isComposing || event.type === "compositionstart" ? "ime" : "typing",
    );
  };
  const visibility = () => probe.resume();
  document.addEventListener("scroll", scroll, { capture: true, passive: true });
  document.addEventListener("keydown", input, { capture: true, passive: true });
  document.addEventListener("input", input, { capture: true, passive: true });
  document.addEventListener("compositionstart", input, { capture: true, passive: true });
  document.addEventListener("visibilitychange", visibility);
  window.addEventListener("blur", probe.suspend);
  window.addEventListener("focus", probe.resume);
  window.addEventListener("pagehide", probe.suspend);
  window.addEventListener("pageshow", probe.resume);
  return () => {
    uninstall();
    probe.stop();
    document.removeEventListener("scroll", scroll, true);
    document.removeEventListener("keydown", input, true);
    document.removeEventListener("input", input, true);
    document.removeEventListener("compositionstart", input, true);
    document.removeEventListener("visibilitychange", visibility);
    window.removeEventListener("blur", probe.suspend);
    window.removeEventListener("focus", probe.resume);
    window.removeEventListener("pagehide", probe.suspend);
    window.removeEventListener("pageshow", probe.resume);
  };
}
