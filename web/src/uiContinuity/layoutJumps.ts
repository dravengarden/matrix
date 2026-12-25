import { QUIET_MS, type ReaderActivity } from "./activity";
import type { AnchorRegion, ContinuityReport } from "./reporter";

// WebKit has no LayoutShift entries. This watches the place of a few regions
// through IntersectionObserver instead: the browser compares each target with
// a frame drawn around its last known place while it renders, and calls back
// only when the target left that frame. Nothing here reads geometry, and a page
// where nothing moves runs no code at all.
//
// A reference is taken when the page has been quiet for QUIET_MS after the
// reader's last action, and dropped by a move that action explains.
//
// It cannot see: a region that is not on this list or is partly scrolled out of
// view; a move of less than MIN_JUMP_PX or one that ends within one rendered
// frame; a region that shrinks inside its old place; and any move within QUIET_MS
// of the reader's own action.

export const MIN_JUMP_PX = 12;
/** A displaced region is located once more after this, where it came to rest. */
export const SETTLE_MS = 300;
const LOOK_AGAIN_MS = 2_000;
const LOOKS = 5;
/** Displacements followed up between two quiet references: something that keeps
 * moving by itself must not keep this running on an idle page. */
const FOLLOW_UPS = 8;

export interface Placement {
  readonly top: number;
  readonly left: number;
  readonly bottom: number;
  readonly right: number;
  /** Visible share of the target inside the frame. */
  readonly ratio: number;
  readonly viewport: { readonly width: number; readonly height: number };
}

export interface LayoutJumpPort {
  after(ms: number, callback: () => void): () => void;
  /** The element that holds the region's place now; a DOM lookup, no layout. */
  find(region: AnchorRegion): Element | null;
  /** Deliver the placement once now, then whenever the target crosses `margin`
   * (IntersectionObserver `rootMargin`). */
  observe(target: Element, margin: string, deliver: (placement: Placement) => void): () => void;
}

interface Slot {
  readonly region: AnchorRegion;
  element: Element | undefined;
  stop: (() => void) | undefined;
  followUps: number;
}

const REGIONS: readonly AnchorRegion[] = [
  "sidebar_row",
  "composer",
  "pane_header",
  "mobile_workbench",
];

const distance = (a: Placement, b: Placement): number =>
  Math.max(Math.abs(a.top - b.top), Math.abs(a.left - b.left));

/** The place itself plus the tolerance, as insets from the viewport's edges. */
function frameAround({ top, left, bottom, right, viewport }: Placement): string {
  const inset = (value: number): string => `${MIN_JUMP_PX - Math.floor(value)}px`;
  return [
    inset(top),
    inset(viewport.width - right),
    inset(viewport.height - bottom),
    inset(left),
  ].join(" ");
}

export function createLayoutJumpMonitor(
  port: LayoutJumpPort,
  activity: Pick<ReaderActivity, "quietIn" | "scrolledRecently">,
  report: ContinuityReport,
) {
  const slots = REGIONS.map(
    (region): Slot => ({ region, element: undefined, stop: undefined, followUps: 0 }),
  );
  let cancelRefresh: (() => void) | undefined;
  let looks = LOOKS;

  const release = (slot: Slot): void => {
    slot.stop?.();
    slot.stop = slot.element = undefined;
  };
  const explained = (region: AnchorRegion): boolean =>
    activity.quietIn() > 0 || (region === "sidebar_row" && activity.scrolledRecently());

  /** One delivery of where `element` is. A place that is not fully in view is
   * no reference: its next move may be a scroll or a sheet. */
  const locate = (slot: Slot, element: Element, then: (at: Placement) => void): void => {
    slot.element = element;
    slot.stop = port.observe(element, "0px", (at) => {
      slot.stop?.();
      slot.stop = undefined;
      if (at.ratio < 1 || at.right <= at.left) release(slot);
      else then(at);
    });
  };

  const watch = (slot: Slot, base: Placement): void => {
    slot.stop = port.observe(slot.element!, frameAround(base), (at) => {
      if (at.ratio >= 1) return;
      slot.stop?.();
      slot.stop = undefined;
      displaced(slot, base, at);
    });
  };

  const displaced = (slot: Slot, base: Placement, at: Placement): void => {
    if (explained(slot.region) || slot.followUps >= FOLLOW_UPS) {
      release(slot);
      return;
    }
    slot.followUps += 1;
    const before = slot.element!;
    const first = before.isConnected ? distance(at, base) : 0;
    slot.stop = port.after(SETTLE_MS, () => {
      slot.stop = undefined;
      const now = port.find(slot.region);
      if (!now || explained(slot.region)) {
        release(slot);
        return;
      }
      locate(slot, now, (settled) => {
        // The place is what counts. Rows that changed order leave the first
        // row's place where it was.
        const rest = distance(settled, base);
        const returned = rest < MIN_JUMP_PX;
        const shift = returned && now === before ? first : rest;
        if (shift >= MIN_JUMP_PX && !explained(slot.region))
          report("layout_jump", { region: slot.region, shift_px: Math.round(shift), returned });
        watch(slot, settled);
      });
    });
  };

  const refresh = (): void => {
    cancelRefresh = undefined;
    const wait = activity.quietIn();
    // The release asks again. It may never come (a native menu takes it), so
    // nothing here waits for it.
    if (wait === Infinity) return;
    if (wait > 0) {
      schedule(wait);
      return;
    }
    let found = false;
    for (const slot of slots) {
      release(slot);
      slot.followUps = 0;
      const element = port.find(slot.region);
      if (!element) continue;
      found = true;
      // A list still coasting has no resting place to compare with.
      if (explained(slot.region)) continue;
      locate(slot, element, (at) => watch(slot, at));
    }
    // A cold start has nothing to watch yet; ask a few times, never forever.
    if (found) looks = 0;
    else if (looks > 0) {
      looks -= 1;
      schedule(LOOK_AGAIN_MS);
    }
  };
  const schedule = (ms: number): void => {
    cancelRefresh = port.after(ms, refresh);
  };

  return {
    /** Take new references once the page is quiet. At most one timer waits. */
    request(): void {
      if (cancelRefresh === undefined) schedule(QUIET_MS);
    },
    suspend(): void {
      cancelRefresh?.();
      cancelRefresh = undefined;
      slots.forEach(release);
    },
  };
}
