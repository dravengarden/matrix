import { apiFetchStatus } from "./api/httpClient";
import { persisted, useStore } from "@cowboy/state-store";
import { createDualKeyStorage } from "./storageCompat";
import {
  DEFAULT_SYSTEM_NOTIFICATION_PREFERENCES,
  isSafeSessionId,
  type NotificationPermissionState,
  type SessionNotificationCategory,
  type SystemNotificationPreferences,
} from "./systemNotificationPolicy.ts";
export type {
  NotificationPermissionState,
  SessionNotificationCategory,
  SystemNotificationPreferences,
} from "./systemNotificationPolicy.ts";

export function normalizePreferences(value: unknown): SystemNotificationPreferences {
  const candidate =
    value && typeof value === "object" ? (value as Partial<SystemNotificationPreferences>) : {};
  const categories =
    candidate.categories && typeof candidate.categories === "object"
      ? (candidate.categories as Partial<Record<SessionNotificationCategory, boolean>>)
      : {};
  // An unversioned value: only permission requests were ever delivered as
  // input, and `completed` was a default, not an opt-in.
  const versioned = candidate.schema === 2;
  const input = versioned ? categories.input !== false : categories.permission !== false;
  return {
    schema: 2,
    enabled: candidate.enabled === true,
    showSessionNames: candidate.showSessionNames === true,
    categories: {
      completed: versioned && categories.completed === true,
      input,
      permission: input,
      error: categories.error !== false,
    },
    mutedSessionIds: Array.isArray(candidate.mutedSessionIds)
      ? [...new Set(candidate.mutedSessionIds.filter(isSafeSessionId))]
      : [],
  };
}

const preferences = persisted<SystemNotificationPreferences>(
  "matrix:system-notifications",
  DEFAULT_SYSTEM_NOTIFICATION_PREFERENCES,
  {
    ...createDualKeyStorage("matrix:system-notifications", "cowboy:system-notifications"),
    serialize: JSON.stringify,
    deserialize: (raw) => normalizePreferences(JSON.parse(raw)),
  },
);

export function useSystemNotificationPreferences(): SystemNotificationPreferences {
  return useStore(preferences);
}

export function getSystemNotificationPreferences(): SystemNotificationPreferences {
  return preferences.get();
}

export function updateSystemNotificationPreferences(
  update: Partial<Omit<SystemNotificationPreferences, "categories" | "mutedSessionIds">> & {
    categories?: Partial<Record<SessionNotificationCategory, boolean>>;
    mutedSessionIds?: string[];
  },
): void {
  preferences.set((current) =>
    normalizePreferences({
      ...current,
      ...update,
      categories: { ...current.categories, ...update.categories },
    }),
  );
  if (preferences.get().enabled) void syncWebPushSubscription();
}

export function sessionNotificationsMuted(sessionId: string): boolean {
  return preferences.get().mutedSessionIds.includes(sessionId);
}

export function setSessionNotificationsMuted(sessionId: string, muted: boolean): void {
  if (!isSafeSessionId(sessionId)) return;
  const current = preferences.get();
  const ids = new Set(current.mutedSessionIds);
  if (muted) ids.add(sessionId);
  else ids.delete(sessionId);
  updateSystemNotificationPreferences({ mutedSessionIds: [...ids] });
}

export function notificationPermissionState(): NotificationPermissionState {
  return typeof globalThis.Notification === "undefined" ||
    !globalThis.navigator?.serviceWorker ||
    typeof globalThis.PushManager === "undefined"
    ? "unsupported"
    : globalThis.Notification.permission;
}

// Browser enrollment is retired. Keep the preference schema, existing endpoint
// updates and logout cleanup for installations enrolled by an older Web build.
// Never wait for a worker to be installed or create a new PushSubscription.
async function existingBrowserSubscription(): Promise<PushSubscription | null> {
  const registration = await globalThis.navigator?.serviceWorker?.getRegistration();
  return (await registration?.pushManager?.getSubscription()) ?? null;
}

export async function disableSystemNotifications(): Promise<void> {
  const subscription = await existingBrowserSubscription();
  if (subscription) {
    try {
      await apiFetchStatus("/api/web-push/subscription", {
        method: "DELETE",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ endpoint: subscription.endpoint }),
      });
    } catch {
      // Invalidating the browser endpoint still stops delivery. The server
      // removes its stale copy after the Push Service returns 404/410.
    }
    await subscription.unsubscribe();
  }
  preferences.set((current) => ({ ...current, enabled: false }));
}

async function putSubscription(
  subscription: PushSubscription,
  prefs: SystemNotificationPreferences,
): Promise<void> {
  const json = subscription.toJSON();
  if (!json.endpoint || !json.keys?.p256dh || !json.keys?.auth) {
    throw new Error("The browser returned an incomplete notification subscription.");
  }
  const response = await apiFetchStatus("/api/web-push/subscription", {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      endpoint: json.endpoint,
      keys: { p256dh: json.keys.p256dh, auth: json.keys.auth },
      preferences: {
        schema: prefs.schema,
        showSessionNames: prefs.showSessionNames,
        categories: prefs.categories,
        mutedSessionIds: prefs.mutedSessionIds,
      },
    }),
  });
  if (!response.ok) throw new Error("Matrix could not save this notification subscription.");
  // Advertise active Service Worker Web Push v2 capability so Automation run
  // notifications are eligible for delivery on this browser subscription without
  // overwriting any user-configured Automation notification toggles.
  try {
    await apiFetchStatus("/api/automations/push-preferences", {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        endpoint: json.endpoint,
        advertised_max_payload_version: 2,
      }),
    });
  } catch {
    // Non-fatal: older servers or offline transient failures do not break session push.
  }
}

async function syncWebPushSubscription(): Promise<void> {
  try {
    const subscription = await existingBrowserSubscription();
    const prefs = preferences.get();
    if (prefs.enabled && subscription) await putSubscription(subscription, prefs);
  } catch {
    // Keep local preferences; a later edit retries the existing endpoint sync.
  }
}

export async function presentTestNotification(): Promise<boolean> {
  if (!preferences.get().enabled || notificationPermissionState() !== "granted") return false;
  try {
    const registration = await globalThis.navigator.serviceWorker.getRegistration();
    const worker = registration?.active ?? registration?.waiting;
    if (!worker) return false;
    worker.postMessage({
      type: "cowboy.session-notification",
      version: 1,
      category: "completed",
      sessionId: "notification-test",
      title: "Matrix notifications work",
      body: "You will be alerted when a session needs attention.",
      test: true,
    });
    return true;
  } catch {
    return false;
  }
}
