import { matcher, fieldAt, readObject, textBody, invokeHook } from "./fixture/inspect.ts";
// Ways there and back that a person waits for. A slow line makes each of them
// half a second or more, so none may come back unnoticed. The same cases in
// seconds: tests/slow-line.
import { expect, test } from "bun:test";
import { record } from "../crates/service/contract.generated.ts";
import { bring, searchAll, wanted } from "../install/find-guard.ts";
import { Following } from "./following.ts";
import { Matrix, Pages } from "./line.ts";
import { Presses } from "./pressed.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const session = "n-long";
const row = (id: string, last: number) => ({
  title: id, created_ms: 1, changed_ms: 2, activity: "idle", approvals: 0, questions: 0,
  queued: 0, last, session: id, provider: "codex", start: { tag: "ready" },
});
const said = (position: number, turn = 100, text = "word ") => ({
  position,
  frame: JSON.stringify({ type: "runtime", frame: {
    type: "worker_event", session_id: session, runtime_seq: position, worker_epoch: "one",
    event: position % turn === 0
      ? { event: "turn_ended", turn_id: "t", stop_reason: "EndTurn" }
      : { event: "update", update: { sessionUpdate: "agent_message_chunk", messageId: `m${String(Math.floor(position / turn))}`, content: { type: "text", text } } },
  } }),
});

interface Ask { readonly path: string; readonly body: Json; readonly reads: string; readonly way: number }

/** A service whose answers all take one way there and back. */
class Far {
  length = 0;
  sessions = 3;
  turn = 100;
  asked: Ask[] = [];
  items: Json[] = [];
  mark: string | undefined;
  refused = "";
  stopped = 10;
  #way = 0;
  readonly #open: (() => void)[] = [];
  #stream: ReadableStreamDefaultController<Uint8Array> | undefined;
  readonly call = async (path: string, init: RequestInit): Promise<Response> => {
    const body: unknown = typeof init.body === "string" ? readObject(init.body) : {};
    if (!record(body)) throw new Error("body");
    this.asked.push({ path, body, reads: new Headers(init.headers).get("matrix-reads") ?? "", way: this.#way });
    await new Promise<void>((resolve) => this.#open.push(resolve));
    if (init.method === "PUT") {
      if (this.refused === path) return new Response(null, { status: 400 });
      const bytes = init.body instanceof Uint8Array ? init.body.length : 0;
      return Response.json({ digest: path.split("/").at(-1), bytes, media: new Headers(init.headers).get("content-type") });
    }
    return this.#answer(path, body);
  };
  /** Runs it and counts how often everything had to wait for the service. */
  async trips(run: Promise<unknown>): Promise<number> {
    let done = false;
    let failed: unknown;
    run.then(() => { done = true; }, (error: unknown) => { done = true; failed = error; });
    const deadline = performance.now() + 4000;
    for (let count = 0; ; ) {
      this.#way = count;
      for (let i = 0; i < 20; i++) await new Promise((resolve) => setImmediate(resolve));
      if (failed !== undefined) throw failed;
      if (done) return count;
      if (count > 200 || performance.now() >= deadline) throw new Error("no end");
      // Idle ticks are timer waits, not network trips.
      if (this.#open.length === 0) {
        await new Promise((resolve) => setTimeout(resolve, 1));
        continue;
      }
      count++;
      for (const answer of this.#open.splice(0)) answer();
    }
  }
  /** Lets the page go on until this is so, or for as long as nothing comes. */
  async until(ready: () => boolean): Promise<void> {
    for (let i = 0; i < 300 && !ready(); i++) await this.trips(new Promise((resolve) => setTimeout(resolve, 5)));
  }
  /** Lets what is under way end, so that it does not count for the next. */
  async rest(): Promise<void> {
    await this.trips(new Promise((resolve) => setTimeout(resolve, 20)));
    this.asked = [];
  }
  grow(line: Json): void {
    this.#stream?.enqueue(new TextEncoder().encode(JSON.stringify(line) + "\n"));
  }
  end(): void {
    this.#stream?.close();
  }
  page(from: number, to: number): Json {
    return {
      events: Array.from({ length: Math.max(0, to - from + 1) }, (_, i) => said(from + i, this.turn)),
      first: 1, last: this.length,
    };
  }
  history(after = 0, order?: number): Json {
    const items = this.items.slice(after, after + 32);
    const next = after + items.length;
    return {
      tag: "record", summary: { ...row(session, this.length), ...(order === undefined ? {} : { order }) }, items,
      ...(this.mark === undefined ? {} : { pause_mark: this.mark }),
      ...(next < this.items.length ? { next: { position: next } } : {}),
    };
  }
  #answer(path: string, body: Json): Response {
    const cursor = record(body["after"]) ? Number(body["after"]["position"]) : 0;
    switch (path) {
      case "/v1/transcript": {
        if (typeof body["after"] === "number")
          return Response.json(this.page(body["after"] + 1, Math.min(this.length, body["after"] + 128)));
        const before = Number(body["before"] ?? this.length + 1);
        return Response.json(this.page(Math.max(1, before - 128), before - 1));
      }
      case "/v1/transcript/follow":
        return new Response(new ReadableStream<Uint8Array>({ start: (controller) => { this.#stream = controller; } }));
    }
    if (body["tag"] === "list") {
      const rows = Array.from({ length: this.sessions }, (_, i) => row(i === 0 ? session : `n-${String(i)}`, this.length));
      const page = rows.slice(cursor, cursor + 200);
      const next = cursor + page.length;
      return Response.json({ tag: "listing", sessions: page, ...(next < rows.length ? { next: { position: next } } : {}) });
    }
    if (body["tag"] === "stop") return Response.json({ tag: "accepted", session, operation: body["operation"] }, { headers: { "matrix-order": String(this.stopped) } });
    if (body["tag"] === "history") return Response.json(this.history(cursor));
    return Response.json({ tag: "error", field: "", rule: "unexpected " + textBody(body["tag"]), value: "" }, { status: 400 });
  }
}
/** Opens the conversation and says where the part begins that the page got. */
async function begin(far: Far, line: Matrix): Promise<number> {
  const opened = line.bootstrap(session);
  await far.trips(opened);
  await far.rest();
  const messages = (await opened)?.["messages"];
  if (!Array.isArray(messages) || !record(messages[0]) || !Array.isArray(messages[0]["events"])) throw new Error("no events");
  return Number(fieldAt(messages[0]["events"][0], "seq"));
}
const kinds = (far: Far) => far.asked.map(({ path, body }) => path.slice(4) + (body["tag"] === undefined ? "" : " " + textBody(body["tag"])));

test("list cursors leave the question page directory callable", async () => {
  const far = new Far();
  far.length = 2;
  const line = new Matrix(new Service(far.call));
  await far.trips(line.connect(() => undefined));
  const directory = line.pages({
    session, source: session, root: undefined, previous: false, before: Infinity, after: 0, limit: 64,
  }, new AbortController().signal);
  await far.trips(directory);
  expect(await directory).toEqual({ total: 0, exact: true, pages: [], next_before_seq: null });
  line.close();
});

test("a list of 1000 sessions takes one way once its pages are known", async () => {
  const far = new Far();
  far.sessions = 1000;
  const kept: string[] = [];
  const pages = () => new Pages({ load: () => kept.at(-1) ?? null, save: (text) => void kept.push(text) });
  const open = async (early: boolean) => {
    const line = new Matrix(new Service(far.call));
    line.listPages = pages();
    if (early) line.early(far.call);
    const messages: Json[] = [];
    const trips = await far.trips(line.connect((message) => messages.push(message)));
    const list = messages.find((message) => message["type"] === "sessions");
    expect(list?.["sessions"]).toHaveLength(1000);
    far.asked = [];
    return trips;
  };
  expect(await open(false)).toBe(5);
  expect(await open(false)).toBe(1);
  expect(await open(true)).toBe(1);
});

test("opening a session takes one way, and its history leaves the answers out", async () => {
  const far = new Far();
  far.length = 1000;
  far.items = [{ prompt: "p", text: "x", state: { tag: "delivered", reply: "" } }];
  const line = new Matrix(new Service(far.call));
  await far.trips(line.connect(() => undefined));
  await far.rest();
  expect(await far.trips(line.bootstrap(session))).toBeLessThanOrEqual(1);
  const history = far.asked.filter(({ body }) => body["tag"] === "history");
  expect(history).toHaveLength(1);
  expect(history[0]?.reads.split(",")).toContain("brief");
  line.close();
});

test("opening in the middle of a long answer does not walk back page by page", async () => {
  const far = new Far();
  far.length = 900;
  far.turn = 5000;
  const line = new Matrix(new Service(far.call));
  await far.trips(line.connect(() => undefined));
  await far.rest();
  const opened = line.bootstrap(session);
  expect(await far.trips(opened)).toBeLessThanOrEqual(5);
  const messages = (await opened)?.["messages"];
  if (!Array.isArray(messages)) throw new Error("no messages");
  expect(messages[0]).toMatchObject({ events: Array.from({ length: 900 }, (_, i) => ({ seq: i + 1 })) });
  const befores = far.asked.flatMap(({ body }) => typeof body["before"] === "number" ? [body["before"]] : []);
  expect(new Set(befores).size).toBe(befores.length);
  line.close();
});

test("finished messages are read once", async () => {
  const far = new Far();
  far.length = 10;
  far.items = Array.from({ length: 100 }, (_, i) => ({ prompt: `p${String(i)}`, text: "x", state: { tag: "delivered", reply: "" } }));
  const line = new Matrix(new Service(far.call));
  await far.trips(line.connect(() => undefined));
  await far.trips(line.bootstrap(session));
  await far.rest();
  await far.trips(line.changed(session));
  expect(kinds(far).filter((kind) => kind.endsWith("history"))).toHaveLength(1);
  line.close();
});

test("a thousand missed frames take two ways, not eight", async () => {
  const far = new Far();
  far.length = 100;
  const line = new Matrix(new Service(far.call));
  const seen: number[] = [];
  await far.trips(line.connect((message) => {
    if (record(message["envelope"])) seen.push(Number(message["envelope"]["seq"]));
  }));
  await far.trips(line.bootstrap(session));
  await far.rest();
  far.length = 700;
  expect(await far.trips(line.changed(session))).toBeLessThanOrEqual(3);
  expect(seen).toEqual(Array.from({ length: 600 }, (_, i) => 101 + i));
  line.close();
});

test("an answer that grows and a message that was taken ask nothing", async () => {
  const far = new Far();
  far.length = 50;
  const line = new Matrix(new Service(far.call));
  const messages: Json[] = [];
  const signal = new AbortController().signal;
  line.looking = () => session;
  line.grows = true;
  await far.trips(line.connect((message) => messages.push(message)));
  await far.trips(line.bootstrap(session));
  await far.rest();
  for (let n = 51; n <= 60; n++) {
    far.length = n;
    far.grow({ page: far.page(n, n) });
    await far.trips(line.follow(session, signal));
  }
  far.items = [{ prompt: "p", text: "hello", state: { tag: "running" } }];
  far.grow({ page: far.page(1, 0), record: far.history() });
  await far.trips(line.follow(session, signal));
  const count = () => messages.filter((message) => record(message["envelope"])).length;
  await far.until(() => count() >= 10);
  expect(kinds(far)).toEqual([]);
  const seen = messages.flatMap((message) => record(message["envelope"]) ? [message["envelope"]["seq"]] : []);
  expect(seen).toEqual([51, 52, 53, 54, 55, 56, 57, 58, 59, 60]);
  // A line that does not fit is never shown. The page reads instead.
  far.length = 70;
  far.grow({ page: far.page(65, 70) });
  const all = () => messages.flatMap((message) => record(message["envelope"]) ? [message["envelope"]["seq"]] : []);
  await far.until(() => all().length >= 20);
  expect(kinds(far)).toContain("transcript");
  expect(all()).toEqual(Array.from({ length: 20 }, (_, i) => 51 + i));
  line.close();
});

test("Stop is one way while the stream shows what came of it", async () => {
  const far = new Far();
  far.length = 10;
  const running = { prompt: "p", text: "hello", state: { tag: "running" } };
  far.items = [running];
  const line = new Matrix(new Service(far.call));
  line.looking = () => session;
  line.grows = true;
  await far.trips(line.connect(() => undefined));
  await far.trips(line.bootstrap(session));
  await far.rest();
  const stop = () => far.trips(line.receive({ type: "cancel", session_id: session }));
  const pressed = stop();
  far.items = [{ ...running, state: { tag: "delivered", reply: "" } }];
  // Any change before the Stop is no proof of it.
  far.grow({ page: far.page(1, 0), record: far.history(0, 9), order: 9 });
  far.grow({ page: far.page(1, 0), record: far.history(0, 11), order: 11 });
  expect(await pressed).toBe(1);
  expect(kinds(far)).toEqual(["commands stop"]);
  // A stream that says nothing is not believed: the page reads.
  far.items = [running];
  far.grow({ page: far.page(1, 0), record: far.history(0, 12), order: 12 });
  await far.rest();
  far.stopped = 13;
  const silent = line.receive({ type: "cancel", session_id: session });
  for (let i = 0; i < 30; i++) await far.trips(new Promise((resolve) => setTimeout(resolve, 20)));
  await silent;
  expect(kinds(far)).toContain("commands history");
  line.close();
});

test("an answer read ahead and the stream only hand on a Stop, with its ledger", async () => {
  const far = new Far();
  far.length = 10;
  far.mark = "a".repeat(64);
  const presses = new Presses(() => undefined, () => undefined);
  const line = new Matrix(new Service(far.call), undefined, undefined, undefined, undefined, undefined, presses);
  const ledger = "c".repeat(24);
  line.origin = () => ledger;
  line.looking = () => session;
  line.grows = true;
  const messages: Json[] = [];
  const holds = () => messages.flatMap(({ type, session: row }) => type === "session_updated" && record(row) ? [row["matrix_hold"]] : []);
  const nothing = presses.press(session).pause_mark;
  line.earlyConversation(session);
  await far.until(() => kinds(far).length >= 2);
  await far.trips(line.connect((message) => messages.push(message)));
  const opened = line.bootstrap(session);
  await far.trips(opened);
  const shown = (await opened)?.["messages"];
  expect(shown).toContainEqual(expect.objectContaining({ type: "session_updated", session: matcher(expect.objectContaining({ matrix_ledger: ledger })) }));
  expect(JSON.stringify(shown)).toContain(`"matrix_hold":"${far.mark}"`);
  // Let the fake accept the follow request before sending its first line.
  await far.rest();
  far.mark = "b".repeat(64);
  far.grow({ page: far.page(1, 0), record: far.history() });
  await far.until(() => holds().includes("b".repeat(64)));
  expect(holds()).toContain("b".repeat(64));
  // The page says what it shows. Nothing here did.
  expect(presses.press(session).pause_mark).toBe(nothing);
  line.close();
});

test("an answer of another ledger that was asked for early is not taken", async () => {
  const far = new Far();
  far.length = 10;
  const service = new Service(far.call, undefined, () => { throw new Error("The service was restored."); });
  (service.early("/v1/transcript", { session, limit: 128 }) ?? Promise.resolve()).catch(error => globalThis.reportError(error));
  await far.until(() => kinds(far).length >= 1);
  const taken = service.transcript(session, {});
  taken.catch(() => undefined);
  await far.until(() => false);
  await expect(taken).rejects.toThrow("restored");
  expect(kinds(far)).toEqual(["transcript"]);
});

test("reading back 2500 frames needs few answers, none of them twice", async () => {
  const far = new Far();
  far.length = 2500;
  const line = new Matrix(new Service(far.call));
  await far.trips(line.connect(() => undefined));
  let before: unknown = await begin(far, line);
  const first = Number(before);
  const seen: number[] = [];
  let answers = 0;
  let trips = 0;
  while (typeof before === "number") {
    const answer = line.older(session, before);
    trips += await far.trips(answer);
    const page = await answer;
    const events = page["events"];
    if (!Array.isArray(events)) throw new Error("no events");
    seen.unshift(...events.map((event: Json) => Number(event["seq"])));
    before = page["next_before_seq"];
    answers++;
  }
  expect(seen).toEqual(Array.from({ length: first - 1 }, (_, i) => i + 1));
  expect(answers).toBeLessThanOrEqual(6);
  expect(trips).toBeLessThanOrEqual(10);
  const befores = far.asked.flatMap(({ body }) => typeof body["before"] === "number" ? [body["before"]] : []);
  expect(new Set(befores).size).toBe(befores.length);
  // The service reads four pages at once for one person.
  line.close();
});

test("the way to one old message is one answer, from where the page really begins", async () => {
  const far = new Far();
  far.length = 2500;
  const line = new Matrix(new Service(far.call));
  await far.trips(line.connect(() => undefined));
  await begin(far, line);
  const { signal } = new AbortController();
  // The page kept more over a reload than this line has read.
  const kept = 1800;
  let there = false;
  const reach = line.reach(session, 5, signal).then(() => { there = true; });
  expect(there).toBe(false);
  // It gives up after some seconds and asks the same again.
  const given = line.older(session, kept);
  const again = line.older(session, kept);
  expect(await far.trips(Promise.all([given, reach]))).toBeLessThanOrEqual(6);
  const events = (await again)["events"];
  if (!Array.isArray(events)) throw new Error("no events");
  expect(events.map((event: Json) => event["seq"])).toEqual(Array.from({ length: kept - 1 }, (_, i) => i + 1));
  const befores = far.asked.flatMap(({ body }) => typeof body["before"] === "number" ? [body["before"]] : []);
  expect(Math.max(...befores)).toBe(kept);
  expect(new Set(befores).size).toBe(befores.length);
  expect(there).toBe(true);
  line.close();
});

test("a message nobody wants any more is not read back to", async () => {
  const far = new Far();
  far.length = 2500;
  const line = new Matrix(new Service(far.call));
  await far.trips(line.connect(() => undefined));
  await begin(far, line);
  const end = new AbortController();
  const reach = line.reach(session, 5, end.signal);
  end.abort();
  await expect(reach).rejects.toThrow("Not wanted");
  const answer = line.older(session, 2000);
  await far.trips(answer);
  expect((await answer)["next_before_seq"]).toBeGreaterThan(1700);
  line.close();
});

test("a sign of life of the watch asks nothing", async () => {
  const far = new Far();
  const line = new Matrix(new Service(async (path, init) => {
    if (path !== "/v1/watch") return far.call(path, init);
    expect(new Headers(init.headers).get("matrix-reads")?.split(",")).toContain("beat");
    return new Response('{"beat":true}\n{"beat":true}\n{}\n');
  }));
  await far.trips(line.connect(() => undefined));
  const seen: unknown[] = [];
  for await (const notice of line.watch(new AbortController().signal)) seen.push(notice);
  // The greeting, a sign of life, and a change of the list.
  expect(seen).toEqual([null, "beat", null]);
});

test("any number of notices during a read ask for one more", async () => {
  const reads: string[] = [];
  const open = new Map<string, () => void>();
  const following = new Following((key) => {
    reads.push(key);
    return new Promise((resolve) => open.set(key, resolve));
  }, () => { throw new Error("failed"); }, (key) => key === "n-seen");
  for (let i = 0; i < 10; i++) following.take("n-1");
  following.take("n-2");
  expect(reads).toEqual(["n-1", "n-2"]);
  open.get("n-1")?.();
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(reads).toEqual(["n-1", "n-2", "n-1"]);
  for (const id of ["n-3", "n-4", "n-5", "n-seen"]) following.take(id);
  expect(reads).toHaveLength(5);
  open.get("n-2")?.();
  await new Promise((resolve) => setTimeout(resolve, 0));
  // Whoever looks at it waits for it.
  expect(reads.at(-1)).toBe("n-seen");
  following.end();
});

test("a search goes back until something is found, and never says so too early", async () => {
  const asked: (number | undefined)[] = [];
  const answers = [{ found: [], before: 900 }, { found: [], before: 400 }, { found: [{ position: 7, person: true, text: "x" }] }];
  const finder = {
    search: async (_: string, __: string, before: number | undefined) => {
      asked.push(before);
      return answers[asked.length - 1] ?? { found: [] };
    },
    reach: async () => undefined,
  };
  const { signal } = new AbortController();
  expect((await searchAll(finder, session, "x", undefined, signal)).found).toHaveLength(1);
  expect(asked).toEqual([undefined, 900, 400]);
  const stuck = { ...finder, search: async () => ({ found: [], before: 900 }) };
  await expect(searchAll(stuck, session, "x", 900, signal)).rejects.toThrow("advance");
  expect([wanted(" a  b "), wanted("#12"), wanted("7"), wanted("x")]).toEqual(["a b", undefined, undefined, undefined]);
});

test("four pictures take two ways, and the message waits for each of them", async () => {
  const far = new Far();
  const line = new Matrix(new Service(far.call), { getItem: () => null, setItem: () => undefined }, 10, 0);
  const messages: Json[] = [];
  await far.trips(line.connect((message) => messages.push(message), { uploads: true }));
  const send = (...data: string[]) => {
    far.asked = [];
    return far.trips(line.receive({
      type: "submit", session_id: session, cmid: data.join(""), text: "look",
      content: data.map((data) => ({ type: "image", mimeType: "image/png", data })),
    }));
  };
  const prompt = () => far.asked.findIndex(({ body }) => body["tag"] === "prompt");
  await send("AQID", "AQIE", "AQIF", "AQIG");
  expect(prompt()).toBe(4);
  expect(far.asked.slice(0, 5).map(({ way }) => way)).toEqual([0, 0, 1, 1, 2]);
  const [first, second] = far.asked;
  // One of them is refused: nothing is sent.
  far.refused = second?.path ?? "";
  await send("AQID", "AQIE");
  expect(first?.path).not.toBe(second?.path);
  expect(prompt()).toBe(-1);
  expect(messages.at(-1)).toMatchObject({ outcome: "rejected" });
  line.close();
});

test("a page that dropped its question for older messages is asked again", async () => {
  const before = globalThis.CSS;
  Object.assign(globalThis, { CSS: { escape: (text: string) => text } });
  try {
    let answered = (): void => undefined;
    const read = new Promise<void>((resolve) => { answered = resolve; });
    // Like the page: "oldest" asks nothing any more, a new gesture does.
    let shows = false;
    const scroller = Object.assign(new EventTarget(), { dataset: { transcriptSession: session }, querySelector: () => shows ? {} : null });
    scroller.addEventListener("touchstart", () => { shows = true; answered(); });
    scroller.addEventListener("cowboy:desktop-transcript-nav", (event) => {
      if(!(event instanceof CustomEvent))throw Error("Missing navigation");
      const request=fieldAt(event.detail,"request");
      if(request != null) invokeHook(fieldAt(request,"onSettled"));
    });
    const finder = { search: () => Promise.reject(new Error("not asked")), reach: () => read };
    await bring(finder, scroller, { position: 7, person: true, text: "x" }, AbortSignal.timeout(4000));
    expect(shows).toBe(true);
  } finally {
    Object.assign(globalThis, { CSS: before });
  }
});

test("the pages of a conversation by question are still answered", async () => {
  const far = new Far();
  far.length = 10;
  const line = new Matrix(new Service(far.call));
  await far.trips(line.connect(() => undefined));
  const ask = { session, source: session, root: undefined, previous: false, before: Infinity, after: 0, limit: 64 };
  const answer = line.pages(ask, new AbortController().signal);
  await far.trips(answer);
  expect(await answer).toBeDefined();
  line.close();
});

test("returning to a painted conversation resumes at its cursor before the first notice", async () => {
  const far = new Far();
  far.length = 50;
  const line = new Matrix(new Service(far.call));
  const seen: number[] = [];
  line.grows = true;
  await far.trips(line.connect(message => {
    if (record(message["envelope"])) seen.push(Number(message["envelope"]["seq"]));
  }));
  await begin(far, line);
  // open_session precedes the DOM change. The page already has the rows
  // and will not ask for another snapshot on this switch.
  line.looking = () => "n-other";
  line.select(session);
  await far.trips(Promise.resolve());
  expect(far.asked.map(a => [a.path, a.body["after"]])).toEqual([["/v1/transcript/follow", 50]]);
  await far.rest();
  line.looking = () => session;
  far.length = 52;
  far.grow({ page: far.page(51, 52) });
  await far.trips(line.follow(session, new AbortController().signal));
  await far.until(() => seen.length === 2);
  expect(seen).toEqual([51, 52]);
  expect(kinds(far)).toEqual([]);
  line.close();
});
