import { fetchWithRecoveryTimeout } from "./api/authExtraApi";
import { forcedBundleRecoveryUrl, latestBundleRecoveryUrl } from "./moduleRecovery";
import { readNativeFunction } from "./nativeBridge";
import { markClientReloadIntent, reportClientLog } from "./observability";
import { readDualStorage, safeSessionStorage, writeDualStorage } from "./storageCompat";

const MODULE_RECOVERY_KEY = "matrix.module-recovery-at";
const LEGACY_MODULE_RECOVERY_KEY = "cowboy.module-recovery-at";
const MODULE_RECOVERY_COOLDOWN_MS = 30_000;

function boundedRecoveryFetch(input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
  return fetchWithRecoveryTimeout(input, init, 4_000);
}

export async function recoverLatestBundle(force = false): Promise<boolean> {
  const now = Date.now();
  const desktopRecovery = readNativeFunction<(force?: boolean) => Promise<void>>(
    "__matrixRecoverLatestBundle",
    "__cowboyRecoverLatestBundle",
  );
  if (desktopRecovery) {
    // The pre-module guard owns Desktop's screen, retry budget and actual
    // navigation, including a manual reset of an exhausted budget.
    await desktopRecovery(force);
    return true;
  }
  // A user-requested retry must actually navigate. The readiness probe below
  // is deliberately conservative for automatic recovery, but it can time out
  // in a stale/backgrounded WKWebView even when a fresh top-level load works.
  // Re-running that probe made the Retry button a no-op while killing and
  // reopening the app recovered immediately.
  if (force) {
    const target = forcedBundleRecoveryUrl(globalThis.location.href, () => now);
    markClientReloadIntent("module_error_manual_retry");
    globalThis.location.replace(target);
    return true;
  }
  const previous = Number(
    readDualStorage(MODULE_RECOVERY_KEY, LEGACY_MODULE_RECOVERY_KEY, safeSessionStorage()) ?? 0,
  );
  if (!force && Number.isFinite(previous) && now - previous < MODULE_RECOVERY_COOLDOWN_MS) {
    return false;
  }
  writeDualStorage(MODULE_RECOVERY_KEY, String(now), safeSessionStorage());
  // Do not wait for the Service Worker updater: native WKWebView has no SW API,
  // and WebKit can leave registration.update() pending while backgrounded.
  if ("serviceWorker" in navigator) {
    void navigator.serviceWorker
      .getRegistration()
      .then((registration) => registration?.update())
      .catch(() => undefined);
  }
  const target = await latestBundleRecoveryUrl(
    globalThis.location.href,
    globalThis.location.origin,
    boundedRecoveryFetch,
    () => now,
  );
  if (!target) {
    reportClientLog(
      "warn",
      "module_recovery_probe_failed",
      "Automatic module recovery did not find a ready bundle",
    );
    return false;
  }
  markClientReloadIntent("module_error_automatic_recovery");
  globalThis.location.replace(target);
  return true;
}
