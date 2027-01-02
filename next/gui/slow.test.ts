import { expect, test } from "bun:test";
import { record } from "../crates/service/contract.generated.ts";

// Every wait runs twenty times faster, the proportions stay.
const FASTER = 20;
interface Opened {
  readonly seen: readonly string[];
  readonly closed: Promise<number>;
  readonly line: WebSocket;
}

const row = (session: string) => ({
  session,
  title: session,
  provider: "codex",
  project: "demo",
  created_ms: 1,
  changed_ms: 1,
  last: 0,
  activity: "idle",
  approvals: 0,
  questions: 0,
  queued: 0,
  start: { tag: "ready" },
});

let delay = 0;
let slowConversation = false;
let greeting = 0;
let drop = () => {};
let late: string | undefined;
let silent: string | undefined;
let pages = 1;
let asked: string[] = [];
let commands: string[] = [];
const network = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
  const path = new URL(input instanceof Request ? input.url : input, "https://fixture.invalid")
    .pathname;
  const body = typeof init?.body === "string" ? init.body : "";
  asked.push(path);
  if (path === "/v1/commands") commands.push(body);
  await new Promise<void>((resolve, reject) => {
    init?.signal?.addEventListener("abort", () => reject(new Error("aborted")));
    const reading = path === "/v1/transcript" || body.includes('"history"');
    if (path !== silent) setTimeout(resolve, slowConversation && reading ? 12_000 : path === late ? 4000 : delay);
  });
  if (path === "/v1/me") return Response.json({ person: "p", expires_ms: Date.now() + 1_000_000 });
  if (path === "/v1/calls/stop") return new Response(null, { status: 202 });
  if (path === "/v1/projects") return Response.json({ accounts: [], projects: [], maintenance: true });
  if (path === "/v1/watch")
    return new Response(
      new ReadableStream<Uint8Array>({
        start(controller) {
          drop = () => controller.error(new Error("cut"));
          const say = () => controller.enqueue(new TextEncoder().encode("{}\n"));
          if ((greeting !== 0 && !Number.isNaN(greeting))) setTimeout(say, greeting);
          else say();
        },
      }),
    );
  if (path === "/v1/transcript") return Response.json({ events: [], first: 0, last: 0 });
  if (body.includes('"history"')) return Response.json({ tag: "record", items: [], summary: row("n-1") });
  if (path === "/v1/folders") return Response.json({ revision: 0, folders: [], places: [], sessions: [], rows: [] });
  const page = commands.filter(command => command.includes('"list"')).length;
  return Response.json({
    tag: "listing",
    sessions: [row("n-" + String(page))],
    ...(page < pages ? { next: { position: page } } : {}),
  });
};

async function checkSilence(open:()=>Opened,has:(opened:Opened,type:string)=>boolean,send:(opened:Opened)=>void,sent:()=>boolean,wait:typeof globalThis.setTimeout){
  delay = 100;
  pages = 1;
  late = undefined;
  for (const path of ["/v1/me", "/v1/watch", "/v1/commands"]) {
    silent = path;
    const opened = open();
    const began = Date.now();
    const early = setInterval(() => send(opened), 100);
    expect(await opened.closed).toBe(1006);
    clearInterval(early);
    const took = (Date.now() - began) * FASTER;
    // Only the silent first frame of a retry has the short deadline.
    // The initial attempt and a retry with progress retain their budget.
    if (path === "/v1/watch") {
      expect(took).toBeGreaterThan(2200);
      expect(took).toBeLessThan(3500);
    } else {
      expect(took).toBeGreaterThan(14_000);
      expect(took).toBeLessThan(20_000);
    }
    // After the preceding connection timed out, WebKit can still assign
    // parallel reads to dead sockets. Wait for a fresh watch greeting.
    if (path === "/v1/watch") {
      expect(asked).not.toContain("/v1/me");
      expect(asked).not.toContain("/v1/projects");
    }
    expect(has(opened, "bootstrap_complete")).toBe(false);
    expect(sent()).toBe(false);
  }
  // The sign-in answered just before. The next attempt does not ask again.
  silent = undefined;
  const last = open();
  while (!has(last, "bootstrap_complete")) await new Promise((resolve) => wait(resolve, 5));
  expect(asked).not.toContain("/v1/me");
  // Whatever the GUI sends or asks for, no answer speaks of an old side.
  const said: string[] = [];
  last.line.onmessage = (event: MessageEvent<string>) => void said.push(event.data);
  for (const type of ["submit", "cancel", "permission", "sync", "rename", "new_session"])
    for (const session of ["n-1", "sess-1", undefined])
      last.line.send(JSON.stringify({ type, session_id: session, cmid: "c", text: "t" }));
  for (const path of ["agents", "agents/options", "sessions", "sessions/sess-1", "machines"])
    said.push(await (await fetch("https://fixture.invalid/api/" + path)).text());
  await new Promise((resolve) => wait(resolve, 100));
  expect(said.length).toBeGreaterThan(10);
  expect(said.join("\n")).not.toMatch(/old matrix|across services/i);
  // A sign-in that the open line asked for speaks of that line only, also when
  // the answer comes after its loss.
  late = "/v1/me";
  asked = [];
  const list = fetch("https://fixture.invalid/api/machines");
  while (!asked.includes("/v1/me")) await new Promise((resolve) => wait(resolve, 1));
  drop();
  expect(await last.closed).toBe(1012);
  await list;
  late = undefined;
  const next = open();
  while (!has(next, "bootstrap_complete")) await new Promise((resolve) => wait(resolve, 5));
  expect(asked).toContain("/v1/me");
  drop();
  expect(await next.closed).toBe(1012);
  // After the unclean close the watch opens first. Headers, greeting
  // and sign-in are individually within budget but together exceed it.
  silent = undefined;
  greeting = 10_000;
  delay = 12_000;
  // No first byte yet. Widen the retry budget until even this line
  // gets through, without starting any of the other reads in parallel.
  for (const budget of [2500, 5000, 10_000]) {
    const start = Date.now();
    const retry = open();
    expect(await retry.closed).toBe(1006);
    const elapsed = (Date.now() - start) * FASTER;
    expect(elapsed).toBeGreaterThan(budget - 300);
    expect(elapsed).toBeLessThan(budget + 1000);
    expect(asked).toEqual(["/v1/watch"]);
  }
  const slow = open();
  let ended = false;
  void slow.closed.then(() => { ended = true; }).catch(error => globalThis.reportError(error));
  while (!has(slow, "bootstrap_complete")) {
    expect(ended).toBe(false);
    if (slow.line.readyState === 1) send(slow);
    await new Promise(resolve => wait(resolve, 5));
  }
  expect(asked).toContain("/v1/me");
  expect(sent()).toBe(false);
  slow.line.close();
}

test("a slow answer to each request still connects, a missing one does not", async () => {
  const originals = new Map<string, PropertyDescriptor | undefined>();
  const store = new Map<string, string>();
  const wait = globalThis.setTimeout;
  const every = globalThis.setInterval;
  const limit = AbortSignal.timeout.bind(AbortSignal);
  let start: () => void = () => undefined;
  const target = new EventTarget();
  const globals = {
    fetch: network,
    WebSocket: class {},
    location: new URL("https://fixture.invalid"),
    document: {
      currentScript: { dataset: { old: "off" } },
      readyState: "loading",
      addEventListener: (type: string, run: () => void) => {
        if (type === "DOMContentLoaded") start = run;
      },
      hidden: true, querySelector: () => null, querySelectorAll: () => [],
    },
    dispatchEvent: target.dispatchEvent.bind(target),
    addEventListener: target.addEventListener.bind(target),
    removeEventListener: target.removeEventListener.bind(target),
    localStorage: {
      get length() {
        return store.size;
      },
      key: (at: number) => [...store.keys()][at] ?? null,
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => store.set(key, value),
      removeItem: (key: string) => store.delete(key),
    },
    setTimeout: (run: () => void, ms = 0) => wait(run, ms / FASTER),
    setInterval: (run: () => void, ms = 0) => every(run, ms / FASTER),
  };
  for (const key of [
    ...Object.keys(globals),
    "window",
    "matrixNewAccess",
    "matrixOnlyNew",
    "matrixQueue",
    "matrixSteer",
    "CowboyDeviceProof",
  ])
    originals.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
  const open = (): Opened => {
    commands = [];
    asked = [];
    const seen: string[] = [];
    const line = new WebSocket("wss://fixture.invalid/ws", ["one"]);
    line.onmessage = (event: MessageEvent<string>) => {
      const message: unknown = JSON.parse(event.data);
      if (record(message)) seen.push(String(message["type"]));
    };
    const closed = new Promise<number>((resolve) => {
      line.onclose = (event) => resolve(event.code);
    });
    return { seen, closed, line };
  };
  const has = (opened: Opened, type: string) => opened.seen.includes(type);
  const send = (opened: Opened) =>
    opened.line.send(
      JSON.stringify({ type: "submit", session_id: "n-1", text: "early", cmid: "c" }),
    );
  const sent = () => commands.some((body) => !body.includes('"list"'));
  try {
    Object.assign(globalThis, globals);
    // Another test may have left a read-only one.
    Object.defineProperty(globalThis, "window", { value: target, configurable: true, writable: true });
    AbortSignal.timeout = (ms) => limit(ms / FASTER);
    // Another test may have loaded the joined form of the same module already.
    // @ts-expect-error The query only makes this a second copy of the module.
    await import("./install.ts?old-off");
    // The questions of the page start before its bundle, which this test has not.
    expect(start).toThrow("Missing GUI entry.");
    while (Reflect.get(globalThis, "matrixNewAccess") !== "ready")
      await new Promise((resolve) => wait(resolve, 5));
    const result = await fetch("https://fixture.invalid/api/sessions/n-1/calls/c-one/cancel", { method: "POST" });
    expect(result.status).toBe(202);
    expect(asked.filter((path) => path === "/v1/calls/stop")).toHaveLength(1);
    for (const [ms, count, slowest] of [
      [1500, 1, undefined],
      [3000, 1, undefined],
      [3000, 2, undefined],
      [9000, 1, undefined],
      [300, 1, "/v1/me"],
      [300, 1, "/v1/watch"],
      [300, 1, "/v1/projects"],
      [300, 1, "/v1/commands"],
    ] as const) {
      delay = ms;
      pages = count;
      late = slowest;
      const opened = open();
      const inherited = ms === 1500 ? fetch("https://fixture.invalid/api/sessions/n-1/lineage") : undefined;
      const began = Date.now();
      while (!has(opened, "bootstrap_complete")) {
        if (opened.line.readyState === WebSocket.CLOSED) throw new Error("cut at " + String(ms));
        if (opened.line.readyState === WebSocket.OPEN) send(opened);
        await new Promise((resolve) => wait(resolve, 5));
      }
      const took = (Date.now() - began) * FASTER;
      // The sign-in, the watch and the offers do not wait for each other.
      expect(took).toBeLessThan((1 + count) * ms + (late === undefined ? 0 : 4000) + 2000);
      expect(asked.filter((path) => path === "/v1/watch")).toHaveLength(1);
      if (inherited != null) {
        const response = await inherited;
        expect(response.status).toBe(200);
        expect(await response.json()).toMatchObject({ session_id: "n-1" });
      }
      // The list is asked with the line, so it is read once more behind it,
      // never while a person waits for the first one.
      expect(commands.length).toBeGreaterThanOrEqual(count);
      expect(commands.length).toBeLessThanOrEqual(2 * count);
      expect(sent()).toBe(false);
      // The GUI gives a quiet line 8 seconds.
      if (took > 8000) expect(opened.seen[0]).toBe("ping");
      opened.line.close();
    }
    await checkProbe(open,has,wait);
    await checkSilence(open,has,send,sent,wait);
  } finally {
    AbortSignal.timeout = limit;
    for (const [key, value] of originals)
      if (value === undefined) Reflect.deleteProperty(globalThis, key);
      else Object.defineProperty(globalThis, key, value);
  }
}, 20_000);

async function checkProbe(open:()=>Opened,has:(opened:Opened,type:string)=>boolean,wait:typeof globalThis.setTimeout){
    // A return and a tap race on Apple phones. Give the conversation
    // twelve seconds and the foreground probe only its real eight.
    delay = 200;
    late = undefined;
    pages = 1;
    const back = open();
    while (!has(back, "bootstrap_complete")) await new Promise(resolve => wait(resolve, 5));
    const probe = Promise.withResolvers<number>();
    back.line.onmessage = event => {
      const reply: unknown = JSON.parse(String(event.data));
      if (record(reply) && reply["type"] === "connection_probe" && reply["nonce"] === 7)
        probe.resolve(Date.now());
    };
    back.line.send(JSON.stringify({ type: "open_session", session_id: "n-1" }));
    slowConversation = true;
    const answer = fetch("https://fixture.invalid/api/sessions/n-1/bootstrap");
    while (!asked.includes("/v1/transcript")) await new Promise(resolve => wait(resolve, 2));
    const began = Date.now();
    const checks = asked.filter(path => path === "/v1/me").length;
    back.line.send(JSON.stringify({ type: "connection_probe", nonce: 7 }));
    const response = await answer;
    const at = await Promise.race([probe.promise, new Promise<number>(resolve => wait(() => resolve(Infinity), 100))]);
    expect((Date.now() - began) * FASTER).toBeGreaterThan(8000);
    expect((at - began) * FASTER).toBeLessThan(8000);
    expect(asked.filter(path => path === "/v1/me")).toHaveLength(checks + 1);
    expect(response.status).toBe(200);
    expect(asked.filter(path => path === "/v1/watch")).toHaveLength(1);
    back.line.close();
    slowConversation = false;

}
