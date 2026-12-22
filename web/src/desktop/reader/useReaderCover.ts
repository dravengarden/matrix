import { type RefObject, useLayoutEffect } from "react";

/** How far a floating layer covers the reader's end. The reader's scroll range
 * grows by both, so its last lines can always be read above them. */
export const APPROVAL_COVER = "--matrix-approval-cover";
export const STATUS_COVER = "--matrix-status-cover";

/** Publish a layer's height as `property` on the element `host` returns. */
export function useReaderCover(
  layer: RefObject<HTMLElement | null>,
  host: (layer: HTMLElement) => HTMLElement | null,
  property: typeof APPROVAL_COVER | typeof STATUS_COVER,
): void {
  // biome-ignore lint/correctness/useExhaustiveDependencies: `host` is a static lookup.
  useLayoutEffect(() => {
    const cover = layer.current;
    const target = cover && host(cover);
    if (!cover || !target || typeof ResizeObserver !== "function") return;
    let frame = 0;
    let previous = 0;
    // One write per frame, outside the observer: WebKit reports a loop otherwise.
    const observer = new ResizeObserver(() => {
      frame ||= requestAnimationFrame(() => {
        frame = 0;
        const height = cover.offsetHeight;
        if (height === previous) return;
        previous = height;
        target.style.setProperty(property, `${String(height)}px`);
      });
    });
    observer.observe(cover);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      target.style.removeProperty(property);
    };
  }, [layer, property]);
}
