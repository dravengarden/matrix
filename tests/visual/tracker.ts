import { type Page, test } from "@playwright/test";
import { expect } from "./harness.ts";

/** One element that left the place it had when tracking started. */
export interface Moved {
  readonly element: string;
  readonly pixels: number;
  readonly region: string;
}

interface Tracker {
  start(fromFirstFrame: boolean): void;
  stop(): { moved: Moved[]; tracked: number };
}
type TrackedWindow = Window & { readonly matrixTracker: Tracker };

/**
 * Follow every piece of text and every control on screen, frame by frame, in
 * viewport coordinates: what the reader's eye or finger is on. Elements that
 * appear later are new content, not displaced content, unless the caller
 * watches a load, where everything is followed from its own first frame.
 *
 * A value that changes in place may grow or shrink from the side it is aligned
 * to. A node React replaced is found again by its text.
 */
export function installTracker(): void {
  interface Place {
    readonly left: number;
    readonly right: number;
    readonly top: number;
    readonly bottom: number;
  }
  interface Followed {
    node: Element;
    readonly key: string;
    readonly name: string;
    readonly region: string;
    readonly at: Place;
    pixels: number;
  }
  const CONTROL = 'button, a[href], input, textarea, [role="button"], [contenteditable="true"]';
  let followed: Followed[] = [];
  let seen = new WeakSet<Element>();
  let running = false;
  let follow = false;

  /** Another layer paints over it: a drawer waiting under the page, say. */
  const covered = (node: Element, rect: DOMRect): boolean => {
    const x = (Math.max(0, rect.left) + Math.min(innerWidth, rect.right)) / 2;
    const y = (Math.max(0, rect.top) + Math.min(innerHeight, rect.bottom)) / 2;
    const top = document.elementFromPoint(x, y);
    return top !== null && !top.contains(node) && !node.contains(top);
  };
  const visible = (node: Element, rect: DOMRect): boolean =>
    rect.width > 0 &&
    rect.height > 0 &&
    rect.bottom > 0 &&
    rect.right > 0 &&
    rect.top < innerHeight &&
    rect.left < innerWidth &&
    node.checkVisibility({ opacityProperty: true, visibilityProperty: true }) &&
    !covered(node, rect);
  const label = (node: Element): string =>
    (node.getAttribute("aria-label") ?? node.textContent ?? "").trim().slice(0, 60);
  const keyOf = (node: Element): string => `${node.tagName}|${label(node)}`;
  const candidates = (): Element[] =>
    [...document.body.querySelectorAll("*")].filter(
      (node) =>
        node.closest("svg, script, style, noscript") === null &&
        (node.matches(CONTROL) ||
          [...node.childNodes].some(
            (child) => child.nodeType === Node.TEXT_NODE && (child.textContent ?? "").trim() !== "",
          )),
    );
  const regionOf = (node: Element): string => {
    if (node.closest("[data-transcript-session]") !== null) return "transcript";
    const owner = node.closest(
      "[data-desktop-pane], [data-desktop-region], [role=dialog], nav, header, footer",
    );
    return (
      owner?.getAttribute("data-desktop-pane") ??
      owner?.getAttribute("data-desktop-region") ??
      owner?.getAttribute("role") ??
      owner?.tagName.toLowerCase() ??
      "page"
    );
  };
  const add = (): void => {
    for (const node of candidates()) {
      if (seen.has(node)) continue;
      const rect = node.getBoundingClientRect();
      if (!visible(node, rect)) continue;
      seen.add(node);
      followed.push({
        at: { left: rect.left, right: rect.right, top: rect.top, bottom: rect.bottom },
        key: keyOf(node),
        name: `${node.tagName.toLowerCase()} "${label(node)}"`,
        node,
        pixels: 0,
        region: regionOf(node),
      });
    }
  };
  const measure = (): void => {
    let byKey: Map<string, Element[]> | undefined;
    for (const item of followed) {
      if (!item.node.isConnected) {
        byKey ??= Map.groupBy(candidates(), keyOf);
        const [again, ...others] = byKey.get(item.key) ?? [];
        if (again === undefined || others.length > 0) continue;
        item.node = again;
      }
      const rect = item.node.getBoundingClientRect();
      if (rect.width === 0 || rect.height === 0) continue;
      const { at } = item;
      const middle = Math.abs((rect.left + rect.right) / 2 - (at.left + at.right) / 2);
      const x = Math.min(Math.abs(rect.left - at.left), Math.abs(rect.right - at.right), middle);
      const y = Math.min(Math.abs(rect.top - at.top), Math.abs(rect.bottom - at.bottom));
      item.pixels = Math.max(item.pixels, x, y);
    }
  };
  const frame = (): void => {
    if (!running) return;
    // The newest ResizeObserver reports last in a frame: the app's own
    // corrections from observers are in, so this is the layout that is painted.
    const painted = new ResizeObserver(() => {
      painted.disconnect();
      if (!running) return;
      measure();
      if (follow) add();
    });
    painted.observe(document.body);
    requestAnimationFrame(frame);
  };
  const tracker: Tracker = {
    start: (fromFirstFrame) => {
      followed = [];
      seen = new WeakSet();
      follow = fromFirstFrame;
      running = true;
      add();
      requestAnimationFrame(frame);
    },
    stop: () => {
      running = false;
      measure();
      return {
        moved: followed
          // Scroll offsets are whole pixels, line heights are not: less than one
          // pixel is the rounding of a held scroll position.
          .filter((item) => item.pixels >= 1)
          .map(({ name, pixels, region }) => ({ element: name, pixels, region }))
          .sort((a, b) => b.pixels - a.pixels),
        tracked: followed.length,
      };
    },
  };
  Object.assign(window, { matrixTracker: tracker });
}

export async function startTracking(page: Page, fromFirstFrame = false): Promise<void> {
  await page.evaluate((follow) => {
    (window as unknown as TrackedWindow).matrixTracker.start(follow);
  }, fromFirstFrame);
}

export async function stopTracking(page: Page): Promise<{ moved: Moved[]; tracked: number }> {
  // Two more frames, so the final layout is always sampled.
  return await page.evaluate(async () => {
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    return (window as unknown as TrackedWindow).matrixTracker.stop();
  });
}

/** Nothing on screen moved, except content `allow` names as intended. */
export async function expectNoDisplacement(
  page: Page,
  state: string,
  allow: (moved: Moved) => boolean = () => false,
): Promise<void> {
  const { moved, tracked } = await stopTracking(page);
  const unexpected = moved.filter((item) => !allow(item));
  const worst = unexpected[0];
  const meant = moved.find(allow);
  test.info().annotations.push({
    type: `displacement: ${state}`,
    description:
      (worst ? `${worst.pixels.toFixed(1)}px ${worst.element}` : "0px") +
      (meant ? ` (meant: ${meant.pixels.toFixed(1)}px ${meant.element})` : ""),
  });
  expect.soft(tracked, "elements tracked").toBeGreaterThan(5);
  expect
    .soft(
      unexpected.slice(0, 12).map((item) => `${item.pixels.toFixed(1)}px ${item.element}`),
      `${state} moved content`,
    )
    .toEqual([]);
}
