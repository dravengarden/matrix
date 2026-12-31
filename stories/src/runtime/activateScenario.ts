/**
 * Scenario activation for the full-app harness: reset the mock server to a
 * scenario and persist the active session so DesktopApp & MobileApp land on
 * the scenario's target session on mount.
 */
import { setActiveSessionId } from "@cowboy/web/controlPlane";
import { openSession } from "@cowboy/web/store";
import { requestPickSession } from "@cowboy/web/sessionPickRequest";
import { recordDesktopVisit } from "@cowboy/web/desktop/sessionVisits";
import { PALETTE_DRAFT, type LiveScenarioId } from "./mockMatrixFixtures";
import { mockMatrixServer } from "./mockMatrixServer";

export const LIVE_SCENARIOS: readonly LiveScenarioId[] = ["workspace", "approval", "empty", "palette"];

export function isLiveScenario(value: unknown): value is LiveScenarioId {
  return typeof value === "string" && (LIVE_SCENARIOS as readonly string[]).includes(value);
}

/** Activate `scenario` on the mock server and persist its active session. */
export function activateScenario(scenario: LiveScenarioId): string {
  mockMatrixServer.activateScenario(scenario);
  const activeId = mockMatrixServer.getInitialSessionId();
  if (scenario === "palette") {
    const keys = mockMatrixServer.snapshotPreview().sessions
      .filter((session) => session.trashed_at_ms === undefined)
      .map((session) => session.id);
    keys.splice(1, 0, `draft:${PALETTE_DRAFT.id}`);
    const now = Date.now();
    for (const [index, key] of [...keys.entries()].reverse()) {
      recordDesktopVisit(key, now - index * 120_000);
    }
  }
  setActiveSessionId(activeId || null);
  try {
    if (activeId) {
      globalThis.localStorage?.setItem("matrix:active-session", activeId);
      globalThis.localStorage?.setItem("matrix:mobile-product", "agent");
      globalThis.localStorage?.removeItem("matrix.desktop.workView.v1");
      globalThis.localStorage?.setItem(
        "matrix.desktop.tabs.v1",
        JSON.stringify({
          tabs: [
            { key: activeId, pinned: false, preview: false },
            ...(activeId !== "sess-live-review"
              ? [{ key: "sess-live-review", pinned: false, preview: false }]
              : []),
          ],
          closed: [],
        }),
      );
    } else {
      globalThis.localStorage?.removeItem("matrix:active-session");
      globalThis.localStorage?.removeItem("matrix.desktop.tabs.v1");
    }
  } catch {
    /* ignore storage errors */
  }
  return activeId;
}

/**
 * Open the scenario's session once the store has loaded sessions. Returns a
 * cleanup for the follow-up pick that covers a late surface mount.
 */
export function focusScenarioSession(): (() => void) | undefined {
  const activeId = mockMatrixServer.getInitialSessionId();
  if (!activeId) return undefined;
  setActiveSessionId(activeId);
  openSession(activeId);
  requestPickSession(activeId);
  const timer = globalThis.setTimeout(() => {
    setActiveSessionId(activeId);
    requestPickSession(activeId);
  }, 60);
  return () => globalThis.clearTimeout(timer);
}
