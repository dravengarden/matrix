import { apiFetch, apiFetchText } from "./api/httpClient";
import { SignalCodes } from "./signalCodes.generated";
import { createConnectionStore } from "@cowboy/app-shell";
import { clientNetworkRecovery } from "./networkRecovery";
import { mayStartAgain, startAgain } from "./ownStarts";
import { moduleEntryFromHtml } from "./serviceWorkerUpdates";
import { markClientReloadIntent, reportClientLog } from "./observability";
import {
  clientUpdateNavigationUrl,
  recordUpdateReload,
  updateReloadFailed,
} from "./updateReloadGuard";

// This module has no session/store dependency: update checks must not open a
// WebSocket or load the workspace while the product login gate is still up.
export function createClientConnection() {
  const loadedEntry = globalThis.document?.querySelector<HTMLScriptElement>(
    'script[type="module"][src]',
  )?.getAttribute("src");
  const origin = globalThis.location?.origin;
  const normalized = (entry: string): string => {
    const url = new URL(entry, origin);
    if (url.origin !== origin || !url.pathname.startsWith("/assets/")) {
      throw new Error("invalid deployed module entry");
    }
    return url.pathname + url.search;
  };
  const current = loadedEntry && origin && new URL(loadedEntry, origin).pathname.startsWith("/assets/")
    ? normalized(loadedEntry) : "development";
  let available: string | undefined;
  let downloaded: string | undefined;
  let navigating = false;
  const storage = () => {
    try { return globalThis.sessionStorage; } catch { return undefined; }
  };
  const store = createConnectionStore({
    versionUrl: "/version",
    updateProbe: async (trigger) => {
      if (current === "development") return { current };
      const response = await apiFetch(`/?cowboy-bundle-probe=${Date.now()}`, {
        cache: "no-store",
        signal: AbortSignal.timeout(8_000),
      });
      if (!response.ok) throw new Error("deployed document unavailable");
      const entry = moduleEntryFromHtml(await apiFetchText(response));
      if (!entry) throw new Error("deployed document has no module entry");
      const deployed = normalized(entry);
      const next = deployed === current ? undefined : deployed;
      if (next && next !== available) {
        reportClientLog("info", "client_update_available", "A new Matrix client build is available", {
          loaded_entry: current.split("/").pop()!,
          deployed_entry: next.split("/").pop()!,
          trigger,
        });
      }
      available = next;
      return { current, available };
    },
  });
  const download = store.downloadUpdate;
  const reload = store.reloadIntoUpdate;
  let byHand = false;
  store.downloadUpdate = async (progress, retry) => {
    downloaded = undefined;
    const target = available;
    if (!target) return "failed";
    byHand = retry === true;
    // The update bar then offers the same build for a press.
    if (!byHand && !mayStartAgain()) return "rejected";
    if (!retry && updateReloadFailed(storage(), current, target)) {
      reportClientLog("warn", "client_update_no_progress", "The previous update kept the old client build; awaiting a retry", {
        loaded_entry: current.split("/").pop()!,
        deployed_entry: target.split("/").pop()!,
      });
      return "rejected";
    }
    const result = await download(progress, retry);
    if (target !== available) return "failed";
    if (result === "ready" || result === "unsupported") downloaded = target;
    return result;
  };
  store.reloadIntoUpdate = async (result) => {
    if (navigating || !downloaded || downloaded !== available || (result !== "ready" && result !== "unsupported")) return;
    if (!byHand && !startAgain()) return;
    navigating = true;
    recordUpdateReload(storage(), current, downloaded);
    markClientReloadIntent("deployed_version_detected", downloaded.split("/").pop());
    if (result === "ready") await reload(result);
    else globalThis.location.replace(clientUpdateNavigationUrl(globalThis.location.href, Date.now()));
  };
  const ready = store.connectionReady;
  const lost = store.connectionLost;
  store.connectionReady = () => {
    connectionWasReady = true;
    bumpConnectionGeneration();
    ready();
    clientNetworkRecovery.hint("connection_ready");
  };
  store.connectionLost = () => {
    if (connectionWasReady) {
      connectionWasReady = false;
      bumpConnectionGeneration();
    }
    return lost();
  };
  return store;
}

let connectionGen = 0;
let connectionWasReady = false;
const connectionGenListeners = new Set<() => void>();

function bumpConnectionGeneration(): void {
  connectionGen += 1;
  for (const listener of connectionGenListeners) listener();
}

export function connectionGeneration(): number {
  return connectionGen;
}

export function subscribeConnectionGeneration(listener: () => void): () => void {
  connectionGenListeners.add(listener);
  return (): void => {
    connectionGenListeners.delete(listener);
  };
}

export const conn = createClientConnection();

// device-proof.js also runs before React and in the worker/bridge. It has no
// application imports. The page admits only its closed, non-secret diagnostic
// codes to the existing client log, never the proof or a raw exception.
function reportChallengeDiagnostic(value: unknown): void {
  const detail = value as { event: string; reason: string; attempt: number; delay_ms: number; status: number } | undefined;
  if (!detail || !["retry", "failed", "recovered"].includes(detail.event) ||
    !["service_worker_fetch", "challenge_network", "challenge_timeout", "challenge_http", "invalid_challenge", "recovered"].includes(detail.reason) ||
    !Number.isInteger(detail.attempt) || detail.attempt < 1 || detail.attempt > 3 ||
    !Number.isFinite(detail.delay_ms) || !Number.isInteger(detail.status)) return;
  try {
    reportClientLog(detail.event === "recovered" ? "info" : "warn",
      detail.event === "retry" ? SignalCodes.ClientDeviceChallengeRetry : detail.event === "failed" ? SignalCodes.ClientDeviceChallengeFailed : SignalCodes.ClientDeviceChallengeRecovered, "Browser device challenge recovery", {
        reason: detail.reason, attempt: detail.attempt, delay_ms: detail.delay_ms, status: detail.status,
      });
  } catch { /* Diagnostics must not disrupt a retry. */ }
}
globalThis.addEventListener?.("cowboy:device-challenge", (event: Event) => {
  reportChallengeDiagnostic((event as CustomEvent<unknown>).detail);
});
try {
  globalThis.navigator?.serviceWorker?.addEventListener("message", (event: MessageEvent) => {
    if (event.data?.type === "cowboy.device-challenge") reportChallengeDiagnostic(event.data.detail);
  });
} catch { /* The platform can deny worker access. */ }
