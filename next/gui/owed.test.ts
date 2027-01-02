import { textBody, objects } from "./fixture/inspect.ts";
import { nonEmpty } from "./truth.ts";
// What a notice is about must reach the page without a hand, whatever happens
// to the stream and to the reads, and what the page shows never goes back.
import { expect, test } from "bun:test";
import { record } from "../crates/service/contract.generated.ts";
import { Delivery } from "./dispatch.ts";
import { Memory, locks } from "./fixture/journal.ts";
import { Following } from "./following.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const session = "n-owed";
const random = (seed: number) => () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const text = new TextEncoder();
type Out = ReadableStreamDefaultController<Uint8Array>;

/** The service as it counts: a state has all that came before its number. */
class Truth {
  last = 0;
  version = 0;
  order = 1000;
  /** What becomes of an answer on its way, and of each piece of a stream. */
  way: (path: string, body: Json) => Promise<Response | undefined> = async () => undefined;
  piece: () => Promise<"sent" | "cut" | "silent"> = async () => "sent";
  asked: string[] = [];
  readonly #watches = new Set<Out>();
  readonly #wakes = new Set<() => void>();
  readonly row = (): Json => ({
    title: `v${String(this.version)}`, created_ms: 1, changed_ms: 2, activity: Boolean(this.version % 2) === true ? "busy" : "idle",
    approvals: 0, questions: 0, queued: 0, last: this.last, session, provider: "codex", start: { tag: "ready" }, order: ++this.order,
  });
  readonly record = (): Json => ({
    tag: "record", summary: this.row(),
    items: [{ prompt: "p", text: "hello", state: Boolean(this.version % 2) === true ? { tag: "running" } : { tag: "delivered", reply: "" } }],
  });
  page(from: number, to: number): Json {
    return {
      events: Array.from({ length: Math.max(0, to - from + 1) }, (_, i) => ({
        position: from + i,
        frame: JSON.stringify({ type: "runtime", frame: { type: "worker_event", session_id: session, runtime_seq: from + i, worker_epoch: "one",
          event: { event: "update", update: { sessionUpdate: "agent_message_chunk", messageId: "m", content: { type: "text", text: "word " } } } } }),
      })),
      first: (this.last !== 0 && !Number.isNaN(this.last)) ? 1 : 0, last: this.last,
    };
  }
  /** A change, and the notice of it. */
  change(frames: number, state = false): void {
    this.last += frames;
    if (state) this.version++;
    const line = text.encode(JSON.stringify({ session, order: ++this.order }) + "\n");
    for (const watch of this.#watches) watch.enqueue(line);
    for (const wake of this.#wakes) wake();
  }
  readonly call = async (path: string, init: RequestInit): Promise<Response> => {
    const body: unknown = JSON.parse(typeof init.body === "string" ? init.body : "{}");
    if (!record(body)) throw new Error("body");
    this.asked.push(path.slice(4) + (body["tag"] === undefined ? "" : " " + textBody(body["tag"])));
    const reads = new Headers(init.headers).get("matrix-reads") ?? "";
    if (path === "/v1/watch") {
      let mine: Out | undefined;
      return new Response(new ReadableStream<Uint8Array>({
        start: (out) => { mine = out; this.#watches.add(out); out.enqueue(text.encode("{}\n")); },
        cancel: () => { if (mine != null) this.#watches.delete(mine); },
      }));
    }
    if (path === "/v1/transcript/follow") return this.#follow(Number(body["after"]), init.signal ?? undefined);
    expect(reads.split(",")).toContain("order");
    // The state is of when the question arrives. The answer has its own way.
    const answer = this.#answer(path, body);
    return await this.way(path, body) ?? answer;
  };
  #answer(path: string, body: Json): Response {
    if (path === "/v1/transcript") {
      const { after, before } = body;
      return Response.json(typeof after === "number" ? this.page(after + 1, Math.min(this.last, after + 128))
        : this.page(Math.max(1, (typeof before === "number" ? before : this.last + 1) - 128), typeof before === "number" ? before - 1 : this.last));
    }
    if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [this.row()] });
    if (body["tag"] === "history") return Response.json(this.record());
    return Response.json({}, { status: 400 });
  }
  #follow(after: number, signal?: AbortSignal): Response {
    let told = -1;
    let due = true;
    let wake = () => {};
    const woken = () => { due = true; wake(); };
    this.#wakes.add(woken);
    let open = true;
    const end = () => { open = false; this.#wakes.delete(woken); wake(); };
    signal?.addEventListener("abort", end);
    return new Response(new ReadableStream<Uint8Array>({ start: async (out) => {
      signal?.addEventListener("abort", () => out.error(new Error("aborted")));
      while (open) {
        if (!due) await new Promise<void>((resolve) => { wake = resolve; });
        if (!open) return;
        due = false;
        const order = ++this.order;
        const page = this.page(after + 1, Math.min(this.last, after + 128));
        after = Math.min(this.last, after + 128);
        const whole = after === this.last;
        due ||= !whole;
        const state = whole && told !== this.version ? { record: this.record() } : {};
        if (whole) told = this.version;
        const line = text.encode(JSON.stringify({ page, ...state, ...(whole ? { order } : {}) }) + "\n");
        // A slow line brings it in pieces.
        for (let from = 0; from < line.length; ) {
          const size = Math.ceil(line.length / 3);
          const fate = await this.piece();
          if (!open) return;
          if (fate === "silent") return;
          if (fate === "cut") { end(); out.close(); return; }
          out.enqueue(line.slice(from, from + size));
          from += size;
        }
      }
    }, cancel: end }));
  }
}

/** What a person sees, as the page keeps it. */
class Screen {
  seen: number[] = [];
  versions: number[] = [];
  readonly take = (message: Json): void => {
    const rows = message["type"] === "sessions" ? message["sessions"] : message["type"] === "session_updated" ? [message["session"]] : [];
    if (Array.isArray(rows)) for (const row of rows) if (record(row)) this.versions.push(Number(String(row["title"]).slice(1)));
    if (message["type"] === "snapshot" && Array.isArray(message["events"])) this.seen = message["events"].map((event: Json) => Number(event["seq"]));
    if (record(message["envelope"])) this.seen.push(Number(message["envelope"]["seq"]));
  };
  back(): boolean {
    return this.versions.some((version, i) => version < (this.versions[i - 1] ?? 0));
  }
}
const quick = (line: Matrix) => {
  line.looking = () => session;
  line.grows = true;
  line.pauseMs = 4;
  line.quietMs = 40;
  line.restMs = 10;
};
const until = async (done: () => boolean, ms = 4000): Promise<void> => {
  for (const end = performance.now() + ms; !done() && performance.now() < end; ) await Bun.sleep(2);
};
const all = (last: number) => Array.from({ length: last }, (_, i) => i + 1);

for (const end of ["ends", "stays silent"]) for (const refusals of [0, 1, 4])
  test(`the end of an answer comes when the stream ${end} after its notice and ${String(refusals)} reads fail`, async () => {
    const far = new Truth();
    far.last = 98;
    let fate: "sent" | "cut" | "silent" = "sent";
    far.piece = async () => fate;
    const line = new Matrix(new Service(far.call));
    quick(line);
    const screen = new Screen();
    await line.connect(screen.take);
    for (const message of objects((await line.bootstrap(session))?.["messages"])) screen.take(message);
    await until(() => far.asked.includes("transcript/follow"));
    await Bun.sleep(20);
    far.asked = [];
    let left = refusals;
    far.way = async (path) => path === "/v1/transcript" && left-- > 0 ? new Response(null, { status: 429 }) : undefined;
    fate = end === "ends" ? "cut" : "silent";
    const following = new Following((key) => line.follow(nonEmpty(key) ?? null, new AbortController().signal), () => { throw new Error("lost"); });
    far.change(2, true);
    following.take(session);
    await until(() => screen.seen.length >= 100 && screen.versions.at(-1) === 1);
    await Bun.sleep(30);
    expect(screen.seen).toEqual(all(100));
    expect(screen.versions.at(-1)).toBe(1);
    expect(far.asked).not.toContain("commands list");
    line.close();
  });

test("the stream alone settles what its notices are about", async () => {
  const far = new Truth();
  far.last = 10;
  const line = new Matrix(new Service(far.call));
  quick(line);
  const screen = new Screen();
  await line.connect(screen.take);
  for (const message of objects((await line.bootstrap(session))?.["messages"])) screen.take(message);
  const end = new AbortController();
  const following = new Following((key) => line.follow(nonEmpty(key) ?? null, end.signal), () => { throw new Error("lost"); });
  const watching = (async () => { for await (const notice of line.watch(end.signal)) if ((notice != null && notice !== "")) following.take(notice); })();
  await Bun.sleep(20);
  far.asked = [];
  for (let i = 0; i < 30; i++) {
    // Every third is about nothing that a line would show.
    far.change(Boolean(i % 3) === true ? 1 : 0, i % 5 === 0);
    await Bun.sleep(5);
  }
  // Longer than a stream may be silent when something is missing.
  await Bun.sleep(80);
  expect(far.asked).toEqual([]);
  expect(screen.seen).toEqual(all(30));
  expect(screen.versions.at(-1)).toBe(6);
  line.close();
  end.abort();
  far.change(0);
  await watching.catch(() => undefined);
});

test("a state that was overtaken on its way is not shown again", async () => {
  const far = new Truth();
  far.last = 5;
  const line = new Matrix(new Service(far.call));
  const screen = new Screen();
  await line.connect(screen.take);
  for (const message of objects((await line.bootstrap(session))?.["messages"])) screen.take(message);
  // The first record is on its way while the list and another one arrive. No
  // frame comes with these changes.
  for (const other of ["list", "history"]) {
    const { promise, resolve } = Promise.withResolvers<undefined>();
    let held = false;
    far.way = async (_, body) => body["tag"] === "history" && !held ? (held = true, await promise) : undefined;
    far.change(0, true);
    const slow = line.changed(session);
    await until(() => held);
    far.change(0, true);
    if (other === "list") {
      const listing = line.refresh(new AbortController().signal);
      await until(() => screen.versions.at(-1) === far.version);
      resolve(undefined);
      await Promise.all([slow, listing]);
    } else {
      await line.info(session);
      resolve(undefined);
      await slow;
    }
    expect(screen.versions.at(-1)).toBe(far.version);
    expect(screen.back()).toBe(false);
  }
  line.close();
});

test("older messages asked for before a clear are not shown after it", async () => {
  const far = new Truth();
  far.last = 400;
  const line = new Matrix(new Service(far.call));
  await line.connect(() => undefined);
  await line.bootstrap(session);
  const kept = await line.older(session, 273);
  expect(kept["events"]).toHaveLength(128);
  const { promise, resolve } = Promise.withResolvers<undefined>();
  far.way = async (_, body) => body["before"] === undefined ? undefined : await promise;
  const under = line.older(session, 145);
  const page = far.page.bind(far);
  far.page = (from, to) => {
    const found = page(from, to);
    for (const event of objects(found["events"])) if (event["position"] === 401)
      event["frame"] = JSON.stringify({ type: "runtime", frame: { type: "worker_event", session_id: session, runtime_seq: 1, worker_epoch: "cleared:c",
        event: { event: "update", update: { sessionUpdate: "context_cleared", at: 1 } } } });
    return found;
  };
  far.change(1);
  await line.changed(session);
  resolve(undefined);
  const nothing = { events: [], next_before_seq: null, reached_start: true };
  expect(await under).toEqual(nothing);
  expect(await line.older(session, 273)).toEqual(nothing);
  expect(await line.older(session, 145)).toEqual(nothing);
  line.close();
});

test("two files of a message are on their way at once, the same one only once", async () => {
  const mark = "a".repeat(24);
  let active = 0, peak = 0;
  const under = new Map<string, number>();
  const journal = new Memory();
  const out = new Delivery("me", mark, journal, async (path) => {
    peak = Math.max(peak, ++active);
    under.set(path, (under.get(path) ?? 0) + 1);
    expect(under.get(path)).toBe(1);
    await Bun.sleep(20);
    under.set(path, 0);
    active--;
    return Response.json({ digest: path.split("/").at(-1), media: "image/png", bytes: 1 }, { headers: { "matrix-ledger": mark } });
  }, () => true, () => undefined, locks(), () => Bun.sleep(1));
  const put = (id: string) => out.call("/v1/uploads/" + id.repeat(64), {
    method: "PUT", body: new Uint8Array([1]), headers: { "matrix-session": session, "content-type": "image/png" },
  });
  const replies = await Promise.all(["c", "d", "c"].map(put));
  expect(replies.map(({ status }) => status)).toEqual([200, 200, 200]);
  expect(peak).toBe(2);
  expect(journal.rows).toEqual([]);
});

// Notices, streams, cuts, refusals and slow readers in any order. In half of the
// runs a failed read opens the line anew, as in the page. In the other half
// nobody does, and the debt alone has to do it.
const seeds = Number(process.env["OWED_SEEDS"] ?? 60);
test("in any order the page ends with what the service has", async () => {
  let streams = 0, anew = 0;
  const run = async (seed: number) => {
    const next = random(seed);
    const far = new Truth();
    far.last = Math.floor(next() * 60);
    let calm = false;
    const slow = () => Bun.sleep(calm ? 0 : next() * next() * 25);
    const bad = next() * 0.35;
    far.way = async () => {
      await slow();
      if (calm || next() > bad) return undefined;
      if (next() < 0.5) return new Response(null, { status: 429 });
      throw new TypeError("network");
    };
    far.piece = async () => {
      await slow();
      const luck = calm ? 1 : next();
      return luck < bad / 4 ? "cut" : luck < bad / 2 ? "silent" : "sent";
    };
    const screen = new Screen();
    const lines: number[][] = [];
    let line: Matrix | undefined;
    let over = false;
    const open = async (): Promise<void> => {
      while (!over) {
        const mine = new Matrix(new Service(far.call));
        const end = new AbortController();
        quick(mine);
        line = mine;
        const { promise: lost, resolve } = Promise.withResolvers<void>();
        const lose = Boolean(seed % 2) === true ? resolve : () => undefined;
        mine.broken = lose;
        try {
          const early = next() < 0.5;
          if (early) { mine.early(far.call); mine.earlyConversation(session, far.call); await slow(); }
          const following = new Following((key) => Boolean(seed % 2) === true ? mine.follow(nonEmpty(key) ?? null, end.signal)
            : mine.follow(nonEmpty(key) ?? null, end.signal).catch(() => undefined), lose);
          const watch = mine.watch(end.signal);
          await watch.next();
          await mine.connect(screen.take);
          // A new line may begin with what an earlier question brought.
          void (async () => {
            for await (const notice of watch) { if (next() < 0.3) await slow(); following.take(notice ?? ""); }
          })().catch(() => undefined);
          const opened = await mine.bootstrap(session);
          for (const message of objects(opened?.["messages"])) screen.take(message);
          if (mine.behind) following.take("");
          await lost;
          following.end();
          anew++;
        } catch { /* The page tries again. */ }
        end.abort();
        mine.close();
        lines.push(screen.versions.splice(0));
        await Bun.sleep(1);
      }
    };
    void open().catch(error => globalThis.reportError(error));
    for (let i = 0; i < 40; i++) {
      far.change(next() < 0.7 ? Math.floor(next() * 4) : 0, next() < 0.4);
      if (next() < 0.7) await Bun.sleep(next() * 12);
    }
    calm = true;
    const good = () => screen.seen.length === far.last && screen.versions.at(-1) === far.version;
    await until(good, 6000);
    await Bun.sleep(60);
    streams += far.asked.filter((ask) => ask === "transcript/follow").length;
    try {
      expect(screen.seen).toEqual(all(far.last));
      expect(screen.versions.at(-1)).toBe(far.version);
      expect([...lines, screen.versions].some((versions) => versions.some((v, i) => v < (versions[i - 1] ?? 0)))).toBe(false);
    } catch (error) {
      throw new Error(`seed ${String(seed)}`, { cause: error });
    } finally {
      over = true;
      line?.close();
    }
  };
  const first = Number(process.env["OWED_FIRST"] ?? 1);
  for (let from = first; from < first + seeds; from += 20)
    await Promise.all(Array.from({ length: Math.min(20, first + seeds - from) }, (_, i) => run(from + i)));
  expect(streams).toBeGreaterThan(seeds);
  if (seeds > 20) expect(anew).toBeGreaterThan(0);
}, 120_000);

test("a conversation read before the watch answers is read once more behind it", async () => {
  const far = new Truth();
  far.last = 5;
  const line = new Matrix(new Service(far.call));
  quick(line);
  line.grows = false;
  const screen = new Screen();
  const greeting = Promise.withResolvers<void>();
  const connected = line.connect(screen.take, {}, [], undefined, greeting.promise);
  for (const message of objects((await line.bootstrap(session))?.["messages"])) screen.take(message);
  far.change(0, true); // Only the state, and no watch is there to name it.
  far.asked = [];
  greeting.resolve();
  await connected;
  expect(line.behind).toBe(false);
  // The list shows the new row. Queue and state come only with the record.
  await until(() => far.asked.includes("commands history"));
  expect(far.asked).toContain("commands history");
  line.close();
});

test("a hidden tab keeps one selected stream with no extra requests on return", async () => {
  const far = new Truth();
  far.last = 5;
  const line = new Matrix(new Service(far.call));
  quick(line);
  const screen = new Screen();
  await line.connect(screen.take);
  const initial = (await line.bootstrap(session))?.["messages"];
  if (!Array.isArray(initial)) throw new Error("missing opening");
  for (const message of initial) if (record(message)) screen.take(message);
  await until(() => far.asked.includes("transcript/follow"));
  line.visible(false);
  far.asked = [];
  for (let n=0; n<10; n++) {
    far.change(1,true);
    await line.follow(session,new AbortController().signal);
  }
  expect(far.asked).toEqual([]);
  line.visible(true);
  await until(() => screen.seen.length >= 15);
  expect(screen.seen).toEqual(all(15));
  expect(far.asked).toEqual([]);
  line.close();
});

test("a list notice arriving during two probes is checked after their shared read", async () => {
  const far = new Truth();
  const line = new Matrix(new Service(far.call));
  const screen = new Screen();
  await line.connect(screen.take);
  far.asked = [];
  const gate = Promise.withResolvers<void>();
  far.way = async (_, body) => {
    if (body["tag"] === "list") await gate.promise;
    return undefined;
  };
  const { signal } = new AbortController();
  let probes = 0;
  const probe = () => line.refresh(signal, () => { probes++; });
  const first = probe();
  await until(() => far.asked.includes("commands list"));
  const second = probe();
  far.change(0, true);
  const notice = line.follow(null, signal);
  gate.resolve();
  await Promise.all([first, second, notice]);
  expect(probes).toBe(2);
  expect(far.asked.filter(x => x === "commands list")).toHaveLength(2);
  expect(screen.versions.at(-1)).toBe(far.version);
  line.close();
});

test("a session created between directory parts survives the complete list without a later notice", async () => {
  const far = new Truth();
  const second = Promise.withResolvers<void>();
  const finish = Promise.withResolvers<void>();
  const rows = Array.from({ length: 59 }, (_, i) => ({ ...far.row(), session: "n-" + String(i) }));
  let checking = false;
  let reads = 0;
  far.way = async (_, body) => {
    if (body["tag"] === "history" && body["session"] === "n-0")
      return Response.json({ tag: "record", summary: { ...far.row(), session: "n-0", title: "edited" }, items: [] });
    if (body["tag"] !== "list") return undefined;
    if (!checking) return Response.json({ tag: "listing", sessions: rows });
    reads++;
    const after = body["after"];
    const offset = record(after) ? Number(after["position"]) : 0;
    if (offset === 4) {
      second.resolve();
      await finish.promise;
    }
    const end = offset + ((offset !== 0 && !Number.isNaN(offset)) ? 12 : 4);
    return Response.json({ tag: "listing", sessions: rows.slice(offset, end),
      ...(end < rows.length ? { next: { position: end } } : {}) });
  };
  const line = new Matrix(new Service(far.call));
  const screen = new Map<string, unknown>();
  const end = new AbortController();
  const watch = line.watch(end.signal);
  await watch.next();
  await line.connect(message => {
    if (message["type"] === "sessions" && Array.isArray(message["sessions"])) {
      screen.clear();
      for (const row of message["sessions"]) if (record(row)) screen.set(String(row["id"]), row["title"]);
    }
    if (message["type"] === "session_updated" && record(message["session"]))
      screen.set(String(message["session"]["id"]), message["session"]["title"]);
  });
  checking = true;
  const probe = line.refresh(end.signal);
  await second.promise;
  far.change(0, true);
  const notice = await watch.next();
  await line.follow(notice.value ?? null, end.signal);
  expect(screen.has(session)).toBe(true);
  await line.follow("n-0", end.signal);
  finish.resolve();
  await probe;
  expect(screen.has(session)).toBe(true);
  expect(screen.get("n-0")).toBe("edited");
  expect(screen.size).toBe(60);
  expect(reads).toBe(6);
  end.abort();
  line.close();
});

test("one hidden permission reaches the alert handler once across wake", async () => {
  const far = new Truth();
  far.last = 5;
  const original = far.page.bind(far);
  const forms: unknown = await Bun.file(new URL("./fixture/forms.json", import.meta.url)).json();
  if (!Array.isArray(forms) || !record(forms[0])) throw new Error("missing permission");
  const event = forms[0]["request"];
  far.page = (from, to) => {
    const page = original(from, to);
    if (Array.isArray(page["events"])) for (const entry of page["events"]) {
      if (record(entry) && entry["position"] === 6) Object.assign(entry, { frame: JSON.stringify({
        type: "runtime", frame: { type: "worker_event", session_id: session, runtime_seq: 6, worker_epoch: "one", event },
      }) });
    }
    return page;
  };
  const line = new Matrix(new Service(far.call));
  quick(line);
  const end = new AbortController();
  const watch = line.watch(end.signal);
  await watch.next();
  let alerts = 0;
  const seen = new Screen();
  await line.connect(message => {
    seen.take(message);
    if (message["type"] === "event" && record(message["envelope"]) &&
        message["envelope"]["kind"] === "permission_request") alerts++;
  });
  await line.bootstrap(session);
  await until(() => far.asked.includes("transcript/follow"));
  line.visible(false);
  far.asked = [];
  far.change(1, true);
  await line.follow((await watch.next()).value ?? null, end.signal);
  await until(() => alerts > 0, 500);
  expect(alerts).toBe(1);
  line.visible(true);
  far.change(1);
  await line.follow((await watch.next()).value ?? null, end.signal);
  await until(() => seen.seen.includes(7));
  expect(seen.seen).toEqual([6, 7]);
  expect(alerts).toBe(1);
  expect(far.asked).toEqual([]);
  end.abort();
  line.close();
});

test("returning to forty changed sessions admits at most four reads", async () => {
  const far = new Truth();
  const line = new Matrix(new Service(far.call));
  const end = new AbortController();
  const release = Promise.withResolvers<void>();
  const ids = Array.from({ length: 40 }, (_, i) => "n-" + String(i));
  let active = 0, peak = 0, completed = 0;
  far.way = async (_, body) => {
    if (body["tag"] === "list")
      return Response.json({ tag: "listing", sessions: ids.map(session => ({ ...far.row(), session })) });
    peak = Math.max(peak, ++active);
    await release.promise;
    active--;
    completed++;
    return Response.json({ tag: "record", summary: { ...far.row(), session: body["session"] }, items: [] });
  };
  await line.connect(() => undefined);
  line.visible(false);
  for (const id of ids) await line.follow(id, end.signal);
  expect(active).toBe(0);
  line.visible(true);
  await until(() => active >= 4);
  release.resolve();
  await until(() => completed === ids.length);
  expect([peak, completed]).toEqual([4, 40]);
  line.close();
});
