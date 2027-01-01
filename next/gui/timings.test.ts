import { matcher, textBody, objects, required } from "./fixture/inspect.ts";
import { afterEach, beforeEach, expect, test } from "bun:test";
import { decodeBatch, Refusal } from "../crates/timings/contract.generated.ts";
import { record } from "../crates/service/contract.generated.ts";
import { download } from "./link.ts";
import { about, template, Timings } from "./timings.ts";

const originals = new Map<string, PropertyDescriptor | undefined>();
const stub = (name: string, value: unknown): void => {
  if (!originals.has(name)) originals.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
  Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
};
let store: Map<string, string>;
let page: EventTarget & { hidden: boolean };
let ahead = 0;
beforeEach(() => {
  store = new Map();
  ahead = 0;
  page = Object.assign(new EventTarget(), { hidden: false });
  stub("document", page);
  stub("localStorage", {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, text: string) => void store.set(key, text),
    removeItem: (key: string) => void store.delete(key),
  });
  // The page's clock can jump. A report leaves within a few real milliseconds.
  const clock = performance.now.bind(performance);
  stub("performance", { now: () => clock() + ahead, timeOrigin: performance.timeOrigin, getEntriesByType: () => [], getEntriesByName: () => [] });
  const wait = globalThis.setTimeout;
  stub("setTimeout", (run: () => void, ms = 0) => wait(run, ms / 500));
  stub("PerformanceObserver", undefined);
  stub("navigator", { userAgent: "Mozilla/5.0 (iPhone) AppleWebKit/605 Safari/604", maxTouchPoints: 5, onLine: true });
});
afterEach(() => {
  for (const [name, value] of originals)
    if (value === undefined) Reflect.deleteProperty(globalThis, name);
    else Object.defineProperty(globalThis, name, value);
  originals.clear();
});
const until = async (done: () => boolean): Promise<void> => {
  const end = Date.now() + 2000;
  while (!done()) {
    if (Date.now() > end) throw new Error("did not happen");
    await Bun.sleep(1);
  }
};
type Row = Readonly<Record<string, unknown>>;
/** What the service would take over of the reports. */
const rows = (reports: readonly string[]): Row[] => reports.flatMap((text) => {
  const batch = decodeBatch(JSON.parse(text));
  if (batch instanceof Refusal) throw new Error(batch.field + " " + batch.rule);
  return batch.events.map((event): Row => ({ ...event }));
});
/** A service with a line, and the reports it got. */
function service(answer: (path: string, init: RequestInit) => Promise<Response> | Response) {
  const reports: string[] = [], asked: Headers[] = [];
  let status = 204;
  const net = async (input: RequestInfo | URL, init: RequestInit = {}): Promise<Response> => {
    if (input === "/v1/timings") {
      if (status === 0) throw new TypeError("no network");
      if (status === 204) reports.push(textBody(init.body));
      return new Response(null, { status });
    }
    asked.push(new Headers(init.headers));
    return answer(input instanceof Request ? input.url : input.toString(), init);
  };
  return { net, reports, asked, fail: (next:number) => { status = next; } };
}
const start = (net: ReturnType<typeof service>["net"]): Timings => {
  const timings = new Timings(net, "abc123");
  timings.offer(true);
  timings.lineOpens();
  timings.lineOpened();
  return timings;
};

test("without the offer a request leaves as it is and nothing is kept", async () => {
  const seen: unknown[] = [];
  const timings = new Timings(async (...all) => { seen.push(...all); return new Response("x"); }, "");
  const init = { method: "POST", body: "{}" };
  await timings.fetch("/v1/transcript", init);
  timings.appOpens();
  timings.lineOpens();
  timings.lineOpened();
  timings.lineCloses("lost", 5);
  expect(Reflect.get(timings.monitor, "enabled")).toBe(false);
  page.hidden = true;
  page.dispatchEvent(new Event("visibilitychange"));
  expect(seen).toEqual(["/v1/transcript", init]);
  expect(seen[1]).toBe(init);
  expect(store.size).toBe(0);
});

test("an address becomes a template and a body gives IDs only", () => {
  expect(template("/v1/transcript/follow")).toBe("transcript/follow");
  expect(template("/v1/uploads/0af7651916cd?name=holiday")).toBe("uploads/id");
  expect(template("/v1/account/work-account")).toBe("account/id");
  expect(template("/assets/main.js")).toBeUndefined();
  const text = 'see {"session":"n-other","tag":"stop"} ' + "x".repeat(5000);
  expect(about("commands", JSON.stringify({ tag: "prompt", operation: "op-1", session: "n-1", text })))
    .toEqual({ kind: "prompt", session: "n-1", operation: "op-1" });
  expect(about("commands", JSON.stringify({ text, tag: "prompt" }))).toEqual({ kind: "prompt" });
  expect(about("transcript", '{"session":"n-1","limit":128,"before":7}')).toEqual({ kind: "older", session: "n-1" });
});

test("a switch, its reads and their headers share one id", async () => {
  const { net, reports, asked } = service(async () => { await Bun.sleep(20); return Response.json({ private: "title" }); });
  const timings = start(net);
  const monitor = timings.monitor;
  timings.lineCloses("slept", 5);
  timings.lineOpens();
  const handle = required(monitor.begin("session.switch", "mobile", "n-1"));
  timings.lineOpened();
  await download((signal) => timings.fetch("/v1/transcript", { method: "POST", body: '{"session":"n-1","limit":32}', signal }), 100_000, 1000);
  monitor.attributeSource(handle, "network");
  monitor.mark(handle, "transcript_shell_committed");
  monitor.end(handle, "completed");
  await until(() => rows(reports).length === 0 && !(Boolean(ahead += 60_000) === true) || rows(reports).length >= 4);
  const all = rows(reports);
  const change = all.find((row) => row["name"] === "session_switch");
  const asking = all.find((row) => row["tag"] === "asked");
  expect(change).toMatchObject({ session: "n-1", outcome: "ok", source: "network" });
  expect(objects(change?.["stages"]).map((stage) => stage["name"])).toEqual(["listed", "asked", "shell"]);
  expect(all.filter((row) => row["name"] === "line_open").at(-1)).toMatchObject({ outcome: "ok", reason: "slept" });
  expect(asking).toMatchObject({ trace: change?.["trace"], route: "transcript", kind: "newest", bytes: 19, status: 200 });
  expect(asked[0]?.get("traceparent")).toBe(`00-${String(change?.["trace"])}-${String(asking?.["span"])}-01`);
  expect(reports.join()).not.toContain("title");
});

test("a read that is cut says how far it came, and the next one that it is a retry", async () => {
  let cut = true;
  const { net, reports } = service((path, init) => path === "/v1/me" ? Promise.reject(init.signal?.reason) : cut ? new Response(new ReadableStream<Uint8Array>({
    start(out) {
      out.enqueue(new Uint8Array(100));
      init.signal?.addEventListener("abort", () => out.error(init.signal?.reason));
    },
  })) : Response.json({}));
  const timings = start(net);
  const get = () => download((signal) => timings.fetch("/v1/transcript", { method: "POST", body: '{"session":"n-1"}', signal }), 1000, 1000);
  await expect(get()).rejects.toThrow();
  cut = false;
  await get();
  await expect(timings.fetch("/v1/me", { signal: AbortSignal.abort(new DOMException("", "TimeoutError")) })).rejects.toThrow();
  await until(() => rows(reports).length === 0 && !(Boolean(ahead += 60_000) === true) || rows(reports).length >= 3);
  const asked = rows(reports).filter((row) => row["tag"] === "asked");
  expect(asked).toContainEqual(matcher(expect.objectContaining({ route: "transcript", outcome: "aborted", reason: "silent", bytes: 100 })));
  expect(asked).toContainEqual(matcher(expect.objectContaining({ route: "transcript", outcome: "ok", attempt: 2 })));
  expect(asked).toContainEqual(matcher(expect.objectContaining({ route: "me", outcome: "aborted", reason: "timeout" })));
});

test("a report waits for a person, gives way to one, and survives the page", async () => {
  let hold: (() => void) | undefined;
  const { net, reports, fail } = service(() => new Promise((resolve) => { hold = () => resolve(Response.json({})); }));
  const timings = start(net);
  timings.lineCloses("lost", 5);
  timings.lineOpens();
  timings.lineOpened();
  const reading = timings.fetch("/v1/transcript", { method: "POST", body: '{"session":"n-1"}' });
  for (let i = 0; i < 10; i++) { ahead += 60_000; await Bun.sleep(12); }
  expect(reports).toEqual([]);
  // The phone drops the page while the read still runs.
  page.hidden = true;
  page.dispatchEvent(new Event("visibilitychange"));
  hold?.();
  await reading;
  fail(0);
  page.hidden = false;
  const later = service(() => Response.json({}));
  const next = new Timings(later.net, "abc123");
  next.lineOpens();
  next.lineOpened();
  await until(() => later.reports.length === 0 && !(Boolean(ahead += 60_000) === true) || rows(later.reports).some((row) => row["outcome"] === "unfinished"));
  expect(rows(later.reports)).toContainEqual(matcher(expect.objectContaining({ route: "transcript", session: "n-1", outcome: "unfinished" })));
  expect(record(JSON.parse(store.get("matrix:timings") ?? "null"))).toBe(true);
  timings.clear();
  next.clear();
  expect(store.size).toBe(0);
});

test("a service that is gone costs a bounded memory and few tries", async () => {
  const { net, reports, fail } = service(() => Response.json({}));
  let tries = 0;
  fail(503);
  const timings = start((input, init) => { if (input === "/v1/timings") tries++; return net(input, init); });
  for (let i = 0; i < 2000; i++) timings.lineCloses("lost", i);
  timings.lineOpens();
  timings.lineOpened();
  // Half an hour of the page's clock.
  for (let i = 0; i < 60; i++) { ahead += 30_000; await Bun.sleep(12); }
  expect(tries).toBeGreaterThan(1);
  expect(tries).toBeLessThan(12);
  page.hidden = true;
  page.dispatchEvent(new Event("visibilitychange"));
  expect(store.get("matrix:timings")?.length).toBeLessThanOrEqual(48 * 1024);
  expect(reports).toEqual([]);
  timings.clear();
});

/** As above, with the offer of a service that also takes the later rows. */
const startMore = (net: ReturnType<typeof service>["net"]): Timings => {
  const timings = new Timings(net, "abc123");
  timings.offer(true, true);
  timings.lineOpens();
  timings.lineOpened();
  return timings;
};
const unpacked = async (body: unknown): Promise<string> => {
  if (!(body instanceof ArrayBuffer)) throw new Error("not packed");
  return new TextDecoder().decode(Bun.gunzipSync(new Uint8Array(body)));
};

test("faults are counted by name, without a text, and a report is packed", async () => {
  const bodies: unknown[] = [];
  const timings = startMore(async (input, init) => {
    if (input === "/v1/timings") {
      expect(new Headers(init?.headers).get("content-encoding")).toBe("gzip");
      bodies.push(init?.body);
      return new Response(null, { status: 204 });
    }
    return new Response("{}");
  });
  for (let i = 0; i < 50; i++) timings.fault("network.anomaly.bootstrap_failed", "error");
  timings.fault("A title of a session", "error");
  ahead += 40_000;
  await until(() => bodies.length > 0);
  const text = await unpacked(bodies[0]);
  expect(text).not.toContain("title");
  const faults = rows([text]).filter((row) => row["tag"] === "fault");
  expect(faults).toMatchObject([{ code: "network.anomaly.bootstrap_failed", count: 50, level: "error" }]);
  timings.clear();
});

test("a service of before gets no row that it would refuse, and no packed report", async () => {
  const net = service(() => new Response("{}"));
  // Written by a page that a later service had served.
  const later = startMore(net.net);
  later.fault("page.error", "error");
  page.hidden = true;
  page.dispatchEvent(new Event("visibilitychange"));
  page.hidden = false;
  expect(store.get("matrix:timings")).toContain("page.error");
  const timings = new Timings(net.net, "abc123");
  timings.offer(true);
  timings.lineOpens();
  timings.lineOpened();
  timings.fault("page.error", "error");
  timings.moves("scroll");
  ahead += 40_000;
  await until(() => net.reports.length > 0);
  expect(net.reports.join("")).not.toMatch(/fault|smooth|page\.error/);
  timings.clear();
  later.clear();
});

test("a late frame while a person scrolls is told once for the whole time", async () => {
  let frame: ((at: number) => void) | undefined;
  stub("requestAnimationFrame", (run: (at: number) => void) => { frame = run; return 1; });
  const bodies: unknown[] = [];
  const timings = startMore(async (input, init) => {
    if (input === "/v1/timings") bodies.push(init?.body);
    return new Response(null, { status: 204 });
  });
  timings.moves("scroll");
  for (const at of [1000, 1016, 1032, 1212, 1228]) frame?.(at);
  // A stream does not take over what a person does.
  timings.moves("stream");
  frame?.(1744);
  page.hidden = true;
  page.dispatchEvent(new Event("visibilitychange"));
  page.hidden = false;
  ahead += 40_000;
  await until(() => bodies.length > 0);
  const smooth = rows([await unpacked(bodies[0])]).filter((row) => row["tag"] === "smooth");
  expect(smooth).toMatchObject([{ during: "scroll", frames: 5, late: 2, worst: 516, ms: 744 }]);
  timings.clear();
});

test("what a person sent is told although it was quick, and a guess is marked", async () => {
  const bodies: unknown[] = [];
  const timings = startMore(async (input, init) => {
    if (input === "/v1/timings") { bodies.push(init?.body); return new Response(null, { status: 204 }); }
    return new Response("{}");
  });
  const ask = (path: string, body: object, purpose?: string) => download((signal) =>
    timings.fetch(path, Object.assign({ method: "POST", body: JSON.stringify(body), signal }, purpose === undefined ? {} : { purpose })), 1000, 1000);
  await ask("/v1/commands", { tag: "prompt", session: "n-1", operation: "op-1", text: "private words" });
  await ask("/v1/commands", { tag: "history", session: "n-1" });
  const scroll = timings.monitor.begin("transcript.scrollback", "mobile");
  await ask("/v1/transcript", { session: "n-1", limit: 128, before: 300 });
  await ask("/v1/transcript", { session: "n-1", limit: 128, before: 172 }, "ahead");
  if (scroll === null) throw new Error("not begun");
  timings.monitor.mark(scroll, "scrollback_page_applied");
  timings.monitor.end(scroll, "completed");
  // The last request may end after a single jump, and the quiet time begins there.
  await until(() => { ahead += 40_000; return bodies.length > 0; });
  const text = await unpacked(bodies[0]);
  expect(text).not.toContain("private");
  const all = rows([text]);
  const asked = all.filter((row) => row["tag"] === "asked");
  expect(asked.map((row) => [row["kind"], row["operation"]])).toEqual([["prompt", "op-1"], ["older", undefined]]);
  const back = all.find((row) => row["name"] === "scrollback");
  expect(back).toMatchObject({ outcome: "ok", stages: [{ name: "page" }] });
  expect(asked[1]?.["trace"]).toBe(back?.["trace"]);
  timings.clear();
});

/** What the service was told is missing, over all reports. */
const missing = (reports: readonly string[]): number => reports.reduce((sum, text) => {
  const batch = decodeBatch(JSON.parse(text));
  return sum + (batch instanceof Refusal ? 0 : batch.dropped);
}, 0);

test("visits that cannot report keep their openings, and what has no room is counted", async () => {
  const lost = service(() => Response.json({}));
  lost.fail(0);
  const visits = 20, each = 30;
  // More than the device keeps, and never a report.
  for (let visit = 0; visit < visits; visit++) {
    const timings = start(lost.net);
    timings.monitor.end(required(timings.monitor.begin("session.switch", "mobile", `n-${visit}`)), "completed");
    for (let i = 0; i < each; i++) timings.lineCloses("lost", i);
    page.hidden = true;
    page.dispatchEvent(new Event("visibilitychange"));
    // The phone ends the page here. It stays hidden and says nothing more.
    page = Object.assign(new EventTarget(), { hidden: false });
    stub("document", page);
    expect(store.get("matrix:timings")?.length).toBeLessThanOrEqual(48 * 1024);
  }
  const { net, reports } = service(() => Response.json({}));
  const last = new Timings(net, "abc123");
  last.offer(true);
  last.lineOpens();
  last.lineOpened();
  await until(() => { ahead += 60_000; return rows(reports).some((row) => row["name"] === "line_open" && reports.length > 1) && JSON.parse(store.get("matrix:timings") ?? "{}").kept?.length === 0; });
  const arrived = rows(reports);
  const opened = new Set(arrived.filter((row) => row["name"] === "session_switch").map((row) => row["session"]));
  expect(opened.size).toBe(visits);
  // Each visit: its line, its switch, the closed lines, and that it was hidden.
  const made = visits * (each + 3) + 1;
  expect(missing(reports)).toBeGreaterThan(0);
  expect(arrived.length + missing(reports)).toBe(made);
  last.clear();
});

test("rows that the service refuses are counted in the next report", async () => {
  const { net, reports, fail } = service(() => Response.json({}));
  fail(422);
  let tries = 0;
  const timings = start((input, init) => { if (input === "/v1/timings") tries++; return net(input, init); });
  timings.lineCloses("lost", 5);
  timings.lineOpens();
  timings.lineOpened();
  await until(() => { ahead += 40_000; return tries > 0; });
  await Bun.sleep(5);
  fail(204);
  timings.lineCloses("lost", 6);
  timings.lineOpens();
  timings.lineOpened();
  await until(() => { ahead += 40_000; return reports.length > 0; });
  expect(missing(reports)).toBe(3);
  timings.clear();
});

test("a report counts to the moment when the service will have it", async () => {
  const { net, reports } = service(async () => { ahead += 180; return Response.json({}); });
  const timings = start(net);
  await timings.fetch("/v1/me", {});
  timings.lineCloses("lost", 5);
  timings.lineOpens();
  await timings.fetch("/v1/me", {});
  timings.lineOpened();
  await until(() => { ahead += 40_000; return reports.length > 0; });
  const batch = decodeBatch(JSON.parse(reports[0] ?? ""));
  if (batch instanceof Refusal) throw new Error(batch.field);
  // Half of there and back. The test's own clock for dates does not jump.
  const early = batch.sent - Date.now();
  expect(early).toBeGreaterThan(50);
  expect(early).toBeLessThan(120);
  timings.clear();
});
