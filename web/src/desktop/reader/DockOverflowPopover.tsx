import { type RefObject, useLayoutEffect } from "react";
import { flushSync } from "react-dom";
import { useSettledState } from "../../settledState";
import { UI_DEFAULT_ROOT_PX } from "../../ui";

export type DockDensity = "full" | "compact" | "narrow";

/** Scale-relative design-px breakpoints for PaneControlDock wrapping:
 * - `full`: all 12 controls with icons + keycaps (~570 design px)
 * - `compact`: all 12 controls, two rows
 * - `narrow`: all 12 controls, rows may wrap further */
export const DOCK_FULL_MIN_DESIGN_PX = 595;
export const DOCK_COMPACT_MIN_DESIGN_PX = 365;

export function resolveDockDensity(availablePx: number, rootFontPx: number): DockDensity {
  if (!Number.isFinite(availablePx) || availablePx <= 0) return "full";
  const scale = Number.isFinite(rootFontPx) && rootFontPx > 0 ? rootFontPx / UI_DEFAULT_ROOT_PX : 1;
  const designPx = availablePx / scale;
  if (designPx >= DOCK_FULL_MIN_DESIGN_PX) return "full";
  if (designPx >= DOCK_COMPACT_MIN_DESIGN_PX) return "compact";
  return "narrow";
}

function readRootFontPx(): number {
  const root = globalThis.document?.documentElement;
  if (!root || typeof globalThis.getComputedStyle !== "function") return UI_DEFAULT_ROOT_PX;
  const parsed = Number.parseFloat(globalThis.getComputedStyle(root).fontSize);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : UI_DEFAULT_ROOT_PX;
}

/** Measuring in the mounting commit would lay out the whole transcript that the
 * same commit mounted. The first observation has the same answer for free. */
export function observeDockDensity(
  host: HTMLElement,
  publish: (density: DockDensity, initial: boolean) => void,
): () => void {
  let initial = true;
  const measure = () => {
    const style =
      typeof globalThis.getComputedStyle === "function" ? globalThis.getComputedStyle(host) : null;
    const pad =
      (style ? Number.parseFloat(style.paddingLeft) || 0 : 0) +
      (style ? Number.parseFloat(style.paddingRight) || 0 : 0);
    const first = initial;
    initial = false;
    publish(resolveDockDensity(Math.max(0, host.clientWidth - pad), readRootFontPx()), first);
  };
  if (typeof ResizeObserver !== "function") {
    measure();
    return () => {};
  }
  const observer = new ResizeObserver(measure);
  observer.observe(host);
  return () => observer.disconnect();
}

// A reader mounts per session in the pane the last one left, so its measured
// density is the first answer; the first observation still corrects it.
let lastMeasured: DockDensity = "full";

export function useDockDensity(
  hostRef: RefObject<HTMLDivElement | null>,
  override?: DockDensity | undefined,
): DockDensity {
  const [measured, setMeasured] = useSettledState(lastMeasured);
  useLayoutEffect(() => {
    if (override) return;
    const host = hostRef.current;
    if (!host) return;
    return observeDockDensity(host, (next, initial) => {
      lastMeasured = next;
      const publish = () => setMeasured(next);
      // Observations arrive before paint; committing the first one there keeps
      // a narrow pane from flashing the full row.
      if (initial) flushSync(publish);
      else publish();
    });
  }, [hostRef, override]);
  return override ?? measured;
}
