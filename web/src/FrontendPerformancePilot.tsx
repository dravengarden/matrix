import {
  hasPerformanceAggregationCapability, hasUiResponseCapability, subscribePerformanceCapabilities,
} from "./auth/authTypes";
import { type ReactNode, useEffect, useMemo, useSyncExternalStore } from "react";
import { useProductAuth } from "./auth/ProductAuthGate";
import {
  disableFrontendPerformancePilot,
  frontendPerformanceAllowed,
  frontendPerformanceIdentity,
  frontendPerformancePilotUser,
  frontendPerformancePilotScope,
  subscribeFrontendPerformancePilot,
} from "./frontendPerformancePolicy";
import { startPerformanceCapture } from "./performanceCapture";
import { ServicesProvider } from "./services/context";
import { createPerformanceMonitor } from "./services/performanceMonitor";
import type { PerformanceMonitor, PerformanceSurface } from "./services/performanceMonitor";

declare global {
  var matrixTimings: PerformanceMonitor | undefined;
}

export function FrontendPerformancePilot({
  surface,
  children,
  scheduleCheck,
}: {
  surface: PerformanceSurface;
  children: ReactNode;
  scheduleCheck?: (check: () => boolean) => () => void;
}): React.JSX.Element {
  const { me } = useProductAuth();
  const pilotUser = useSyncExternalStore(subscribeFrontendPerformancePilot, frontendPerformancePilotUser);
  const scope = useSyncExternalStore(subscribeFrontendPerformancePilot, frontendPerformancePilotScope);
  const uiResponse = useSyncExternalStore(subscribePerformanceCapabilities, () => hasUiResponseCapability(pilotUser));
  const aggregated = useSyncExternalStore(
    subscribePerformanceCapabilities, () => hasPerformanceAggregationCapability(pilotUser),
  );
  const identity = useMemo(() => frontendPerformanceIdentity(navigator.userAgent, navigator.maxTouchPoints), []);
  const enabled = pilotUser !== null && pilotUser === me.user_id &&
    frontendPerformanceAllowed(surface, identity, scope);
  const monitor = useMemo(() => enabled ? createPerformanceMonitor(undefined, { aggregated }) : null,
    [enabled, surface, pilotUser, uiResponse, aggregated]);
  useEffect(() => {
    if (!monitor) return undefined;
    const capture = startPerformanceCapture({
      monitor,
      surface,
      uiResponse,
      ...identity,
      ...(scheduleCheck && { scheduleCheck }),
      onRefused: disableFrontendPerformancePilot,
    });
    globalThis.addEventListener("cowboy:product-sign-out", disableFrontendPerformancePilot);
    return () => {
      capture.stop();
      globalThis.removeEventListener("cowboy:product-sign-out", disableFrontendPerformancePilot);
    };
  }, [monitor, surface, identity, scheduleCheck, uiResponse]);
  // Keep the provider mounted across live flag changes so the app does not
  // remount or lose focused editor state during a policy refresh.
  // The adapter of the new service installs its own monitor before this bundle.
  const installed = monitor ?? globalThis.matrixTimings;
  return <ServicesProvider services={installed ? { performanceMonitor: installed } : {}}>{children}</ServicesProvider>;
}
