import { fetchWithRecoveryTimeout } from "./api/authExtraApi";
import { forcedBundleRecoveryUrl } from "./moduleRecovery";
import { readNativeFunction } from "./nativeBridge";
import { markClientReloadIntent, reportClientLog } from "./observability";
import { startAgain } from "./ownStarts";
import { settleUpdateAttempt } from "./updateAttempt";
import { completeStoredShell, MAX_AUTOMATIC_RECOVERIES, prepareCleanRestart, readCrashRecovery, recordCrashRecovery, resetCrashedView } from "./crashRecovery";

/** `unavailable`: Matrix cannot be reached, probe again later.
 *  `exhausted`: automatic reloads keep landing on the card, so stop. */
export type BundleRecovery = "navigating" | "unavailable" | "exhausted";

function boundedRecoveryFetch(input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
  return fetchWithRecoveryTimeout(input, init, 20_000);
}

export async function recoverLatestBundle(
  force = false,
  superseded: () => boolean = () => false,
  onProgress: (done: number, total: number) => void = () => undefined,
): Promise<BundleRecovery> {
  const now = Date.now();
  const desktopRecovery = readNativeFunction<(force?: boolean) => Promise<void>>(
    "__matrixRecoverLatestBundle",
    "__cowboyRecoverLatestBundle",
  );
  if (desktopRecovery) {
    // The pre-module guard owns Desktop's screen, retry budget and actual
    // navigation, including a manual reset of an exhausted budget.
    if (force) recordCrashRecovery("manual");
    await desktopRecovery(force);
    return "navigating";
  }
  // A user-requested retry must actually navigate. The readiness probe below
  // is deliberately conservative for automatic recovery, but it can time out
  // in a stale/backgrounded WKWebView even when a fresh top-level load works.
  // Re-running that probe made the Retry button a no-op while killing and
  // reopening the app recovered immediately.
  if (force) {
    const target = forcedBundleRecoveryUrl(globalThis.location.href, () => now);
    recordCrashRecovery("manual");
    settleUpdateAttempt();
    markClientReloadIntent("module_error_manual_retry");
    globalThis.location.replace(target);
    return "navigating";
  }
  if (readCrashRecovery().automatic >= MAX_AUTOMATIC_RECOVERIES) return "exhausted";
  // Do not wait for the Service Worker updater: WebKit can leave
  // registration.update() pending while backgrounded.
  if ("serviceWorker" in navigator) {
    void navigator.serviceWorker
      .getRegistration()
      .then((registration) => registration?.update())
      .catch(() => undefined);
  }
  // With the whole app here, the next document does not depend on the line.
  const target = await completeStoredShell(onProgress)
    ? forcedBundleRecoveryUrl(globalThis.location.href)
    : undefined;
  if (superseded()) return "navigating";
  if (!target) {
    reportClientLog(
      "warn",
      "module_recovery_probe_failed",
      "Automatic module recovery did not find a ready bundle",
    );
    return "unavailable";
  }
  if (!startAgain() || !recordCrashRecovery("automatic")) return "exhausted";
  // This document stopped for a missing chunk, not because its build is bad.
  settleUpdateAttempt();
  markClientReloadIntent("module_error_automatic_recovery");
  globalThis.location.replace(target);
  return "navigating";
}

/** Download the deployed app again, then reopen it. `false` leaves everything
 *  as it was. Queued messages and drafts are never touched. */
export async function cleanRestart(
  resetView: boolean,
  onProgress: (done: number, total: number) => void,
): Promise<boolean> {
  const target = await prepareCleanRestart({
    currentUrl: globalThis.location.href,
    resetView,
    worker: globalThis.navigator.serviceWorker?.controller,
    fetchRecovery: boundedRecoveryFetch,
    onProgress,
  });
  if (!target) return false;
  if (resetView) resetCrashedView();
  recordCrashRecovery("manual");
  markClientReloadIntent("crash_clean_restart");
  globalThis.location.replace(target);
  return true;
}
