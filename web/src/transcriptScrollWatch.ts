import { reportClientLog } from "./observability";
import { recordUiAnomaly, sanitizeUiTraceId } from "./uiTelemetry";

const MIN_SWIPE_PX = 48;
const EDGE_PX = 2;
const REPORT_INTERVAL_MS = 60_000;
/** Fast flicks on iOS WebKit often emit their first `scroll` event on the
 *  compositor frame *after* `touchend` (1–30ms later). Waiting briefly before
 *  measuring avoids both false positives and forced layout on momentum frame 1. */
export const STALL_CONFIRM_DELAY_MS = 100;

/** A deliberate vertical swipe that should have moved a scroller and did not.
 *  In a column-reverse scroller the newest edge is `scrollTop` 0 and older
 *  content is negative, so a finger moving down reveals older rows. */
export function swipeShouldHaveScrolled(sample: {
  deltaX: number;
  deltaY: number;
  scrollEvents: number;
  scrollTop: number;
  scrollHeight: number;
  clientHeight: number;
}): boolean {
  const { deltaX, deltaY, scrollEvents, scrollTop, scrollHeight, clientHeight } = sample;
  if (scrollEvents > 0) return false;
  if (Math.abs(deltaY) < MIN_SWIPE_PX) return false;
  if (Math.abs(deltaY) < Math.abs(deltaX) * 2) return false;
  const range = scrollHeight - clientHeight;
  if (range <= EDGE_PX) return false;
  const position = Math.max(0, -scrollTop);
  return deltaY > 0 ? position < range - EDGE_PX : position > EDGE_PX;
}

// Document capture also sees gestures on controls floating above the transcript.
// Keep evidence for overlays that appeared or disappeared during confirmation.
export function externalButtonSwipe(
  scroller: HTMLElement,
  target: Element | null,
  hit: Element | null,
): boolean {
  if (!target || !hit || scroller.contains(target) || scroller.contains(hit)) return false;
  const button = target.closest("button, [role='button']");
  return button !== null && button === hit.closest("button, [role='button']");
}

/** Report a Transcript that ignored a vertical swipe, with what was under the
 *  finger. Read-only and passive: it measures only after a gesture that did not
 *  scroll within `STALL_CONFIRM_DELAY_MS`, so normal swipes and fast flicks
 *  cost zero layout. */
export function watchTranscriptScroll(
  scroller: HTMLElement,
  sessionId: string,
  confirmDelayMs = STALL_CONFIRM_DELAY_MS,
): () => void {
  let gesture: {
    x: number;
    y: number;
    lastX: number;
    lastY: number;
    scrollEvents: number;
    prevented: boolean;
    target: EventTarget | null;
  } | null = null;
  let lastReportAt = -REPORT_INTERVAL_MS;
  let pendingTimer: number | undefined;

  const cancelPending = (): void => {
    if (pendingTimer !== undefined) {
      globalThis.clearTimeout(pendingTimer);
      pendingTimer = undefined;
    }
  };

  const onScroll = (): void => {
    if (gesture) gesture.scrollEvents += 1;
    cancelPending();
  };
  const onStart = (event: TouchEvent): void => {
    cancelPending();
    const touch = event.touches[0];
    gesture = event.touches.length === 1 && touch
      ? {
        x: touch.clientX,
        y: touch.clientY,
        lastX: touch.clientX,
        lastY: touch.clientY,
        scrollEvents: 0,
        prevented: false,
        target: event.target,
      }
      : null;
  };
  const onMove = (event: TouchEvent): void => {
    const touch = event.touches[0];
    if (!gesture || !touch) return;
    gesture.lastX = touch.clientX;
    gesture.lastY = touch.clientY;
    gesture.prevented ||= event.defaultPrevented;
  };
  const onCancel = (): void => {
    cancelPending();
    gesture = null;
  };
  const inspectStalled = (
    finished: NonNullable<typeof gesture>,
    deltaX: number,
    deltaY: number,
  ): void => {
    if (!scroller.isConnected) return;
    const { scrollTop, scrollHeight, clientHeight } = scroller;
    if (
      !swipeShouldHaveScrolled({
        deltaX,
        deltaY,
        scrollEvents: finished.scrollEvents,
        scrollTop,
        scrollHeight,
        clientHeight,
      })
    ) return;
    const bounds = scroller.getBoundingClientRect();
    if (
      finished.x < bounds.left || finished.x > bounds.right ||
      finished.y < bounds.top || finished.y > bounds.bottom
    ) return;
    const hit = document.elementFromPoint(finished.x, finished.y);
    // An open rail or sheet legitimately owns this touch.
    if (hit?.closest("[data-detent-sheet='true'], [role='dialog']")) return;
    const target = finished.target instanceof Element ? finished.target : null;
    if (externalButtonSwipe(scroller, target, hit)) return;
    const now = performance.now();
    if (now - lastReportAt < REPORT_INTERVAL_MS) return;
    lastReportAt = now;
    const style = getComputedStyle(scroller);
    const details = {
      session_id: sessionId,
      delta_x: Math.round(deltaX),
      delta_y: Math.round(deltaY),
      scroll_top: Math.round(scrollTop),
      scroll_height: scrollHeight,
      client_height: clientHeight,
      overflow_y: style.overflowY,
      pointer_events: style.pointerEvents,
      visibility: style.visibility,
      touch_action: style.touchAction,
      prevented: finished.prevented,
      target_inside: target ? scroller.contains(target) : false,
      hit_inside: hit ? scroller.contains(hit) : false,
      hit_tag: hit?.tagName ?? "none",
      drawer_open: document.querySelector("[data-mobile-drawer-open]") !== null,
      drawer_moving: document.querySelector("[data-mobile-drawer-moving]") !== null,
      product_moving: document.querySelector("[data-mobile-product-moving]") !== null,
      render_paused: scroller.hasAttribute("data-render-paused"),
    };
    reportClientLog(
      "warn",
      "transcript_scroll_stalled",
      "Transcript ignored a vertical swipe",
      details,
    );
    recordUiAnomaly(
      "transcript",
      "transcript.scroll.anomaly.stalled_swipe",
      "Transcript ignored a vertical swipe",
      details,
      sanitizeUiTraceId("s", sessionId),
    );
  };
  const onEnd = (): void => {
    const finished = gesture;
    gesture = null;
    if (!finished || !scroller.isConnected) return;
    if (finished.scrollEvents > 0) return;
    const deltaX = finished.lastX - finished.x;
    const deltaY = finished.lastY - finished.y;
    if (Math.abs(deltaY) < MIN_SWIPE_PX) return;
    if (Math.abs(deltaY) < Math.abs(deltaX) * 2) return;
    cancelPending();
    pendingTimer = globalThis.setTimeout(() => {
      pendingTimer = undefined;
      inspectStalled(finished, deltaX, deltaY);
    }, confirmDelayMs);
  };

  scroller.addEventListener("scroll", onScroll, { passive: true });
  const options = { capture: true, passive: true };
  document.addEventListener("touchstart", onStart, options);
  document.addEventListener("touchmove", onMove, options);
  document.addEventListener("touchend", onEnd, options);
  document.addEventListener("touchcancel", onCancel, options);
  return () => {
    cancelPending();
    scroller.removeEventListener("scroll", onScroll);
    document.removeEventListener("touchstart", onStart, options);
    document.removeEventListener("touchmove", onMove, options);
    document.removeEventListener("touchend", onEnd, options);
    document.removeEventListener("touchcancel", onCancel, options);
  };
}
