// Fine-grained, zero-reflow Transcript scroll diagnostics routed into the
// async Clio LogFs pipeline (`uiTelemetry.ts`).
//
// Reads zero DOM layout properties on its own — callers pass scalar values
// (`scrollTop`, `scrollHeight`, `clientHeight`) they have already read.

import {
  recordUiAnomaly,
  recordUiBreadcrumb,
  recordUiEvent,
  round1,
  sanitizeUiTraceId,
  setUiTelemetryBusy,
} from "./uiTelemetry.ts";

export type TranscriptScrollTrigger =
  | "touch"
  | "wheel"
  | "pointer_scrollbar"
  | "keyboard"
  | "desktop_nav"
  | "direct_manip"
  | "nested_scroll"
  | "programmatic"
  | "settle_magnetic"
  | "sticky_store"
  | "locate_tool"
  | "projection_restore"
  | "viewport_restore"
  | "explore_page_start"
  | "explore_page_bottom"
  | "optimistic_send"
  | "catch_up_tap"
  | "page_settled"
  | "unknown";

export interface ScrollGeometry {
  scrollTop: number;
  scrollHeight: number;
  clientHeight: number;
}

export interface TranscriptScrollContext {
  sessionId: string;
  mode: "history" | "page";
  working: boolean;
  windowLive: boolean;
  itemsCount: number;
}

interface ActiveGesture {
  trigger: TranscriptScrollTrigger;
  startMs: number;
  startScrollTop: number;
  lastScrollTop: number;
  minScrollTop: number;
  maxScrollTop: number;
  scrollEvents: number;
  followingBefore: boolean;
  renderPausedSinceMs: number | null;
}

const UNEXPECTED_JUMP_PX = 120;
const FOLLOW_DRIFT_PX = 24;
const DETACH_SNAPBACK_PREV_PX = 120;
const RENDER_PAUSE_STUCK_MS = 5_000;
const ANOMALY_COOLDOWN_MS = 5_000;

export class TranscriptScrollTracker {
  private gesture: ActiveGesture | null = null;
  private lastScrollTop: number | null = null;
  private lastScrollHeight: number | null = null;
  private lastClientHeight: number | null = null;
  private lastSessionId = "";
  private lastAnomalyAt = new Map<string, number>();

  constructor(
    private readonly now: () => number = () => performance.now(),
    private readonly emitAnomaly = recordUiAnomaly,
  ) {}

  private traceId(sessionId: string): string | undefined {
    return sanitizeUiTraceId("s", sessionId);
  }

  private resetIfSessionChanged(sessionId: string): void {
    if (this.lastSessionId === sessionId) return;
    this.lastSessionId = sessionId;
    this.lastScrollTop = null;
    this.lastScrollHeight = null;
    this.lastClientHeight = null;
    this.gesture = null;
    setUiTelemetryBusy("scroll", false);
  }

  private canEmitAnomaly(kind: string): boolean {
    const t = this.now();
    const prev = this.lastAnomalyAt.get(kind) ?? -ANOMALY_COOLDOWN_MS;
    if (t - prev < ANOMALY_COOLDOWN_MS) return false;
    this.lastAnomalyAt.set(kind, t);
    return true;
  }

  /** Called when native scroll ownership begins or extends. */
  onGestureActivity(
    trigger: TranscriptScrollTrigger,
    geom: ScrollGeometry,
    following: boolean,
    renderPaused: boolean,
    ctx: TranscriptScrollContext,
  ): void {
    this.resetIfSessionChanged(ctx.sessionId);
    const t = this.now();
    setUiTelemetryBusy("scroll", true);
    if (!this.gesture) {
      this.gesture = {
        trigger,
        startMs: t,
        startScrollTop: geom.scrollTop,
        lastScrollTop: geom.scrollTop,
        minScrollTop: geom.scrollTop,
        maxScrollTop: geom.scrollTop,
        scrollEvents: 0,
        followingBefore: following,
        renderPausedSinceMs: renderPaused ? t : null,
      };
      recordUiBreadcrumb(
        "transcript",
        "transcript.scroll.gesture_start",
        "Transcript scroll gesture started",
        {
          trigger,
          scroll_top: round1(geom.scrollTop),
          from_bottom: round1(Math.max(0, -geom.scrollTop)),
          scroll_height: Math.round(geom.scrollHeight),
          client_height: Math.round(geom.clientHeight),
          following,
          working: ctx.working,
          mode: ctx.mode,
        },
        this.traceId(ctx.sessionId),
      );
      return;
    }
    if (
      renderPaused && this.gesture.renderPausedSinceMs !== null &&
      t - this.gesture.renderPausedSinceMs > RENDER_PAUSE_STUCK_MS &&
      this.canEmitAnomaly("render_pause_stuck")
    ) {
      this.emitAnomaly(
        "transcript",
        "transcript.scroll.anomaly.render_pause_stuck",
        "Transcript render pause exceeded threshold during scroll",
        {
          trigger: this.gesture.trigger,
          paused_ms: Math.round(t - this.gesture.renderPausedSinceMs),
          scroll_events: this.gesture.scrollEvents,
          from_bottom: round1(Math.max(0, -geom.scrollTop)),
          working: ctx.working,
          mode: ctx.mode,
        },
        this.traceId(ctx.sessionId),
      );
    }
  }

  /** Called inside `onScroll` with already-read geometry; detects unexpected
   *  jumps or snap-backs without touching DOM layout. */
  onScrollSample(
    geom: ScrollGeometry,
    state: {
      following: boolean;
      nativeScrollActive: boolean;
      viewportRestoreActive: boolean;
      selfCorrection: boolean;
      hadReaderIntent: boolean;
    },
    ctx: TranscriptScrollContext,
  ): void {
    this.resetIfSessionChanged(ctx.sessionId);
    const prevTop = this.lastScrollTop;
    const prevHeight = this.lastScrollHeight;
    const prevClientHeight = this.lastClientHeight;
    this.lastScrollTop = geom.scrollTop;
    this.lastScrollHeight = geom.scrollHeight;
    this.lastClientHeight = geom.clientHeight;

    if (this.gesture) {
      this.gesture.scrollEvents += 1;
      this.gesture.lastScrollTop = geom.scrollTop;
      if (geom.scrollTop < this.gesture.minScrollTop) {
        this.gesture.minScrollTop = geom.scrollTop;
      }
      if (geom.scrollTop > this.gesture.maxScrollTop) {
        this.gesture.maxScrollTop = geom.scrollTop;
      }
    }

    if (prevTop === null || state.selfCorrection || state.viewportRestoreActive) {
      return;
    }

    const deltaTop = geom.scrollTop - prevTop;
    const prevFromBottom = Math.max(0, -prevTop);
    const fromBottom = Math.max(0, -geom.scrollTop);
    const heightDelta = prevHeight === null ? 0 : geom.scrollHeight - prevHeight;
    const clientHeightDelta = prevClientHeight === null ? 0 : geom.clientHeight - prevClientHeight;

    // 1) Detached reader unexpectedly snapped back to the bottom edge without
    //    active native scrolling.
    if (
      !state.following &&
      !state.nativeScrollActive &&
      prevFromBottom >= DETACH_SNAPBACK_PREV_PX &&
      fromBottom <= 2 &&
      this.canEmitAnomaly("detach_snapback")
    ) {
      this.emitAnomaly(
        "transcript",
        "transcript.scroll.anomaly.detach_snapback",
        "Detached transcript unexpectedly snapped back to latest edge",
        {
          prev_scroll_top: round1(prevTop),
          scroll_top: round1(geom.scrollTop),
          delta_px: round1(deltaTop),
          height_delta_px: Math.round(heightDelta),
          scroll_height: Math.round(geom.scrollHeight),
          client_height: Math.round(geom.clientHeight),
          working: ctx.working,
          mode: ctx.mode,
          window_live: ctx.windowLive,
          items_count: ctx.itemsCount,
        },
        this.traceId(ctx.sessionId),
      );
      return;
    }

    // 2) Unexpected idle jumps or extreme single-sample native teleports.
    const residualJump = Math.abs(deltaTop - clientHeightDelta);
    if (
      (state.nativeScrollActive
        ? (heightDelta >= 200 && residualJump >= 600) || Math.abs(deltaTop) >= 1200
        : residualJump >= UNEXPECTED_JUMP_PX && !(state.following && fromBottom <= 2)) &&
      this.canEmitAnomaly("unexpected_jump")
    ) {
      this.emitAnomaly(
        "transcript",
        "transcript.scroll.anomaly.unexpected_jump",
        "Transcript scrollTop jumped unexpectedly",
        {
          prev_scroll_top: round1(prevTop),
          scroll_top: round1(geom.scrollTop),
          delta_px: round1(deltaTop),
          height_delta_px: Math.round(heightDelta),
          client_height_delta_px: Math.round(clientHeightDelta),
          from_bottom: round1(fromBottom),
          scroll_height: Math.round(geom.scrollHeight),
          client_height: Math.round(geom.clientHeight),
          following: state.following,
          had_reader_intent: state.hadReaderIntent,
          native_scroll_active: state.nativeScrollActive,
          working: ctx.working,
          mode: ctx.mode,
          window_live: ctx.windowLive,
          items_count: ctx.itemsCount,
        },
        this.traceId(ctx.sessionId),
      );
    }
  }

  onPrependJumpRecovered(
    phase: "layout" | "scroll", before: number, after: number,
    addedHeight: number, ctx: TranscriptScrollContext,
  ): void {
    this.resetIfSessionChanged(ctx.sessionId);
    this.lastScrollTop = after;
    this.emitAnomaly("transcript", "transcript.scroll.anomaly.prepend_jump_recovered",
      "Transcript history prepend jump recovered", {
        phase, scroll_top_before: round1(before), scroll_top_after: round1(after),
        added_height_px: Math.round(addedHeight), mode: ctx.mode,
      }, this.traceId(ctx.sessionId));
  }

  /** Called when native scroll ownership settles (or direct manipulation ends). */
  onGestureSettled(
    decision: "follow" | "detached" | "direct_manip_end" | "unmount" | "reset",
    geom: ScrollGeometry,
    followingAfter: boolean,
    anchorCaptured: boolean,
    ctx: TranscriptScrollContext,
  ): void {
    setUiTelemetryBusy("scroll", false);
    const active = this.gesture;
    this.gesture = null;
    if (!active) return;

    const t = this.now();
    const durationMs = Math.max(0, t - active.startMs);
    const renderPausedMs = active.renderPausedSinceMs !== null
      ? Math.max(0, t - active.renderPausedSinceMs)
      : 0;
    const fromBottom = Math.max(0, -geom.scrollTop);
    const spanPx = Math.abs(active.maxScrollTop - active.minScrollTop);

    recordUiEvent(
      "transcript",
      "info",
      "transcript.scroll.gesture",
      "Transcript scroll gesture settled",
      {
        trigger: active.trigger,
        decision,
        duration_ms: Math.round(durationMs),
        render_paused_ms: Math.round(renderPausedMs),
        scroll_events: active.scrollEvents,
        start_scroll_top: round1(active.startScrollTop),
        end_scroll_top: round1(geom.scrollTop),
        delta_px: round1(geom.scrollTop - active.startScrollTop),
        span_px: round1(spanPx),
        from_bottom: round1(fromBottom),
        scroll_height: Math.round(geom.scrollHeight),
        client_height: Math.round(geom.clientHeight),
        following_before: active.followingBefore,
        following_after: followingAfter,
        anchor_captured: anchorCaptured,
        working: ctx.working,
        mode: ctx.mode,
        window_live: ctx.windowLive,
        items_count: ctx.itemsCount,
      },
      this.traceId(ctx.sessionId),
    );

    if (
      followingAfter &&
      decision !== "unmount" &&
      decision !== "reset" &&
      fromBottom > FOLLOW_DRIFT_PX &&
      this.canEmitAnomaly("follow_drift")
    ) {
      this.emitAnomaly(
        "transcript",
        "transcript.scroll.anomaly.follow_drift",
        "Following transcript settled away from latest edge",
        {
          trigger: active.trigger,
          decision,
          from_bottom: round1(fromBottom),
          scroll_top: round1(geom.scrollTop),
          scroll_height: Math.round(geom.scrollHeight),
          client_height: Math.round(geom.clientHeight),
          working: ctx.working,
          mode: ctx.mode,
        },
        this.traceId(ctx.sessionId),
      );
    }
  }

  /** Record follow <-> detach transitions. */
  onFollowChanged(
    following: boolean,
    trigger: TranscriptScrollTrigger,
    geom: ScrollGeometry | null,
    ctx: TranscriptScrollContext,
  ): void {
    this.resetIfSessionChanged(ctx.sessionId);
    recordUiEvent(
      "transcript",
      "info",
      "transcript.scroll.follow",
      following ? "Transcript entered follow mode" : "Transcript detached from latest",
      {
        following,
        trigger,
        scroll_top: geom ? round1(geom.scrollTop) : null,
        from_bottom: geom ? round1(Math.abs(geom.scrollTop)) : null,
        scroll_height: geom ? Math.round(geom.scrollHeight) : null,
        client_height: geom ? Math.round(geom.clientHeight) : null,
        working: ctx.working,
        mode: ctx.mode,
        window_live: ctx.windowLive,
        items_count: ctx.itemsCount,
      },
      this.traceId(ctx.sessionId),
    );
  }

  /** Record detached anchor restore results. Tiny (<0.5px) no-op restores stay
   *  in breadcrumbs only; visible corrections or missing anchors emit events. */
  onAnchorRestore(
    reason: "timeline_update" | "resize" | "scrollback_replace",
    result: {
      hadKey: boolean;
      scrollTopBefore: number;
      scrollTopAfter: number;
      scrollHeight: number;
      clientHeight: number;
    },
    ctx: TranscriptScrollContext,
  ): void {
    const delta = result.scrollTopAfter - result.scrollTopBefore;
    const fields = {
      reason,
      had_key: result.hadKey,
      scroll_top_before: round1(result.scrollTopBefore),
      scroll_top_after: round1(result.scrollTopAfter),
      delta_px: round1(delta),
      scroll_height: Math.round(result.scrollHeight),
      client_height: Math.round(result.clientHeight),
      working: ctx.working,
      mode: ctx.mode,
      window_live: ctx.windowLive,
      items_count: ctx.itemsCount,
    };
    if (Math.abs(delta) >= 0.5 || !result.hadKey) {
      recordUiEvent(
        "transcript",
        Math.abs(delta) >= UNEXPECTED_JUMP_PX ? "warn" : "debug",
        "transcript.scroll.anchor",
        "Transcript detached anchor restored",
        fields,
        this.traceId(ctx.sessionId),
      );
    } else {
      recordUiBreadcrumb(
        "transcript",
        "transcript.scroll.anchor",
        "Transcript detached anchor checked",
        fields,
        this.traceId(ctx.sessionId),
      );
    }
  }

  /** Record session/page viewport restoration outcome. */
  onViewportRestore(
    sessionId: string,
    detail: {
      mode: "history" | "page";
      savedFound: boolean;
      savedFollowing: boolean;
      savedOffset: number | null;
      actualScrollTop: number;
      anchorFound: boolean;
      tries: number;
      timedOut: boolean;
      offsetFallback?: boolean;
      durationMs: number;
    },
  ): void {
    const driftPx = detail.savedOffset !== null
      ? Math.abs(detail.actualScrollTop - detail.savedOffset)
      : 0;
    const fields = {
      mode: detail.mode,
      saved_found: detail.savedFound,
      saved_following: detail.savedFollowing,
      saved_offset: detail.savedOffset !== null ? round1(detail.savedOffset) : null,
      actual_scroll_top: round1(detail.actualScrollTop),
      drift_px: round1(driftPx),
      anchor_found: detail.anchorFound,
      tries: detail.tries,
      timed_out: detail.timedOut,
      offset_fallback: detail.offsetFallback ?? false,
      duration_ms: Math.round(detail.durationMs),
    };
    if (detail.timedOut) {
      this.emitAnomaly(
        "transcript",
        "transcript.scroll.anomaly.restore_timeout",
        detail.mode === "history"
          ? "Transcript viewport restore timed out and fell back to latest"
          : "Transcript page viewport restore timed out",
        fields,
        this.traceId(sessionId),
      );
    } else {
      recordUiEvent(
        "transcript",
        "info",
        "transcript.scroll.viewport_restore",
        "Transcript viewport restored",
        fields,
        this.traceId(sessionId),
      );
    }
  }

  /** Record scrollback / history pagination events. */
  onScrollback(
    sessionId: string,
    phase: "start" | "page_loaded" | "replace" | "retry" | "failed" | "backfill_start",
    fields: {
      beforeSeq: number | null;
      rowsDelta?: number;
      heightDelta?: number;
      fromTop?: number;
      fromBottom?: number;
      scrollHeight?: number;
      clientHeight?: number;
      attempt?: number;
    },
  ): void {
    const payload = {
      phase,
      before_seq: fields.beforeSeq,
      rows_delta: fields.rowsDelta,
      height_delta: fields.heightDelta !== undefined
        ? Math.round(fields.heightDelta)
        : undefined,
      from_top: fields.fromTop !== undefined ? round1(fields.fromTop) : undefined,
      from_bottom: fields.fromBottom !== undefined
        ? round1(fields.fromBottom)
        : undefined,
      scroll_height: fields.scrollHeight !== undefined
        ? Math.round(fields.scrollHeight)
        : undefined,
      client_height: fields.clientHeight !== undefined
        ? Math.round(fields.clientHeight)
        : undefined,
      attempt: fields.attempt,
    };
    if (phase === "failed") {
      this.emitAnomaly(
        "transcript",
        "transcript.scroll.anomaly.scrollback_failed",
        "Transcript scrollback history load failed",
        payload,
        this.traceId(sessionId),
      );
    } else {
      recordUiEvent(
        "transcript",
        "debug",
        "transcript.scroll.scrollback",
        `Transcript scrollback ${phase}`,
        payload,
        this.traceId(sessionId),
      );
    }
  }

  /** Record live row-windowing state transitions. */
  onLiveWindowToggle(
    sessionId: string,
    windowLive: boolean,
    totalRows: number,
    mountedRows: number,
    recycledHeight: number,
  ): void {
    recordUiEvent(
      "transcript",
      "debug",
      "transcript.scroll.live_window",
      windowLive ? "Transcript live windowing enabled" : "Transcript live windowing disabled",
      {
        window_live: windowLive,
        total_rows: totalRows,
        mounted_rows: mountedRows,
        recycled_rows: Math.max(0, totalRows - mountedRows),
        recycled_height: Math.round(recycledHeight),
      },
      this.traceId(sessionId),
    );
  }
}

const trackers = new WeakMap<HTMLElement, TranscriptScrollTracker>();

export function transcriptScrollTracker(
  el: HTMLElement,
): TranscriptScrollTracker {
  let tracker = trackers.get(el);
  if (!tracker) {
    tracker = new TranscriptScrollTracker();
    trackers.set(el, tracker);
  }
  return tracker;
}

export function trackAnchorRestore(
  el: HTMLElement,
  reason: "timeline_update" | "resize" | "scrollback_replace",
  hadKey: boolean,
  scrollTopBefore: number,
  ctx: TranscriptScrollContext,
): void {
  transcriptScrollTracker(el).onAnchorRestore(
    reason,
    {
      hadKey,
      scrollTopBefore,
      scrollTopAfter: el.scrollTop,
      scrollHeight: el.scrollHeight,
      clientHeight: el.clientHeight,
    },
    ctx,
  );
}

const SCROLLBACK_MOUNT_WAIT_MS = 900;

export async function waitForScrollbackMount(
  el: HTMLElement,
  previousRowCount: number,
  previousContentHeight: number,
  stillCurrent: () => boolean,
  deferred: () => boolean = () => false,
  committed?: () => boolean,
): Promise<boolean> {
  let deadline = performance.now() + SCROLLBACK_MOUNT_WAIT_MS;
  const changed = (): boolean => {
    // A committed prefix can contain only non-painting events. Conversely,
    // an unrelated resize is not evidence that this page was presented.
    if (committed) return committed();
    const bandHeight = el.querySelector<HTMLElement>(
      "[data-transcript-scrollback-fill]",
    )?.getBoundingClientRect().height ?? 0;
    const rowCount = el.querySelectorAll<HTMLElement>("[data-key]").length;
    const contentHeight = Math.max(0, el.scrollHeight - bandHeight);
    return rowCount > previousRowCount || contentHeight > previousContentHeight + 1;
  };
  while (stillCurrent() && (deferred() || performance.now() < deadline)) {
    await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    if (!stillCurrent()) return false;
    if (deferred()) deadline = performance.now() + SCROLLBACK_MOUNT_WAIT_MS;
    else if (changed()) return true;
    if (!committed) await new Promise<void>((resolve) => globalThis.setTimeout(resolve, 32));
  }
  return stillCurrent() && changed();
}
