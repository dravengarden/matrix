// Executable contract for the service worker's app shell
// (docs/offline-first-sync.md §Boot). The worker is plain JS, so it is
// evaluated here against in-memory fakes of `caches`, `fetch` and `self`.
import { readFile } from "node:fs/promises";
import { test } from "../../next/gui/fixture/time.ts";
import { assert, assertEquals } from "../../tools/test-assert.ts";

const source = await readFile(new URL("../public/sw.js", import.meta.url), "utf8");
const version = /const VERSION = "(cowboy-v\d+)"/.exec(source)![1]!;
const SHELL = `${version}-shell`;
const ASSETS = `${version}-assets`;
const ORIGIN = "https://cowboy.test";

function path(request: string | { url: string }): string {
  if (typeof request === "string") return request;
  const url = new URL(request.url);
  return url.pathname + url.search;
}

class FakeCache {
  readonly entries = new Map<string, Response>();
  put(request: string | { url: string }, response: Response): Promise<void> {
    this.entries.set(path(request), response);
    return Promise.resolve();
  }
  match(request: string | { url: string }): Promise<Response | undefined> {
    return Promise.resolve(this.entries.get(path(request))?.clone());
  }
  delete(request: string | { url: string }): Promise<boolean> {
    return Promise.resolve(this.entries.delete(path(request)));
  }
}

class FakeCaches {
  readonly byName = new Map<string, FakeCache>();
  open(name: string): Promise<FakeCache> {
    let cache = this.byName.get(name);
    if (!cache) {
      cache = new FakeCache();
      this.byName.set(name, cache);
    }
    return Promise.resolve(cache);
  }
  keys(): Promise<string[]> {
    return Promise.resolve([...this.byName.keys()]);
  }
  async match(
    request: string | { url: string },
    options?: { cacheName?: string },
  ): Promise<Response | undefined> {
    if (options?.cacheName !== undefined) {
      return await this.byName.get(options.cacheName)?.match(request);
    }
    for (const cache of this.byName.values()) {
      const hit = await cache.match(request);
      if (hit) return hit;
    }
    return undefined;
  }
  delete(name: string): Promise<boolean> {
    return Promise.resolve(this.byName.delete(name));
  }
}

function basic(body: string, status = 200, mime = "text/html; charset=utf-8"): Response {
  return asBasic(new Response(body, { status, headers: { "content-type": mime } }));
}

function asBasic(response: Response): Response {
  // Real fetched responses and Cache Storage clones retain their basic type.
  const clone = response.clone.bind(response);
  Object.defineProperty(response, "type", { value: "basic" });
  Object.defineProperty(response, "clone", { value: () => asBasic(clone()) });
  return response;
}

function script(body: string, status = 200): Response {
  return basic(body, status, "text/javascript");
}

function shellHtml(entry: string, boot: readonly string[]): string {
  return `<html><head><script type="application/json" id="cowboy-boot-assets">${
    JSON.stringify(boot)
  }</script></head><body><script type="module" src="${entry}"></script></body></html>`;
}

interface Worker {
  readonly caches: FakeCaches;
  readonly fetched: string[];
  readonly credentials: Map<string, RequestCredentials | undefined>;
  readonly intercepted: string[];
  network: (url: string) => Promise<Response>;
  navigate(url: string): { response: Promise<Response>; settled: () => Promise<unknown> };
  get(url: string, headers?: HeadersInit): Promise<Response>;
  /** Everything the reply port received, settling message last. */
  message(data: unknown): Promise<unknown[]>;
}

function startWorker(): Worker {
  const listeners = new Map<string, (event: unknown) => void>();
  const caches = new FakeCaches();
  const fetched: string[] = [];
  const intercepted: string[] = [];
  const worker: Worker = {
    caches,
    fetched,
    credentials: new Map(),
    intercepted,
    network: () => Promise.reject(new TypeError("offline")),
    navigate(url) {
      let response: Promise<Response> | undefined;
      const waits: Promise<unknown>[] = [];
      listeners.get("fetch")!({
        request: { method: "GET", url: ORIGIN + url, mode: "navigate" },
        respondWith: (value: Promise<Response> | Response) => {
          response = Promise.resolve(value);
        },
        waitUntil: (value: Promise<unknown>) => waits.push(value),
      });
      if (response === undefined) throw new Error("the worker did not answer " + url);
      return { response, settled: () => Promise.all(waits) };
    },
    get(url, headers) {
      let response: Promise<Response> | undefined;
      listeners.get("fetch")!({
        request: { method: "GET", url: ORIGIN + url, mode: "cors", headers: new Headers(headers) },
        respondWith: (value: Promise<Response> | Response) => {
          intercepted.push(url);
          response = Promise.resolve(value);
        },
        waitUntil: () => undefined,
      });
      // No respondWith means the browser takes its normal network path.
      if (response !== undefined) return response;
      fetched.push(url);
      return worker.network(url);
    },
    message(data) {
      return new Promise((resolve) => {
        const waits: Promise<unknown>[] = [];
        // The refresh streams its progress down the same port before it
        // settles, so the whole conversation is what a caller has to assert on.
        const received: unknown[] = [];
        listeners.get("message")!({
          data,
          ports: [{
            postMessage: (message: unknown) => {
              received.push(message);
              if ((message as { type?: string }).type !== "progress") resolve(received);
            },
          }],
          waitUntil: (value: Promise<unknown>) => waits.push(value),
        });
      });
    },
  };
  const self = {
    CowboyDeviceProof: { install() {} },
    location: { origin: ORIGIN },
    addEventListener: (type: string, listener: (event: unknown) => void) =>
      listeners.set(type, listener),
    skipWaiting: () => Promise.resolve(),
    clients: { claim: () => Promise.resolve(), matchAll: () => Promise.resolve([]) },
    registration: { showNotification: () => Promise.resolve() },
  };
  const fetchFake = (request: string | { url: string }, init?: RequestInit): Promise<Response> => {
    const url = path(request);
    worker.credentials.set(url, init?.credentials);
    fetched.push(url);
    return worker.network(url);
  };
  // The waits between two attempts, not the limits.
  const soon = (run: () => void, ms: number) => setTimeout(run, ms <= 5_000 ? 0 : ms);
  new Function("self", "caches", "fetch", "importScripts", "setTimeout", source)(self, caches, fetchFake, () => {}, soon);
  return worker;
}

async function cachedText(caches: FakeCaches, name: string, key: string): Promise<string | undefined> {
  return await (await caches.match(key, { cacheName: name }))?.text();
}

test("a cached shell answers a navigation while the network is still hanging", async () => {
  const worker = startWorker();
  await (await worker.caches.open(SHELL)).put("/", basic("cached shell"));
  // A weak connection is slow, not failed: this request never settles.
  worker.network = () => new Promise(() => undefined);
  const { response } = worker.navigate("/?session=abc");
  const winner = await Promise.race([
    response.then((value) => value.text()),
    new Promise<string>((resolve) => setTimeout(() => resolve("waited for the network"), 50)),
  ]);
  assertEquals(winner, "cached shell");
});

test("the deployed shell is promoted only once its boot assets are cached", async () => {
  const worker = startWorker();
  await (await worker.caches.open(SHELL)).put("/", basic("old shell"));
  const deployed = shellHtml("/assets/main-new.js", ["/assets/DesktopApp-new.js", "/assets/DesktopCockpitShell-new.js"]);
  let chunkReady = false;
  worker.network = (url) => {
    if (url === "/") return Promise.resolve(basic(deployed));
    if (url === "/assets/main-new.js") return Promise.resolve(script("entry"));
    if (url === "/assets/DesktopApp-new.js") return Promise.resolve(script("surface"));
    if (url === "/assets/DesktopCockpitShell-new.js") {
      return Promise.resolve(chunkReady ? script("cockpit") : basic("temporarily unavailable", 502));
    }
    return Promise.reject(new TypeError("unexpected " + url));
  };

  const first = worker.navigate("/");
  assertEquals(await (await first.response).text(), "old shell");
  await first.settled();
  // One boot asset failed: the old shell must stay, or the next launch would
  // open a document whose surface chunk still needs the network.
  assertEquals(await cachedText(worker.caches, SHELL, "/"), "old shell");

  chunkReady = true;
  const second = worker.navigate("/");
  assertEquals(await (await second.response).text(), "old shell");
  await second.settled();
  assertEquals(await cachedText(worker.caches, SHELL, "/"), deployed);
  assertEquals(await cachedText(worker.caches, ASSETS, "/assets/main-new.js"), "entry");
  assertEquals(await cachedText(worker.caches, ASSETS, "/assets/DesktopApp-new.js"), "surface");
  assertEquals(await cachedText(worker.caches, ASSETS, "/assets/DesktopCockpitShell-new.js"), "cockpit");

  // The launch after the deploy boots the new build entirely from cache.
  worker.network = () => new Promise(() => undefined);
  assertEquals(await (await worker.navigate("/").response).text(), deployed);
});

test("network-first recovery does not pin a shell with a missing or non-script cockpit", async () => {
  const worker = startWorker();
  const old = basic("complete previous shell");
  await (await worker.caches.open(SHELL)).put("/", old);
  const deployed = shellHtml("/assets/main.js", ["/assets/DesktopCockpitShell-new.js"]);
  let cockpit = () => basic("proxy failure", 502);
  worker.network = (url) => Promise.resolve(
    url.startsWith("/?") || url === "/" ? basic(deployed)
      : url === "/assets/main.js" ? script("entry") : cockpit(),
  );
  for (const attempt of [1, 2, 3]) {
    const recovery = worker.navigate(`/?cowboy-recover=${attempt}`);
    assertEquals(await (await recovery.response).text(), deployed);
    await recovery.settled();
    assertEquals(await cachedText(worker.caches, SHELL, "/"), "complete previous shell");
    // Neither an HTTP failure nor an HTML answer with status 200 is a module.
    cockpit = () => basic("<html>not a chunk</html>");
  }
  cockpit = () => script("cockpit");
  const recovered = worker.navigate("/?cowboy-recover=4");
  await recovered.response;
  await recovered.settled();
  assertEquals(await cachedText(worker.caches, SHELL, "/"), deployed);
  assertEquals(await cachedText(worker.caches, ASSETS, "/assets/DesktopCockpitShell-new.js"), "cockpit");
});

test("a page and the stored app share one download, handed on as a whole", async () => {
  const worker = startWorker();
  let asked = 0;
  let send!: ReadableStreamDefaultController<Uint8Array>;
  const cut = new TypeError("The network connection was lost.");
  worker.network = (url) => {
    if (url === "/") return Promise.resolve(basic(shellHtml("/assets/main.js", [])));
    asked++;
    if (asked === 2) return Promise.resolve(script("whole"));
    const body = new ReadableStream<Uint8Array>({ start: (to) => { send = to; to.enqueue(new Uint8Array([1])); } });
    return Promise.resolve(asBasic(new Response(body, { headers: { "content-type": "text/javascript" } })));
  };
  const stored = worker.message({ type: "matrix.refresh-shell" });
  let answered = false;
  const page = worker.get("/assets/main.js").then((response) => { answered = true; return response.text(); });
  await new Promise((resolve) => setTimeout(resolve, 20));
  assertEquals([asked, answered], [1, false]);
  send.error(cut);
  assertEquals(await page, "whole");
  assertEquals(await stored, [{ ok: true }]);
  assertEquals(asked, 2);
});

test("a part that is gone is answered at once", async () => {
  const worker = startWorker();
  worker.network = () => Promise.resolve(basic("", 404));
  assertEquals((await worker.get("/assets/old.js")).status, 404);
  assertEquals(worker.fetched, ["/assets/old.js"]);
});

test("a retained incorrect module response does not mask a repaired cached asset", async () => {
  const worker = startWorker();
  const chunk = "/assets/DesktopCockpitShell-new.js";
  await (await worker.caches.open("cowboy-v1-assets")).put(chunk, basic("<html>not a chunk</html>"));
  worker.network = () => Promise.resolve(script("cockpit"));
  assertEquals(await (await worker.get(chunk)).text(), "cockpit");
  await new Promise((resolve) => setTimeout(resolve, 0));
  worker.network = () => Promise.reject(new TypeError("offline"));
  assertEquals(await (await worker.get(chunk)).text(), "cockpit");
});

test("a new worker generation opens from the previous generation's shell", async () => {
  const worker = startWorker();
  await (await worker.caches.open("cowboy-v7-shell")).put("/", basic("older"));
  await (await worker.caches.open("cowboy-v9-shell")).put("/", basic("previous"));
  worker.network = () => new Promise(() => undefined);
  assertEquals(await (await worker.navigate("/").response).text(), "previous");
});

test("a device with no shell, an update and a recovery all go to the network", async () => {
  const worker = startWorker();
  worker.network = (url) =>
    url.startsWith("/?") || url === "/"
      ? Promise.resolve(basic("deployed"))
      : Promise.reject(new TypeError("unexpected " + url));
  const cold = worker.navigate("/");
  assertEquals(await (await cold.response).text(), "deployed");
  await cold.settled();
  assertEquals(await cachedText(worker.caches, SHELL, "/"), "deployed");

  await (await worker.caches.open(SHELL)).put("/", basic("cached shell"));
  for (const url of ["/?cowboy-update=1", "/?cowboy-recover=1"]) {
    const visit = worker.navigate(url);
    assertEquals(await (await visit.response).text(), "deployed");
    await visit.settled();
  }
  // Without a network those explicit requests still fall back to the cache.
  worker.network = () => Promise.reject(new TypeError("offline"));
  assertEquals(await (await worker.navigate("/?cowboy-update=2").response).text(), "deployed");
});

test("a retry without a network boots the cached shell and its recovery surface", async () => {
  const worker = startWorker();
  const html = shellHtml("/assets/main-1.js", ["/assets/Mobile.js", "/assets/MobileRecovery.js"]);
  worker.network = (url) => Promise.resolve(url === "/" ? basic(html) : script(`body of ${url}`));
  const first = worker.navigate("/");
  await first.response;
  await first.settled();

  worker.network = () => Promise.reject(new TypeError("offline"));
  const retry = worker.navigate("/?matrix-recover=1");
  assertEquals(await (await retry.response).text(), html);
  const surface = await worker.get("/assets/MobileRecovery.js");
  assertEquals(await surface.text(), "body of /assets/MobileRecovery.js");
});

test("a shell parameter on another URL never becomes the app shell", async () => {
  const worker = startWorker();
  await (await worker.caches.open(SHELL)).put("/", basic("cached shell"));
  const script = new Response("public script", { headers: { "content-type": "text/javascript" } });
  Object.defineProperty(script, "type", { value: "basic" });
  worker.network = (url) =>
    Promise.resolve(url === "/" ? basic(shellHtml("/assets/main.js", [])) : url === "/assets/main.js" ? basic("a", 200, "text/javascript") : script);
  const navigation = worker.navigate("/device-proof.js?cowboy-update=1");
  assertEquals(await (await navigation.response).text(), "public script");
  await navigation.settled();
  assert((await cachedText(worker.caches, SHELL, "/"))?.includes("/assets/main.js"));
});

test("a non-HTML answer at the root never becomes the app shell", async () => {
  const worker = startWorker();
  await (await worker.caches.open(SHELL)).put("/", basic("cached shell"));
  const text = new Response("not a document", { headers: { "content-type": "text/plain" } });
  Object.defineProperty(text, "type", { value: "basic" });
  worker.network = (url) =>
    url === "/" && !worker.fetched.includes("/?cowboy-update=1")
      ? Promise.reject(new TypeError("offline"))
      : Promise.resolve(text.clone());
  const navigation = worker.navigate("/?cowboy-update=1");
  await navigation.response;
  await navigation.settled();
  assertEquals(await cachedText(worker.caches, SHELL, "/"), "cached shell");
});

test("complete history pages stay in the worker cache sign-out can clear", async () => {
  const worker = startWorker();
  const page = (headers: Record<string, string>): Response => {
    const response = new Response("{}", { headers });
    Object.defineProperty(response, "type", { value: "basic" });
    return response;
  };
  const history = `${version}-history`;
  const answers: Record<string, Response> = {
    "/api/history/s?before=1": page({ "cache-control": "private, no-store", "x-cowboy-history": "complete" }),
    "/api/history/s?before=2": page({ "cache-control": "public, max-age=31536000, immutable" }),
    "/api/history/s": page({ "cache-control": "no-store" }),
  };
  worker.network = (url) => Promise.resolve(answers[url]!);
  for (const url of Object.keys(answers)) await worker.get(url);
  await new Promise((resolve) => setTimeout(resolve, 0));
  const pinned = await Promise.all(
    Object.keys(answers).map(async (url) => (await worker.caches.match(url, { cacheName: history })) !== undefined),
  );
  assertEquals(pinned, [true, true, false]);
});

test("the update action learns whether the deployed shell was downloaded", async () => {
  const worker = startWorker();
  worker.network = () => Promise.reject(new TypeError("offline"));
  assertEquals(await worker.message({ type: "cowboy.refresh-shell" }), [{ ok: false }]);
  worker.network = (url) =>
    Promise.resolve(url === "/" ? basic(shellHtml("/assets/main.js", [])) : script("asset"));
  const replies = await worker.message({ type: "cowboy.refresh-shell" });
  assertEquals(replies.at(-1), { ok: true });
  assert((await cachedText(worker.caches, SHELL, "/"))?.includes("/assets/main.js"));
});

test("an update request cannot acknowledge a refresh started before the deploy", async () => {
  const worker = startWorker();
  const previous = shellHtml("/assets/previous.js", []);
  const next = shellHtml("/assets/next.js", []);
  let deployed = previous;
  let started!: () => void;
  let finish!: (response: Response) => void;
  const assetStarted = new Promise<void>((resolve) => { started = resolve; });
  const oldAsset = new Promise<Response>((resolve) => { finish = resolve; });
  await (await worker.caches.open(SHELL)).put("/", basic(previous));
  worker.network = (url) => {
    if (url === "/") return Promise.resolve(basic(deployed));
    if (url === "/assets/previous.js") { started(); return oldAsset; }
    return Promise.resolve(script("new asset"));
  };
  const navigation = worker.navigate("/");
  assertEquals(await (await navigation.response).text(), previous);
  await assetStarted;
  // The old background fetch already selected its HTML. A newer deployment
  // must still be fetched before acknowledging the page's update request.
  deployed = next;
  const update = worker.message({ type: "cowboy.refresh-shell" });
  await new Promise((resolve) => setTimeout(resolve, 0));
  finish(script("old asset"));
  assertEquals(await update, [{ ok: true }]);
  assertEquals(await cachedText(worker.caches, SHELL, "/"), next);
  assertEquals(await cachedText(worker.caches, ASSETS, "/assets/next.js"), "new asset");
  worker.network = () => Promise.reject(new TypeError("offline"));
  const offline = worker.navigate("/");
  assertEquals(await (await offline.response).text(), next);
  await offline.settled();
});

test("a page that opened a newer build is not taken back to the one still being stored", async () => {
  const worker = startWorker();
  const first = shellHtml("/assets/first.js", []);
  const newer = shellHtml("/assets/newer.js", []);
  let deployed = first;
  let started!: () => void;
  let finish!: (response: Response) => void;
  const assetStarted = new Promise<void>((resolve) => { started = resolve; });
  const slow = new Promise<Response>((resolve) => { finish = resolve; });
  worker.network = (url) => {
    if (url === "/") {
      const page = basic(deployed);
      page.headers.set("etag", deployed === first ? '"first"' : '"newer"');
      return Promise.resolve(page);
    }
    if (url === "/assets/first.js") { started(); return slow; }
    return Promise.resolve(script("new asset"));
  };
  const opening = worker.navigate("/");
  assertEquals(await (await opening.response).text(), first);
  await assetStarted;
  deployed = newer;
  const reload = worker.navigate("/");
  assertEquals(await (await reload.response).text(), newer);
  finish(script("first asset"));
  await opening.settled();
  assert(await cachedText(worker.caches, SHELL, "/") !== first);
  await reload.settled();
  assertEquals(await cachedText(worker.caches, SHELL, "/"), newer);
});

test("an unflagged refresh still gets exactly one reply", async () => {
  // The client on the other end of this port is the PREVIOUS build, the one
  // asking to be replaced, and it resolves on the first message it receives:
  // anything without `ok` reads as a failed download. Progress sent at it
  // unasked strands it on "could not be downloaded yet", retrying every minute
  // against a download that actually succeeded. This legacy shape is a
  // compatibility contract, not an implementation detail.
  const worker = startWorker();
  const boot = Array.from({ length: 8 }, (_, index) => `/assets/chunk-${String(index)}.js`);
  worker.network = (url) =>
    Promise.resolve(url === "/" ? basic(shellHtml("/assets/main.js", boot)) : script("asset"));
  assertEquals(await worker.message({ type: "cowboy.refresh-shell" }), [{ ok: true }]);
});

test("the refresh reports the boot assets as they land", async () => {
  // The page fills its update bar from this count, so it has to arrive during
  // the download and end on the real total — a bar that only ever reads 0%
  // until the reload is no better than no bar at all.
  const worker = startWorker();
  const boot = Array.from({ length: 8 }, (_, index) => `/assets/chunk-${String(index)}.js`);
  worker.network = (url) =>
    Promise.resolve(url === "/" ? basic(shellHtml("/assets/main.js", boot)) : script("asset"));
  const replies = await worker.message({ type: "cowboy.refresh-shell", progress: true });
  assertEquals(replies.at(-1), { ok: true });
  // 9 urls (the entry plus eight chunks) in batches of six.
  assertEquals(replies.slice(0, -1), [
    { type: "progress", done: 0, total: 9 },
    { type: "progress", done: 6, total: 9 },
    { type: "progress", done: 9, total: 9 },
  ]);
});

test("a refresh that fails stops short of a full count", async () => {
  // The bar keeps the ground the download took and says so; it must never be
  // told 100% for a build that is not wholly here.
  const worker = startWorker();
  const boot = Array.from({ length: 8 }, (_, index) => `/assets/chunk-${String(index)}.js`);
  worker.network = (url) => {
    if (url === "/") return Promise.resolve(basic(shellHtml("/assets/main.js", boot)));
    if (url === "/assets/chunk-7.js") return Promise.resolve(basic("gone", 404));
    return Promise.resolve(script("asset"));
  };
  const replies = await worker.message({ type: "cowboy.refresh-shell", progress: true });
  assertEquals(replies.at(-1), { ok: false });
  assertEquals(replies.slice(0, -1), [
    { type: "progress", done: 0, total: 9 },
    { type: "progress", done: 6, total: 9 },
  ]);
  assertEquals(await cachedText(worker.caches, SHELL, "/"), undefined);
});

test("a build that did not start is put back to the one that did", async () => {
  // The two-generation retention is what makes this possible: the build the
  // user was running moments ago is still whole, document and assets alike.
  const worker = startWorker();
  const previous = version.replace(/\d+$/, (n) => String(Number(n) - 1));
  await (await worker.caches.open(`${previous}-shell`)).put("/", basic("the build that works"));
  await (await worker.caches.open(SHELL)).put("/", basic("the build that does not start"));

  assertEquals(await worker.message({ type: "cowboy.rollback-shell" }), [{
    ok: true,
    version: previous,
    attempts: 1,
  }]);
  assertEquals(await cachedText(worker.caches, SHELL, "/"), "the build that works");

  // And a navigation now opens it, with no network at all.
  worker.network = () => Promise.reject(new TypeError("offline"));
  assertEquals(await (await worker.navigate("/").response).text(), "the build that works");
});

test("a rolled-back device stops being handed the build it rejected", async () => {
  const worker = startWorker();
  const previous = version.replace(/\d+$/, (n) => String(Number(n) - 1));
  await (await worker.caches.open(`${previous}-shell`)).put("/", basic("the build that works"));
  await worker.message({ type: "cowboy.rollback-shell" });

  // The deployed build is reachable and perfectly healthy. That is not the
  // point: this device has watched it fail to start.
  worker.network = (url) =>
    Promise.resolve(url === "/" ? basic(shellHtml("/assets/main.js", [])) : script("asset"));
  const replies = await worker.message({ type: "cowboy.refresh-shell", progress: true });
  assertEquals(replies, [{ ok: false, rolledBack: true, attempts: 1 }]);
  assertEquals(await cachedText(worker.caches, SHELL, "/"), "the build that works");

  // Not even a background navigation refresh may quietly put it back.
  const visit = worker.navigate("/");
  await visit.settled();
  assertEquals(await cachedText(worker.caches, SHELL, "/"), "the build that works");
});

test("asking again is what lifts a rejection", async () => {
  const worker = startWorker();
  const previous = version.replace(/\d+$/, (n) => String(Number(n) - 1));
  await (await worker.caches.open(`${previous}-shell`)).put("/", basic("the build that works"));
  await worker.message({ type: "cowboy.rollback-shell" });
  worker.network = (url) =>
    Promise.resolve(url === "/" ? basic(shellHtml("/assets/main.js", [])) : script("asset"));

  const replies = await worker.message({
    type: "cowboy.refresh-shell",
    progress: true,
    retry: true,
  });
  assertEquals(replies.at(-1), { ok: true });
  assert((await cachedText(worker.caches, SHELL, "/"))?.includes("/assets/main.js"));
});

test("a clean restart downloads over a damaged cached copy", async () => {
  const worker = startWorker();
  const html = shellHtml("/assets/main-1.js", ["/assets/Mobile.js"]);
  worker.network = (url) => Promise.resolve(url === "/" ? basic(html) : script("damaged"));
  await worker.message({ type: "matrix.refresh-shell" });

  worker.network = (url) => Promise.resolve(url === "/" ? basic(html) : script("repaired"));
  const replies = await worker.message({ type: "matrix.clean-shell" });
  assertEquals(replies[0], { type: "progress", done: 0, total: 0 });
  assertEquals(replies.at(-1), { ok: true });
  assertEquals(await cachedText(worker.caches, ASSETS, "/assets/Mobile.js"), "repaired");
});

test("a clean restart without a network keeps the cached app and a rollback mark", async () => {
  const worker = startWorker();
  const html = shellHtml("/assets/main-1.js", ["/assets/Mobile.js"]);
  worker.network = (url) => Promise.resolve(url === "/" ? basic(html) : script("cached"));
  await worker.message({ type: "matrix.refresh-shell" });
  const state = await worker.caches.open(`${version}-state`);
  const mark = /const ROLLBACK_MARK = "([^"]+)"/.exec(source)![1]!;
  await state.put(mark, new Response("2"));

  worker.network = () => Promise.reject(new TypeError("offline"));
  assertEquals((await worker.message({ type: "matrix.clean-shell" })).at(-1), { ok: false });
  assertEquals(await cachedText(worker.caches, SHELL, "/"), html);
  assertEquals(await cachedText(worker.caches, ASSETS, "/assets/Mobile.js"), "cached");
  assertEquals(await (await state.match(mark))!.text(), "2");
});

test("a second failed start is counted, so the surface can give up", async () => {
  const worker = startWorker();
  const previous = version.replace(/\d+$/, (n) => String(Number(n) - 1));
  await (await worker.caches.open(`${previous}-shell`)).put("/", basic("the build that works"));
  assertEquals((await worker.message({ type: "cowboy.rollback-shell" }))[0], {
    ok: true,
    version: previous,
    attempts: 1,
  });
  assertEquals((await worker.message({ type: "cowboy.rollback-shell" }))[0], {
    ok: true,
    version: previous,
    attempts: 2,
  });
});

test("with nothing cached to fall back to, the rollback refuses", async () => {
  // Refusing is the honest answer: the caller keeps running what it has, and
  // the client falls through to its ordinary forward recovery.
  const worker = startWorker();
  await (await worker.caches.open(SHELL)).put("/", basic("the only build here"));
  assertEquals(await worker.message({ type: "cowboy.rollback-shell" }), [{
    ok: false,
    attempts: 0,
  }]);
  assertEquals(await cachedText(worker.caches, SHELL, "/"), "the only build here");
});

test("admin, passkey and identity requests never touch the shell cache", async () => {
  const worker = startWorker();
  await (await worker.caches.open(SHELL)).put("/", basic("cached shell"));
  worker.network = (url) => Promise.resolve(basic("network " + url));
  for (const url of ["/admin", "/admin/users", "/passkey.html"]) {
    assertEquals(await (await worker.navigate(url).response).text(), "network " + url);
  }
  assertEquals(await cachedText(worker.caches, SHELL, "/"), "cached shell");
});

test("the challenge and page-signed API reads bypass the worker and never fall back to a cache", async () => {
  const worker = startWorker();
  const challenge = "/api/auth/browser/challenge";
  const signed = ["/api/auth/status", "/api/admin/status", "/api/usage", "/api/provider-accounts/usage"];
  const cache = await worker.caches.open(ASSETS);
  // Even an accidentally stored entry must not answer a session-specific GET.
  for (const path of [challenge, ...signed]) await cache.put(path, basic("not a live response"));
  const proof = { "x-cowboy-browser-proof": "already-signed" };
  worker.network = () => Promise.reject(new TypeError("Load failed"));
  for (const path of [challenge, ...signed]) {
    assertEquals(await worker.get(path, path === challenge ? undefined : proof).then(() => "served a cache", () => "network failed"), "network failed");
  }
  assertEquals(worker.fetched, [challenge, ...signed]);
  assertEquals(worker.intercepted, []);
  worker.network = (path) => Promise.resolve(basic("network " + path));
  for (const path of [challenge, ...signed]) {
    assertEquals(await (await worker.get(path, path === challenge ? undefined : proof)).text(), "network " + path);
    assertEquals(await cachedText(worker.caches, ASSETS, path), "not a live response");
  }
  assertEquals(worker.intercepted, []);
});

test("unsigned protected GETs still use the worker signer without auth/admin or ordinary API caching", async () => {
  const worker = startWorker();
  const unsigned = ["/api/auth/status", "/api/admin/users", "/api/artifacts/image.png", "/api/usage"];
  worker.network = (path) => Promise.resolve(basic("network " + path));
  for (const path of unsigned) {
    assertEquals(await (await worker.get(path)).text(), "network " + path);
    assertEquals(await worker.caches.match(path), undefined);
  }
  assertEquals(worker.intercepted, unsigned);
  worker.network = () => Promise.reject(new TypeError("offline"));
  for (const path of unsigned) {
    assertEquals(await worker.get(path).then(() => "cached", () => "network failed"), "network failed");
  }
  assertEquals(worker.fetched, [...unsigned, ...unsigned]);
});

test("a page-signed immutable history read still owns its intentional history cache", async () => {
  const worker = startWorker();
  const page = "/api/history/session?before=1";
  const response = new Response("complete page", { headers: { "x-cowboy-history": "complete" } });
  Object.defineProperty(response, "type", { value: "basic" });
  worker.network = () => Promise.resolve(response);
  const headers = { "x-cowboy-browser-proof": "already-signed" };
  assertEquals(await (await worker.get(page, headers)).text(), "complete page");
  await new Promise((resolve) => setTimeout(resolve, 0));
  worker.network = () => Promise.reject(new TypeError("offline"));
  assertEquals(await (await worker.get(page, headers)).text(), "complete page");
  assertEquals(worker.fetched, [page]);
  assertEquals(worker.intercepted, [page, page]);
});

test("ci-count: refresh shares six sliding slots and carries retained shell assets forward", async () => {
  const worker = startWorker();
  const vendor = "/assets/vendor.js";
  const stale = "cowboy-v1-assets";
  await (await worker.caches.open(stale)).put(vendor, script("old vendor"));
  await worker.caches.open("cowboy-v2-shell");
  const boot = Array.from({ length: 24 }, (_, i) => `/assets/chunk-${i}.js`);
  const slow = Promise.withResolvers<Response>();
  const advanced = Promise.withResolvers<void>();
  let active = 0;
  let peak = 0;
  worker.network = async (url) => {
    if (url === "/") return basic(shellHtml("/assets/main.js", [...boot, vendor]));
    peak = Math.max(peak, ++active);
    if (url === boot[6]) advanced.resolve();
    const result = await (url === boot[0] ? slow.promise : Promise.resolve(script("ok")));
    active--;
    return result;
  };
  const request = { type: "cowboy.refresh-shell", progress: true };
  const one = worker.message(request);
  const two = worker.message(request);
  await advanced.promise;
  slow.resolve(script("late"));
  for (const replies of await Promise.all([one, two])) {
    assertEquals(replies.at(-1), { ok: true });
    assertEquals(replies.at(-2), { type: "progress", done: 26, total: 26 });
    assert(replies.length <= 4);
  }
  assertEquals(peak, 6);
  assertEquals(worker.fetched.filter((url) => url === "/").length, 1);
  assertEquals(worker.credentials.get("/"), "same-origin");
  for (const url of boot) assertEquals(worker.credentials.get(url), "omit");
  assert(!worker.fetched.includes(vendor));
  assertEquals(await cachedText(worker.caches, ASSETS, vendor), "old vendor");
  assert(!worker.caches.byName.has(stale));
  await worker.get("/assets/optional.js");
  assertEquals(worker.credentials.get("/assets/optional.js"), "omit");
});

test("canonical matrix service-worker commands, boot assets, and matrix-v caches work alongside legacy names", async () => {
  const worker = startWorker();
  const prevMatrixShell = "matrix-v1-shell";
  const prevMatrixAssets = "matrix-v1-assets";
  await (await worker.caches.open(prevMatrixShell)).put("/", basic("previous matrix shell"));
  await (await worker.caches.open(prevMatrixAssets)).put("/assets/retained.js", script("retained"));

  worker.network = async (url) => {
    if (url === "/") {
      return basic(
        '<html><head><script type="application/json" id="matrix-boot-assets">["/assets/retained.js","/assets/new.js"]</script></head><body><script type="module" src="/assets/main.js"></script></body></html>',
      );
    }
    return script(`fresh:${url}`);
  };

  const refreshReplies = await worker.message({ type: "matrix.refresh-shell", progress: true });
  assertEquals(refreshReplies.at(-1), { ok: true });
  assert(!worker.fetched.includes("/assets/retained.js"));
  assertEquals(await cachedText(worker.caches, ASSETS, "/assets/retained.js"), "retained");
  assertEquals(await cachedText(worker.caches, ASSETS, "/assets/new.js"), "fresh:/assets/new.js");

  const rollbackReplies = await worker.message({ type: "matrix.rollback-shell" });
  assertEquals(rollbackReplies.at(-1), { ok: true, version: "matrix-v1", attempts: 1 });
  assertEquals(await cachedText(worker.caches, SHELL, "/"), "previous matrix shell");
});

test("sign-in, callback and sign-out navigations bypass a warm shell exactly", async () => {
  const worker = startWorker();
  await (await worker.caches.open(SHELL)).put("/", basic("cached app"));
  for (const url of ["/auth/sign-in", "/auth/callback?state=offline&code=fake", "/auth/sign-out"]) {
    let bypassed = false;
    try {
      await worker.navigate(url).response;
    } catch (error) {
      bypassed = String(error).includes("the worker did not answer");
    }
    assert(bypassed, url);
  }
  assertEquals(await worker.navigate("/auth/sign-in-extra").response.then((r) => r.text()), "cached app");
});

test("the controlling worker explicitly confirms the sign-in exception", async () => {
  const worker = startWorker();
  assertEquals(await Promise.race([
    worker.message({ type: "matrix.auth-navigation" }),
    new Promise((resolve) => setTimeout(() => resolve(null), 100)),
  ]), [{ ready: true }]);
});
