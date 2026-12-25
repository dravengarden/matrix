import { installPlaceholderObserver } from "../ui/primitives/loadingMarks";
import { SignalCodes } from "../signalCodes.generated";
import { recordUiAnomaly } from "../uiTelemetry";
import { createReaderActivity } from "./activity";
import { type BlankPagePort, createBlankPageCheck, hasPaint } from "./blankPage";
import { createLayoutJumpMonitor, type LayoutJumpPort, type Placement } from "./layoutJumps";
import { hasMarkedSurface, installNavigationObserver, type NavigationKind } from "./marks";
import { createPlaceholderMonitor, type PlaceholderPort } from "./placeholders";
import {
  type AnchorRegion,
  type ContinuityEmit,
  type ContinuitySignals,
  createContinuityReporter,
} from "./reporter";

export interface ContinuityPorts {
  readonly document: Document;
  readonly window: Window;
  readonly timing: Pick<BlankPagePort, "now" | "after"> &
    Pick<PlaceholderPort, "frame" | "cancelFrame" | "settled">;
  readonly observe: LayoutJumpPort["observe"] | undefined;
  readonly emit: ContinuityEmit;
}

const ANCHORS: Record<AnchorRegion, string> = {
  composer: "[data-composer-stack-slot='primary']",
  mobile_workbench: "[data-mobile-session-nav='true']",
  pane_header: "[data-cockpit-pane-header]",
  sidebar_row: "[data-desktop-region='sessions.list'] ul, ul[data-mobile-overflow-layer='true']",
};

function findAnchor(document: Document, region: AnchorRegion): Element | null {
  const element = document.querySelector(ANCHORS[region]);
  // The place of the first row, whichever row that is.
  return region === "sidebar_row" ? (element?.firstElementChild ?? null) : element;
}

/** Whether the reader has anything to look at where this phase leads. */
function painted(document: Document, phase: "boot" | NavigationKind): boolean {
  // The saved last screen still covers the page (bootSnapshot.ts).
  if (document.getElementById("boot-snapshot")) return true;
  const root = document.getElementById("root");
  if (!root || !hasPaint(root)) return false;
  if (phase === "boot") return true;
  // The reading area alone: the sidebar and the composer paint around a hole.
  const cockpit = document.querySelector("[data-cockpit-work-area]");
  if (cockpit) return hasPaint(cockpit);
  const mobile = document.querySelector("[data-mobile-session-surface='true']");
  if (!mobile) return true;
  const page = mobile.querySelector("[data-mobile-drawer-surface='true']");
  return page !== null && hasPaint(page);
}

/** Wire the monitors to one page. Returns the teardown. */
export function startUiContinuity(ports: ContinuityPorts): () => void {
  const { document, window, timing } = ports;
  const visible = (): boolean => document.visibilityState === "visible";
  const activity = createReaderActivity(timing.now);
  const report = createContinuityReporter(timing.now, ports.emit);
  const placeholders = createPlaceholderMonitor({ ...timing, visible }, activity, report);
  const blank = createBlankPageCheck(
    {
      ...timing,
      visible,
      marked: hasMarkedSurface,
      painted: (phase) => painted(document, phase),
    },
    report,
  );
  const jumps = ports.observe
    ? createLayoutJumpMonitor(
        {
          after: timing.after,
          find: (region) => findAnchor(document, region),
          observe: ports.observe,
        },
        activity,
        report,
      )
    : undefined;

  const acted = (): void => {
    activity.acted();
    jumps?.request();
  };
  const moved = (): void => {
    activity.moved();
    jumps?.request();
  };
  const down = (): void => {
    activity.hold("pointer", true);
    acted();
  };
  const up = (): void => {
    activity.hold("pointer", false);
    moved();
  };
  const touch = (event: Event): void => {
    activity.hold("touch", (event as TouchEvent).touches.length > 0);
    if (event.type === "touchstart") acted();
    else moved();
  };
  const visibility = (): void => {
    blank.drop();
    if (visible()) moved();
    else jumps?.suspend();
  };
  const listeners: readonly (readonly [EventTarget | null, string, (event: Event) => void])[] = [
    [document, "pointerdown", down],
    [document, "pointerup", up],
    [document, "pointercancel", up],
    [document, "touchstart", touch],
    [document, "touchend", touch],
    [document, "touchcancel", touch],
    [document, "keydown", acted],
    [document, "beforeinput", acted],
    [document, "focusin", moved],
    [document, "focusout", moved],
    [document, "scroll", activity.scrolled],
    [document, "visibilitychange", visibility],
    [window, "resize", moved],
    [window.visualViewport, "resize", moved],
  ];
  const options = { capture: true, passive: true };
  for (const [target, type, handler] of listeners) target?.addEventListener(type, handler, options);

  const stopPlaceholders = installPlaceholderObserver(placeholders);
  const stopNavigation = installNavigationObserver({
    surfaceCommitted: placeholders.contentChanged,
    navigated(kind) {
      placeholders.contentChanged();
      acted();
      blank.expect(kind);
    },
  });
  blank.expect("boot");
  moved();

  return () => {
    stopPlaceholders();
    stopNavigation();
    blank.drop();
    jumps?.suspend();
    for (const [target, type, handler] of listeners)
      target?.removeEventListener(type, handler, options);
  };
}

function observePlacement(
  target: Element,
  margin: string,
  deliver: (placement: Placement) => void,
): () => void {
  const observer = new IntersectionObserver(
    (entries) => {
      const entry = entries.at(-1);
      if (!entry?.rootBounds) return;
      const { top, left, bottom, right } = entry.boundingClientRect;
      const ratio = entry.isIntersecting ? entry.intersectionRatio : 0;
      const { width, height } = entry.rootBounds;
      deliver({ top, left, bottom, right, ratio, viewport: { width, height } });
    },
    { rootMargin: margin, threshold: 1 },
  );
  observer.observe(target);
  return () => observer.disconnect();
}

type Fields<Signal extends keyof ContinuitySignals> = ContinuitySignals[Signal] & { count: number };
const emitters: {
  [Signal in keyof ContinuitySignals]: (fields: Fields<Signal>) => void;
} = {
  blank_page: (fields) =>
    recordUiAnomaly("signals", SignalCodes.SignalsContinuityBlankPage, "blank page", fields),
  layout_jump: (fields) =>
    recordUiAnomaly("signals", SignalCodes.SignalsContinuityLayoutJump, "layout jump", fields),
  placeholder_flash: (fields) =>
    recordUiAnomaly(
      "signals",
      SignalCodes.SignalsContinuityPlaceholderFlash,
      "placeholder flash",
      fields,
    ),
  placeholder_reentry: (fields) =>
    recordUiAnomaly(
      "signals",
      SignalCodes.SignalsContinuityPlaceholderReentry,
      "placeholder re-entry",
      fields,
    ),
};

let installed = false;

/** Field signals of the uninterrupted UI contract (docs/ui-continuity.md).
 * Called once by the product entry, before the first render. */
export function installUiContinuity(): void {
  if (installed || typeof document === "undefined") return;
  installed = true;
  startUiContinuity({
    document,
    window,
    timing: {
      now: () => performance.now(),
      after(ms, callback) {
        const timer = setTimeout(callback, ms);
        return () => clearTimeout(timer);
      },
      frame: (callback) => requestAnimationFrame(callback),
      cancelFrame: (id) => cancelAnimationFrame(id),
      settled: (callback) => queueMicrotask(callback),
    },
    observe: typeof IntersectionObserver === "function" ? observePlacement : undefined,
    emit: (signal, fields) => emitters[signal](fields as never),
  });
}
