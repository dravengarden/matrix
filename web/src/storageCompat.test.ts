import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import {
  clearDualStorage,
  createDualKeyStorage,
  openDualBroadcastChannel,
  readDualPrefixedEntries,
  readDualStorage,
  removeDualStorage,
  type StorageChangeLike,
  type StorageLike,
  writeDualStorage,
} from "./storageCompat.ts";

function makeMemoryStorage(
  initial: ReadonlyArray<readonly [string, string]> = [],
): Storage & { readonly entries: Map<string, string> } {
  const entries = new Map<string, string>(initial);
  return {
    entries,
    get length(): number {
      return entries.size;
    },
    clear(): void {
      entries.clear();
    },
    getItem(key: string): string | null {
      return entries.has(key) ? entries.get(key)! : null;
    },
    key(index: number): string | null {
      return [...entries.keys()][index] ?? null;
    },
    removeItem(key: string): void {
      entries.delete(key);
    },
    setItem(key: string, value: string): void {
      entries.set(key, value);
    },
  };
}

test("readDualStorage prefers canonical key, falls back to legacy, and returns null when neither exists", () => {
  const canonical = "matrix:pref";
  const legacy = "legacy:pref";

  // Neither present
  const empty = makeMemoryStorage();
  assertEquals(readDualStorage(canonical, legacy, empty), null);

  // Legacy-only fallback; legacy data stays untouched
  const legacyOnly = makeMemoryStorage([[legacy, "dark"]]);
  assertEquals(readDualStorage(canonical, legacy, legacyOnly), "dark");
  assertEquals(legacyOnly.getItem(legacy), "dark");
  assertEquals(legacyOnly.getItem(canonical), null);

  // Canonical present wins even when legacy differs
  const both = makeMemoryStorage([
    [legacy, "dark"],
    [canonical, "light"],
  ]);
  assertEquals(readDualStorage(canonical, legacy, both), "light");
  assertEquals(both.getItem(legacy), "dark");

  // Empty canonical string is still present and wins over legacy
  const emptyCanonical = makeMemoryStorage([
    [legacy, "dark"],
    [canonical, ""],
  ]);
  assertEquals(readDualStorage(canonical, legacy, emptyCanonical), "");
});

test("writeDualStorage and removeDualStorage preserve legacy data across rollback and offline reload", () => {
  const canonical = "matrix:workspaceHierarchy";
  const legacy = "legacy:workspaceHierarchy";
  const storage = makeMemoryStorage([[legacy, "false"]]);

  // Upgraded client reads legacy state before any new write
  assertEquals(readDualStorage(canonical, legacy, storage), "false");

  // Upgraded client writes canonical key without deleting or mutating legacy
  writeDualStorage(canonical, "true", storage);
  assertEquals(storage.getItem(canonical), "true");
  assertEquals(storage.getItem(legacy), "false");
  assertEquals(readDualStorage(canonical, legacy, storage), "true");

  // Simulated rollback to prior build: reading legacy still returns prior user data
  assertEquals(storage.getItem(legacy), "false");

  // Simulated offline reload and reconnect on upgraded build still sees canonical
  assertEquals(readDualStorage(canonical, legacy, storage), "true");

  // Removing canonical preserves legacy for rollback
  removeDualStorage(canonical, storage);
  assertEquals(storage.getItem(canonical), null);
  assertEquals(storage.getItem(legacy), "false");
  assertEquals(readDualStorage(canonical, legacy, storage), "false");
});

test("clearDualStorage removes both canonical and legacy keys for transient markers", () => {
  const canonical = "matrix:transient-marker";
  const legacy = "legacy:transient-marker";
  const storage = makeMemoryStorage([
    [canonical, "1"],
    [legacy, "1"],
  ]);

  clearDualStorage(canonical, legacy, storage);
  assertEquals(storage.getItem(canonical), null);
  assertEquals(storage.getItem(legacy), null);
});

test("createDualKeyStorage reads dual keys, writes only canonical, and forwards cross-tab changes for both keys", () => {
  const canonical = "matrix:theme-settings";
  const legacy = "legacy:theme-settings";
  const backing = makeMemoryStorage([[legacy, '{"mode":"dark"}']]);
  const listeners = new Set<(event: StorageChangeLike) => void>();
  const { storage, changes } = createDualKeyStorage(canonical, legacy, backing, {
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  });

  if (!storage || !changes) throw new Error("expected dual key storage adapter");

  // Legacy-only fallback
  assertEquals(storage.getItem(canonical), '{"mode":"dark"}');

  // Write canonical only; legacy stays intact
  storage.setItem(canonical, '{"mode":"light"}');
  assertEquals(backing.getItem(canonical), '{"mode":"light"}');
  assertEquals(backing.getItem(legacy), '{"mode":"dark"}');
  assertEquals(storage.getItem(canonical), '{"mode":"light"}');

  // Cross-tab change notifications for canonical, legacy, and full clear
  const received: Array<string | null> = [];
  const unsubscribe = changes.subscribe((event) => {
    assertEquals(event.storageArea, storage);
    received.push(event.key);
  });

  const emit = (key: string | null, storageArea: StorageLike | null = backing): void => {
    for (const listener of listeners) listener({ key, storageArea });
  };

  emit(canonical);
  emit(legacy);
  emit("unrelated:key");
  emit(canonical, makeMemoryStorage());
  emit(null);
  assertEquals(received, [canonical, canonical, null]);

  unsubscribe();
  emit(canonical);
  assertEquals(received.length, 3);
});

test("readDualPrefixedEntries merges prefixes with canonical winning per suffix without mutating legacy", () => {
  const storage = makeMemoryStorage([
    ["legacy:draft:s1", "old-s1"],
    ["legacy:draft:s2", "old-s2"],
    ["matrix:draft:s1", "new-s1"],
    ["matrix:draft:s3", "new-s3"],
    ["other:draft:s4", "ignored"],
  ]);

  const entries = readDualPrefixedEntries("matrix:draft:", "legacy:draft:", storage);
  assertEquals(
    [...entries.entries()].sort(([a], [b]) => a.localeCompare(b)),
    [
      ["s1", "new-s1"],
      ["s2", "old-s2"],
      ["s3", "new-s3"],
    ],
  );
  assertEquals(storage.getItem("legacy:draft:s1"), "old-s1");
  assertEquals(storage.getItem("legacy:draft:s2"), "old-s2");
});

test("openDualBroadcastChannel bridges mixed canonical and legacy tabs and closes cleanly", () => {
  const bus = new Map<string, Set<FakeChannel>>();
  class FakeChannel {
    readonly name: string;
    closed = false;
    private readonly handlers = new Set<(event: MessageEvent) => void>();

    constructor(name: string) {
      this.name = name;
      let group = bus.get(name);
      if (!group) {
        group = new Set();
        bus.set(name, group);
      }
      group.add(this);
    }

    addEventListener(_type: string, listener: (event: MessageEvent) => void): void {
      this.handlers.add(listener);
    }

    removeEventListener(_type: string, listener: (event: MessageEvent) => void): void {
      this.handlers.delete(listener);
    }

    postMessage(data: unknown): void {
      for (const peer of bus.get(this.name) ?? []) {
        if (peer === this || peer.closed) continue;
        for (const handler of peer.handlers) {
          handler({ data } as MessageEvent);
        }
      }
    }

    close(): void {
      this.closed = true;
      bus.get(this.name)?.delete(this);
    }
  }

  const dualReceived: unknown[] = [];
  const legacyTabReceived: unknown[] = [];
  const canonicalTabReceived: unknown[] = [];

  const dual = openDualBroadcastChannel(
    "matrix:signal-spool-lifetime",
    "legacy:signal-spool-lifetime",
    (event) => dualReceived.push(event.data),
    FakeChannel as unknown as typeof BroadcastChannel,
  );
  if (!dual) throw new Error("expected dual broadcast channel");

  const legacyTab = new FakeChannel("legacy:signal-spool-lifetime");
  legacyTab.addEventListener("message", (event) => legacyTabReceived.push(event.data));
  const canonicalTab = new FakeChannel("matrix:signal-spool-lifetime");
  canonicalTab.addEventListener("message", (event) => canonicalTabReceived.push(event.data));

  // Dual tab broadcasts reach both legacy and canonical sibling tabs
  dual.postMessage("sign-out");
  assertEquals(legacyTabReceived, ["sign-out"]);
  assertEquals(canonicalTabReceived, ["sign-out"]);

  // Messages from either a legacy tab or a canonical tab reach the dual tab
  legacyTab.postMessage("legacy-ping");
  canonicalTab.postMessage("canonical-ping");
  assertEquals(dualReceived, ["legacy-ping", "canonical-ping"]);

  // Closing unregisters both channels cleanly
  dual.close();
  legacyTab.postMessage("after-close");
  canonicalTab.postMessage("after-close");
  assertEquals(dualReceived, ["legacy-ping", "canonical-ping"]);

  legacyTab.close();
  canonicalTab.close();
});
