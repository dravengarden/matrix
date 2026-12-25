// Closed, coarse context only. No event targets, coordinates, content or IDs
// survive the event handler. The hooks are inert unless a WebKit probe owns them.
export const stallContextLabels = {
  interaction: ["typing", "ime", "scroll", "swipe", "session_switch", "ui_response", "idle"],
  mounted: ["unknown", "0", "1-49", "50-199", "200+"],
  ws_messages: ["0", "1-4", "5-19", "20+"],
  react_commits: ["0", "1-4", "5-19", "20+"],
  stream: ["active", "inactive"],
  visibility: ["visible"],
  detector: ["heartbeat", "frame_gap"],
} as const;
export type StallContext = {
  [K in keyof typeof stallContextLabels]: (typeof stallContextLabels)[K][number];
};
export type StallInteraction = Exclude<StallContext["interaction"], "idle">;

export interface StallActivity {
  busy(): boolean;
  activity(kind: StallInteraction): void;
  stream(): void;
  message(): void;
  commit(mounted: number): void;
}
let active: StallActivity | undefined;
let pendingResponse = false;
export function isUiResponsePending(): boolean {
  return pendingResponse;
}
export function setUiResponsePending(pending: boolean): void {
  pendingResponse = pending;
}
export function installStallActivity(owner: StallActivity): () => void {
  active = owner;
  return () => {
    if (active === owner) active = undefined;
  };
}
export function isStallActivityBusy(): boolean {
  return active?.busy() ?? false;
}
export function noteStallInteraction(kind: StallInteraction): void {
  active?.activity(kind);
}
export function noteStallStream(): void {
  active?.stream();
}
export function noteStallMessage(): void {
  active?.message();
}
export function noteStallCommit(mounted: number): void {
  active?.commit(mounted);
}

/** The page's own recent stall observations: Blink long tasks or the WebKit
 * probe. Only start and end times are kept, in a fixed ring. */
const RECENT_STALLS = 32;
const stallStarts = new Float64Array(RECENT_STALLS);
const stallEnds = new Float64Array(RECENT_STALLS);
let stallCursor = 0;
export function noteObservedStall(startedMs: number, durationMs: number): void {
  stallStarts[stallCursor] = startedMs;
  stallEnds[stallCursor] = startedMs + durationMs;
  stallCursor = (stallCursor + 1) % RECENT_STALLS;
}
/** Observed stalls cover at least half of the interval. The task that handles
 * the input itself starts just before it and must not count as its cause. */
export function wasStalledDuring(startMs: number, endMs: number): boolean {
  let covered = 0;
  for (let i = 0; i < RECENT_STALLS; i++)
    covered += Math.max(0, Math.min(stallEnds[i]!, endMs) - Math.max(stallStarts[i]!, startMs));
  return covered > 0 && covered >= (endMs - startMs) / 2;
}
/** Whether the WebKit stall probe is running on this page. */
export function isStallProbeActive(): boolean {
  return active !== undefined;
}

export function countBucket(count: number): StallContext["ws_messages"] {
  return count === 0 ? "0" : count < 5 ? "1-4" : count < 20 ? "5-19" : "20+";
}
export function mountedBucket(count: number): StallContext["mounted"] {
  return count === 0 ? "0" : count < 50 ? "1-49" : count < 200 ? "50-199" : "200+";
}
