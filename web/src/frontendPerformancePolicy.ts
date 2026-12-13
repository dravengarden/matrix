import { rememberAuthStatus } from "./auth/authStatus";
import type { AuthStatus, FrontendPerformanceScope } from "./auth/authTypes";
import type { PerformanceSurface } from "./services/performanceMonitor";

import { frontendPerformanceIdentity } from "./browserIdentity";
export { frontendPerformanceIdentity, type PerformanceEngine, type PerformancePlatform } from "./browserIdentity";

export function frontendPerformanceAllowed(
  surface: PerformanceSurface,
  { platform, engine }: ReturnType<typeof frontendPerformanceIdentity>,
  scope: FrontendPerformanceScope = "desktop-blink",
): boolean {
  if (scope === "off") return false;
  if (surface === "desktop" && platform !== "ios") {
    return (engine === "blink" && (scope === "desktop-blink" || scope === "all")) ||
      (engine === "webkit" && (scope === "desktop-webkit" || scope === "all"));
  }
  return surface !== "desktop" && engine === "webkit" && (scope === "mobile-webkit" || scope === "all");
}

// Only a live authenticated status response can grant this page's pilot.
let pilotUser: string | null = null;
let pilotScope: FrontendPerformanceScope = "off";
export function frontendPerformancePilotScope(): FrontendPerformanceScope { return pilotScope; }
const listeners = new Set<() => void>();

export function subscribeFrontendPerformancePilot(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

export function frontendPerformancePilotUser(): string | null {
  return pilotUser;
}

export function disableFrontendPerformancePilot(): void {
  updatePilotUser(null, "off");
}

function updatePilotUser(user: string | null, scope: FrontendPerformanceScope): void {
  if (user === pilotUser && scope === pilotScope) return;
  pilotUser = user;
  pilotScope = scope;
  for (const listener of listeners) listener();
}

export function rememberLiveFrontendPerformancePolicy(status: AuthStatus | undefined): void {
  if (status) rememberAuthStatus(status);
  const scope = status?.frontend_performance_scope ?? "off";
  updatePilotUser(scope !== "off" ? status?.me?.user_id ?? null : null, scope);
}
