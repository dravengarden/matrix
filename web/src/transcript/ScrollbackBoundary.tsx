import { memo, useLayoutEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { ScrollbackLoadingSkeleton } from "./TranscriptEmptyViews";

/** Removing the final boundary is safe only if the remaining scroll range
 * still contains the reader's current offset. Column-reverse otherwise
 * clamps the offset and moves even an entirely unchanged message. */
export function canReleaseScrollbackBoundary(
  scrollHeight: number,
  clientHeight: number,
  scrollTop: number,
  height: number,
): boolean {
  return Math.abs(scrollTop) <= Math.max(0, scrollHeight - clientHeight - height);
}

interface ScrollbackBoundaryProps {
  visible: boolean;
  reachedStart: boolean;
  height: number;
  loading: boolean;
  failed: boolean;
  onRetry: () => void;
}

function ScrollbackBoundaryInner({
  visible,
  reachedStart,
  height,
  loading,
  failed,
  onRetry,
}: ScrollbackBoundaryProps) {
  const [reserved, setReserved] = useState(0);
  const spacer = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (visible) setReserved(height);
    else if (!reachedStart) setReserved(0);
  }, [visible, reachedStart, height]);

  useLayoutEffect(() => {
    const node = spacer.current;
    const scroller = node?.parentElement;
    if (!node || !scroller) return;
    const safe = () =>
      canReleaseScrollbackBoundary(
        scroller.scrollHeight,
        scroller.clientHeight,
        scroller.scrollTop,
        reserved,
      );
    // The final page may already be tall enough. Otherwise wait until the
    // reader scrolls away from the boundary; never steal their offset.
    if (safe()) {
      setReserved(0);
      return;
    }
    let timer: ReturnType<typeof setTimeout> | undefined;
    const settle = () => {
      clearTimeout(timer);
      timer = setTimeout(() => {
        // Read only at scroll settle, and commit the safe contraction before
        // another gesture can move the reader back into the retained slot.
        if (safe()) flushSync(() => setReserved(0));
      }, 120);
    };
    scroller.addEventListener("scroll", settle, { passive: true });
    return () => {
      clearTimeout(timer);
      scroller.removeEventListener("scroll", settle);
    };
  }, [visible, reachedStart, reserved]);

  if (visible)
    return (
      <ScrollbackLoadingSkeleton
        height={height}
        loading={loading}
        failed={failed}
        onRetry={onRetry}
      />
    );
  if (!reachedStart || reserved === 0) return null;
  return (
    <div
      ref={spacer}
      aria-hidden
      data-transcript-final-boundary
      style={{ height: reserved, flex: "0 0 auto", pointerEvents: "none" }}
    />
  );
}

/** Memoize the boundary so streaming transcript chunks never re-render the
 * 5-turn ScrollbackLoadingSkeleton when paging props are unchanged. */
export const ScrollbackBoundary = memo(
  ScrollbackBoundaryInner,
  (prev, next) =>
    prev.visible === next.visible &&
    prev.reachedStart === next.reachedStart &&
    prev.height === next.height &&
    prev.loading === next.loading &&
    prev.failed === next.failed &&
    (!next.failed || prev.onRetry === next.onRetry),
);
