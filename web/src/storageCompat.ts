// Dual-key browser storage and BroadcastChannel compatibility helpers.
//
// Reads canonical `matrix*` keys first and falls back to legacy keys
// when the canonical key is absent. Writes go only to the canonical key so
// prior legacy data remains intact through rollback.

export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export interface StorageChangeLike {
  key: string | null;
  storageArea: StorageLike | null;
}

export interface StorageChangesLike {
  subscribe(listener: (event: StorageChangeLike) => void): () => void;
}

export function safeLocalStorage(): Storage | undefined {
  try {
    return globalThis.localStorage;
  } catch {
    return undefined;
  }
}

export function safeSessionStorage(): Storage | undefined {
  try {
    return globalThis.sessionStorage;
  } catch {
    return undefined;
  }
}

/** Read canonical key first; fall back to legacy key only when canonical is absent.
 * Never deletes or mutates the legacy key on read. */
export function readDualStorage(
  canonicalKey: string,
  legacyKey: string,
  storage: Pick<StorageLike, "getItem"> | null | undefined = safeLocalStorage(),
): string | null {
  if (!storage) return null;
  try {
    const canonical = storage.getItem(canonicalKey);
    if (canonical !== null) return canonical;
    return storage.getItem(legacyKey);
  } catch {
    return null;
  }
}

/** Write only the canonical key, preserving any existing legacy entry for rollback. */
export function writeDualStorage(
  canonicalKey: string,
  value: string,
  storage: Pick<StorageLike, "setItem"> | null | undefined = safeLocalStorage(),
): void {
  if (!storage) return;
  try {
    storage.setItem(canonicalKey, value);
  } catch {
    return;
  }
}

/** Remove only the canonical key, preserving any legacy entry for rollback. */
export function removeDualStorage(
  canonicalKey: string,
  storage: Pick<StorageLike, "removeItem"> | null | undefined = safeLocalStorage(),
): void {
  if (!storage) return;
  try {
    storage.removeItem(canonicalKey);
  } catch {
    return;
  }
}

/** Remove both canonical and legacy keys for transient one-shot markers or sign-out cleanup. */
export function clearDualStorage(
  canonicalKey: string,
  legacyKey: string,
  storage: Pick<StorageLike, "removeItem"> | null | undefined = safeLocalStorage(),
): void {
  if (!storage) return;
  try {
    storage.removeItem(canonicalKey);
    storage.removeItem(legacyKey);
  } catch {
    return;
  }
}

/** Build a `KvStorage` + `StorageChanges` adapter for reactive `persisted()` stores
 * that reads canonical first, falls back to legacy on absence, writes only canonical
 * (preserving legacy data for rollback), and listens to cross-tab storage events
 * for both keys. */
export function createDualKeyStorage(
  canonicalKey: string,
  legacyKey: string,
  base: StorageLike | null | undefined = safeLocalStorage() ?? null,
  baseChanges?: StorageChangesLike,
): { storage: StorageLike | null; changes?: StorageChangesLike } {
  if (!base) return { storage: null };
  const adapter: StorageLike = {
    getItem(key: string): string | null {
      const primary = base.getItem(key);
      if (primary !== null) return primary;
      return key === canonicalKey ? base.getItem(legacyKey) : null;
    },
    setItem(key: string, value: string): void {
      base.setItem(key, value);
    },
    removeItem(key: string): void {
      base.removeItem(key);
    },
  };
  if (baseChanges) {
    return {
      storage: adapter,
      changes: {
        subscribe(listener) {
          return baseChanges.subscribe((event) => {
            if (event.storageArea !== base) return;
            if (event.key === null || event.key === canonicalKey || event.key === legacyKey) {
              listener({ key: event.key === null ? null : canonicalKey, storageArea: adapter });
            }
          });
        },
      },
    };
  }
  if (
    typeof globalThis.addEventListener !== "function" ||
    typeof globalThis.removeEventListener !== "function"
  ) {
    return { storage: adapter };
  }
  const changes: StorageChangesLike = {
    subscribe(listener) {
      const handler = (event: Event): void => {
        if (
          "key" in event &&
          (event.key === null || typeof event.key === "string") &&
          "storageArea" in event &&
          event.storageArea === base
        ) {
          if (event.key === null || event.key === canonicalKey || event.key === legacyKey) {
            listener({ key: event.key === null ? null : canonicalKey, storageArea: adapter });
          }
        }
      };
      globalThis.addEventListener("storage", handler);
      return () => globalThis.removeEventListener("storage", handler);
    },
  };
  return { storage: adapter, changes };
}

/** Collect key suffixes matching either canonical or legacy prefix; canonical wins
 * when both exist for the same suffix. Never deletes legacy keys. */
export function readDualPrefixedEntries(
  canonicalPrefix: string,
  legacyPrefix: string,
  storage: Storage | null | undefined = safeLocalStorage(),
): Map<string, string> {
  const result = new Map<string, string>();
  if (!storage) return result;
  try {
    const legacyEntries = new Map<string, string>();
    for (let index = 0; index < storage.length; index += 1) {
      const key = storage.key(index);
      if (!key) continue;
      if (key.startsWith(canonicalPrefix)) {
        const value = storage.getItem(key);
        if (value !== null) result.set(key.slice(canonicalPrefix.length), value);
      } else if (key.startsWith(legacyPrefix)) {
        const value = storage.getItem(key);
        if (value !== null) legacyEntries.set(key.slice(legacyPrefix.length), value);
      }
    }
    for (const [suffix, value] of legacyEntries) {
      if (!result.has(suffix)) result.set(suffix, value);
    }
  } catch {
    return result;
  }
  return result;
}

export interface DualBroadcastChannel {
  postMessage(message: unknown): void;
  close(): void;
}

/** Open both canonical and legacy BroadcastChannels so tabs running mixed
 * generations remain synchronized across sign-out and lifecycle broadcasts. */
export function openDualBroadcastChannel(
  canonicalName: string,
  legacyName: string,
  onMessage: (event: MessageEvent) => void,
  ChannelCtor: typeof BroadcastChannel | undefined = typeof BroadcastChannel !== "undefined"
    ? BroadcastChannel
    : undefined,
): DualBroadcastChannel | undefined {
  if (!ChannelCtor) return undefined;
  const channels: BroadcastChannel[] = [];
  for (const name of canonicalName === legacyName ? [canonicalName] : [canonicalName, legacyName]) {
    try {
      const ch = new ChannelCtor(name);
      ch.addEventListener("message", onMessage);
      channels.push(ch);
    } catch {
      continue;
    }
  }
  if (channels.length === 0) return undefined;
  return {
    postMessage(message: unknown): void {
      for (const ch of channels) {
        try {
          ch.postMessage(message);
        } catch {
          continue;
        }
      }
    },
    close(): void {
      for (const ch of channels) {
        try {
          ch.removeEventListener("message", onMessage);
          ch.close();
        } catch {
          continue;
        }
      }
    },
  };
}
