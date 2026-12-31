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
      if (status === 204) reports.push(String(init.body));
      return new Response(null, { status });
    }
    asked.push(new Headers(init.headers));
    return answer(String(input), init);
  };
  return { net, reports, asked, fail(next: number) { status = next; } };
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
  const monitor = timings.monitor as {
    begin(operation: string, surface: string, target: string): object;
    mark(handle: object, stage: string): void;
    attributeSource(handle: object, source: string): void;
    end(handle: object, outcome: string): void;
  };
  timings.lineCloses("slept", 5);
  timings.lineOpens();
  const handle = monitor.begin("session.switch", "mobile", "n-1");
  timings.lineOpened();
  await download((signal) => timings.fetch("/v1/transcript", { method: "POST", body: '{"session":"n-1","limit":32}', signal }), 100_000, 1000);
  monitor.attributeSource(handle, "network");
  monitor.mark(handle, "transcript_shell_committed");
  monitor.end(handle, "completed");
  await until(() => rows(reports).length === 0 && !(ahead += 60_000) || rows(reports).length >= 4);
  const all = rows(reports);
  const change = all.find((row) => row["name"] === "session_switch");
  const asking = all.find((row) => row["tag"] === "asked");
  expect(change).toMatchObject({ session: "n-1", outcome: "ok", source: "network" });
  expect((change?.["stages"] as { name: string }[]).map((stage) => stage.name)).toEqual(["listed", "asked", "shell"]);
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
  await until(() => rows(reports).length === 0 && !(ahead += 60_000) || rows(reports).length >= 3);
  const asked = rows(reports).filter((row) => row["tag"] === "asked");
  expect(asked).toContainEqual(expect.objectContaining({ route: "transcript", outcome: "aborted", reason: "silent", bytes: 100 }));
  expect(asked).toContainEqual(expect.objectContaining({ route: "transcript", outcome: "ok", attempt: 2 }));
  expect(asked).toContainEqual(expect.objectContaining({ route: "me", outcome: "aborted", reason: "timeout" }));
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
  await until(() => later.reports.length === 0 && !(ahead += 60_000) || rows(later.reports).some((row) => row["outcome"] === "unfinished"));
  expect(rows(later.reports)).toContainEqual(expect.objectContaining({ route: "transcript", session: "n-1", outcome: "unfinished" }));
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
