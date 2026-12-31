import { presentUiResponse } from "@cowboy/app-shell";
import { noteStallInteraction } from "../stallContext";
import { useContext, useEffect, useLayoutEffect } from "react";
import { useServices } from "../services/context";
import type {
  PerformanceHandle,
  PerformanceMonitor,
  PerformanceOutcome,
  PerformanceSurface,
} from "../services/performanceMonitor";
import { SurfaceContext } from "../surface/SurfaceProfile";
import { readPresentedTranscriptStatus } from "../store";
import { markSurface } from "../uiContinuity/marks";

interface PendingSwitch {
  readonly target: string;
  readonly handle: PerformanceHandle;
  readonly timeout: ReturnType<typeof setTimeout>;
  accepted: boolean;
}

// Product root owns one session switch per injected monitor. The target is
// local navigation state only and never enters a performance sample.
const pending = new WeakMap<PerformanceMonitor, PendingSwitch>();

// The latest completed switch that still waits for its paint opportunity.
const paints = new WeakMap<PerformanceMonitor, () => void>();

function cancelPaint(monitor: PerformanceMonitor): void {
  paints.get(monitor)?.();
}

/** Observe the commit's paint the way ui.response does: the first frame may
 * paint it and the second runs after that opportunity. The operation itself
 * has already ended at the commit. */
function observePaint(monitor: PerformanceMonitor, record: () => void): void {
  if (typeof requestAnimationFrame !== "function") return;
  cancelPaint(monitor);
  let frame = requestAnimationFrame(() => {
    frame = requestAnimationFrame(() => {
      paints.delete(monitor);
      if (document.visibilityState === "visible") record();
    });
  });
  paints.set(monitor, () => {
    cancelAnimationFrame(frame);
    paints.delete(monitor);
  });
}

function finish(monitor: PerformanceMonitor, request: PendingSwitch, outcome: PerformanceOutcome): void {
  if (pending.get(monitor) !== request) return;
  pending.delete(monitor);
  clearTimeout(request.timeout);
  monitor.end(request.handle, outcome);
}

export function beginSessionSwitch(
  monitor: PerformanceMonitor,
  surface: PerformanceSurface,
  current: string | null,
  target: string,
  alreadyPresented = false,
): { accept(): void; fail(): void } | undefined {
  if (!monitor.enabled) return undefined;
  const previous = pending.get(monitor);
  if (previous?.target === target && previous.accepted) return undefined;
  if (previous) finish(monitor, previous, "superseded");
  if (target === current || target.startsWith("draft:")) return undefined;
  noteStallInteraction("session_switch");
  const handle = monitor.begin("session.switch", surface, target);
  if (!handle) return undefined;
  if (alreadyPresented) monitor.attributeSource(handle, "memory");
  const request: PendingSwitch = {
    target,
    handle,
    accepted: false,
    timeout: setTimeout(() => finish(monitor, request, "timeout"), 30_000),
  };
  pending.set(monitor, request);
  return {
    accept: () => { request.accepted = true; },
    fail: () => finish(monitor, request, "failed"),
  };
}

export function useSessionSwitchMonitoring(surface: "desktop" | "touch", active: string | null) {
  const { performanceMonitor } = useServices();
  const profile = useContext(SurfaceContext);
  const kind = surface === "desktop" ? "desktop" : profile?.kind === "tablet" ? "tablet" : "mobile";
  useEffect(() => {
    if (!performanceMonitor.enabled) return undefined;
    const cancel = (): void => {
      const request = pending.get(performanceMonitor);
      if (request) finish(performanceMonitor, request, "cancelled");
      cancelPaint(performanceMonitor);
    };
    const visibility = (): void => {
      if (document.visibilityState === "hidden") cancel();
    };
    const signOut = (): void => {
      cancel();
      performanceMonitor.reset();
    };
    globalThis.addEventListener("cowboy:product-sign-out", signOut);
    globalThis.addEventListener("pagehide", cancel);
    document.addEventListener("visibilitychange", visibility);
    return () => {
      cancel();
      globalThis.removeEventListener("cowboy:product-sign-out", signOut);
      globalThis.removeEventListener("pagehide", cancel);
      document.removeEventListener("visibilitychange", visibility);
    };
  }, [performanceMonitor]);
  return (target: string) => beginSessionSwitch(
    performanceMonitor, kind, active, target,
    performanceMonitor.enabled && readPresentedTranscriptStatus(target).hydrated,
  );
}

export function recordSessionSwitchCommit(
  monitor: PerformanceMonitor, target: string, ready: boolean, source?: "replica" | "live",
): void {
  if (!monitor.enabled) return;
  const request = pending.get(monitor);
  if (request?.target !== target || !request.accepted) return;
  monitor.mark(request.handle, "transcript_shell_committed");
  presentUiResponse("view");
  if (!ready) return;
  if (source) monitor.attributeSource(request.handle, source === "replica" ? "replica" : "network");
  monitor.mark(request.handle, "history_committed");
  const paint = monitor.trail?.(request.handle, "paint");
  finish(monitor, request, "completed");
  if (paint) observePaint(monitor, paint);
}

export function useSessionSwitchCommit(target: string, ready: boolean): void {
  const { performanceMonitor } = useServices();
  useEffect(markSurface, [target]);
  useLayoutEffect(() => {
    if (!performanceMonitor.enabled) return;
    const { source } = readPresentedTranscriptStatus(target);
    recordSessionSwitchCommit(performanceMonitor, target, ready, source);
    if (ready) performanceMonitor.presented?.(target, source);
  }, [performanceMonitor, target, ready]);
}

export function useSessionSwitchFirstScreen(target: string, hasRows: boolean): void {
  const { performanceMonitor } = useServices();
  useLayoutEffect(() => {
    if (!hasRows || !performanceMonitor.enabled) return;
    const request = pending.get(performanceMonitor);
    if (request?.target !== target || !request.accepted) return;
    performanceMonitor.mark(request.handle, "first_screen_rows_committed");
  }, [performanceMonitor, target, hasRows]);
}
