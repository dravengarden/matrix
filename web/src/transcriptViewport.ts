import type { getTranscriptViewport } from "./transcriptViewportStore";

export interface TranscriptViewportBackfillInput {
  managed: boolean;
  allowed: boolean;
  desktop: boolean;
  fromResize: boolean;
  reachedStart: boolean;
  loadingOlder: boolean;
  beforeSeq: number | null;
  scrollHeight: number;
  clientHeight: number;
  loadingFillHeight: number | null;
  visibleTopGap?: number;
}

/** Count only rows that Transcript actually paints. Structural markers such as
 *  `forked` and unpainted lifecycle rows never render a DOM row, so counting
 *  them made freshly forked sessions bypass every empty state into a blank void. */
export function countVisibleTranscriptItems<TStatus extends string>(
  items: readonly ({ kind: "lifecycle"; status: TStatus } | { kind: string })[],
  shouldPaintLifecycle: (status: TStatus) => boolean,
): number {
  let count = 0;
  for (const item of items) {
    if (item.kind === "forked") continue;
    if (
      item.kind === "lifecycle" &&
      "status" in item &&
      !shouldPaintLifecycle(item.status as TStatus)
    ) {
      continue;
    }
    count += 1;
  }
  return count;
}

export function shouldShowFreshSessionEmptyState(input: {
  loading: boolean;
  itemCount: number;
  isLive: boolean;
  busy: boolean;
  reachedStart: boolean | undefined;
  timelineEventCount: number;
}): boolean {
  if (input.loading || input.itemCount !== 0 || !input.isLive || input.busy) {
    return false;
  }
  // A fresh session can contain lifecycle metadata while still having no
  // conversation. Conversely, a tail made only of orphan tool deltas has no
  // renderable items but explicitly has older durable history. Never describe
  // that second case as a brand-new session.
  return input.reachedStart ?? input.timelineEventCount === 0;
}

export function shouldShowClearedConversationEmptyState(
  itemKinds: readonly string[],
): boolean {
  const clearedAt = itemKinds.lastIndexOf("cleared");
  if (clearedAt < 0) return false;
  return !itemKinds.slice(clearedAt + 1).some((kind) =>
    kind === "message" || kind === "thought" || kind === "tool" ||
    kind === "permission"
  );
}

/** Which conversation empty state a session with no renderable conversation
 *  should show, and whether it must also say the agent is still booting.
 *
 *  The startup fact outranks the emptiness flavour: a session that was just
 *  cleared (or freshly created) restarts its agent, so for a few seconds the
 *  transcript is BOTH "no conversation yet" AND "not ready". The old chain
 *  checked `status === "starting"` only in the `itemCount === 0` branch, so a
 *  cleared session fell through to the cleared copy and told the user the agent
 *  "is ready with a fresh context" while it was still spinning up — the single
 *  most visible contradiction in the startup UI.
 *
 *  `preparing` is a MODIFIER, not a kind: the cleared/fresh wording stays (it is
 *  still true and still the more informative sentence) and only its readiness
 *  claim plus the progress bar follow the session status. */
export function conversationEmptyPresentation(input: {
  status: string;
  itemCount: number;
  optimisticCount: number;
  cleared: boolean;
  fresh: boolean;
  /** Its complete history holds no conversation (a crash marker at most). */
  unstarted?: boolean;
}): { kind: "preparing" | "blocked" | "cleared" | "ready"; preparing: boolean } | null {
  // An optimistic bubble is already conversation: never replace it with an
  // empty state, however the session status reads.
  if (input.optimisticCount > 0) return null;
  const preparing = input.status === "starting";
  if (input.itemCount === 0 && preparing) {
    return { kind: "preparing", preparing: true };
  }
  // A session that failed before its first turn is still a startup: show the
  // stopped startup in place, not an empty page with a footer error.
  if (
    input.itemCount === 0 && input.status === "crashed" &&
    input.unstarted === true && !input.cleared
  ) {
    return { kind: "blocked", preparing: false };
  }
  if (input.cleared) return { kind: "cleared", preparing };
  if (input.fresh) return { kind: "ready", preparing };
  return null;
}

export function shouldRecoverUnrenderableHistory(input: {
  managed: boolean;
  itemCount: number;
  timelineEventCount: number;
  reachedStart: boolean;
  loadingOlder: boolean;
  beforeSeq: number | null;
}): boolean {
  return input.managed && input.itemCount === 0 &&
    input.timelineEventCount > 0 &&
    !input.reachedStart && !input.loadingOlder && input.beforeSeq !== null;
}

export function shouldBackfillTranscriptViewport(
  input: TranscriptViewportBackfillInput,
): boolean {
  if (
    !input.managed ||
    !input.allowed ||
    input.reachedStart ||
    input.loadingOlder ||
    input.beforeSeq === null ||
    (input.desktop && input.fromResize)
  ) {
    return false;
  }
  // Once mounted, the flex filler is the exact unused reading area. Ignore a
  // tiny remainder so fractional layout and safe-area rounding cannot create a
  // load/stop oscillation. A measured hole above the first real row is the
  // same signal after images collapse or a recycled spacer peeks into view.
  // Before either measurement exists, a non-overflowing scroll box is enough
  // to start the first small request and reveal the filler.
  if (input.visibleTopGap !== undefined) return input.visibleTopGap > 16;
  if (input.loadingFillHeight !== null) return input.loadingFillHeight > 16;
  return input.scrollHeight <= input.clientHeight + 1;
}

export function visibleTranscriptTopGap(input: {
  viewportTop: number;
  paddingTop: number;
  firstContentTop: number | null;
}): number {
  if (input.firstContentTop === null) return 0;
  return Math.max(
    0,
    input.firstContentTop - input.viewportTop - Math.max(0, input.paddingTop),
  );
}

/** Transcript rows are newest-first in the DOM and visually reversed by the
 * scroller. The last DOM row is therefore the row nearest the visual top. */
export function columnReverseVisualFirstRowIndex(
  rowCount: number,
): number | null {
  return rowCount > 0 ? rowCount - 1 : null;
}

export function shouldShowScrollbackLoadingSkeleton(input: {
  managed: boolean;
  desktop: boolean;
  backfillingViewport: boolean;
  beforeSeq: number | null;
  reachedStart: boolean;
}): boolean {
  return input.managed && input.beforeSeq !== null && !input.reachedStart &&
    (input.desktop || !input.backfillingViewport);
}

export function restoredTranscriptFollowing(input: {
  canRestore: boolean;
  savedFollowing: boolean;
  mode: "history" | "page";
}): boolean {
  return input.canRestore ? input.savedFollowing : input.mode === "history";
}

export function shouldMaskRestoringTranscript(input: {
  desktop: boolean;
  canRestore: boolean;
  savedFollowing: boolean;
}): boolean {
  return input.desktop && input.canRestore && !input.savedFollowing;
}

/** A mounted anchor wins over the old offset after content or pane size changes. */
export function transcriptRestoreTargetOffset(input: {
  savedOffset: number;
  currentOffset: number;
  anchorTop: number | null;
  savedAnchorTop: number;
}): number {
  return input.anchorTop === null
    ? input.savedOffset
    : input.currentOffset + input.anchorTop - input.savedAnchorTop;
}

export const TRANSCRIPT_VIEWPORT_RESTORE_FRAME_LIMIT = 480;
export const TRANSCRIPT_VIEWPORT_RESTORE_MAX_DURATION_MS = 800;
export const TRANSCRIPT_VIEWPORT_RESTORE_WATCHDOG_MS = 1_500;
export const TRANSCRIPT_VIEWPORT_RESTORE_SEEK_PAGE_LIMIT = 2;

interface ViewportRestoreProgress {
  tries: number;
  stableFrames: number;
  liveEdge?: boolean;
  anchorFound?: boolean | undefined;
  anchorPending?: boolean | undefined;
  elapsedMs?: number;
  maxDurationMs?: number;
}

function restoreBudgetExpired(input: ViewportRestoreProgress): boolean {
  return input.tries >= TRANSCRIPT_VIEWPORT_RESTORE_FRAME_LIMIT ||
    (input.elapsedMs !== undefined && input.maxDurationMs !== undefined &&
      input.elapsedMs >= input.maxDurationMs);
}

export function shouldContinueTranscriptViewportRestore(input: ViewportRestoreProgress): boolean {
  if (restoreBudgetExpired(input)) return false;
  if (!input.liveEdge && input.anchorFound !== undefined) {
    if (input.anchorFound) return input.stableFrames < 3;
    return input.anchorPending !== false || input.tries < 4 || input.stableFrames < 3;
  }
  const minTries = input.liveEdge ? 6 : 30;
  const minStable = input.liveEdge ? 3 : 8;
  return input.tries < minTries || input.stableFrames < minStable;
}

export function transcriptViewportRestoreTimedOut(input: ViewportRestoreProgress): boolean {
  if (!restoreBudgetExpired(input)) return false;
  if (!input.liveEdge && input.anchorFound !== undefined) {
    return (!input.anchorFound && input.anchorPending !== false) || input.stableFrames < 3;
  }
  return input.stableFrames < (input.liveEdge ? 3 : 8);
}

export function shouldWaitForMissingRestoreAnchor(input: {
  loading: boolean;
  itemsCount: number;
  reachedStart: boolean;
  loadingOlder: boolean;
  backfilling: boolean;
  seekingOlderAnchor: boolean;
  anchorSeq: number | null;
  oldestLoadedSeq: number | null;
}): boolean {
  if (input.loading || input.itemsCount === 0) return true;
  if (input.reachedStart) return false;
  if (input.anchorSeq !== null && input.oldestLoadedSeq !== null &&
      input.anchorSeq >= input.oldestLoadedSeq) return false;
  return input.loadingOlder || input.backfilling || input.seekingOlderAnchor;
}

export function shouldAllowTranscriptViewportBackfill(input: {
  following: boolean;
  restoring: boolean;
}): boolean {
  return input.following || input.restoring;
}

export interface VisibleScrollbackBoundaryPrefetchInput {
  managed: boolean;
  restoring: boolean;
  requested: boolean;
  busy: boolean;
  reachedStart: boolean;
  beforeSeq: number | null;
  viewportTop: number;
  viewportBottom: number;
  boundaryTop: number;
  boundaryBottom: number;
}

export function scrollbackBoundaryRequestKey(input: {
  sessionId: string;
  managed: boolean;
  pageId: string | null;
  beforeSeq: number | null;
}): string {
  return input.managed
    ? `${input.sessionId}:history:${input.beforeSeq ?? "none"}`
    : `${input.sessionId}:page:${input.pageId ?? ""}`;
}

/** True once visible-boundary polling has no reason to keep spinning on the
 *  current cursor: unmanaged view, already requested, active fetch, reached
 *  start, or pagination has not arrived yet (`undefined` / `null` cursor). */
export function isVisibleScrollbackBoundaryTerminal(input: {
  managed: boolean;
  requested: boolean;
  fillActive: boolean;
  loadingOlder: boolean | undefined;
  reachedStart: boolean | undefined;
  beforeSeq: number | null | undefined;
}): boolean {
  return !input.managed ||
    input.requested ||
    input.fillActive ||
    input.loadingOlder === true ||
    input.reachedStart === true ||
    input.beforeSeq == null;
}

export function shouldPrefetchVisibleScrollbackBoundary(
  input: VisibleScrollbackBoundaryPrefetchInput,
): boolean {
  if (
    !input.managed || input.restoring || input.requested || input.busy ||
    input.reachedStart || input.beforeSeq === null
  ) {
    return false;
  }
  // A rendered loading boundary is a promise that more history is on its way.
  // Fulfil it once it occupies real reading space, including after a saved
  // viewport is restored without producing reader-owned scroll events.
  return input.boundaryBottom > input.viewportTop + 1 &&
    input.boundaryTop < input.viewportBottom - 1 &&
    input.boundaryBottom - input.boundaryTop > 1;
}

export interface HistoryPrefetchInput {
  managed: boolean;
  detached: boolean;
  armed: boolean;
  fromTop: number;
  threshold: number;
}

/** Wheel input only pages directly when native scrolling cannot move farther. */
export function wheelHistoryPrefetch(armed: boolean, fromTop: number): boolean {
  return armed && fromTop <= 2;
}

/** Do not change the off-screen extent under native momentum. */
export function deferHistoryPrepend(active: boolean, fromTop: number, viewportHeight: number): boolean {
  return active && fromTop > viewportHeight;
}

export function historyPrefetchTransition(
  input: HistoryPrefetchInput,
): { armed: boolean; request: boolean } {
  if (!input.managed) return { armed: false, request: false };
  if (!input.detached) return { armed: true, request: false };
  if (input.fromTop >= input.threshold) return { armed: true, request: false };
  if (input.armed) return { armed: false, request: true };
  return { armed: false, request: false };
}

export function scrollbackFillRemaining(input: {
  targetHeight: number;
  baseScrollHeight: number;
  currentScrollHeight: number;
  skeletonHeight: number;
}): number {
  const addedHeight = Math.max(
    0,
    input.currentScrollHeight - input.baseScrollHeight - input.skeletonHeight,
  );
  return Math.max(0, input.targetHeight - addedHeight);
}

/**
 * Once an older page has mounted, the quiet boundary now represents the next
 * page rather than the page that just loaded. If the reader is still looking
 * at that boundary, advance exactly past it so the fetched rows occupy the
 * placeholder's former screen area. A reader who has moved away keeps native
 * ownership of the viewport.
 */
export function scrollbackReplacementFromTop(input: {
  currentFromTop: number;
  boundaryHeight: number;
  mountedContent: boolean;
}): number | null {
  if (!input.mountedContent || input.boundaryHeight <= 1) return null;
  if (input.currentFromTop >= input.boundaryHeight - 1) return null;
  return input.boundaryHeight;
}

export function shouldContinueScrollbackFill(input: {
  remaining: number;
  loadedRows: number;
  minimumRows: number;
  fromTop: number;
  viewportHeight: number;
  reachedStart: boolean;
  loadingOlder: boolean;
  beforeSeq: number | null;
}): boolean {
  return !input.reachedStart &&
    !input.loadingOlder &&
    input.beforeSeq !== null &&
    input.fromTop <= input.viewportHeight * 3 &&
    (input.loadedRows < input.minimumRows || input.remaining > 24);
}

export interface TranscriptMagnetInput {
  history: boolean;
  working: boolean;
  detached: boolean;
  touching: boolean;
  fromBottom: number;
  threshold: number;
  followHeldOff?: boolean;
}

/** History always owns bottom-following. Page View only owns it while its live
 * tail is actively streaming; a settled page's control remains a plain
 * scroll-to-page-bottom action. */
export function shouldMagnetizeTranscript(
  input: TranscriptMagnetInput,
): boolean {
  return (input.history || input.working) &&
    input.detached &&
    !input.followHeldOff &&
    !input.touching &&
    input.fromBottom <= input.threshold;
}

export type TranscriptScrollSettleDecision = "defer" | "follow" | "settle";

/** A native touch must remain authoritative until the finger lifts. The
 * inactivity timer can expire during a long pull at the live edge without a
 * final `scroll` event; treating that as settled loses the only opportunity to
 * re-enter Following after touchend. */
export function transcriptScrollSettleDecision(
  input: TranscriptMagnetInput,
): TranscriptScrollSettleDecision {
  if (input.touching) return "defer";
  return shouldMagnetizeTranscript(input) ? "follow" : "settle";
}

export function magneticHapticTransition(
  armed: boolean,
  fromBottom: number,
  threshold: number,
): { armed: boolean; fire: boolean } {
  if (!armed && fromBottom <= threshold) return { armed: true, fire: true };
  // Native scroll settling can oscillate by a few pixels at the boundary.
  // Require a deliberate retreat before another quiet orientation tick.
  if (armed && fromBottom >= threshold * 1.75) {
    return { armed: false, fire: false };
  }
  return { armed, fire: false };
}

export function positionTranscriptViewport(
  el: HTMLElement,
  saved: ReturnType<typeof getTranscriptViewport>,
  following: boolean,
  oldestOffset: (el: HTMLElement, scrollHeight: number) => number,
  cachedAnchor: { row: HTMLElement | null },
) {
  const anchorAttr = saved?.anchorAttr ?? "data-key";
  const anchorRow = saved?.anchorKey == null
    ? null
    : cachedAnchor.row && el.contains(cachedAnchor.row) && cachedAnchor.row.getAttribute(anchorAttr) === saved.anchorKey
      ? cachedAnchor.row
      : el.querySelector<HTMLElement>(`[${anchorAttr}="${CSS.escape(saved.anchorKey)}"]`);
  cachedAnchor.row = anchorRow;
  const anchorTop = anchorRow
    ? anchorRow.getBoundingClientRect().top - el.getBoundingClientRect().top
    : null;
  const offsetBefore = el.scrollTop;
  const scrollHeight = el.scrollHeight;
  let target = saved
    ? transcriptRestoreTargetOffset({
        savedOffset: saved.scrollOffset,
        currentOffset: offsetBefore,
        anchorTop,
        savedAnchorTop: saved.anchorOffset,
      })
    : following ? 0 : oldestOffset(el, scrollHeight);
  if (saved) {
    // After a resize or tail trim, the saved position or mounted anchor
    // can fall beyond the scroll range. Settle at the nearest reachable pixel.
    const oldest = oldestOffset(el, scrollHeight);
    target = Math.max(Math.min(0, oldest), Math.min(target, Math.max(0, oldest)));
  }
  const tolerance = target === 0 || anchorTop !== null ? 1 : 0.5;
  if (Math.abs(offsetBefore - target) > tolerance) el.scrollTop = target;
  const offsetAfter = Math.abs(offsetBefore - target) > tolerance ? el.scrollTop : offsetBefore;
  return {
    scrollHeight,
    settledAnchorTop: anchorTop === null ? null : anchorTop + offsetBefore - offsetAfter,
    scrollTop: offsetAfter,
    stableOffset: Math.abs(offsetAfter - target) <= tolerance,
    // The reading row already sat where it was saved. Rows still mounting
    // beyond it change the scroll extent, not what the reader sees.
    anchorHeld: saved !== null && anchorTop !== null && offsetAfter === offsetBefore &&
      Math.abs(anchorTop - saved.anchorOffset) <= tolerance,
  };
}
