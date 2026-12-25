/** What the reader did lately. Every handler writes a number or two: no DOM
 * access, no allocation, safe on the typing and scrolling paths. */
export interface ReaderActivity {
  /** A press, key, touch, edit or navigation. */
  acted(): void;
  /** Resize, keyboard inset, focus, end of a drag: moves layout for a reason. */
  moved(): void;
  scrolled(): void;
  hold(kind: "pointer" | "touch", held: boolean): void;
  actedSince(at: number): boolean;
  scrolledRecently(): boolean;
  /** Time left until the page counts as quiet; 0 when it is, Infinity while a
   * pointer or finger is down. */
  quietIn(): number;
}

/** A displacement this soon after the reader's action is the action's effect. */
export const QUIET_MS = 1_000;

export function createReaderActivity(now: () => number): ReaderActivity {
  let lastAct = -Infinity;
  let lastMove = -Infinity;
  let lastScroll = -Infinity;
  const held = { pointer: false, touch: false };
  return {
    acted() {
      lastAct = lastMove = now();
    },
    moved() {
      lastMove = now();
    },
    scrolled() {
      lastScroll = now();
    },
    hold(kind, down) {
      held[kind] = down;
    },
    actedSince: (at) => lastAct >= at,
    scrolledRecently: () => now() - lastScroll < QUIET_MS,
    quietIn: () =>
      held.pointer || held.touch ? Infinity : Math.max(0, lastMove + QUIET_MS - now()),
  };
}
