import { useId, useLayoutEffect } from "react";

// A request that appears by itself can land under a pointer that is already
// clicking, selecting text or scrolling. Its panel therefore ignores every
// press that began before the panel had been on screen for a moment, however
// late that press is released. Keys have their own guard
// (desktop/attention/useApprovalCommands.ts).

/** How long a request is on screen before a press can answer it. */
export const ARRIVAL_GUARD_MS = 600;

/** A click follows its release at once; touch engines may hold it back while
 * they rule out a double tap. */
const CLICK_AFTER_RELEASE_MS = 700;

const PANEL = "data-arrival-press-guard";

interface Press {
  readonly downAt: number;
  readonly upAt: number | null;
}

export interface PressEvent {
  readonly type: string;
  readonly timeStamp: number;
  readonly detail?: number;
  readonly pointerId?: number;
}

/** Traces a click to the moment its press began. */
export class PressLog {
  private readonly held = new Map<number, number>();
  private last: Press | null = null;

  record({ type, timeStamp, pointerId = 0 }: PressEvent): void {
    if (type === "pointerdown") {
      this.held.set(pointerId, timeStamp);
      this.last = { downAt: timeStamp, upAt: null };
    } else if (type === "pointerup" || type === "pointercancel") {
      // A release without a known start began before anyone was listening.
      const downAt = this.held.get(pointerId) ?? Number.NEGATIVE_INFINITY;
      this.held.delete(pointerId);
      this.last = { downAt, upAt: timeStamp };
    }
  }

  /** Whether a panel that takes presses from `openAt` on ignores this event. */
  refuses({ type, detail, timeStamp }: PressEvent, openAt: number): boolean {
    // Keys, assistive technology and scripts click without a pointer.
    if (type === "click" && detail === 0) return false;
    // The last pointer to act made this event. Its own pointerId cannot tell:
    // WebKit gives the click of a tap the id of the mouse.
    const { last } = this;
    if (last === null) return false;
    if (last.upAt !== null && timeStamp - last.upAt > CLICK_AFTER_RELEASE_MS) return false;
    return last.downAt < openAt;
  }
}

/** When each guarded panel on screen starts to take presses. */
const panels = new Map<string, number>();
const log = new PressLog();

function onPress(event: Event): void {
  log.record(event as PointerEvent);
  // Releases always pass: a selection or drag that began elsewhere must end.
  if (event.type === "pointerup" || event.type === "pointercancel") return;
  const panel = event.target instanceof Element ? event.target.closest(`[${PANEL}]`) : null;
  const openAt = panels.get(panel?.getAttribute(PANEL) ?? "");
  if (openAt === undefined || !log.refuses(event as PointerEvent, openAt)) return;
  event.stopImmediatePropagation();
  // Keeps focus and the text selection where they are. The other two only
  // announce the press, and touchstart must stay free to scroll.
  if (event.type === "mousedown" || event.type === "click") event.preventDefault();
}

// On the window and from the first import, so that this sees a press before
// any other listener does, and also one that began before the first request.
if (typeof document !== "undefined" && typeof globalThis.addEventListener === "function") {
  const passive = ["pointerdown", "pointerup", "pointercancel", "touchstart"];
  for (const type of passive)
    globalThis.addEventListener(type, onPress, { capture: true, passive: true });
  for (const type of ["mousedown", "click"]) globalThis.addEventListener(type, onPress, true);
}

/**
 * Spread the result on the root of a panel that shows a request. `identity`
 * names what is on screen: the guard starts again whenever it changes. Pass
 * null for a panel the person opened on purpose.
 */
export function useArrivalPressGuard(identity: string | null): { [PANEL]: string } {
  const id = useId();
  useLayoutEffect(() => {
    if (identity === null) return;
    // Count from the frame that shows it: a hidden or busy page paints late.
    panels.set(id, Number.POSITIVE_INFINITY);
    const frame = requestAnimationFrame(() => {
      panels.set(id, performance.now() + ARRIVAL_GUARD_MS);
    });
    return () => {
      cancelAnimationFrame(frame);
      panels.delete(id);
    };
  }, [id, identity]);
  return { [PANEL]: id };
}
