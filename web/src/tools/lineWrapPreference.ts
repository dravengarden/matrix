import { useSyncExternalStore } from "react";
import { readDualStorage, writeDualStorage } from "../storageCompat";

// Line layout is a reading preference, not a property of one block: moving to
// the next tool must not undo it. Horizontal scrolling stays the default.
const STORAGE_KEY = "matrix.toolLineWrap";
const LEGACY_STORAGE_KEY = "cowboy.toolLineWrap";
const listeners = new Set<() => void>();

function stored(): boolean {
  return readDualStorage(STORAGE_KEY, LEGACY_STORAGE_KEY) === "true";
}

let current = stored();

function setToolLineWrap(next: boolean): void {
  current = next;
  writeDualStorage(STORAGE_KEY, String(next));
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useToolLineWrap(): readonly [boolean, (next: boolean) => void] {
  return [useSyncExternalStore(subscribe, () => current), setToolLineWrap];
}
