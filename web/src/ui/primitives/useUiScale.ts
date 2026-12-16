import { useSyncExternalStore } from "react";
import { UI_DEFAULT_ROOT_PX } from "../tokens/designTokens";

/**
 * The global font scale (L50) as a factor of the design scale. Use it where a
 * component compares measured CSS px against design-px thresholds (`uiSize`
 * Read the same scale as --matrix-ui-unit
 * instead of the root font size, which the browser may clamp to its minimum.
 *
 * The root font size changes through `<html>` style/class (the scale setting)
 * or a media query (window resize); `ResizeObserver` on `<html>` sees neither
 * when the width stays put, so this watches both directly.
 */
export function readScale(): number {
  if (typeof document === "undefined") return 1;
  const root = document.documentElement;
  const computed = getComputedStyle(root);
  const readProp = (name: string): string =>
    root.style.getPropertyValue(name).trim() || computed.getPropertyValue(name).trim();
  const readNumber = (name: string): number => Number(readProp(name));
  const fontScale = Number(readProp("--matrix-font-scale") || readProp("--cowboy-font-scale"));
  if (Number.isFinite(fontScale) && fontScale > 0) {
    const dynamicType = readNumber("--apple-dynamic-type-scale");
    const dynamicScale = Number.isFinite(dynamicType) && dynamicType > 0 ? dynamicType : 1;
    return (16 * fontScale * dynamicScale) / UI_DEFAULT_ROOT_PX;
  }
  const fontSize = Number.parseFloat(computed.fontSize);
  return Number.isFinite(fontSize) && fontSize > 0 ? fontSize / UI_DEFAULT_ROOT_PX : 1;
}

let current = typeof document === "undefined" ? 1 : readScale();
const listeners = new Set<() => void>();
let teardown: (() => void) | null = null;

function refresh(): void {
  const next = readScale();
  if (next === current) return;
  current = next;
  for (const l of listeners) l();
}

/** Overlay stacking and scroll locks also write root styles. Comparing inline
 * inputs avoids flushing the whole page's computed style on those mutations. */
export function scaleMutationHandler(root: HTMLElement, update: () => void): () => void {
  const inputs = () => [
    root.className,
    root.style.fontSize,
    root.style.getPropertyValue("--matrix-font-scale") ||
      root.style.getPropertyValue("--cowboy-font-scale"),
    root.style.getPropertyValue("--apple-dynamic-type-scale"),
  ];
  let previous = inputs();
  return () => {
    const next = inputs();
    if (next.every((value, index) => value === previous[index])) return;
    previous = next;
    update();
  };
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (listeners.size === 1 && typeof document !== "undefined") {
    current = readScale();
    const observer =
      typeof MutationObserver === "undefined" ? undefined : new MutationObserver(scaleMutationHandler(document.documentElement, refresh));
    observer?.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["style", "class"],
    });
    window.addEventListener("resize", refresh);
    teardown = () => {
      observer?.disconnect();
      window.removeEventListener("resize", refresh);
    };
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) {
      teardown?.();
      teardown = null;
    }
  };
}

const snapshot = (): number => current;
const serverSnapshot = (): number => 1;

/** UI unit / design root (1 at the default scale). */
export function useUiScale(): number {
  return useSyncExternalStore(subscribe, snapshot, serverSnapshot);
}
