import { readDualStorage, removeDualStorage, safeSessionStorage, writeDualStorage } from "./storageCompat";
import type { FreezeAnchor } from "./transcriptScrollAnchor";

export type TranscriptViewportMode = "history" | "page";

// Device-local, runtime-only reading positions. They deliberately do not own
// session state and do not survive a PWA reload/relaunch. A bounded TTL/LRU map
// is enough to make ordinary session round-trips feel continuous without
// retaining transcript data or accumulating one entry per historical session.
export interface TranscriptViewport {
  sessionId: string;
  mode: TranscriptViewportMode;
  pageId: string | null;
  anchorAttr?: "data-key" | "data-ancestor-item" | undefined;
  anchorKey: string | null;
  anchorOffset: number;
  scrollOffset: number;
  following: boolean;
  touchedAt: number;
}

const TTL_MS = 24 * 60 * 60 * 1_000;
const MAX_ENTRIES = 32;
const STORAGE_KEY = "matrix:transcript-viewports:v1";
const LEGACY_STORAGE_KEY = "cowboy:transcript-viewports:v1";
const entries = new Map<string, TranscriptViewport>();

function key(sessionId: string, mode: TranscriptViewportMode): string {
  return `${sessionId}:${mode}`;
}

function persist(): void {
  writeDualStorage(STORAGE_KEY, JSON.stringify([...entries.values()]), safeSessionStorage());
}

function restore(): void {
  const session = safeSessionStorage();
  if (!session) return;
  try {
    const stored = JSON.parse(
      readDualStorage(STORAGE_KEY, LEGACY_STORAGE_KEY, session) ?? "[]",
    ) as TranscriptViewport[];
    for (const entry of stored) {
      if (
        entry &&
        typeof entry.sessionId === "string" &&
        (entry.mode === "history" || entry.mode === "page") &&
        typeof entry.scrollOffset === "number" &&
        typeof entry.touchedAt === "number"
      ) {
        entries.set(key(entry.sessionId, entry.mode), entry);
      }
    }
  } catch {
    removeDualStorage(STORAGE_KEY, session);
  }
}

function prune(now = Date.now()): void {
  let changed = false;
  for (const [entryKey, entry] of entries) {
    if (now - entry.touchedAt > TTL_MS) {
      entries.delete(entryKey);
      changed = true;
    }
  }
  const overflow = entries.size - MAX_ENTRIES;
  if (overflow <= 0) {
    if (changed) persist();
    return;
  }
  const oldest = [...entries.entries()].sort(
    (a, b) => a[1].touchedAt - b[1].touchedAt,
  );
  for (let index = 0; index < overflow; index++) {
    const entryKey = oldest[index]?.[0];
    if (entryKey) {
      entries.delete(entryKey);
      changed = true;
    }
  }
  if (changed) persist();
}

restore();

export function saveTranscriptViewport(
  entry: Omit<TranscriptViewport, "touchedAt">,
  now = Date.now(),
): void {
  entries.set(key(entry.sessionId, entry.mode), { ...entry, touchedAt: now });
  prune(now);
  persist();
}

/** Keep only the latest scalar sample during scrolling. Precise saves use the
 * freshly captured anchor. An unmount may have no DOM left to sample, so a
 * dirty reader offset is saved without the previous gesture's anchor. */
export function createTranscriptViewportCheckpoint(
  identity: Pick<TranscriptViewport, "sessionId" | "mode" | "pageId">,
) {
  let pendingOffset: number | null = null;
  let anchorDirty = false;
  const discard = (): void => {
    pendingOffset = null;
    anchorDirty = false;
  };
  const save = (scrollOffset: number, following: boolean, anchor?: FreezeAnchor): void => {
    discard();
    saveTranscriptViewport({
      ...identity,
      scrollOffset,
      following,
      anchorAttr: anchor?.attr,
      anchorKey: following ? null : (anchor?.key ?? null),
      anchorOffset: anchor?.top ?? 0,
    });
  };
  return {
    remember(scrollOffset: number, readerOwned: boolean): void {
      pendingOffset = scrollOffset;
      anchorDirty ||= readerOwned;
    },
    hasPending: (): boolean => pendingOffset !== null,
    save,
    savePending(following: boolean, anchor: FreezeAnchor): void {
      if (pendingOffset !== null) save(pendingOffset, following, anchorDirty ? undefined : anchor);
    },
    discard,
  };
}

export function getTranscriptViewport(
  sessionId: string,
  mode: TranscriptViewportMode,
  now = Date.now(),
): TranscriptViewport | null {
  prune(now);
  const entry = entries.get(key(sessionId, mode));
  if (!entry) return null;
  entry.touchedAt = now;
  return { ...entry };
}

export function canRestoreTranscriptViewport(
  entry: TranscriptViewport | null,
  mode: TranscriptViewportMode,
  pageId: string | null,
): entry is TranscriptViewport {
  return entry !== null &&
    (mode === "history" || entry.pageId === pageId);
}

export function clearTranscriptViewport(
  sessionId: string,
  mode?: TranscriptViewportMode,
): void {
  if (mode) entries.delete(key(sessionId, mode));
  else {
    entries.delete(key(sessionId, "history"));
    entries.delete(key(sessionId, "page"));
  }
  persist();
}

export function retainTranscriptViewportSessions(
  sessionIds: ReadonlySet<string>,
): void {
  for (const [entryKey, entry] of entries) {
    if (!sessionIds.has(entry.sessionId)) entries.delete(entryKey);
  }
  persist();
}

export function resetTranscriptViewportStoreForTest(): void {
  entries.clear();
  persist();
}
