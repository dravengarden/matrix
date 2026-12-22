// Desktop's jump list (FOCUS.md "Recent"): the Sessions and Drafts this
// device opened, most recent first. `␣⇥` returns to the previous one and `␣O`
// lists the rest. Keys are workspace item keys: a session id or
// `draft:<id>`. Per device and never synced; Mobile does not record it.

import { pinnedDocId } from "../pinnedDocs/model";
import type { SessionPinnedDoc } from "../api/pinnedDocsApi";
import { useSyncExternalStore } from "react";
import type { DraftMetadata } from "../documents/model";
import type { SessionMeta, Status } from "../protocol";
import {
  cancelAutoReturn,
  createJumplistStore,
  jumpBack,
  jumpForward,
  pushJump,
  type JumpLocation,
} from "./stage/jumplistStore";
import { readDualStorage, writeDualStorage } from "../storageCompat";
import { sessionProjectLabel } from "../sessionProject";

const STORAGE_KEY = "matrix.desktop.visits.v1";
const LEGACY_STORAGE_KEY = "cowboy.desktop.visits.v1";
/** Remembered visits; deleted items fall out when the list is resolved. */
export const DESKTOP_VISIT_LIMIT = 30;
/** Rows in the Recent dialog: one per digit key. */
export const DESKTOP_RECENT_SHOWN = 9;

export interface DesktopVisit {
  readonly key: string;
  readonly at: number;
}

export interface DesktopRecentItem {
  readonly key: string;
  readonly kind: "session" | "draft" | "pinned_doc";
  readonly title: string;
  readonly detail: string;
  readonly at: number;
  readonly provider?: string;
  readonly status?: Status;
  /** What the session waits for, when it needs the user (Shift Shift). */
  readonly waiting?: string;
}

/** Move `key` to the front, keeping the list short and free of duplicates. */
export function withDesktopVisit(
  visits: readonly DesktopVisit[],
  key: string,
  at: number,
): DesktopVisit[] {
  return [{ key, at }, ...visits.filter((visit) => visit.key !== key)].slice(
    0,
    DESKTOP_VISIT_LIMIT,
  );
}

/** The visits other than the current item that still exist, newest first. */
export function desktopRecentItems(
  visits: readonly DesktopVisit[],
  currentKey: string | null,
  sessions: readonly SessionMeta[],
  drafts: readonly DraftMetadata[],
  limit = DESKTOP_RECENT_SHOWN,
  parents: ReadonlyMap<string, string> = new Map(),
  docs: readonly SessionPinnedDoc[] = [],
): DesktopRecentItem[] {
  const sessionById = new Map(sessions.map((session) => [session.id, session]));
  const draftById = new Map(
    drafts
      .filter((draft) => draft.kind === "document" && !draft.deleted)
      .map((draft) => [draft.id, draft]),
  );
  const items: DesktopRecentItem[] = [];
  for (const visit of visits) {
    if (items.length >= limit) break;
    if (visit.key === currentKey || parents.has(visit.key)) continue;
    const id = pinnedDocId(visit.key);
    if (id) {
      const doc = docs.find((entry) => entry.id === id);
      if (doc) items.push({ key: visit.key, kind: "pinned_doc", title: doc.title, detail: "Pinned document", at: visit.at });
      continue;
    }
    if (visit.key.startsWith("draft:")) {
      const draft = draftById.get(visit.key.slice("draft:".length));
      if (!draft) continue;
      items.push({
        key: visit.key,
        kind: "draft",
        title: draft.title || "Untitled draft",
        detail: "Draft",
        at: visit.at,
      });
      continue;
    }
    const session = sessionById.get(visit.key);
    if (!session) continue;
    items.push({
      key: visit.key,
      kind: "session",
      title: session.title,
      detail: sessionProjectLabel(session) ?? "",
      at: visit.at,
      provider: session.provider,
      status: session.status,
    });
  }
  return items;
}

function parse(raw: string | null): DesktopVisit[] {
  try {
    const value: unknown = JSON.parse(raw ?? "[]");
    if (!Array.isArray(value)) return [];
    return value
      .filter(
        (visit): visit is DesktopVisit =>
          typeof visit === "object" &&
          visit !== null &&
          typeof (visit as DesktopVisit).key === "string" &&
          typeof (visit as DesktopVisit).at === "number",
      )
      .slice(0, DESKTOP_VISIT_LIMIT);
  } catch {
    return [];
  }
}

let visits: readonly DesktopVisit[] = parse(readDualStorage(STORAGE_KEY, LEGACY_STORAGE_KEY));
const listeners = new Set<() => void>();

let jumps: ReturnType<typeof createJumplistStore> | null = null;
let currentVisitKey: string | null = null;
let currentLocation: JumpLocation | null = null;
let pendingArrival: string | null = null;

/** The same device-local history is used by the current shell and by the
 * multi-pane stage. MRU visits remain a separate list for Recent/Alt-Tab. */
export function desktopJumplist(): ReturnType<typeof createJumplistStore> {
  return (jumps ??= createJumplistStore());
}

export function currentDesktopVisitKey(): string | null {
  return currentVisitKey;
}

function initialLocation(key: string): JumpLocation {
  return {
    sessionId: key.startsWith("draft:") || pinnedDocId(key) ? null : key,
    paneId: null,
    itemId: key,
    scrollTop: 0,
  };
}

export function recordDesktopVisitPosition(key: string, location: JumpLocation): void {
  if (key !== currentVisitKey) return;
  currentLocation = { ...location };
}

function recordJumpVisit(key: string): void {
  if (key === currentVisitKey) return;
  if (currentLocation && pendingArrival !== key) {
    const origin = currentLocation;
    desktopJumplist().update((state) => pushJump(state, origin));
  }
  pendingArrival = null;
  currentVisitKey = key;
  currentLocation = initialLocation(key);
}

/** Attention/stage controllers already pushed the exact origin in their
 * jumplist action. Mark the explicit workspace arrival before navigating so
 * the shell's MRU visit callback does not push it twice or cancel a return. */
export function expectDesktopJumpArrival(workspaceKey: string): void {
  pendingArrival = workspaceKey;
}

/** Legacy route arrival: do not push the origin again when Back/Forward
 * selected a workspace item. Dead items are discarded, never substituted. */
export function stepDesktopVisitJump(
  direction: -1 | 1,
  exists: (key: string) => boolean,
): JumpLocation | null {
  const here = currentLocation;
  if (!here) return null;
  const store = desktopJumplist();
  const available = (location: JumpLocation): boolean => {
    const key = location.sessionId ?? location.itemId;
    return !!key && exists(key);
  };
  const result =
    direction === -1
      ? jumpBack(store.get(), here, available)
      : jumpForward(store.get(), here, available);
  if (result.location) pendingArrival = result.location.sessionId ?? result.location.itemId;
  store.update(() => cancelAutoReturn(result.state));
  return result.location;
}

let persistTimer: ReturnType<typeof setTimeout> | undefined;
function flushDesktopVisits(): void {
  if (persistTimer === undefined) return;
  clearTimeout(persistTimer);
  persistTimer = undefined;
  writeDualStorage(STORAGE_KEY, JSON.stringify(visits));
}
if (typeof window !== "undefined") {
  window.addEventListener("pagehide", flushDesktopVisits);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") flushDesktopVisits();
  });
}

export function recordDesktopVisit(key: string, at = Date.now()): void {
  recordJumpVisit(key);
  if (visits[0]?.key === key) return;
  visits = withDesktopVisit(visits, key, at);
  if (persistTimer === undefined) persistTimer = setTimeout(flushDesktopVisits, 180);
  for (const listener of listeners) listener();
}

export function useDesktopVisits(): readonly DesktopVisit[] {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => visits,
    () => visits,
  );
}
