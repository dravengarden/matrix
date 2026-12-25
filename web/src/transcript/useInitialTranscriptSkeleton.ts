import { useLayoutEffect, useRef } from "react";
import { useSettledState } from "../settledState";
import { initialSkeletonTiming } from "./initialSkeletonTiming";

/** Scoped to the selected reader; navigating away never inherits its hold. */
export function useInitialTranscriptSkeleton(sessionId: string, loading: boolean): boolean {
  const [visibleSession, setVisibleSession] = useSettledState<string | null>(null);
  const timing = useRef<ReturnType<typeof initialSkeletonTiming> | null>(null);
  const visible = visibleSession === sessionId;

  useLayoutEffect(() => {
    setVisibleSession(null);
    const controller = initialSkeletonTiming((show) => setVisibleSession(show ? sessionId : null));
    timing.current = controller;
    return () => {
      controller.dispose();
      timing.current = null;
    };
  }, [sessionId]);

  useLayoutEffect(() => {
    timing.current?.update(loading);
  }, [sessionId, loading]);

  useLayoutEffect(() => {
    if (visible) timing.current?.committedVisible();
  }, [sessionId, visible]);

  return visible;
}
