import { describe, expect, test } from "bun:test";
import { HEDGE_MS, kindOf, Place, STORE, ways, WRITE_MS } from "./place.ts";

const HOME = "https://gz.next.test";
interface Call { readonly path: string; readonly way: "place" | "direct"; readonly init: RequestInit; readonly at: number; aborted: boolean }
type Reply = Response | "fail" | "hang" | { readonly after: number; readonly reply: Response | "fail" };

const flush = async (): Promise<void> => { for (let i = 0; i < 30; i++) await Promise.resolve(); };
const good = (body = "ok", status = 200): Response =>
  new Response(status === 204 ? null : body, { status, headers: { "matrix-ledger": "a".repeat(24) } });
const gone = (status = 503): Response => new Response("", { status, headers: { "matrix-place": "gz" } });

/** Two networks, a clock and a device that only this test moves. */
class World {
  now = 1_000_000;
  readonly calls: Call[] = [];
  readonly store = new Map<string, string>();
  seen = true;
  near: (call: Call) => Reply = () => good("near");
  far: (call: Call) => Reply = (call) => call.path === "/v1/place" ? good("", 204) : good("far");
  #jobs: { at: number; go: () => void }[] = [];
  readonly storage = {
    getItem: (name: string): string | null => this.store.get(name) ?? null,
    setItem: (name: string, value: string): void => { this.store.set(name, value); },
    removeItem: (name: string): void => { this.store.delete(name); },
  };
  readonly later = (go: () => void, ms: number): (() => void) => {
    const job = { at: this.now + ms, go };
    this.#jobs.push(job);
    return () => { this.#jobs = this.#jobs.filter((other) => other !== job); };
  };
  readonly net = async (input: RequestInfo | URL, init: RequestInit = {}): Promise<Response> => {
    if (typeof input !== "string") throw new Error("an address");
    const way = input.startsWith(HOME) ? "place" : "direct";
    const call: Call = { path: way === "place" ? input.slice(HOME.length) : input, way, init, at: this.now, aborted: false };
    this.calls.push(call);
    const reply = way === "place" ? this.near(call) : this.far(call);
    return new Promise((done, fail) => {
      const give = (what: Response | "fail"): void => { if (what === "fail") fail(new TypeError("network")); else done(what); };
      const signal = init.signal;
      const stop = (): void => { call.aborted = true; fail(signal?.reason); };
      if (signal?.aborted === true) { stop(); return; }
      signal?.addEventListener("abort", stop, { once: true });
      if (reply === "hang") return;
      if (reply instanceof Response || reply === "fail") give(reply);
      else this.later(() => give(reply.reply), reply.after);
    });
  };
  make(): Place { return new Place(this.net, this.storage, this.later, () => this.now, () => this.seen); }
  async pass(ms: number): Promise<void> {
    const end = this.now + ms;
    await flush();
    for (;;) {
      const next = this.#jobs.filter((job) => job.at <= end).toSorted((a, b) => a.at - b.at)[0];
      if (next === undefined) break;
      this.#jobs = this.#jobs.filter((job) => job !== next);
      this.now = Math.max(this.now, next.at);
      next.go();
      await flush();
    }
    this.now = end;
  }
  /** Offered and found good. */
  async up(): Promise<Place> {
    const place = this.make();
    place.offer({ origin: HOME });
    await this.pass(6000);
    expect(place.up).toBe(true);
    this.calls.length = 0;
    return place;
  }
  sent(path: string): readonly string[] { return this.calls.filter((call) => call.path === path).map((call) => call.way); }
}
const text = async (reply: Promise<Response>): Promise<string> => (await reply).text();
const prompt = (operation: string): RequestInit => ({ method: "POST", body: JSON.stringify({ tag: "prompt", operation, text: '{"tag":"list"}' }) });

describe("without an offer", () => {
  test("every call passes as the very same objects, and nothing else happens", async () => {
    const seen: unknown[][] = [];
    const reply = good();
    const world = new World();
    const place = new Place((...args) => { seen.push(args); return Promise.resolve(reply); }, world.storage, world.later, () => world.now);
    const init: RequestInit = { method: "POST", body: "{}", credentials: "same-origin" };
    for (const offer of [undefined, null, {}, { origin: 1 }, { origin: "http://gz.next.test" }, { origin: HOME + "/" }, "x"]) place.offer(offer);
    expect(await place.fetch("/v1/commands", init)).toBe(reply);
    expect(seen).toEqual([["/v1/commands", init]]);
    expect(seen[0]?.[1]).toBe(init);
    await world.pass(3_600_000);
    expect(seen.length).toBe(1);
    expect(world.store.size).toBe(0);
    expect(ways.get(reply)).toBeUndefined();
  });
});

test("only what changes nothing is a read", () => {
  const post = (body: string): RequestInit => ({ method: "POST", body });
  expect(kindOf("/v1/projects")).toBe("read");
  expect(kindOf("/v1/tree?path=a")).toBe("read");
  expect(kindOf("/v1/transcript", post("{}"))).toBe("read");
  expect(kindOf("/v1/commands", post('{"tag":"list"}'))).toBe("read");
  expect(kindOf("/v1/commands", post('{"tag":"lookup","operation":"a"}'))).toBe("read");
  expect(kindOf("/v1/watch", post("{}"))).toBe("stream");
  expect(kindOf("/v1/uploads/abc", { method: "PUT" })).toBe("upload");
  expect(kindOf("/v1/commands", prompt("a"))).toBe("write");
  expect(kindOf("/v1/commands", post('{"tag":"listen"}'))).toBe("write");
  expect(kindOf("/v1/commands", post('{"text":"x","tag":"list"}'))).toBe("write");
  expect(kindOf("/v1/folders", post("{}"))).toBe("write");
  expect(kindOf("/v1/unknown", post("{}"))).toBe("write");
});

describe("an offered place", () => {
  test("is used after two good looks five seconds apart, and keeps the sign-in where it is", async () => {
    const world = new World();
    let signed = false;
    world.near = () => signed ? good("near") : good("no", 401);
    world.far = (call) => { if (call.path === "/v1/place") { signed = true; return good("", 204); } return good("far"); };
    const place = world.make();
    place.offer({ origin: HOME });
    await world.pass(100);
    expect(world.sent("/v1/place")).toEqual(["direct"]);
    expect(place.up).toBe(false);
    expect(await text(place.fetch("/v1/projects"))).toBe("far");
    await world.pass(5000);
    expect(place.up).toBe(true);
    const reply = await place.fetch("/v1/projects", { credentials: "same-origin" });
    expect(await reply.text()).toBe("near");
    expect(ways.get(reply)).toBe("place");
    expect(world.calls.at(-1)?.init.credentials).toBe("include");
    for (const path of ["/v1/me", "/v1/place", "/auth/sign-out", "/assets/a.js"]) {
      await place.fetch(path);
      expect(world.calls.at(-1)?.way).toBe("direct");
    }
    // The next start begins with what is known.
    expect(world.make().up).toBe(true);
    place.clear();
    expect(world.store.size).toBe(0);
    expect(await text(place.fetch("/v1/projects"))).toBe("far");
  });

  test("that refuses this browser is left alone", async () => {
    const world = new World();
    world.near = () => good("no", 401);
    const place = world.make();
    place.offer({ origin: HOME });
    await world.pass(1_200_000);
    expect(place.up).toBe(false);
    // 30, 60, 120, 240, then 300 seconds.
    expect(world.sent("/v1/place").length).toBeLessThanOrEqual(8);
  });
});

describe("a read", () => {
  test("without an answer is asked straight too, and the first answer wins", async () => {
    const world = new World();
    const place = await world.up();
    world.near = (call) => call.path === "/v1/me" ? good() : { after: 4000, reply: good("near") };
    world.far = () => ({ after: 200, reply: good("far") });
    const asked = text(place.fetch("/v1/projects"));
    await world.pass(HEDGE_MS - 1);
    expect(world.sent("/v1/projects")).toEqual(["place"]);
    await world.pass(300);
    expect(await asked).toBe("far");
    expect(world.calls[0]?.aborted).toBe(true);
    expect(place.up).toBe(true);
    // Twice in a row asks whether the place is still there. It is.
    const again = text(place.fetch("/v1/projects"));
    await world.pass(HEDGE_MS + 300);
    expect(await again).toBe("far");
    expect(world.sent("/v1/me")).toEqual(["place"]);
    expect(place.up).toBe(true);
  });

  for (const [what, reply] of [["fails", "fail"], ["gets no line", gone()], ["gets a broken line", gone(502)]] as const)
    test(`that ${what} is answered straight, and the place is down`, async () => {
      const world = new World();
      const place = await world.up();
      world.near = () => reply === "fail" ? reply : reply.clone();
      expect(await text(place.fetch("/v1/projects"))).toBe("far");
      await flush();
      expect(place.up).toBe(false);
      expect(world.sent("/v1/projects")).toEqual(["place", "direct"]);
    });

  test("keeps a refusal and a fault of the service as they are", async () => {
    const world = new World();
    const place = await world.up();
    for (const status of [400, 403, 404, 409, 500, 503]) {
      world.near = () => good("its own", status);
      const reply = await place.fetch("/v1/projects");
      expect([reply.status, await reply.text()]).toEqual([status, "its own"]);
    }
    expect(world.sent("/v1/projects")).toEqual(Array.from({ length: 6 }, () => "place"));
    expect(place.up).toBe(true);
  });

  test("that the page gives up is not asked elsewhere, and says nothing about the place", async () => {
    const world = new World();
    const place = await world.up();
    world.near = () => "hang";
    const end = new AbortController();
    const asked = place.fetch("/v1/projects", { signal: end.signal });
    await flush();
    end.abort(new Error("left"));
    expect(await asked.then(() => "answered", (error: unknown) => error instanceof Error ? error.message : "")).toBe("left");
    await world.pass(10_000);
    expect(world.calls.length).toBe(1);
    expect(place.up).toBe(true);
  });

  test("whose session at the place ended gets a new one, and its answer straight", async () => {
    const world = new World();
    const place = await world.up();
    let signed = false;
    world.near = () => signed ? good("near") : good("no", 401);
    world.far = (call) => { if (call.path === "/v1/place") { signed = true; return good("", 204); } return good("far"); };
    expect(await text(place.fetch("/v1/projects"))).toBe("far");
    await flush();
    expect(place.up).toBe(true);
    expect(await text(place.fetch("/v1/projects"))).toBe("near");
    // Signed out everywhere: the service says so itself.
    world.near = () => good("no", 401);
    world.far = () => good("signed out", 401);
    expect((await place.fetch("/v1/projects")).status).toBe(401);
    await flush();
    expect(place.up).toBe(false);
  });
});

describe("a write", () => {
  test("leaves once. What is lost is reported as lost, and the repeat goes straight", async () => {
    for (const reply of ["fail", gone(502), gone(503)] as const) {
      const world = new World();
      const place = await world.up();
      world.near = () => reply === "fail" ? reply : reply.clone();
      const lost = await place.fetch("/v1/commands", prompt("a")).then(() => "answered", (error: unknown) => error instanceof TypeError ? "lost" : "other");
      expect(lost).toBe("lost");
      expect(world.sent("/v1/commands")).toEqual(["place"]);
      // The journal asks again with the same ID, at once and without waiting for the look.
      expect(await text(place.fetch("/v1/commands", prompt("a")))).toBe("far");
      expect(world.sent("/v1/commands")).toEqual(["place", "direct"]);
      const bodies = world.calls.filter((call) => call.path === "/v1/commands").map((call) => call.init.body);
      expect(bodies[0]).toBe(bodies[1]);
    }
  });

  test("that hangs ends when the place is gone, not before", async () => {
    const world = new World();
    const place = await world.up();
    world.near = (call) => call.path === "/v1/me" ? good() : { after: 9000, reply: good("slow") };
    const slow = text(place.fetch("/v1/commands", prompt("slow")));
    await world.pass(9100);
    expect(await slow).toBe("slow");
    expect(world.sent("/v1/commands")).toEqual(["place"]);
    world.near = () => "hang";
    const from = world.now;
    let end = 0;
    const gone = place.fetch("/v1/commands", prompt("b")).then(() => "answered", () => { end = world.now; return "lost"; });
    await world.pass(20_000);
    expect(await gone).toBe("lost");
    expect(end - from).toBe(WRITE_MS + 2500);
    expect(place.up).toBe(false);
    expect(world.sent("/v1/commands")).toEqual(["place", "place"]);
  });

  test("that the guard refused before reading goes straight, and only then", async () => {
    const world = new World();
    const place = await world.up();
    world.near = () => good("no", 401);
    expect(await text(place.fetch("/v1/commands", prompt("a")))).toBe("far");
    expect(world.sent("/v1/commands")).toEqual(["place", "direct"]);
  });

  test("as an upload keeps the limit of its caller", async () => {
    const world = new World();
    const place = await world.up();
    world.near = () => ({ after: 60_000, reply: good("stored") });
    const stored = text(place.fetch("/v1/uploads/abc", { method: "PUT", body: "x" }));
    await world.pass(60_001);
    expect(await stored).toBe("stored");
    expect(world.calls.length).toBe(1);
  });
});

describe("a stream", () => {
  const open = (world: World): ReadableStreamDefaultController<Uint8Array>[] => {
    const all: ReadableStreamDefaultController<Uint8Array>[] = [];
    world.near = (call) => call.path === "/v1/me" ? good() :
      new Response(new ReadableStream<Uint8Array>({ start: (out) => { all.push(out); } }), { headers: { "matrix-ledger": "l" } });
    return all;
  };
  test("that says nothing for too long asks for the place, and ends with it", async () => {
    const world = new World();
    const place = await world.up();
    const [watch] = [open(world)];
    const reply = await place.fetch("/v1/watch", { method: "POST", body: "{}" });
    const follow = await place.fetch("/v1/transcript/follow", { method: "POST", body: "{}" });
    const reader = reply.body?.getReader(), quiet = follow.body?.getReader();
    if (reader === undefined || quiet === undefined) throw new Error("no body");
    watch[0]?.enqueue(new Uint8Array([1]));
    expect((await reader.read()).value).toEqual(new Uint8Array([1]));
    const next = reader.read().then(() => "read", () => "ended"), other = quiet.read().then(() => "read", () => "ended");
    await world.pass(13_000);
    expect(world.sent("/v1/me")).toEqual(["place"]);
    expect(place.up).toBe(true);
    world.near = () => "hang";
    await world.pass(16_000);
    expect(place.up).toBe(false);
    // The body of a real answer ends with its signal. Here the signal is enough.
    expect(world.calls.filter((call) => call.path !== "/v1/me").every((call) => call.init.signal?.aborted === true)).toBe(true);
    watch[0]?.error(new Error("cut")); watch[1]?.error(new Error("cut"));
    expect([await next, await other]).toEqual(["ended", "ended"]);
  });
  test("that was opened straight stays there when the place is back", async () => {
    const world = new World();
    const place = await world.up();
    world.near = () => "fail";
    const reply = await place.fetch("/v1/watch", { method: "POST", body: "{}" });
    world.near = () => good("near");
    await world.pass(40_000);
    expect(place.up).toBe(true);
    expect(await reply.text()).toBe("far");
    expect(world.calls.filter((call) => call.path === "/v1/watch" && call.way === "direct" && call.init.signal?.aborted === true).length).toBe(0);
  });
});

describe("a return", () => {
  test("needs two quick looks, waits longer each time, and only while someone looks", async () => {
    const world = new World();
    const place = await world.up();
    world.near = () => "fail";
    await place.fetch("/v1/projects");
    await flush();
    world.calls.length = 0;
    await world.pass(29_000);
    expect(world.calls.length).toBe(0);
    await world.pass(600_000);
    const at = world.calls.map((call) => call.at);
    expect(at.slice(1).map((time, i) => Math.round((time - (at[i] ?? 0)) / 1000))).toEqual([60, 120, 240]);
    world.seen = false;
    world.calls.length = 0;
    world.near = () => good("near");
    await world.pass(900_000);
    expect(world.calls.length).toBe(0);
    world.seen = true;
    place.returned();
    await world.pass(6000);
    expect(place.up).toBe(true);
    // A slow place is no gain.
    world.near = () => "fail";
    await place.fetch("/v1/projects");
    world.near = () => ({ after: 2100, reply: good("near") });
    await world.pass(900_000);
    expect(place.up).toBe(false);
    // The long leg alone takes more than a second now and then.
    world.near = () => ({ after: 1900, reply: good("near") });
    place.returned();
    await world.pass(15_000);
    expect(place.up).toBe(true);
  });

  test("of a place that keeps failing comes ever later, and quickly again once it was steady", async () => {
    const world = new World();
    const place = await world.up();
    const times: number[] = [];
    for (let i = 0; i < 5; i++) {
      world.near = () => "fail";
      await place.fetch("/v1/projects");
      await flush();
      expect(place.up).toBe(false);
      world.near = () => good("near");
      const from = world.now;
      while (!place.up) await world.pass(1000);
      times.push(Math.round((world.now - from) / 1000));
    }
    expect(times).toEqual([35, 65, 125, 245, 305]);
    await world.pass(700_000);
    world.near = () => "fail";
    await place.fetch("/v1/projects");
    world.near = () => good("near");
    await world.pass(36_000);
    expect(place.up).toBe(true);
  });

  test("is known in the other tab, and so is a failure", async () => {
    const world = new World();
    const one = await world.up(), two = world.make();
    expect(two.up).toBe(true);
    world.near = (call) => call.path === "/v1/commands" ? "hang" : "fail";
    const waiting = two.fetch("/v1/commands", prompt("two")).then(() => "answered", () => "lost");
    await one.fetch("/v1/projects");
    await flush();
    two.reload();
    expect(two.up).toBe(false);
    // What the other tab still waits for ends now, and never leaves again.
    expect(await waiting).toBe("lost");
    expect(world.sent("/v1/commands")).toEqual(["place"]);
    one.clear();
    two.reload();
    expect(await text(two.fetch("/v1/projects"))).toBe("far");
  });
});

test("200 random lines: a write never leaves twice, a read always gets its answer, and nothing flaps", async () => {
  for (let seed = 1; seed <= 200; seed++) {
    let n = seed * 7919;
    const random = (most: number): number => { n = (n * 48_271) % 2_147_483_647; return n % most; };
    const world = new World();
    const place = await world.up();
    let weather = 0;
    world.near = (call) => {
      if (weather === 0) return { after: 80 + random(400), reply: good("near") };
      switch (random(7)) {
        case 0: return "fail";
        case 1: return "hang";
        case 2: return gone(502 + random(3));
        case 3: return { after: random(9000), reply: "fail" };
        case 4: return { after: random(9000), reply: good("near") };
        case 5: return call.path === "/v1/me" ? "fail" : { after: random(3000), reply: gone() };
        default: return { after: random(300), reply: good("near") };
      }
    };
    world.far = (call) => call.path === "/v1/place" ? good("", 204) : { after: 230 + random(900), reply: good("far") };
    let changes = 0, before = true;
    const reads: Promise<string>[] = [];
    const from = world.now;
    for (let step = 0; step < 40; step++) {
      if (random(8) === 0) weather = random(2);
      if (random(3) === 0) void place.fetch("/v1/commands", prompt(`${seed}-${step}`)).catch(() => undefined);
      else reads.push(text(place.fetch(`/v1/tree?path=${step}`)));
      await world.pass(random(20_000));
      const kept: unknown = JSON.parse(world.store.get(STORE) ?? "{}");
      const up = typeof kept === "object" && kept !== null && "up" in kept && kept.up === true;
      if (up !== before) { changes++; before = up; }
    }
    await world.pass(120_000);
    const operations = world.calls.filter((call) => call.path === "/v1/commands").map((call) => JSON.stringify(call.init.body));
    expect(new Set(operations).size).toBe(operations.length);
    for (const answer of await Promise.all(reads)) expect(["near", "far"]).toContain(answer);
    // Each way down costs at least 30 seconds before the way up.
    expect(changes).toBeLessThanOrEqual(2 * Math.ceil((world.now - from) / 35_000) + 1);
  }
});
