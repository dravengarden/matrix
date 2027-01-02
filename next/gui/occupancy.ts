import { isTruthy, nonEmpty } from "./truth.ts";
import { onMachinesEntry } from "../install/machines-navigation.ts";

// Worker transitions and settings navigation can overlap a slow snapshot.
// Read once more after the in-flight request instead of racing two answers.
export function followMachines(
  signal: AbortSignal,
  enabled: () => boolean,
  read: (signal: AbortSignal) => Promise<unknown>,
  publish: (rows: unknown) => void,
): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let pending = false;
  let again = false;
  let retry = 0;
  let waited = true;
  const refresh = () => {
    clearTimeout(timer);
    if (signal.aborted || !enabled() || document.hidden) return;
    if (pending) {
      again = true;
      return;
    }
    pending = true;
    void read(AbortSignal.any([signal, AbortSignal.timeout(10000)])).catch(() => undefined).then(rows => {
      pending = false;
      if (signal.aborted || !enabled() || document.hidden) return;
      // Several reads can fail in one moment, as at the entry of the settings.
      // Only a failure after the whole wait makes the next one longer.
      if (rows !== undefined) retry = 0;
      else if (waited || retry === 0) retry = Math.min(60000, nonEmpty(retry * 2) ?? 4000);
      waited = false;
      if (!again || !isTruthy(rows)) publish(rows);
      // Reconcile changes outside this person's session list, too.
      const soon = again;
      timer = setTimeout(() => { waited = !soon; refresh(); }, soon ? 0 : nonEmpty(retry) ?? 30000);
      again = false;
    }).catch(error => globalThis.reportError(error));
  };
  if (signal.aborted || !enabled()) return refresh;
  signal.addEventListener("abort", () => clearTimeout(timer), { once: true });
  onMachinesEntry(signal, refresh);
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) refresh();
  }, { signal });
  refresh();
  return refresh;
}

// Keep refreshes away from a hidden screen. A read that expires while
// hidden belongs to the next refresh. Never park a write or an outbox read.
export function foregroundRead(path: string, init: RequestInit): Promise<void> | undefined {
  const auxiliary = path === "/v1/pins/list" ||
    ((init.method ?? "GET") === "GET" &&
      ["/v1/drafts/library", "/v1/settings/providers", "/v1/settings/usage"].includes(path));
  if (!auxiliary || !document.hidden) return;
  const signal = init.signal ?? AbortSignal.timeout(15000);
  return new Promise((resolve, reject) => {
    signal.throwIfAborted();
    const cancel = () => reject(signal.reason);
    const show = () => {
      if (document.hidden) return;
      document.removeEventListener("visibilitychange", show);
      signal.removeEventListener("abort", cancel);
      resolve();
    };
    document.addEventListener("visibilitychange", show, {signal});
    signal.addEventListener("abort", cancel, {once:true});
  });
}
