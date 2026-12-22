import { apiFetchStatus } from "./api/httpClient";
import { readDualStorage, writeDualStorage } from "./storageCompat";
// Tells the Controller which session this device is looking at, so a failure or
// completion waits rather than alerts while the person is there. A lease that
// stops renewing expires on its own; any failure here only means a notification
// arrives (docs/task-notifications.md#presence).

const RENEW_MS = 15_000;
const DEVICE_KEY = "matrix:notification-device";
const LEGACY_DEVICE_KEY = "cowboy:notification-device";

function deviceId(): string {
  const stored = readDualStorage(DEVICE_KEY, LEGACY_DEVICE_KEY);
  if (stored) return stored;
  const id = globalThis.crypto.randomUUID();
  writeDualStorage(DEVICE_KEY, id);
  return id;
}

function request(method: "PUT" | "DELETE", body: Record<string, string>): void {
  void apiFetchStatus("/api/notifications/presence", {
    method,
    keepalive: true,
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  }).catch(() => undefined);
}

export interface NotificationPresence {
  /** Report a change right away. */
  publish(): void;
  /** Report focus changes and renew the lease until the result is called. */
  start(): () => void;
}

/** Nothing listens or runs before `start`, so importing an owner is harmless. */
export function createNotificationPresence(current: () => string | null): NotificationPresence {
  if (typeof globalThis.addEventListener !== "function" || typeof globalThis.fetch !== "function") {
    return { publish: () => undefined, start: () => () => undefined };
  }
  let held: string | null = null;
  const publish = (): void => {
    const session = current();
    if (session) {
      request("PUT", { device_id: deviceId(), session_id: session });
    } else if (held) {
      request("DELETE", { device_id: deviceId() });
    }
    held = session;
  };
  const start = (): (() => void) => {
    const events = new AbortController();
    const { signal } = events;
    globalThis.addEventListener("focus", publish, { signal });
    globalThis.addEventListener("blur", publish, { signal });
    globalThis.addEventListener("hashchange", publish, { signal });
    globalThis.document?.addEventListener("visibilitychange", publish, { signal });
    const renewal = globalThis.setInterval(publish, RENEW_MS);
    return () => {
      events.abort();
      globalThis.clearInterval(renewal);
    };
  };
  return { publish, start };
}
