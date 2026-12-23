import { type RefObject, useLayoutEffect } from "react";

/** How far a floating layer covers the reader's end. The reader's scroll range
 * grows by both, so its last lines can always be read above them. */
export const APPROVAL_COVER = "--matrix-approval-cover";
export const STATUS_COVER = "--matrix-status-cover";

/** Publish a layer's height as `property` on the element `host` returns; `host`
 * must keep its identity between renders. */
export function useReaderCover(
  layer: RefObject<HTMLElement | null>,
  host: (layer: HTMLElement) => HTMLElement | null,
  property: typeof APPROVAL_COVER | typeof STATUS_COVER,
): void {
  useLayoutEffect(() => {
    const cover = layer.current;
    const target = cover && host(cover);
    if (!cover || !target || typeof ResizeObserver !== "function") return;
    return publishCoverHeight(cover, target, property);
  }, [layer, host, property]);
}

/** The height is read inside the observation, where layout is current: a frame
 * callback would force it again after that frame's other callbacks wrote. */
export function publishCoverHeight(
  cover: HTMLElement,
  target: HTMLElement,
  property: string,
): () => void {
  let frame = 0;
  let height = 0;
  let previous = 0;
  // One write per frame, outside the observer: WebKit reports a loop otherwise.
  const observer = new ResizeObserver(() => {
    height = cover.offsetHeight;
    frame ||= requestAnimationFrame(() => {
      frame = 0;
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
}
