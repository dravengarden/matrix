import { apiFetch, apiReadBody } from "./api/httpClient";
/** A Service/principal-owned browser dataset. No old unowned record is adopted
 * or resent implicitly. Database v2 fences v1 writers without deleting data.
 */
import type { ClientSnapshot, LocalPersistence } from "@cowboy/state-sync";
import {
  createIdbPersistenceOwner,
  type IdbOwnerOpts,
  IdbPersistenceError,
  type IdbPersistenceOwner,
  type ValuePersistence,
} from "@cowboy/state-sync-idb";
import { clearDualStorage, readDualStorage } from "./storageCompat";
import { productSyncPrincipal } from "./productSyncIdentity.ts";
import { productSessionSignal } from "./productSessionEnd.ts";
import { isUiTelemetryBusy, recoverUiSpool } from "./uiTelemetry";
import { emptySpool, type SpoolState } from "./uiSignalSpool";

export const DATASET_SCHEMA = "dravengarden.cowboy.product-sync-dataset/v1";

export interface SyncDataset {
  readonly schema: typeof DATASET_SCHEMA;
  readonly dataset_id: string;
  readonly user_id: string;
  readonly database_version: 2;
  readonly outbox_contract: "atomic-delta-v1";
}

export const PRODUCT_SYNC_SUBPROTOCOL = "cowboy-sync-v1";

export class ProductSyncDatasetChangedError extends Error {
  constructor() {
    super("Product dataset changed; reload before sending");
    this.name = "ProductSyncDatasetChangedError";
  }
}

function invalid(): never {
  throw new Error("Product dataset unavailable or changed; reload before sending");
}

export function decodeSyncDataset(value: unknown, user: string): SyncDataset {
  if (!value || typeof value !== "object" || Array.isArray(value)) invalid();
  const row = value as Record<string, unknown>;
  if (
    Object.keys(row).sort().join(",") !==
      "database_version,dataset_id,outbox_contract,schema,user_id" ||
    row.schema !== DATASET_SCHEMA ||
    typeof row.dataset_id !== "string" ||
    !/^dataset-[0-9a-f]{64}$/.test(row.dataset_id) ||
    !/^[A-Za-z0-9_-]{1,128}$/.test(user) ||
    row.user_id !== user ||
    row.database_version !== 2 ||
    row.outbox_contract !== "atomic-delta-v1"
  )
    invalid();
  return Object.freeze({
    schema: row.schema,
    dataset_id: row.dataset_id,
    user_id: user,
    database_version: 2,
    outbox_contract: row.outbox_contract,
  });
}

export async function discoverSyncDataset(user: string): Promise<SyncDataset> {
  const response = await apiFetch("/api/sync/dataset", {
    credentials: "same-origin",
    cache: "no-store",
    signal: AbortSignal.timeout(8000),
  });
  try {
    return await apiReadBody(response, async () => {
      const reader = response.body?.getReader();
      if (!reader) invalid();
      try {
        if (!response.ok || !response.headers.get("content-type")?.includes("application/json")) {
          invalid();
        }
        const bytes: number[] = [];
        for (;;) {
          const { done, value } = await reader.read();
          if (done) break;
          if (bytes.length + value.byteLength > 2048) invalid();
          bytes.push(...value);
        }
        return decodeSyncDataset(
          JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(new Uint8Array(bytes))),
          user,
        );
      } finally {
        await reader.cancel().catch(() => undefined);
        reader.releaseLock();
      }
    });
  } catch {
    return invalid();
  }
}

/** Remembers the dataset this device adopted for a user, so the local replica
 * and the outboxes open without a network round trip. A weak connection is
 * slow rather than failed: waiting on discovery kept every cached paint behind
 * an 8 s request (docs/offline-first-sync.md §Boot). The remembered identity
 * is still verified by `connection()`, which fences the owner and forgets the
 * record when the Service was replaced. */
export interface SyncDatasetCache {
  read(user: string): SyncDataset | undefined;
  write(dataset: SyncDataset): void;
  forget(user: string): void;
}

const DATASET_CACHE_PREFIX = "matrix:sync-dataset:";
const LEGACY_DATASET_CACHE_PREFIX = "cowboy:sync-dataset:";

export function localStorageDatasetCache(
  storage: () => Pick<Storage, "getItem" | "setItem" | "removeItem"> | undefined = () => {
    try {
      return globalThis.localStorage;
    } catch {
      return undefined;
    }
  },
): SyncDatasetCache {
  return {
    read(user): SyncDataset | undefined {
      try {
        const raw = readDualStorage(
          DATASET_CACHE_PREFIX + user,
          LEGACY_DATASET_CACHE_PREFIX + user,
          storage(),
        );
        return raw === null || raw === undefined
          ? undefined
          : decodeSyncDataset(JSON.parse(raw), user);
      } catch {
        return undefined;
      }
    },
    write(dataset): void {
      try {
        storage()?.setItem(DATASET_CACHE_PREFIX + dataset.user_id, JSON.stringify(dataset));
      } catch {
        // Quota or privacy mode: the next boot simply discovers again.
      }
    },
    forget(user): void {
      clearDualStorage(DATASET_CACHE_PREFIX + user, LEGACY_DATASET_CACHE_PREFIX + user, storage());
    },
  };
}

export type ProductSyncScope =
  | { readonly kind: "document"; readonly document: string; readonly state: "entry" }
  | {
      readonly kind: "service";
      readonly state: "title" | "order" | "folders" | "workspace-order";
    }
  | {
      readonly kind: "session";
      readonly session: string;
      readonly state: "queue" | "mobile-review";
    };

function suffix(scope: ProductSyncScope): string {
  if (scope.kind === "document") {
    if (scope.state !== "entry" || !/^[A-Za-z0-9_-]{1,128}$/.test(scope.document)) invalid();
    return `document:${scope.document}:entry`;
  }
  if (scope.kind === "service") {
    if (
      scope.state !== "title" &&
      scope.state !== "order" &&
      scope.state !== "folders" &&
      scope.state !== "workspace-order"
    )
      invalid();
    return `service:${scope.state}`;
  }
  if (
    scope.kind !== "session" ||
    typeof scope.session !== "string" ||
    !/^[A-Za-z0-9_-]{1,128}$/.test(scope.session) ||
    (scope.state !== "queue" && scope.state !== "mobile-review")
  )
    invalid();
  return `session:${scope.session}:${scope.state}`;
}

/** Closed scopes for server-derived paint caches (docs/offline-first-sync.md).
 * A cache is never an outbox: it holds the last value the Hub sent, so this
 * device can open before the socket answers. */
export type ProductCacheScope =
  | {
      readonly kind: "service";
      // `editor-plugins` is device-local installed editor plugins (code,
      // settings, data). It shares the dataset fence but survives sign-out.
      readonly state: "sessions" | "machines" | "drafts" | "tails" | "editor-plugins" | "signal-spool";
    }
  | {
      readonly kind: "session";
      readonly session: string;
      // `draft` holds the composer's staged attachments (bytes too large for
      // the localStorage text mirror); it is device-local, never server-derived,
      // but shares the dataset fence and the sign-out discard. `edits` holds the
      // attachments of the session's in-progress Queue/Draft row edits likewise.
      readonly state: "tail" | "older" | "delivery" | "draft" | "edits";
    };

const CACHE_SESSION_STATES = ["tail", "older", "delivery", "draft", "edits"] as const;

/** The name of `older` begins and ends like a tail, because a page from before
 * it knows only tails: its sign-out erases what ends in `:tail`, and after a
 * restore it drops what begins with `tail`. Its lists of tails skip the name. */
const cacheName = (state: (typeof CACHE_SESSION_STATES)[number]): string =>
  state === "older" ? "tail:older:tail" : state;

function cacheSuffix(scope: ProductCacheScope): string {
  if (scope.kind === "service") {
    if (
      scope.state !== "sessions" &&
      scope.state !== "machines" &&
      scope.state !== "drafts" &&
      scope.state !== "tails" &&
      scope.state !== "editor-plugins" &&
      scope.state !== "signal-spool"
    )
      invalid();
    return `service:${scope.state}`;
  }
  if (
    scope.kind !== "session" ||
    typeof scope.session !== "string" ||
    !/^[A-Za-z0-9_-]{1,128}$/.test(scope.session) ||
    !CACHE_SESSION_STATES.includes(scope.state)
  )
    invalid();
  return `session:${scope.session}:${cacheName(scope.state)}`;
}

export interface ProductCache<T> {
  load(): Promise<T | null>;
  save(value: T): Promise<void>;
  discard(): Promise<void>;
  /** Strict read-modify-write in one transaction (`null` deletes): a value
   * other tabs share is merged into, never overwritten from a stale or failed
   * read. */
  update(merge: (stored: T | null) => T | null): Promise<void>;
}

async function readQueueHasPending(
  owner: IdbPersistenceOwner,
  resolvePrefix: () => Promise<string>,
  assertCurrent: () => void,
  sessionId: string,
): Promise<boolean> {
  if (!/^[A-Za-z0-9_-]{1,128}$/.test(sessionId)) return false;
  try {
    const key = `${await resolvePrefix()}session:${sessionId}:queue`;
    assertCurrent();
    const snapshot = await owner.peek<{ pending?: unknown[] }>(key);
    assertCurrent();
    if (snapshot === null) return false;
    return !Array.isArray(snapshot.pending) || snapshot.pending.length > 0;
  } catch {
    return true;
  }
}

async function retireDeliveryWhenQueueSettled(
  owner: IdbPersistenceOwner,
  resolvePrefix: () => Promise<string>,
  assertCurrent: () => void,
  sessionId: string,
): Promise<boolean> {
  if (!/^[A-Za-z0-9_-]{1,128}$/.test(sessionId)) return false;
  try {
    const base = `${await resolvePrefix()}session:${sessionId}:`;
    assertCurrent();
    const discarded = await owner.discardIf<{ pending?: unknown[] }>(
      `${base}delivery`,
      `${base}queue`,
      (snapshot) =>
        snapshot === null || (Array.isArray(snapshot.pending) && snapshot.pending.length === 0),
    );
    assertCurrent();
    return discarded;
  } catch {
    return false;
  }
}

async function listScopedIds(
  owner: IdbPersistenceOwner,
  resolvePrefix: () => Promise<string>,
  assertAdmission: () => void,
  kind: string,
  suffixText: string,
  limit?: number,
): Promise<string[]> {
  const start = `${await resolvePrefix()}${kind}:`;
  assertAdmission();
  const keys = await owner.listKeys({ strict: true, prefix: start });
  assertAdmission();
  return scopedIds(keys, start, suffixText, limit);
}

function scopedIds(keys: string[], start: string, suffixText: string, limit?: number): string[] {
  const matched = keys
    .filter((key) => key.startsWith(start) && key.endsWith(suffixText))
    .map((key) => key.slice(start.length, -suffixText.length))
    .filter((id) => /^[A-Za-z0-9_-]{1,128}$/.test(id));
  if (limit !== undefined && matched.length > limit) {
    throw new IdbPersistenceError("key_limit_exceeded");
  }
  return matched;
}

/** A discovery read never adopts the outbox baseline: the selected clients
 * still perform their own fenced hydrate before any durable write. Unknown
 * shapes and failed reads are conservatively restored. */
async function queueRecoverySessions(
  owner: IdbPersistenceOwner,
  resolvePrefix: () => Promise<string>,
  assertCurrent: () => void,
  recoveryOnly: boolean,
): Promise<string[]> {
  // Give first paint and the opened tail a turn before discovery. Keep
  // recovery moving under continuous input, with only one read at a time.
  if (recoveryOnly) await new Promise<void>(resolve => setTimeout(resolve, 0));
  const start = await resolvePrefix();
  const sessionPrefix = `${start}session:`;
  assertCurrent();
  const keys = await owner.listKeys({ strict: true, prefix: sessionPrefix });
  assertCurrent();
  const sessions = scopedIds(keys, sessionPrefix, ":queue", 4096);
  if (!recoveryOnly) return sessions;
  const delivery = scopedIds(keys, sessionPrefix, ":delivery");
  const held = new Set(delivery);
  const candidates = [...new Set([...sessions, ...delivery])];
  const selected: string[] = [];
  for (let i = 0; i < candidates.length;) {
    const busy = isUiTelemetryBusy();
    const batch = candidates.slice(i, i + (busy ? 1 : 4));
    i += batch.length;
    assertCurrent();
    const needed = await Promise.all(batch.map(async (id) => {
      try {
        const key = `${start}session:${id}:`;
        const snapshot = await owner.peek<ClientSnapshot<{
          queue: unknown[]; drafts: unknown[]; inFlight: unknown[]; editing?: unknown;
        }>>(`${key}queue`);
        if (snapshot !== null) {
          const value = snapshot.base?.value;
          if (!Array.isArray(snapshot.pending) || snapshot.pending.length ||
            !value || [value.queue, value.drafts, value.inFlight === undefined ? [] : value.inFlight].some(
              rows => !Array.isArray(rows) || rows.length > 0,
            ) || value.editing != null) return true;
        }
        if (!held.has(id)) return false;
        const record = await owner.peek<{ held: unknown[] }>(`${key}delivery`);
        return record !== null && (!Array.isArray(record.held) || record.held.length > 0);
      } catch {
        return true;
      }
    }));
    assertCurrent();
    selected.push(...batch.filter((_, index) => needed[index]));
    if (i < candidates.length) await new Promise<void>(resolve => setTimeout(resolve, busy ? 50 : 0));
  }
  return selected;
}

async function discardDocumentOutbox<T>(
  owner: IdbPersistenceOwner,
  borrowed: Set<string>,
  resolvePrefix: () => Promise<string>,
  assertCurrent: () => void,
  id: string,
  shouldDiscard?: (stored: ClientSnapshot<T> | null) => boolean,
): Promise<boolean> {
  const start = await resolvePrefix();
  assertCurrent();
  const localKey = `document:${id}:entry`;
  if (shouldDiscard) {
    const retired = await owner.retireOutboxIf<ClientSnapshot<T>>(`${start}${localKey}`, shouldDiscard);
    if (retired) borrowed.delete(localKey);
    return retired;
  }
  borrowed.delete(localKey);
  await owner.retireOutbox(`${start}${localKey}`);
  return true;
}

function ownedPaintCache(key:string,start:string):boolean {
  return key.startsWith(start) && (
    ["sessions","machines","drafts","tails"].some(state=>key===`${start}service:${state}`) ||
    CACHE_SESSION_STATES.some(state=>key.startsWith(`${start}session:`) && key.endsWith(`:${cacheName(state)}`))
  );
}

async function discardOwnedPaintCaches(owner: IdbPersistenceOwner, resolvePrefix: () => Promise<string>, assertCurrent: () => void): Promise<void> {
  const start = await resolvePrefix();
  assertCurrent();
  const keys = await owner.listKeys({ strict: true, prefix: start });
  assertCurrent();
  const owned = keys.filter(key => ownedPaintCache(key, start));
  const outcomes = await Promise.allSettled(owned.map(key => owner.discard(key)));
  const failed = outcomes.find(outcome => outcome.status === "rejected");
  if (failed?.status === "rejected") throw failed.reason;
}

/** The signal spool has its own shared page epoch, not a paint-cache
 * deletion. A late sign-out may clear only its adopted epoch; another
 * already authenticated tab's newer generation survives. No discovery
 * or new dataset admission during the root's cleanup barrier. */
async function sealOwnedSignalSpool(owner: IdbPersistenceOwner, start: string | undefined, assertCurrent: () => void, epoch: string | undefined, replacement: string | undefined): Promise<void> {
  if (!start || !epoch) return;
  assertCurrent();
  const record = owner.persistence<SpoolState>(`${start}service:signal-spool`, { strictReads: true, strictWrites: true });
  await record.update(stored => {
    if (stored?.epoch && stored.epoch !== epoch) return stored;
    return replacement ? { ...emptySpool(), epoch: replacement } : null;
  });
  assertCurrent();
}

function serializeLegacy(key: string, value: unknown): string {
  // Bounded JSON-only export, NEVER import/resend. Stored data may be
  // malformed, cyclic, oversized or belong to a previous account.
  let budget = 8 * 1024 * 1024;
  let nodes = 100_000;
  const visit = (item: unknown, depth: number): void => {
    if (--nodes < 0 || depth > 64 || budget < 0) invalid();
    if (typeof item === "string") {
      budget -= item.length * 6 + 2;
      return;
    }
    if (
      item === null ||
      typeof item === "boolean" ||
      (typeof item === "number" && Number.isFinite(item))
    ) {
      budget -= 32;
      return;
    }
    if (Array.isArray(item)) {
      for (const child of item) visit(child, depth + 1);
      return;
    }
    if (item && typeof item === "object" && Object.getPrototypeOf(item) === Object.prototype) {
      for (const [name, child] of Object.entries(item)) {
        budget -= name.length * 6 + 4;
        visit(child, depth + 1);
      }
      return;
    }
    invalid();
  };
  visit(value, 0);
  if (budget < 0) invalid();
  const serialized = JSON.stringify({
    schema: "dravengarden.cowboy.unowned-outbox-export/v1",
    replay_authorized: false,
    key,
    value,
  });
  if (new TextEncoder().encode(serialized).byteLength > 8 * 1024 * 1024) {
    invalid();
  }
  return serialized;
}

export function createProductSyncDatabase(
  currentPrincipal: () => string | undefined,
  discover = discoverSyncDataset,
  opts: Pick<IdbOwnerOpts, "factory" | "dbName" | "openTimeoutMs"> & {
    readonly context?: AbortSignal;
    readonly datasetCache?: SyncDatasetCache;
    readonly onAdopt?: () => void;
  } = {},
) {
  const { context, datasetCache, onAdopt, ...storageOptions } = opts;
  const owner: IdbPersistenceOwner = createIdbPersistenceOwner({
    ...storageOptions,
    schemaVersion: 2,
    connectionLifetime: "idle",
  });
  let dataset: SyncDataset | undefined;
  let loading: Promise<SyncDataset> | undefined;
  let closed = false;
  let changed = false;
  const lifetime = new AbortController();
  const endAdmission = () => {
    context?.removeEventListener("abort", endAdmission);
    owner.releaseConnection();
    lifetime.abort();
  };
  const seal = () => {
    closed = true;
    endAdmission();
  };
  if (context?.aborted) endAdmission();
  else context?.addEventListener("abort", endAdmission, { once: true });
  const borrowed = new Set<string>();
  const assertCurrent = (): void => {
    if (changed) throw new ProductSyncDatasetChangedError();
    if (closed || (dataset && currentPrincipal() !== dataset.user_id)) {
      seal(); // an observed principal change cannot ABA-revive this owner
      invalid();
    }
  };
  const assertAdmission = (): void => {
    assertCurrent();
    if (lifetime.signal.aborted) invalid();
  };
  const ready = (): Promise<SyncDataset> => {
    assertAdmission();
    if (dataset) return Promise.resolve(dataset);
    if (loading) return loading;
    const principal = currentPrincipal();
    if (!principal) {
      return Promise.reject(new Error("Product dataset requires an authenticated principal"));
    }
    // The identity this device adopted last time opens local data at once.
    // `connection()` still verifies it against the Service before any socket
    // admission and fences this owner if the dataset was replaced.
    const remembered = datasetCache?.read(principal);
    if (remembered) {
      dataset = remembered;
      onAdopt?.();
      return Promise.resolve(dataset);
    }
    // Only discovery before ownership may be retried. Never change an adopted
    // dataset to follow a new cookie, Service, user or schema version.
    loading = discover(principal)
      .then((value) => {
        assertAdmission();
        if (currentPrincipal() !== principal) {
          seal();
          invalid();
        }
        dataset = decodeSyncDataset(value, principal);
        datasetCache?.write(dataset);
        onAdopt?.();
        return dataset;
      })
      .finally(() => {
        loading = undefined;
      });
    return loading;
  };
  const prefix = (identity: SyncDataset): string => `cowboy:dataset:${identity.dataset_id}:`;
  return {
    /** Invalidation only, not a serialized grant or permission to open buffers.
     * Borrowers must await ready() before acquiring the bound Service context.
     */
    get signal(): AbortSignal {
      return lifetime.signal;
    },
    /** The permanent product-root shutdown fences remote consumers and new
     * borrowers before draining existing local writers, then calls dispose().
     */
    stopAdmission: endAdmission,
    ready,
    // Diagnostic borrowers never initiate their own product HTTP discovery.
    adoptedDataset: () => { assertAdmission(); return dataset; },
    rememberedDatasetId: (): string | undefined => {
      const principal = currentPrincipal();
      return dataset?.dataset_id ?? (principal ? datasetCache?.read(principal)?.dataset_id : undefined);
    },
    async connection(): Promise<SyncDataset> {
      const identity = await ready();
      assertAdmission();
      // A new Controller at the same origin is not the original Service. A
      // reconnect may verify the adopted dataset but may never replace it.
      const fresh = decodeSyncDataset(await discover(identity.user_id), identity.user_id);
      assertAdmission();
      if (fresh.dataset_id !== identity.dataset_id) {
        // The reload that follows must discover the replacement, not adopt
        // the remembered identity again.
        datasetCache?.forget(identity.user_id);
        changed = true;
        seal();
        throw new ProductSyncDatasetChangedError();
      }
      datasetCache?.write(identity);
      return identity;
    },
    outbox<T>(scope: ProductSyncScope): LocalPersistence<ClientSnapshot<T>> {
      assertAdmission();
      const localKey = suffix(scope);
      if (borrowed.has(localKey)) {
        throw new IdbPersistenceError("record_mode_conflict");
      }
      borrowed.add(localKey);
      let local: LocalPersistence<ClientSnapshot<T>> | undefined;
      const acquire = async (): Promise<LocalPersistence<ClientSnapshot<T>>> => {
        // Already-borrowed local writers may drain their original dataset
        // after authority ends. Do not rediscover or acquire a new namespace.
        const identity = dataset ?? (await ready());
        assertCurrent();
        local ??= owner.outbox<T>(`${prefix(identity)}${localKey}`);
        return local;
      };
      return {
        load: async () => {
          const record = await acquire();
          const value = await record.load();
          assertCurrent();
          return value;
        },
        acceptLoadedSnapshot: (value) => {
          assertCurrent();
          if (!local?.acceptLoadedSnapshot) {
            throw new IdbPersistenceError("outbox_loading");
          }
          local.acceptLoadedSnapshot(value);
        },
        save: async (value) => {
          assertCurrent();
          if (!local) throw new IdbPersistenceError("outbox_loading");
          await local.save(value);
          assertCurrent();
        },
      };
    },
    draftDocumentIds: (): Promise<string[]> =>
      listScopedIds(owner, async () => prefix(await ready()), assertAdmission, "document", ":entry", 20000),
    peekDocument: async <T>(id: string): Promise<ClientSnapshot<T> | null> => {
      const identity = dataset ?? (await ready()); assertCurrent();
      const value = await owner.peek<ClientSnapshot<T>>(`${prefix(identity)}document:${id}:entry`); assertCurrent(); return value;
    },
    discardDocument: async (id: string): Promise<void> => {
      await discardDocumentOutbox(owner, borrowed, async () => prefix(dataset ?? (await ready())), assertCurrent, id);
    },
    discardDocumentIf: <T>(id: string, shouldDiscard: (stored: ClientSnapshot<T> | null) => boolean): Promise<boolean> =>
      discardDocumentOutbox(owner, borrowed, async () => prefix(dataset ?? (await ready())), assertCurrent, id, shouldDiscard),
    queueSessions: (recoveryOnly = false): Promise<string[]> =>
      queueRecoverySessions(owner, async () => prefix(await ready()), assertAdmission, recoveryOnly),
    queueHasPending: (sessionId: string): Promise<boolean> =>
      readQueueHasPending(owner, async () => prefix(dataset ?? (await ready())), assertCurrent, sessionId),
    retireDeliveryIfSettled: (sessionId: string): Promise<boolean> =>
      retireDeliveryWhenQueueSettled(owner, async () => prefix(dataset ?? (await ready())), assertCurrent, sessionId),
    /** Borrow one paint cache. Like an outbox, an already-borrowed cache may
     * finish its original dataset's writes after admission ends; it never
     * rediscovers or adopts a new dataset. */
    /** `strict`: failed reads and writes reject instead of reading as absent
     * or passing silently, for a record whose absence the caller acts on. */
    cache<T>(scope: ProductCacheScope, opts: { strict?: boolean } = {}): ProductCache<T> {
      assertAdmission();
      const localKey = cacheSuffix(scope);
      let local: ValuePersistence<T> | undefined;
      let key: string | undefined;
      const acquire = async (): Promise<ValuePersistence<T>> => {
        const identity = dataset ?? (await ready());
        assertCurrent();
        key ??= `${prefix(identity)}${localKey}`;
        local ??= owner.persistence<T>(
          key,
          opts.strict === true ? { strictReads: true, strictWrites: true } : {},
        );
        return local;
      };
      return {
        load: async () => {
          const record = await acquire();
          const value = await record.load();
          assertCurrent();
          return value;
        },
        save: async (value) => {
          const record = await acquire();
          await record.save(value);
          assertCurrent();
        },
        discard: async () => {
          await acquire();
          assertCurrent();
          await owner.discard(key!);
        },
        update: async (merge) => {
          const record = await acquire();
          assertCurrent();
          await record.update(merge);
          assertCurrent();
        },
      };
    },
    /** Session ids that own a cache of `state` in this dataset. */
    cacheSessions: (state: (typeof CACHE_SESSION_STATES)[number]): Promise<string[]> =>
      listScopedIds(owner, async () => prefix(dataset ?? (await ready())), assertCurrent, "session", `:${cacheName(state)}`),
    /** Delete every paint cache of this dataset. Outboxes are untouched: a
     * sign-out ends what this device shows, not what it still owes. */
    discardCaches: () => discardOwnedPaintCaches(owner, async () => prefix(dataset ?? (await ready())), assertCurrent),
    sealSignalSpool: (epoch: string | undefined, replacement: string | undefined) =>
      sealOwnedSignalSpool(owner, dataset ? prefix(dataset) : undefined, assertCurrent, epoch, replacement),
    async legacyRecords(): Promise<string[]> {
      await ready();
      assertAdmission();
      const keys = await owner.listKeys({ strict: true, prefix: "cowboy:sync:", limit: 4096 });
      assertAdmission();
      return keys.filter((key) => key.startsWith("cowboy:sync:"));
    },
    async exportLegacy(key: string): Promise<string> {
      await ready();
      assertAdmission();
      if (!key.startsWith("cowboy:sync:") || key.length > 4096) invalid();
      const value = await owner.persistence<unknown>(key).load();
      assertAdmission();
      if (value === null) invalid();
      return serializeLegacy(key, value);
    },
    /** Discard one retained record on this device. Deliberately reachable only
     * from an explicit reader action: v2 fences v1 writers without deleting
     * their data, so nothing here may run as a migration, a cleanup or a
     * side effect of adoption. The key must be a retained one — an owned
     * dataset record is never a candidate. */
    async discardLegacy(key: string): Promise<void> {
      await ready();
      assertAdmission();
      if (!key.startsWith("cowboy:sync:") || key.length > 4096) invalid();
      await owner.discard(key);
      assertAdmission();
    },
    dispose(): Promise<void> {
      seal();
      return owner.dispose();
    },
    get lifecycle() {
      return owner.lifecycle;
    },
  };
}

// The product root owns this shared data source; consumers borrow handles.
// Construction performs no fetch, database open or login/transport effect.
export const productSyncDatabase = createProductSyncDatabase(
  productSyncPrincipal,
  discoverSyncDataset,
  { context: productSessionSignal(), datasetCache: localStorageDatasetCache(), onAdopt: recoverUiSpool },
);

const meta = import.meta;
if (import.meta.env?.NODE_ENV === "test" && "require" in meta && typeof meta.require === "function") {
  const { test } = meta.require("bun:test");
  const { assertEquals } = meta.require("../../tools/test-assert.ts");
  test("[ci-count] consecutive product transactions reuse one native connection", async () => {
    const { FakeIndexedDb } = await import("./idbPersistence.fixture");
    const factory = new FakeIndexedDb();
    const db = createProductSyncDatabase(() => "owner", async () => ({
      schema: DATASET_SCHEMA,
      dataset_id: "dataset-" + "a".repeat(64), user_id: "owner",
      database_version: 2, outbox_contract: "atomic-delta-v1",
    }), { factory });
    try {
      const cache = db.cache<number>({ kind: "service", state: "sessions" }, { strict: true });
      await cache.save(1);
      assertEquals(await cache.load(), 1);
      assertEquals(factory.requests.length, 1);
      factory.databases[0]!.dispatchEvent(new Event("versionchange"));
      assertEquals(factory.databases[0]!.closeCalls, 1);
      assertEquals(await cache.load(), 1);
      assertEquals(factory.requests.length, 2);
    } finally {
      await db.dispose();
    }
    assertEquals(factory.databases[1]!.closeCalls, 1);
  });
}
