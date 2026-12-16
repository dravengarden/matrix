import { readDualStorage } from "../../storageCompat";

// Local UI state only. The caller supplies a decoder for its versioned key.
// A blocked/full storage area must not prevent using the current window.
export type LocalStageStorage = Pick<Storage, "getItem" | "setItem">;

export interface StageStore<T> {
  get: () => T;
  update: (reduce: (current: T) => T) => T;
  subscribe: (listener: () => void) => () => void;
}

export function stageStorage(): LocalStageStorage | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

export function createStageStore<T>(
  initial: T,
  persistence?: {
    key: string;
    legacyKey?: string;
    storage: LocalStageStorage | null;
    decode: (raw: unknown) => T;
    encode?: (state: T) => unknown;
  },
): StageStore<T> {
  let current = initial;
  let lastPersisted: string | null = null;
  if (persistence?.storage) {
    try {
      const raw = persistence.legacyKey
        ? readDualStorage(persistence.key, persistence.legacyKey, persistence.storage)
        : persistence.storage.getItem(persistence.key);
      if (raw !== null) {
        current = persistence.decode(JSON.parse(raw));
        lastPersisted = raw;
      }
    } catch {
      // Corrupt or inaccessible storage falls back to the in-memory default.
    }
  }
  const listeners = new Set<() => void>();
  return {
    get: () => current,
    update: (reduce) => {
      const next = reduce(current);
      if (Object.is(next, current)) return current;
      current = next;
      if (persistence?.storage) {
        try {
          const value = persistence.encode ? persistence.encode(next) : next;
          const encoded = JSON.stringify(value);
          if (encoded !== lastPersisted) {
            persistence.storage.setItem(persistence.key, encoded);
            lastPersisted = encoded;
          }
        } catch {
          // Losing persistence is not losing the live view.
        }
      }
      for (const listener of listeners) listener();
      return current;
    },
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function validId(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0;
}
