import { isBrowserHash } from "./standaloneBrowser/route";
import { createNotificationPresence } from "./notificationPresence";
import { isPinnedDocHash, usePinnedDocRoute } from "./pinnedDocs/navigation";
import { isEvalsHash } from "./evals/route";
import { useDraftRoute } from "./documents/navigation";
import { useEffect, useSyncExternalStore } from "react";
import { persisted } from "@cowboy/state-store";
import { createDualKeyStorage } from "./storageCompat";
import type { SessionMeta } from "./protocol";
import { openingSession } from "./sessionSelection";
import { conn, useStoreSelector } from "./store";
import {
  resolveWorkspaceBinding,
  type WorkspaceBinding,
} from "./workspaceBinding";
export type { WorkspaceBinding } from "./workspaceBinding";

// One lifecycle owner for every Matrix product surface. The current daemon wire
// still carries Agent events alongside control state; Review must consume this
// singleton rather than create another socket/reconnect/update loop. The data
// planes can split behind this boundary without changing Mobile Shell.
export const controlPlaneConnection = conn;

const activeSessionStore = persisted<string | null>("matrix:active-session", null, {
  ...createDualKeyStorage("matrix:active-session", "cowboy:active-session"),
  serialize: (id) => id ?? "",
  deserialize: (raw) => (raw === "" ? null : raw),
});
const activeSessionListeners = new Set<() => void>();

function notificationSessionDeepLink(): string | null {
  try {
    const url = new URL(globalThis.location.href);
    const sessionId = url.searchParams.get("session");
    if (!sessionId || !/^[A-Za-z0-9_-]{1,160}$/.test(sessionId)) return null;
    url.searchParams.delete("session");
    globalThis.history.replaceState(globalThis.history.state, "", `${url.pathname}${url.search}${url.hash}`);
    return sessionId;
  } catch {
    return null;
  }
}

const linkedSessionId = notificationSessionDeepLink();
/** The loading row of the session this page was opened for. This device may
 *  not know it yet; until the live list answers, no other session may take
 *  its place. */
export const linkedSession: SessionMeta | null = linkedSessionId === null ? null : openingSession(linkedSessionId);
let activeSessionId = linkedSessionId ?? activeSessionStore.get();
if (activeSessionId !== activeSessionStore.get()) activeSessionStore.set(activeSessionId);

// Hash routes for workspace items that are not a Session.
function standaloneWorkspaceHash(hash: string): boolean {
  return /^#drafts(?:\/|$)/.test(hash) || isPinnedDocHash(hash) || isEvalsHash(hash) || isBrowserHash(hash);
}

function presentSession(): string | null {
  if (standaloneWorkspaceHash(globalThis.location?.hash ?? "")) return null;
  const document = globalThis.document;
  return document?.visibilityState === "visible" && document.hasFocus() ? activeSessionId : null;
}

const presence = createNotificationPresence(presentSession);

/** Report the session in view while a product surface is mounted. */
export function useSessionPresence(): void {
  useEffect(() => presence.start(), []);
}

export function getActiveSessionId(): string | null {
  return activeSessionId;
}

export function setActiveSessionId(id: string | null): void {
  if (standaloneWorkspaceHash(globalThis.location?.hash ?? "")) globalThis.location.hash = "";
  if (id === activeSessionId) return;
  activeSessionId = id;
  activeSessionStore.set(id);
  presence.publish();
  for (const listener of activeSessionListeners) listener();
}

export function subscribeActiveSession(listener: () => void): () => void {
  activeSessionListeners.add(listener);
  return () => activeSessionListeners.delete(listener);
}

export function useActiveSessionId(): string | null {
  return useSyncExternalStore(
    subscribeActiveSession,
    getActiveSessionId,
    getActiveSessionId,
  );
}

export function useActiveWorkspaceBinding(): WorkspaceBinding | null {
  const selectedSessionId = useActiveSessionId();
  const draft = useDraftRoute();
  const doc = usePinnedDocRoute();
  return useStoreSelector(
    (snapshot) => draft.active || doc ? null : resolveWorkspaceBinding(
      snapshot.sessions, selectedSessionId, snapshot.sessionsSource === "live" ? null : linkedSession,
    ),
    (previous, next) =>
      previous?.sessionId === next?.sessionId &&
      previous?.cwd === next?.cwd &&
      previous?.provider === next?.provider &&
      previous?.title === next?.title,
  );
}

/** A cheap invalidation signal for session-owned data planes.
 *
 * Review deliberately shares Agent's control-plane socket. File operations
 * performed by the active agent produce timeline events, so the latest sequence
 * is a useful prompt to revalidate Code's stable HTTP data plane without
 * creating another websocket. The data plane retains a slow polling fallback
 * for edits made outside Matrix.
 */
export function useControlPlaneSessionActivity(
  sessionId: string | undefined,
): string {
  return useStoreSelector((snapshot) => {
    if (!sessionId) return "none";
    const timeline = snapshot.timelines.get(sessionId);
    return `${snapshot.connected ? "online" : "offline"}:${
      timeline?.at(-1)?.seq ?? 0
    }`;
  });
}
