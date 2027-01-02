// The local replica: last known server-derived state, persisted per dataset so
// the app can open, read and compose before the Hub answers
// (docs/offline-first-sync.md §Architecture 1). Every value here is a paint
// cache. The Hub's next broadcast replaces it; nothing in it is an obligation
// and nothing in it is ever sent.
import { isUiTelemetryBusy } from "./uiTelemetry";
import { lastContextClearSeq } from "./canonicalTimeline.ts";
import { projectConfigOptions } from "./configOptionProjection";
import { decodeKnownRows, type KnownRows } from "./lastKnownRows";
import { changeKept, decodeKept, type KeptChange, type KeptSessions, surplus } from "./replicaBudget.ts";
import { joinOlder, OLDER_MAX_BYTES, type ReplicaOlder } from "./replicaOlder.ts";
import { eventsBytes, REPLICA_TAIL_MAX_BYTES } from "./replicaTail.ts";
import { splitsMessage } from "./streamFold.ts";
import type { NativeDeliveryReceipt } from "./nativeDeliveryState";
import type {
  ConfigOption,
  Envelope,
  MachineSummary,
  SessionMeta,
} from "./protocol.ts";
import type {
  ProductCache,
  ProductCacheScope,
} from "./productSyncDatabase.ts";

export interface ReplicaSessions {
  readonly receivedAt: number;
  readonly sessions: readonly SessionMeta[];
  /** What these rows show beside their own fields. */
  readonly known?: KnownRows;
}

export interface ReplicaMachines {
  readonly receivedAt: number;
  readonly revision: number;
  readonly machines: readonly MachineSummary[];
}

export interface ReplicaTail {
  readonly receivedAt: number;
  readonly lastSeq: number;
  readonly reachedStart: boolean;
  readonly events: readonly Envelope[];
  readonly configOptions?: readonly ConfigOption[];
  /** Everything of the service up to here is in it. Kept in the index. */
  readonly through?: number;
}

export interface ReplicaDelivery {
  /** Mutation ids the user left unsent after a timeout. Never auto-resent. */
  readonly held: readonly string[];
  readonly nativeReceipts?: Readonly<Record<string, NativeDeliveryReceipt>>;
}

export interface ReplicaDatabase {
  cache<T>(scope: ProductCacheScope): ProductCache<T>;
  cacheSessions(state: "tail" | "older" | "delivery"): Promise<string[]>;
  discardCaches(): Promise<void>;
}

/** Trailing quiet window before a scheduled write lands. */
export const REPLICA_WRITE_DEBOUNCE_MS = 400;
/** Upper bound on how long a continuously changing value can defer its write. */
export const REPLICA_WRITE_MAX_WAIT_MS = 4_000;
export const SESSIONS_REPLICA_WRITE_DEBOUNCE_MS = 2_500;
export const SESSIONS_REPLICA_WRITE_MAX_WAIT_MS = 10_000;

const SESSION_ID = /^[A-Za-z0-9_-]{1,128}$/;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function finite(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

export function decodeReplicaSessions(value: unknown): ReplicaSessions | null {
  if (!isRecord(value) || !finite(value.receivedAt) || !Array.isArray(value.sessions)) {
    return null;
  }
  const sessions: SessionMeta[] = [];
  for (const row of value.sessions) {
    if (
      !isRecord(row) || typeof row.id !== "string" || !SESSION_ID.test(row.id) ||
      typeof row.provider !== "string" || typeof row.cwd !== "string" ||
      typeof row.title !== "string" || typeof row.status !== "string"
    ) return null;
    sessions.push(row as unknown as SessionMeta);
  }
  const known = decodeKnownRows(value.known);
  return { receivedAt: value.receivedAt, sessions, ...(known ? { known } : {}) };
}

export function decodeReplicaMachines(value: unknown): ReplicaMachines | null {
  if (
    !isRecord(value) || !finite(value.receivedAt) || !finite(value.revision) ||
    !Array.isArray(value.machines)
  ) return null;
  const machines: MachineSummary[] = [];
  for (const row of value.machines) {
    if (
      !isRecord(row) || typeof row.id !== "string" || row.id.length === 0 ||
      typeof row.display_name !== "string" || !Array.isArray(row.workspaces) ||
      !Array.isArray(row.components) || !isRecord(row.capacity)
    ) return null;
    machines.push(row as unknown as MachineSummary);
  }
  return { receivedAt: value.receivedAt, revision: value.revision, machines };
}

function decodeRun(value: unknown): Envelope[] | null {
  if (!Array.isArray(value)) return null;
  const events: Envelope[] = [];
  let previous = Number.NEGATIVE_INFINITY;
  for (const row of value) {
    if (
      !isRecord(row) || typeof row.session_id !== "string" ||
      !finite(row.seq) || row.seq <= previous || typeof row.kind !== "string"
    ) return null;
    previous = row.seq;
    events.push(row as unknown as Envelope);
  }
  return splitsMessage(events) ? null : events;
}

export function decodeReplicaOlder(value: unknown): ReplicaOlder | null {
  if (!isRecord(value) || typeof value.reachedStart !== "boolean" || (value.before !== null && !finite(value.before))) return null;
  const events = decodeRun(value.events);
  return events === null ? null : { events, before: value.before, reachedStart: value.reachedStart };
}

export function decodeReplicaTail(value: unknown): ReplicaTail | null {
  if (
    !isRecord(value) || !finite(value.receivedAt) || !finite(value.lastSeq) ||
    typeof value.reachedStart !== "boolean"
  ) return null;
  const events = decodeRun(value.events);
  if (events === null) return null;
  const configOptions = Array.isArray(value.configOptions)
    ? projectConfigOptions(value.configOptions)
    : undefined;
  return {
    receivedAt: value.receivedAt,
    lastSeq: value.lastSeq,
    reachedStart: value.reachedStart,
    events,
    ...(configOptions !== undefined ? { configOptions } : {}),
  };
}

export function decodeReplicaDelivery(value: unknown): ReplicaDelivery | null {
  if (!isRecord(value) || !Array.isArray(value.held)) return null;
  if (!value.held.every((id) => typeof id === "string" && id.length > 0 && id.length <= 256)) {
    return null;
  }
  const held = value.held as string[];
  // Legacy records lack receipt facts. A malformed optional fact must
  // neither lose the held message nor authorize another native request.
  const receipts = isRecord(value.nativeReceipts)
    ? Object.fromEntries(held.flatMap((id) => {
      const outcome = (value.nativeReceipts as Record<string, unknown>)[id];
      return outcome === "not_delivered" || outcome === "unknown" ? [[id, outcome]] : [];
    })) as Record<string, NativeDeliveryReceipt>
    : {};
  return { held, ...(Object.keys(receipts).length ? { nativeReceipts: receipts } : {}) };
}

interface ReplicaWriter<T> {
  /** Register the newest producer. The value is read when the write lands, so
   * a burst of changes costs one serialization. */
  schedule(produce: () => T | null, opts?: { readonly immediate?: boolean }): void;
  flush(): Promise<void>;
  cancel(): Promise<void>;
}

function createWriter<T>(
  cache: ProductCache<T>,
  timing: { readonly debounceMs: number; readonly maxWaitMs: number },
  active: () => boolean,
  onError: (error: unknown) => void,
  mergeStored?: (stored: T | null, next: T) => T,
  written?: (value: T) => void,
): ReplicaWriter<T> {
  let producer: (() => T | null) | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let firstScheduledAt: number | undefined;
  let tail: Promise<void> = Promise.resolve();
  const clear = (): void => {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
    firstScheduledAt = undefined;
  };
  const land = (): Promise<void> => {
    clear();
    const produce = producer;
    producer = undefined;
    if (produce === undefined || !active()) return tail;
    let value: T | null;
    try {
      value = produce();
    } catch (error) {
      onError(error);
      return tail;
    }
    if (value === null) return tail;
    const next = value;
    tail = tail
      .then(() => {
        if (!active()) return undefined;
        let value: T = next;
        const saving = mergeStored !== undefined && typeof cache.update === "function"
          ? cache.update((stored) => { value = mergeStored(stored, next); return value; })
          : cache.save(next);
        return written === undefined ? saving : saving.then(() => written(value));
      })
      .catch(onError);
    return tail;
  };
  const landWhenQuiet = (): void => {
    if (active() && isUiTelemetryBusy()) {
      timer = setTimeout(landWhenQuiet, 500);
      return;
    }
    land().catch(onError);
  };
  return {
    schedule: (produce, opts = {}): void => {
      if (!active()) return;
      producer = produce;
      if (opts.immediate === true) {
        void land();
        return;
      }
      const now = Date.now();
      firstScheduledAt ??= now;
      if (timer !== undefined) clearTimeout(timer);
      const remaining = Math.max(0, firstScheduledAt + timing.maxWaitMs - now);
      timer = setTimeout(landWhenQuiet, isUiTelemetryBusy() ? 500 : Math.min(timing.debounceMs, remaining));
    },
    flush: (): Promise<void> => producer === undefined ? tail : land(),
    cancel: (): Promise<void> => {
      clear();
      producer = undefined;
      return tail.catch(() => undefined);
    },
  };
}

export interface SessionReplica {
  loadTail(): Promise<ReplicaTail | null>;
  /** What was read before the tail, when this device has any of it. */
  loadOlder(): Promise<ReplicaOlder | null>;
  scheduleOlder(produce: () => ReplicaOlder | null): void;
  discardOlder(): Promise<void>;
  scheduleTail(produce: () => ReplicaTail | null, opts?: { readonly immediate?: boolean }): void;
  loadDelivery(): Promise<ReplicaDelivery | null>;
  saveDelivery(delivery: ReplicaDelivery): Promise<void>;
  discardTail(): Promise<void>;
  discardDelivery(): Promise<void>;
  retireDelivery(retire: () => Promise<unknown>): Promise<void>;
  discard(): Promise<void>;
}

export interface Replica {
  loadSessions(): Promise<ReplicaSessions | null>;
  /** `known` is read when the write lands. */
  recordSessions(
    sessions: readonly SessionMeta[],
    known?: (sessions: readonly SessionMeta[]) => KnownRows | undefined,
  ): void;
  /** Write the list of the last `recordSessions` again with its present facts. */
  recordKnownRows(): void;
  loadMachines(): Promise<ReplicaMachines | null>;
  recordMachines(revision: number, machines: readonly MachineSummary[]): void;
  session(sessionId: string): SessionReplica;
  /** Opened just now: it is the last one to make room. */
  used(sessionId: string): void;
  /** What the index says of a session on this device. */
  kept(sessionId: string): KeptSessions[string] | undefined;
  /** Sessions with a cached transcript tail; empty when the store is unreadable. */
  listTailSessions(): Promise<string[]>;
  /** Drop caches for sessions the Hub no longer lists. Throttled by callers. */
  retainSessions(
    valid: ReadonlySet<string>,
    opts?: {
      readonly keepDelivery?: (sessionId: string) => boolean | Promise<boolean>;
      readonly retireDelivery?: (sessionId: string) => Promise<unknown>;
    },
  ): Promise<void>;
  flush(): Promise<void>;
  /** Stop scheduling writes. Pending producers are dropped. */
  seal(): void;
  /** Explicit sign-out: forget everything this device painted. */
  discardAll(): Promise<void>;
}

function mergeTailAcrossClear(stored: ReplicaTail | null, next: ReplicaTail): ReplicaTail {
  const existing = stored === null ? null : decodeReplicaTail(stored);
  const storedClear = existing === null ? null : lastContextClearSeq(existing.events);
  if (storedClear !== null && next.lastSeq < storedClear) return existing!;
  return next;
}

function createSessionReplica(
  db: ReplicaDatabase,
  sessionId: string,
  timing: { readonly debounceMs: number; readonly maxWaitMs: number },
  active: () => boolean,
  onError: (error: unknown) => void,
  onDiscard: () => void,
  keep: (change: KeptChange) => void,
): { replica: SessionReplica; writer: ReplicaWriter<ReplicaTail>; older: ReplicaWriter<ReplicaOlder> } {
  const tailCache = db.cache<unknown>({ kind: "session", session: sessionId, state: "tail" });
  const deliveryCache = db.cache<unknown>({ kind: "session", session: sessionId, state: "delivery" });
  const olderCache = db.cache<unknown>({ kind: "session", session: sessionId, state: "older" });
  const older = createWriter<ReplicaOlder>(
    olderCache as ProductCache<ReplicaOlder>,
    timing,
    active,
    onError,
    (stored, next) => joinOlder(decodeReplicaOlder(stored), next),
    (written) => keep({ older: eventsBytes(written.events) }),
  );
  const writer = createWriter<ReplicaTail>(
    tailCache as ProductCache<ReplicaTail>,
    timing,
    active,
    onError,
    mergeTailAcrossClear,
    ({ events, receivedAt, through }) =>
      keep({ at: receivedAt, tail: eventsBytes(events), ...(through === undefined ? {} : { through }) }),
  );
  const discardOlder = async (): Promise<void> => {
    await older.cancel();
    keep({ older: 0 });
    try {
      await olderCache.discard();
    } catch (error) {
      onError(error);
    }
  };
  let deliveryWrite: Promise<void> = Promise.resolve();
  const decode = async <T>(
    cache: ProductCache<unknown>,
    decoder: (value: unknown) => T | null,
  ): Promise<T | null> => {
    try {
      const value = await cache.load();
      return value === null ? null : decoder(value);
    } catch {
      return null;
    }
  };
  const replica: SessionReplica = {
    loadTail: () => decode(tailCache, decodeReplicaTail),
    loadOlder: () => decode(olderCache, decodeReplicaOlder),
    scheduleOlder: (produce) => older.schedule(produce),
    discardOlder,
    scheduleTail: (produce, scheduleOpts) => writer.schedule(produce, scheduleOpts),
    loadDelivery: () => decode(deliveryCache, decodeReplicaDelivery),
    saveDelivery: (delivery) => {
      if (!active()) return Promise.resolve();
      const next = deliveryWrite
        .catch(() => undefined)
        .then(async () => {
          if (!active()) return;
          try {
            await (deliveryCache as ProductCache<ReplicaDelivery>).save(delivery);
          } catch (error) {
            onError(error);
          }
        });
      deliveryWrite = next;
      return next;
    },
    discardTail: async () => {
      await Promise.all([writer.cancel(), discardOlder()]);
      keep(null);
      try {
        await tailCache.discard();
      } catch (error) {
        onError(error);
      }
    },
    discardDelivery: async () => {
      const next = deliveryWrite
        .catch(() => undefined)
        .then(async () => {
          try {
            await deliveryCache.discard();
          } catch (error) {
            onError(error);
          }
        });
      deliveryWrite = next;
      await next;
    },
    retireDelivery: async (retire) => {
      const next = deliveryWrite
        .catch(() => undefined)
        .then(async () => {
          try {
            await retire();
          } catch (error) {
            onError(error);
          }
        });
      deliveryWrite = next;
      await next;
    },
    discard: async () => {
      onDiscard();
      // Order deletion strictly after any in-flight tail or delivery write
      // so an active save cannot land after the session was removed.
      await Promise.allSettled([writer.cancel(), discardOlder(), deliveryWrite]);
      keep(null);
      const outcomes = await Promise.allSettled([tailCache.discard(), deliveryCache.discard()]);
      for (const outcome of outcomes) {
        if (outcome.status === "rejected") onError(outcome.reason);
      }
    },
  };
  return { replica, writer, older };
}

/** The one small record of what each session takes. It decides what goes. */
function createKeptIndex(
  db: ReplicaDatabase,
  debounceMs: number,
  active: () => boolean,
  report: (error: unknown) => void = () => undefined,
  discard: (victims: ReturnType<typeof surplus>) => Promise<void>,
) {
  const cache = db.cache<unknown>({ kind: "service", state: "tails" });
  let kept: KeptSessions = {};
  let changes = new Map<string, KeptChange>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let writing: Promise<void> = Promise.resolve();
  let relieved = false;
  const write = (): Promise<void> => {
    clearTimeout(timer);
    timer = undefined;
    writing = writing.then(async () => {
      if (!active() || changes.size === 0) return;
      const batch = changes;
      changes = new Map();
      await cache.update((stored) => { kept = changeKept(decodeKept(stored), batch); return kept; });
      const victims = surplus(kept);
      if (victims.whole.length + victims.older.length > 0) await discard(victims);
    }).catch(report);
    return writing;
  };
  const change = (id: string, next: KeptChange): void => {
    if (!active() || (kept[id] === undefined && next?.tail === undefined)) return;
    const before = changes.get(id);
    changes.set(id, next === null || before == null ? next : { ...before, ...next });
    kept = changeKept(kept, new Map([[id, next]]));
    timer ??= setTimeout(() => void write(), debounceMs);
  };
  return {
    change,
    read: (id: string) => kept[id],
    flush: write,
    /** Copies without a row are of an earlier release, or of a page that ended
     * before it wrote the row. They count in full and go first. */
    load: async (ids: readonly string[], olders: readonly string[]): Promise<void> => {
      kept = { ...decodeKept(await cache.load().catch(() => null)), ...kept };
      const here = new Set(ids);
      for (const id of ids) if (kept[id] === undefined) change(id, { tail: REPLICA_TAIL_MAX_BYTES });
      for (const id of olders) if (kept[id]?.older === 0) change(id, { older: OLDER_MAX_BYTES });
      for (const id of Object.keys(kept)) if (!here.has(id) && !changes.has(id)) change(id, null);
    },
    /** A full device gives up half of its copies, once for one page. */
    onError: (error: unknown): void => {
      report(error);
      const full = isRecord(error) && (error["nativeErrorName"] ?? error["name"]) === "QuotaExceededError";
      if (!full || relieved || !active()) return;
      relieved = true;
      void discard(surplus(kept, Math.floor(Object.keys(kept).length / 2), 0)).catch(report);
    },
  };
}

async function retainSessions(
  db: ReplicaDatabase,
  session: (id: string) => SessionReplica,
  active: () => boolean,
  onError: (error: unknown) => void,
  valid: ReadonlySet<string>,
  retainOpts: NonNullable<Parameters<Replica["retainSessions"]>[1]>,
): Promise<void> {
  if (!active()) return;
  let tails: string[];
  let olders: string[];
  let deliveries: string[];
  try {
    [tails, olders, deliveries] = await Promise.all([
      db.cacheSessions("tail"),
      db.cacheSessions("older"),
      db.cacheSessions("delivery"),
    ]);
  } catch (error) {
    onError(error);
    return;
  }
  if (!active()) return;
  const stale = [...new Set([...tails, ...olders, ...deliveries])].filter((id) => !valid.has(id));
  await Promise.all(
    stale.map(async (id) => {
      if (retainOpts.retireDelivery) {
        await session(id).discardTail();
        await session(id).retireDelivery(() => retainOpts.retireDelivery!(id));
        return;
      }
      const keepDelivery = retainOpts.keepDelivery
        ? await retainOpts.keepDelivery(id)
        : false;
      if (keepDelivery) await session(id).discardTail();
      else await session(id).discard();
    }),
  );
}

export function createReplica(
  db: ReplicaDatabase,
  opts: {
    readonly now?: () => number;
    readonly debounceMs?: number;
    readonly maxWaitMs?: number;
    readonly onError?: (error: unknown) => void;
    /** These sessions made room and are not on this device any more. */
    readonly onRoom?: (sessions: readonly string[]) => void;
  } = {},
): Replica {
  const now = opts.now ?? Date.now;
  const timing = {
    debounceMs: opts.debounceMs ?? REPLICA_WRITE_DEBOUNCE_MS,
    maxWaitMs: opts.maxWaitMs ?? REPLICA_WRITE_MAX_WAIT_MS,
  };
  let sealed = false;
  const active = (): boolean => !sealed;
  const sessions = new Map<string, ReturnType<typeof createSessionReplica>>();
  const index = createKeptIndex(db, timing.debounceMs, active, opts.onError, async ({ whole, older }) => {
    opts.onRoom?.(whole);
    await Promise.all([
      ...whole.map((id) => session(id).discardTail()),
      ...older.map((id) => session(id).discardOlder()),
    ]);
  });
  const onError = index.onError;
  const sessionsCache = db.cache<unknown>({ kind: "service", state: "sessions" });
  const machinesCache = db.cache<unknown>({ kind: "service", state: "machines" });
  const sessionsWriter = createWriter<ReplicaSessions>(
    sessionsCache as ProductCache<ReplicaSessions>,
    {
      debounceMs: opts.debounceMs ?? SESSIONS_REPLICA_WRITE_DEBOUNCE_MS,
      maxWaitMs: opts.maxWaitMs ?? SESSIONS_REPLICA_WRITE_MAX_WAIT_MS,
    },
    active,
    onError,
  );
  const machinesWriter = createWriter<ReplicaMachines>(
    machinesCache as ProductCache<ReplicaMachines>,
    timing,
    active,
    onError,
  );
  let writeSessions: (() => void) | undefined;
  // A load that fails is simply "nothing cached": the socket remains the
  // authority and the next broadcast repopulates the cache. It is not reported
  // through `onError`, because the common cause (no authenticated principal yet
  // while the login page is showing) is not a persistence problem.
  const decodeWith = async <T>(
    cache: ProductCache<unknown>,
    decode: (value: unknown) => T | null,
  ): Promise<T | null> => {
    try {
      const value = await cache.load();
      return value === null ? null : decode(value);
    } catch {
      return null;
    }
  };
  const session = (sessionId: string): SessionReplica => {
    if (!SESSION_ID.test(sessionId)) throw new Error("invalid session id");
    const existing = sessions.get(sessionId);
    if (existing !== undefined) return existing.replica;
    const entry = createSessionReplica(
      db,
      sessionId,
      timing,
      active,
      onError,
      () => sessions.delete(sessionId),
      (change) => index.change(sessionId, change),
    );
    sessions.set(sessionId, entry);
    return entry.replica;
  };
  return {
    loadSessions: () => decodeWith(sessionsCache, decodeReplicaSessions),
    recordSessions: (list, known): void => {
      const snapshot = [...list];
      writeSessions = () => sessionsWriter.schedule(() => {
        const facts = known?.(snapshot);
        return { receivedAt: now(), sessions: snapshot, ...(facts ? { known: facts } : {}) };
      });
      writeSessions();
    },
    recordKnownRows: () => writeSessions?.(),
    loadMachines: () => decodeWith(machinesCache, decodeReplicaMachines),
    recordMachines: (revision, machines): void => {
      const snapshot = [...machines];
      machinesWriter.schedule(() => ({ receivedAt: now(), revision, machines: snapshot }));
    },
    session,
    used: (sessionId) => index.change(sessionId, { at: now() }),
    kept: index.read,
    listTailSessions: async (): Promise<string[]> => {
      if (sealed) return [];
      try {
        const [ids, olders] = await Promise.all([db.cacheSessions("tail"), db.cacheSessions("older")]);
        await index.load(ids, olders);
        return ids;
      } catch {
        return [];
      }
    },
    retainSessions: (valid, retainOpts = {}) => retainSessions(db, session, active, onError, valid, retainOpts),
    flush: async (): Promise<void> => {
      await Promise.all([
        sessionsWriter.flush(),
        machinesWriter.flush(),
        ...[...sessions.values()].flatMap((entry) => [entry.writer.flush(), entry.older.flush()]),
      ]);
      await index.flush();
    },
    seal: (): void => {
      sealed = true;
      sessionsWriter.cancel();
      machinesWriter.cancel();
      for (const entry of sessions.values()) { entry.writer.cancel(); entry.older.cancel(); }
    },
    discardAll: async (): Promise<void> => {
      sealed = true;
      sessionsWriter.cancel();
      machinesWriter.cancel();
      for (const entry of sessions.values()) { entry.writer.cancel(); entry.older.cancel(); }
      sessions.clear();
      await db.discardCaches();
    },
  };
}
