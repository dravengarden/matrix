import { required, readCommand } from "./fixture/inspect.ts";
import { isTruthy } from "./truth.ts";
// Take back at every cut point, with a journal that copies rows as IndexedDB does.
import { expect, test } from "bun:test";
import { Delivery, type Entry, type Journal, type SlowMessage } from "./dispatch.ts";
import { Memory, locks } from "./fixture/journal.ts";
const mark = "a".repeat(24),
  path = "/v1/commands",
  session = "n-test";
class Copies extends Memory implements Journal {
  override async add(r: Entry) {
    await Bun.sleep(0);
    this.rows.push(structuredClone(r));
  }
  override async first(l: string) {
    await Bun.sleep(0);
    const r = this.rows.find((x) => x.lane === l);
    return isTruthy(r) ? structuredClone(r) : undefined;
  }
  override async pending(o: string) {
    await Bun.sleep(0);
    return structuredClone(this.rows.filter((x) => x.owner === o));
  }
  override async update(r: Entry, accepted = false) {
    await Bun.sleep(0);
    const c = structuredClone(r);
    await super.update(c,accepted);
  }
  override async remove(i: string) {
    await Bun.sleep(0);
    this.rows = this.rows.filter((x) => x.id !== i);
  }
}
class Server {
  ran: string[] = [];
  closed = new Set<string>();
  log: string[] = [];
  take(q: { tag: string; operation: string }) {
    const say = (b: unknown, s = 200) =>
      Response.json(b, { status: s, headers: { "Matrix-Ledger": mark } });
    this.log.push(q.tag + " " + q.operation);
    if (q.tag === "close") {
      if (this.ran.includes(q.operation))
        return say({ tag: "accepted", session, operation: q.operation });
      this.closed.add(q.operation);
      return say({ tag: "closed", session, operation: q.operation });
    }
    if (this.closed.has(q.operation))
      return say({ tag: "error", field: "operation", rule: "operation closed", value: "" }, 409);
    if (!this.ran.includes(q.operation)) this.ran.push(q.operation);
    return say({ tag: "accepted", session, operation: q.operation });
  }
}
const post = (operation: string) => ({
  method: "POST",
  body: JSON.stringify({ tag: "prompt", session, operation, text: operation }),
});
type Tab = { d: Delivery; notes: string[]; slow: Map<string, SlowMessage>; live: { on: boolean } };
function tab(
  j: Copies,
  lock: LockManager,
  call: (p: string, i: RequestInit) => Promise<Response>,
  notice = 8,
): Tab {
  const live = { on: true },
    notes: string[] = [],
    slow = new Map<string, SlowMessage>();
  const d = new Delivery(
    "me",
    mark,
    j,
    async (p, i) => {
      if (!live.on) throw Error("gone");
      const r = await call(p, i);
      if (!live.on) throw Error("gone");
      return r;
    },
    () => live.on,
    (t) => {
      notes.push(t);
    },
    lock,
    () => Bun.sleep(2),
    notice,
  );
  d.onSlow = (id, m) => {
    if (m != null) slow.set(id, m);
    else slow.delete(id);
  };
  return { d, notes, slow, live };
}
const until = async (f: () => unknown, n = 400) => {
  for (let i = 0; i < n; i++) {
    if (isTruthy(f())) return;
    await Bun.sleep(5);
  }
  throw Error("never");
};

test("take back in one tab, that tab reloads while another tab waits for the same message", async () => {
  const j = new Copies(),
    lock = locks(),
    s = new Server();
  let line = false;
  const call = async (_: string, i: RequestInit) => {
    await Bun.sleep(1);
    if (!line) throw Error("offline");
    return s.take(readCommand(i.body));
  };
  const a = tab(j, lock, call);
  void a.d.call(path, post("one")).catch(() => {});
  await until(() => a.slow.size);
  const b = tab(j, lock, call);
  await b.d.resume();
  await Bun.sleep(15);
  await required([...a.slow.values()][0]).stop();
  expect(j.rows[0]?.refusal).toBeDefined();
  await Bun.sleep(15);
  a.live.on = false; // the person reloads tab A, still offline
  const c = tab(j, lock, call);
  await c.d.resume();
  await Bun.sleep(40);
  line = true;
  await until(() => j.rows.length === 0);
  await Bun.sleep(30);
  expect(s.log).toEqual(["close one"]);
  expect(s.ran).toEqual([]);
  expect([...b.notes, ...c.notes]).toEqual(["Taken back. It can never run."]);
});

for (const tabs of [1, 2])
  test("random cuts, " + tabs + " tab(s)", async () => {
    let bad = 0,
      silent = 0,
      back = 0,
      accepted = 0,
      pressed = 0,
      lost = 0,
      newSend = 0,
      ranOnlyByIt = 0;
    const ex: string[] = [];
    async function run(seed: number) {
      let x = (seed * 2654435761) % 4294967296;
      const r = () => {
        x = (x * 1664525 + 1013904223) % 4294967296;
        return x / 4294967296;
      };
      const j = new Copies(),
        lock = locks(),
        s = new Server();
      const late: Promise<unknown>[] = [];
      let calm = false,
        hit = false,
        after = false;
      const call = async (_: string, i: RequestInit) => {
        const q = readCommand(i.body);
        if (hit && q["tag"] === "prompt" && q["operation"] === "one" && !s.ran.includes("one"))
          after = true;
        const k = calm ? 1 : r(),
          w = Math.floor(r() * 4);
        await Bun.sleep(w);
        if (k < 0.25) throw Error("cut before");
        if (k < 0.45) {
          late.push(Bun.sleep(Math.floor(r() * 40)).then(() => s.take(q)));
          throw Error("cut, late copy");
        }
        const a = s.take(q);
        if (k < 0.65) throw Error("cut after");
        if (k < 0.75) return new Response("", { status: 507 });
        return a;
      };
      const all: Tab[] = [tab(j, lock, call, 3)];
      void required(all[0]).d.call(path, post("one")).catch(() => {});
      void required(all[0]).d.call(path, post("two")).catch(() => {});
      await Bun.sleep(2);
      if (tabs === 2) {
        const t = tab(j, lock, call, 3);
        all.push(t);
        await t.d.resume();
      }
      for (let n = 0; n < 14; n++) {
        const live = all.filter((t) => t.live.on),
          t = required(live[Math.floor(r() * live.length)]);
        const m = [...t.slow.values()].find((m) => m.operation === "one");
        if (m != null && !hit && r() < 0.6) {
          await m.stop();
          hit = true;
        } else if (r() < 0.2) {
          t.live.on = false;
          t.slow.clear();
          const n = tab(j, lock, call, 3);
          all.push(n);
          await n.d.resume();
        }
        await Bun.sleep(Math.floor(r() * 4));
      }
      calm = true;
      await until(() => j.rows.length === 0);
      await Promise.all(late);
      await Bun.sleep(4);
      const notes = all.flatMap((t) => t.notes),
        ran = s.ran.includes("one");
      const said = notes.some((t) => t.startsWith("Taken back")),
        told = notes.some((t) => t.startsWith("It was already"));
      if (hit) pressed++;
      if (said) back++;
      if (told) accepted++;
      if (said && ran) {
        bad++;
        ex.push(seed + " " + s.log);
      }
      if (hit && ran && !told) {
        silent++;
      }
      if (after) newSend++;
      if (after && ran) ranOnlyByIt++;
      if (!hit && !ran) lost++;
      if (!s.ran.includes("two")) lost++;
      if (s.ran.indexOf("two") < s.ran.indexOf("one")) ex.push("order " + seed);
    }
    // Independent stores and locks per seed. Overlap only short simulated cuts.
    for (let base = 1; base <= 600; base += 8)
      await Promise.all(Array.from({ length: 8 }, (_, i) => run(base + i)));
    console.log(
      "RANDOM tabs",
      tabs,
      {
        pressed,
        back,
        accepted,
        saidBackButRan: bad,
        pressedRanNotTold: silent,
        sentAfterThePress: newSend,
        andRan: ranOnlyByIt,
        lost,
      },
      ex.slice(0, 5),
    );
    expect({ bad, newSend, lost, ex }).toEqual({ bad: 0, newSend: 0, lost: 0, ex: [] });
  }, 40000);

test("taking over a frozen prompt honors a Take back stored during the lock wait", async () => {
  const blocked = Promise.withResolvers<void>(), proceed = Promise.withResolvers<void>();
  const journal = new class extends Copies {
    override async rekey(head: Entry) {
      blocked.resolve();
      await proceed.promise;
      await super.rekey(head);
    }
  }();
  const lock = locks(), server = new Server();
  const entered = Promise.withResolvers<void>();
  const thaw = Promise.withResolvers<void>();
  const first = tab(journal, lock, async () => {
    entered.resolve();
    await thaw.promise;
    throw Error("lost reply");
  });
  const pending = first.d.call(path, post("one"));
  await entered.promise;
  await until(() => first.slow.size > 0);
  const second = new Delivery("me", mark, journal, async (_, init) =>
    server.take(readCommand(init.body)), () => true, () => {}, lock, () => Bun.sleep(2), 10, 80);
  try {
    await second.resume();
    // The pending lock request already saw the old copy.
    await blocked.promise;
    await required([...first.slow.values()][0]).stop();
    proceed.resolve();
    await until(() => journal.rows.length === 0);
    expect(server.log).toEqual(["close one"]);
    expect(server.ran).toEqual([]);
  } finally {
    first.live.on = false;
    thaw.resolve();
    await pending;
  }
});

for (const same of [true, false]) test(same
  ? "a reconnect joins its own pending prompt without taking over"
  : "Take back on the first tab closes the operation after another tab took over", async () => {
  const journal = new Copies(), lock = locks(), server = new Server();
  const thaw = Promise.withResolvers<void>();
  let sends = 0;
  const make = () => new Delivery("me", mark, journal, async (_, init) => {
    const q = readCommand(init.body);
    if (q["tag"] === "prompt" && ++sends <= (same ? 1 : 2)) {
      await thaw.promise;
      throw Error("line down");
    }
    return server.take(q);
  }, () => true, () => {}, lock, () => Bun.sleep(1), 5, 25);
  const first = make();
  const button = Promise.withResolvers<SlowMessage>();
  first.onSlow = (_, item) => { if (item != null) button.resolve(item); };
  const pending = first.call(path, post("one"));
  const original = await button.promise;
  const id = required(journal.rows[0]).id;
  try {
    await (same ? first : make()).resume();
    if (same) {
      await Bun.sleep(100);
      expect(journal.rows[0]?.id).toBe(id);
      expect(sends).toBe(1);
    } else {
      await until(() => sends === 2);
      expect(journal.rows[0]?.id).not.toBe(id);
    }
    await original.stop();
    expect(journal.rows[0]?.refusal).toBeDefined();
  } finally {
    thaw.resolve();
    await pending;
    await until(() => journal.rows.length === 0);
  }
  expect(server.log).toEqual(["close one"]);
  expect(server.ran).toEqual([]);
});

test("a late busy reply cannot erase Take back or transfer it to a successor", async () => {
  const journal = new Copies();
  const entry = { ...post("one"), headers: [], id:"old", owner:"me", mark, lane:"lane", path };
  await journal.add(entry);
  await journal.rekey(entry);
  const active = required((await journal.first(entry.lane)));
  expect(await journal.takeBack(entry)).toBe(true);
  await journal.update({...active,busy:1});
  expect((await journal.first(entry.lane))?.refusal).toBeDefined();
  await journal.remove(active.id);
  await journal.add({...entry,...post("two"),id:"next"});
  expect(await journal.takeBack(entry)).toBe(false);
  expect((await journal.first(entry.lane))?.refusal).toBeUndefined();
});
