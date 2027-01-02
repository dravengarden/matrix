import { test } from "../../next/gui/fixture/time.ts";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import type { ProductCache, ProductCacheScope } from "./productSyncDatabase.ts";
import type { Envelope, MachineSummary, SessionMeta } from "./protocol.ts";
import {
  createReplica,
  decodeReplicaDelivery,
  decodeReplicaSessions,
  decodeReplicaTail,
  type ReplicaDatabase,
} from "./replica.ts";

function memoryDatabase(): ReplicaDatabase & { readonly data: Map<string, unknown>; saves: number } {
  const data = new Map<string, unknown>();
  const keyOf = (scope: ProductCacheScope): string =>
    scope.kind === "service" ? `service:${scope.state}` : `session:${scope.session}:${scope.state}`;
  const db = {
    data,
    saves: 0,
    cache<T>(scope: ProductCacheScope): ProductCache<T> {
      const key = keyOf(scope);
      return {
        load: () => Promise.resolve((data.has(key) ? structuredClone(data.get(key)) : null) as T | null),
        save: (value: T) => {
          db.saves += 1;
          data.set(key, structuredClone(value));
          return Promise.resolve();
        },
        discard: () => {
          data.delete(key);
          return Promise.resolve();
        },
        update: (merge: (stored: T | null) => T | null) => {
          const current = (data.has(key) ? structuredClone(data.get(key)) : null) as T | null;
          const next = merge(current);
          if (next === null) data.delete(key);
          else {
            db.saves += 1;
            data.set(key, structuredClone(next));
          }
          return Promise.resolve();
        },
      };
    },
    cacheSessions: (state: "tail" | "older" | "delivery") =>
      Promise.resolve(
        [...data.keys()]
          .filter((key) => key.startsWith("session:") && key.endsWith(`:${state}`))
          .map((key) => key.slice("session:".length, -(state.length + 1))),
      ),
    discardCaches: () => {
      data.clear();
      return Promise.resolve();
    },
  };
  return db;
}

const meta = (id: string): SessionMeta => ({
  id,
  provider: "codex",
  cwd: "/w",
  title: id,
  status: "running",
});

const event = (seq: number): Envelope => ({
  session_id: "a",
  seq,
  kind: "update",
  update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "x" } },
});

const tick = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));

test("decoders reject malformed cache records instead of painting them", () => {
  assertEquals(decodeReplicaSessions(null), null);
  assertEquals(decodeReplicaSessions({ receivedAt: 1, sessions: [{ id: "x" }] }), null);
  assertEquals(decodeReplicaSessions({ receivedAt: 1, sessions: [meta("a")] })?.sessions.length, 1);
  assertEquals(decodeReplicaTail({ receivedAt: 1, lastSeq: 2, reachedStart: false, events: [event(2), event(1)] }), null);
  const tail = decodeReplicaTail({ receivedAt: 1, lastSeq: 2, reachedStart: true, events: [event(1), event(2)], configOptions: "no" });
  assertEquals(tail?.events.length, 2);
  assertEquals(tail?.configOptions, undefined);
  assertEquals(decodeReplicaDelivery({ held: ["a", 1] }), null);
  assertEquals(decodeReplicaDelivery({ held: ["a"] }), { held: ["a"] });
  assertEquals(decodeReplicaDelivery({ held: ["a", "b"], nativeReceipts: { a: "not_delivered", b: "unknown", c: "injected" } }), {
    held: ["a", "b"], nativeReceipts: { a: "not_delivered", b: "unknown" },
  });
  assertEquals(decodeReplicaDelivery({ held: ["a"], nativeReceipts: { a: "injected" } }), { held: ["a"] });
});

test("machine replica retains the picker visibility projection and accepts older snapshots", async () => {
  const replica = createReplica(memoryDatabase());
  const machine = {
    id: "hawk",
    display_name: "Hawk",
    workspaces: [{ id: "od-1", display_name: "Design", canonical_path: "/work/design" }],
    components: [],
    capacity: { max_sessions: 8, draining: false },
  } as MachineSummary;
  const updated = { ...machine, picker_hidden_workspaces: ["od-1"] };
  for (const [revision, snapshot] of [[1, machine], [2, updated], [3, machine]] as const) {
    replica.recordMachines(revision, [snapshot]);
    await replica.flush();
    assertEquals((await replica.loadMachines())?.machines, [snapshot]);
  }
});

test("[PERF-CI-13] replica coalesces bursts into one write and lands immediate checkpoints", async () => {
  const db = memoryDatabase();
  let clock = 1000;
  const replica = createReplica(db, { now: () => clock, debounceMs: 1, maxWaitMs: 10 });
  replica.recordSessions([meta("a")]);
  replica.recordSessions([meta("a"), meta("b")]);
  await replica.flush();
  assertEquals(db.saves, 1);
  assertEquals((await replica.loadSessions())?.sessions.map((s) => s.id), ["a", "b"]);
  clock = 2000;
  const session = replica.session("a");
  session.scheduleTail(() => ({ receivedAt: clock, lastSeq: 1, reachedStart: true, events: [event(1)] }));
  session.scheduleTail(
    () => ({ receivedAt: clock, lastSeq: 2, reachedStart: true, events: [event(1), event(2)] }),
    { immediate: true },
  );
  await replica.flush();
  await tick();
  // The tail and its row in the index.
  assertEquals(db.saves, 3);
  assertEquals((await session.loadTail())?.lastSeq, 2);
  // A null producer means "nothing to persist" and writes nothing.
  session.scheduleTail(() => null, { immediate: true });
  await replica.flush();
  assertEquals(db.saves, 3);
});

test("replica retains only listed sessions and forgets everything on discardAll", async () => {
  const db = memoryDatabase();
  const replica = createReplica(db, { debounceMs: 1, maxWaitMs: 5 });
  await replica.session("a").saveDelivery({ held: ["m1"] });
  replica.session("b").scheduleTail(
    () => ({ receivedAt: 1, lastSeq: 1, reachedStart: true, events: [event(1)] }),
    { immediate: true },
  );
  await replica.flush();
  await replica.retainSessions(new Set(["a"]));
  assertEquals([...db.data.keys()].filter((key) => key.startsWith("session:")), ["session:a:delivery"]);
  assertEquals((await replica.session("a").loadDelivery())?.held, ["m1"]);
  replica.recordMachines(3, []);
  await replica.discardAll();
  assertEquals(db.data.size, 0);
  // Sealed: later schedules are ignored.
  replica.recordSessions([meta("a")]);
  await replica.flush();
  assertEquals(db.data.size, 0);
});

test("replica seal drops pending producers without writing", async () => {
  const db = memoryDatabase();
  const replica = createReplica(db, { debounceMs: 50, maxWaitMs: 100 });
  replica.recordSessions([meta("a")]);
  replica.seal();
  await replica.flush();
  await new Promise((resolve) => setTimeout(resolve, 60));
  assert(db.data.size === 0);
});

test("discardTail and retainSessions keep held deliveries while evicting removed tails", async () => {
  const db = memoryDatabase();
  const replica = createReplica(db, { debounceMs: 1, maxWaitMs: 5 });
  await replica.session("held-removed").saveDelivery({ held: ["m-held"] });
  replica.session("held-removed").scheduleTail(
    () => ({ receivedAt: 1, lastSeq: 1, reachedStart: true, events: [event(1)] }),
    { immediate: true },
  );
  await replica.session("clean-removed").saveDelivery({ held: ["m-old"] });
  await replica.flush();

  await replica.session("held-removed").discardTail();
  assertEquals(await replica.session("held-removed").loadTail(), null);
  assertEquals((await replica.session("held-removed").loadDelivery())?.held, ["m-held"]);

  // Full-list pruning also keeps deliveries protected by unresolved outbox entries.
  await replica.retainSessions(new Set(), {
    keepDelivery: (id) => id === "held-removed",
  });
  assertEquals((await replica.session("held-removed").loadDelivery())?.held, ["m-held"]);
  assertEquals(await replica.session("clean-removed").loadDelivery(), null);

  await replica.session("held-removed").discardDelivery();
  assertEquals(await replica.session("held-removed").loadDelivery(), null);
});

test("clear boundary stored in replica tail rejects delayed pre-Clear writes from another tab", async () => {
  const db = memoryDatabase();
  const tabA = createReplica(db, { debounceMs: 1, maxWaitMs: 5 });
  const tabB = createReplica(db, { debounceMs: 1, maxWaitMs: 5 });
  const clearEnv: Envelope = {
    session_id: "a",
    seq: 50,
    kind: "update",
    update: { sessionUpdate: "context_cleared" },
  };
  tabA.session("a").scheduleTail(
    () => ({ receivedAt: 2, lastSeq: 50, reachedStart: true, events: [clearEnv] }),
    { immediate: true },
  );
  await tabA.flush();

  // Delayed tab B attempts to flush a stale pre-Clear tail (lastSeq 40 < 50).
  tabB.session("a").scheduleTail(
    () => ({ receivedAt: 1, lastSeq: 40, reachedStart: false, events: [event(40)] }),
    { immediate: true },
  );
  await tabB.flush();

  const stored = await tabA.session("a").loadTail();
  assertEquals(stored?.lastSeq, 50);
  assertEquals(stored?.events.map((e) => e.seq), [50]);

  // Atomic retireDelivery hook runs on stale sessions in retainSessions.
  await tabA.session("a").saveDelivery({ held: ["m1"] });
  const retired: string[] = [];
  await tabA.retainSessions(new Set(), {
    retireDelivery: async (id) => {
      retired.push(id);
      db.data.delete(`session:${id}:delivery`);
    },
  });
  assertEquals(retired, ["a"]);
  assertEquals(await tabA.session("a").loadDelivery(), null);
});

test("default session index writes lag behind ordinary tail writes", async () => {
  const db = memoryDatabase();
  const replica = createReplica(db);
  try {
    replica.recordSessions([meta("a")]);
    replica.session("a").scheduleTail(() => ({
      receivedAt: 1, lastSeq: 1, reachedStart: true, events: [event(1)],
    }));
    await new Promise((resolve) => setTimeout(resolve, 600));
    assertEquals(db.data.has("session:a:tail"), true);
    assertEquals(db.data.has("service:sessions"), false);
    await replica.flush();
    assertEquals(db.data.has("service:sessions"), true);
  } finally {
    replica.seal();
  }
});

test("explicit index debounce overrides the slower default", async () => {
  const db = memoryDatabase();
  const replica = createReplica(db, { debounceMs: 1, maxWaitMs: 5 });
  replica.recordSessions([meta("a")]);
  await new Promise((resolve) => setTimeout(resolve, 30));
  assertEquals(db.data.has("service:sessions"), true);
  replica.seal();
});

test("a tail and its row in the index are written together, and copies of an earlier release get one", async () => {
  const db = memoryDatabase();
  db.data.set("session:before:tail", { receivedAt: 1, lastSeq: 1, reachedStart: true, events: [event(1)] });
  const gone: string[] = [];
  const replica = createReplica(db, { debounceMs: 1, maxWaitMs: 5, onRoom: (ids) => gone.push(...ids) });
  assertEquals(await replica.listTailSessions(), ["before"]);
  replica.session("a").scheduleTail(() => ({ receivedAt: 7, lastSeq: 2, reachedStart: true, events: [event(1), event(2)], through: 9 }));
  await replica.flush();
  const index = db.data.get("service:tails") as Record<string, { at: number; through?: number }>;
  assertEquals([index["before"]?.at, index["a"]?.at, index["a"]?.through], [0, 7, 9]);
  // More sessions than the device carries: the one nobody used goes, with all of it.
  for (let at = 0; at < 63; at++)
    replica.session(`s${String(at)}`).scheduleTail(() => ({ receivedAt: 10 + at, lastSeq: 1, reachedStart: true, events: [event(1)] }));
  await replica.flush();
  await replica.flush();
  assertEquals(gone, ["before"]);
  assertEquals([db.data.has("session:before:tail"), db.data.has("session:a:tail")], [false, true]);
});

test("a full device gives up half of its copies once", async () => {
  const db = memoryDatabase();
  const cache = db.cache;
  let full = false;
  db.cache = <T,>(scope: ProductCacheScope): ProductCache<T> => {
    const real = cache<T>(scope);
    return { ...real, update: (merge) => full ? Promise.reject(Object.assign(new Error("full"), { name: "QuotaExceededError" })) : real.update(merge) };
  };
  const replica = createReplica(db, { debounceMs: 1, maxWaitMs: 5 });
  const tail = (at: number) => () => ({ receivedAt: at, lastSeq: 1, reachedStart: true, events: [event(1)] });
  for (let at = 1; at <= 4; at++) replica.session(`s${String(at)}`).scheduleTail(tail(at));
  await replica.flush();
  full = true;
  replica.session("s4").scheduleTail(tail(9));
  await replica.flush();
  await tick();
  assertEquals([...db.data.keys()].filter((key) => key.endsWith(":tail")).sort(), ["session:s3:tail", "session:s4:tail"]);
});
