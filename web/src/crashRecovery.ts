// The recovery budget of the crash card, and the clean restart it offers.
//
// The ledger is per tab and counts document replacements the card made. Only a
// surface that mounted and stayed up settles it (CrashRecoverySettled), so a
// crash during a slow boot can never replenish its own budget. Automatic and
// manual attempts are separate: presses made while offline must not use up the
// reload that should happen by itself once the network is back.
import { forcedBundleRecoveryUrl, latestBundleRecoveryUrl } from "./moduleRecovery";
import { safeLocalStorage, safeSessionStorage, type StorageLike } from "./storageCompat";

const LEDGER_KEY = "matrix:crash-recovery";
const LEDGER_TTL_MS = 30 * 60_000;
export const MAX_AUTOMATIC_RECOVERIES = 2;
/** Recoveries that led back to the card before it offers a clean restart. */
export const CLEAN_RESTART_AFTER = 2;

export interface CrashRecoveryLedger {
  readonly automatic: number;
  readonly manual: number;
  readonly at: number;
}

function count(value: unknown): number {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : 0;
}

export function readCrashRecovery(
  now = Date.now(),
  storage: StorageLike | undefined = safeSessionStorage(),
): CrashRecoveryLedger {
  const empty = { automatic: 0, manual: 0, at: now };
  try {
    const parsed: unknown = JSON.parse(storage?.getItem(LEDGER_KEY) ?? "null");
    if (typeof parsed !== "object" || parsed === null) return empty;
    const { automatic, manual, at } = parsed as Partial<CrashRecoveryLedger>;
    if (typeof at !== "number" || at > now || now - at > LEDGER_TTL_MS) return empty;
    return { automatic: count(automatic), manual: count(manual), at };
  } catch {
    return empty;
  }
}

/** Record one document replacement. `false` means it could not be recorded, so
 *  an automatic caller must not navigate: nothing would bound the loop. */
export function recordCrashRecovery(
  kind: "automatic" | "manual",
  now = Date.now(),
  storage: StorageLike | undefined = safeSessionStorage(),
): boolean {
  const ledger = readCrashRecovery(now, storage);
  const next = JSON.stringify({ ...ledger, [kind]: ledger[kind] + 1, at: now });
  try {
    storage?.setItem(LEDGER_KEY, next);
    return storage?.getItem(LEDGER_KEY) === next;
  } catch {
    return false;
  }
}

export function settleCrashRecovery(storage: StorageLike | undefined = safeSessionStorage()): void {
  try {
    storage?.removeItem(LEDGER_KEY);
  } catch {
    // Without storage there is no ledger to settle.
    return;
  }
}

export function offersCleanRestart(ledger: CrashRecoveryLedger): boolean {
  return ledger.automatic + ledger.manual >= CLEAN_RESTART_AFTER;
}

/** Wait before probe number `failures + 1` of an unreachable deployment. */
export function recoveryProbeDelayMs(failures: number): number {
  return Math.min(30_000, 2_000 * 2 ** Math.min(failures, 4));
}

/** Leave the screen that crashed. Queued messages, drafts and every setting
 *  stay; only which session and page open next is forgotten. The legacy keys
 *  are read when a canonical one is absent, so write values, never remove. */
export function resetCrashedView(
  storage: StorageLike | undefined = safeLocalStorage(),
  tab: Pick<StorageLike, "removeItem"> | undefined = safeSessionStorage(),
): void {
  try {
    storage?.setItem("matrix:active-session", "");
    storage?.setItem("matrix:mobile-product", "agent");
    tab?.removeItem("matrix:tab-session");
  } catch {
    // The restart still loads fresh code on the same screen.
    return;
  }
}

export interface ShellWorker {
  postMessage(message: unknown, transfer: Transferable[]): void;
}

const WORKER_ACK_MS = 5_000;
const WORKER_IDLE_MS = 45_000;

/** Have the service worker download the deployed app again over its cached
 *  copy. `undefined` when no worker understands the request (native shells,
 *  or a worker from an earlier build), so the caller verifies the network
 *  itself. The worker removes nothing: a failed download leaves the cached app
 *  exactly as it was. */
export function downloadCleanShell(
  worker: ShellWorker | null | undefined,
  onProgress: (done: number, total: number) => void,
  ackMs = WORKER_ACK_MS,
  idleMs = WORKER_IDLE_MS,
  request: object = { type: "matrix.clean-shell" },
): Promise<boolean | undefined> {
  if (!worker || typeof MessageChannel === "undefined") return Promise.resolve(undefined);
  return new Promise((resolve) => {
    const channel = new MessageChannel();
    const finish = (result: boolean | undefined): void => {
      clearTimeout(timer);
      channel.port1.close();
      resolve(result);
    };
    let timer = setTimeout(() => finish(undefined), ackMs);
    channel.port1.onmessage = (event: MessageEvent<unknown>): void => {
      const reply = (event.data ?? {}) as { type?: string; done?: number; total?: number; ok?: boolean; rolledBack?: boolean };
      if (reply.type !== "progress") {
        // A build this device rejected is not stored; ask the network instead.
        finish(reply.rolledBack === true ? undefined : reply.ok === true);
        return;
      }
      clearTimeout(timer);
      timer = setTimeout(() => finish(false), idleMs);
      if (count(reply.total) > 0) onProgress(count(reply.done), count(reply.total));
    };
    try {
      worker.postMessage(request, [channel.port2]);
    } catch {
      finish(undefined);
    }
  });
}

/** The worker of this page. On a first visit the cut that stopped the app can
 *  have stopped its installation too, so that is asked for again. */
async function startedWorker(limitMs = 8_000): Promise<ServiceWorker | undefined> {
  const container = navigator.serviceWorker;
  const found = await container.getRegistration().catch(() => undefined);
  if (found?.active) return found.active;
  const ready = container.register("/sw.js").then(() => container.ready).then((it) => it.active ?? undefined);
  const late = new Promise<undefined>((resolve) => setTimeout(() => resolve(undefined), limitMs));
  return Promise.race([ready, late]).catch(() => undefined);
}

/** Read a file to its end. The limit counts silence, so a slow line passes. It
 *  rejects by itself: WebKit does not always end a read after an abort. */
async function readWhole(url: string, quietMs = 15_000): Promise<Response> {
  const stop = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let silent: (reason: Error) => void = () => undefined;
  const silence = new Promise<never>((_, reject) => { silent = reject; });
  const heard = <T>(step: Promise<T>): Promise<T> => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      silent(new TypeError("The download went silent."));
      stop.abort();
    }, quietMs);
    return Promise.race([step, silence]);
  };
  try {
    const response = await heard(fetch(url, { cache: url === "/" ? "no-store" : "default", signal: stop.signal }));
    const reader = response.body?.getReader();
    while (reader && !(await heard(reader.read())).done);
    return response;
  } finally {
    clearTimeout(timer);
  }
}

/** Without a worker: the parts this page has asked for, each as a whole, into
 *  the browser's own cache. A part that is gone belongs to an earlier build. */
async function fetchParts(onProgress: (done: number, total: number) => void): Promise<boolean> {
  if (!(await readWhole("/")).ok) return false;
  const links = document.querySelectorAll<HTMLLinkElement>('link[rel="modulepreload"], link[rel="stylesheet"]');
  const urls = [...new Set(Array.from(links, (link) => link.href))]
    .filter((url) => url.startsWith(`${location.origin}/assets/`));
  let done = 0;
  const next = async (): Promise<void> => {
    for (let url = urls.pop(); url !== undefined; url = urls.pop()) {
      for (let attempt = 1; ; attempt++) {
        const status = await readWhole(url).then((response) => response.status, () => 503);
        if (status < 500) break;
        if (attempt === 4) throw new Error("unavailable");
        await new Promise((resolve) => setTimeout(resolve, 1_500 * attempt));
      }
      onProgress(++done, done + urls.length);
    }
  };
  await Promise.all([next(), next(), next(), next()]);
  return true;
}

/** Have every file of the app on this device before it is opened again. Only
 *  what is missing is downloaded. `false`: Matrix cannot be reached now. */
export async function completeStoredShell(
  onProgress: (done: number, total: number) => void = () => undefined,
): Promise<boolean> {
  const worker = "serviceWorker" in navigator ? await startedWorker() : undefined;
  const stored = await downloadCleanShell(worker, onProgress, 30_000, 30_000, {
    type: "matrix.refresh-shell",
    progress: true,
  });
  return stored ?? fetchParts(onProgress).catch(() => false);
}

/** The URL a clean restart opens, or `undefined` when Matrix is unreachable. */
export async function prepareCleanRestart(options: {
  readonly currentUrl: string;
  readonly resetView: boolean;
  readonly worker: ShellWorker | null | undefined;
  readonly fetchRecovery: typeof fetch;
  readonly onProgress: (done: number, total: number) => void;
}): Promise<string | undefined> {
  const origin = new URL(options.currentUrl).origin;
  const downloaded = await downloadCleanShell(options.worker, options.onProgress);
  if (downloaded === false) return undefined;
  if (
    downloaded === undefined &&
    !await latestBundleRecoveryUrl(options.currentUrl, origin, options.fetchRecovery)
  ) return undefined;
  const target = new URL(options.currentUrl);
  if (options.resetView) {
    target.searchParams.delete("session");
    target.hash = "";
  }
  return forcedBundleRecoveryUrl(target.toString());
}
