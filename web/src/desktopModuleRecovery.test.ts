// The pre-module guard has to run before React or even Vite's entry script
// exists. Execute the actual inline script in a new fake document for each
// navigation, keeping the URL and tab storage, just as WebKit does.
import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert.ts";

const html = await readFile(new URL("../index.html", import.meta.url), "utf8");
const guard = [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)]
  .map((match) => match[1]!)
  .find((script) => script.includes('const KEY = "cowboy:desktop-module-recovery"'))!;
const origin = "https://cowboy.test";
const ledger = "cowboy:desktop-module-recovery";
const cockpit = "/assets/DesktopCockpitShell-fresh.js";
const bootDocument = `<link rel="modulepreload" href="/assets/shared.js">
<script type="module" src="/assets/main-fresh.js"></script>
<script type="application/json" id="cowboy-boot-assets">
["/assets/DesktopApp-fresh.js", "${cockpit}", "/assets/stage.css"]
</script>`;
const ready = (path: string) => path === "/"
  ? new Response(bootDocument, { headers: { "content-type": "text/html" } })
  : new Response("", { headers: { "content-type": path.endsWith(".css") ? "text/css" : "text/javascript" } });

async function settle(): Promise<void> {
  // Responses in the fixture settle in microtasks, including the six-asset
  // Promise.all. No real time or network is used to decide the counts.
  for (let i = 0; i < 40; i++) await Promise.resolve();
}

class Clock {
  now = 1_000_000;
  private next = 0;
  private timers = new Map<number, { at: number; run: () => void }>();
  set = (run: () => void, ms: number): number => {
    const id = ++this.next;
    this.timers.set(id, { at: this.now + ms, run });
    return id;
  };
  clear = (id: number): void => { this.timers.delete(id); };
  discardDocument(): void { this.timers.clear(); }
  async advance(ms: number): Promise<void> {
    const end = this.now + ms;
    // Deliver the current task's microtasks before time advances to the
    // first timer, as the browser event loop would.
    await settle();
    while (true) {
      const next = [...this.timers].sort((a, b) => a[1].at - b[1].at)[0];
      if (!next || next[1].at > end) break;
      this.now = next[1].at;
      this.timers.delete(next[0]);
      next[1].run();
      await settle();
    }
    this.now = end;
    await settle();
  }
}

function fixture({ denyStorage = false, desktop = true, workerPending = false, held = false, shown = false } = {}) {
  const clock = new Clock();
  const storage = new Map<string, string>();
  const navigations: { url: string; at: number }[] = [];
  const requests: { path: string; method: string }[] = [];
  const services = { network: async (path: string, _init: RequestInit): Promise<Response> => ready(path) };
  const sessionStorage = {
    getItem: (key: string) => {
      if (denyStorage) throw new Error("storage denied");
      return storage.get(key) ?? null;
    },
    setItem: (key: string, value: string) => {
      if (denyStorage) throw new Error("storage denied");
      storage.set(key, value);
    },
    removeItem: (key: string) => {
      if (denyStorage) throw new Error("storage denied");
      storage.delete(key);
    },
  };
  function boot(url = origin + "/?session=one#drafts") {
    clock.discardDocument();
    let nextUrl: string | undefined;
    let click: (() => void) | undefined;
    const listeners = new Map<string, (event: unknown) => void>();
    const root = { innerHTML: shown ? "the cockpit" : "" };
    const window: {
      __cowboyRecoverLatestBundle?: (force?: boolean) => Promise<void>;
      __cowboyDesktopBootReady?: () => (() => void) | undefined;
      matrixStartAgain?: () => boolean;
    } = held ? { matrixStartAgain: () => false } : {};
    const document = {
      readyState: "complete",
      visibilityState: "visible",
      addEventListener: (type: string, listen: (event: unknown) => void) => listeners.set(type, listen),
      getElementById: (id: string) => id === "root" ? root :
        id === "app-splash" ? (shown ? null : root) :
        id === "cowboy-recovery-retry" && root.innerHTML.includes(id)
          ? { addEventListener: (_type: string, run: () => void) => { click = run; } }
          : null,
    };
    const location = {
      get href() { return url; },
      origin,
      replace: (target: string) => {
        navigations.push({ url: target, at: clock.now });
        nextUrl = target;
      },
    };
    new Function(
      "window", "document", "navigator", "location", "sessionStorage", "history", "matchMedia",
      "Date", "setTimeout", "clearTimeout", "addEventListener", "fetch", "HTMLScriptElement", guard,
    )(
      window, document, {
        platform: desktop ? "MacIntel" : "iPhone",
        maxTouchPoints: desktop ? 0 : 5,
        // Some WKWebViews leave this promise pending after a deploy.
        serviceWorker: { getRegistration: () => workerPending ? new Promise(() => {}) : Promise.resolve(undefined) },
      },
      location, sessionStorage,
      { state: {}, replaceState: (_state: unknown, _unused: string, target: string) => { url = target; } },
      () => ({ matches: desktop }), { now: () => clock.now }, clock.set, clock.clear,
      (type: string, listen: (event: unknown) => void) => listeners.set(type, listen),
      (url: string | URL, init: RequestInit) => {
        const path = new URL(url, origin).pathname;
        requests.push({ path, method: init.method ?? "GET" });
        return services.network(path, init);
      },
      class Script {},
    );
    const emit = (type: string, event: unknown = {}) => listeners.get(type)?.(event);
    return {
      get nextUrl() { return nextUrl; },
      get url() { return url; },
      signalMounted: window.__cowboyDesktopBootReady,
      recover: window.__cowboyRecoverLatestBundle,
      fail: () => emit("unhandledrejection", { reason: new TypeError("Importing a module script failed."), preventDefault() {} }),
      emit,
      screen: () => root.innerHTML,
      retry: () => { assert(click !== undefined, "manual recovery button"); click!(); },
    };
  }
  return { clock, storage, navigations, requests, services, boot };
}

for (const denyStorage of [false, true]) {
  test(`[ci-count] 66 rapid failed boots cannot become a document replacement storm (storage denied: ${denyStorage})`, async () => {
    const lab = fixture({ denyStorage });
    let page = lab.boot();
    for (let iteration = 0; iteration < 66; iteration++) {
      if (page.nextUrl) page = lab.boot(page.nextUrl);
      // Previously DesktopApp acknowledged boot before the cockpit resolved;
      // a second error signal (React's boundary) could also join this one.
      page.signalMounted?.();
      page.fail();
      await page.recover?.();
      for (const event of ["focus", "online", "pageshow", "visibilitychange"]) page.emit(event);
      await lab.clock.advance(250);
    }
    assertEquals(lab.navigations.length, 3);
    assert(lab.navigations[1]!.at - lab.navigations[0]!.at >= 1_000);
    assert(lab.navigations[2]!.at - lab.navigations[1]!.at >= 2_000);
    assert(page.screen().includes("Retry update"));
    await lab.clock.advance(120_000);
    page.fail();
    page.emit("online");
    await settle();
    assertEquals(lab.navigations.length, 3, "neither time nor a lifecycle event resets the cap");
    assertEquals(lab.requests.filter((r) => r.path === "/").length, 3, "no background storm at the cap");

    // An explicit press starts a new bounded recovery episode.
    page.retry();
    await settle();
    assertEquals(lab.navigations.length, 4);
    assert(new URL(lab.navigations.at(-1)!.url).searchParams.get("cowboy-recover")!.endsWith(".1"));
  });
}

test("a restart with 502s and a missing cockpit waits in one document until the boot closure is ready", async () => {
  const lab = fixture();
  let phase: "down" | "partial" | "ready" = "down";
  lab.services.network = async (path) => {
    if (phase === "down" || (phase === "partial" && path === cockpit)) {
      return new Response("unavailable", { status: 502 });
    }
    return ready(path);
  };
  const page = lab.boot();
  page.fail();
  await settle();
  assertEquals(lab.navigations.length, 0);
  assertEquals(lab.storage.has(ledger), false);
  phase = "partial";
  await lab.clock.advance(2_000);
  assert(lab.requests.some((request) => request.path === cockpit && request.method === "HEAD"));
  assertEquals(lab.navigations.length, 0, "main.js is reachable, but cockpit is not");
  for (const event of ["focus", "online", "pageshow", "visibilitychange"]) page.emit(event);
  await settle();
  assertEquals(lab.requests.filter((r) => r.path === "/").length, 2);
  phase = "ready";
  await lab.clock.advance(4_000);
  assertEquals(lab.navigations.length, 1);
  assert(lab.requests.some((request) => request.path === "/assets/stage.css"));

  const recovered = lab.boot(page.nextUrl);
  assert(new URL(recovered.url).searchParams.has("cowboy-recover"));
  const cleanup = recovered.signalMounted?.();
  await lab.clock.advance(7_999);
  assert(lab.storage.has(ledger), "partly mounted is not settled");
  cleanup?.(); // StrictMode or a failed commit cannot settle the ledger.
  await lab.clock.advance(1);
  assert(lab.storage.has(ledger));
  recovered.signalMounted?.();
  await lab.clock.advance(8_000);
  assertEquals(lab.storage.has(ledger), false);
  assertEquals(recovered.url, origin + "/?session=one#drafts");
  recovered.fail();
  await settle();
  assertEquals(lab.navigations.length, 2, "a genuinely later failure gets a fresh budget");
});

test("a wedged readiness fetch is aborted and retried without navigating", async () => {
  const lab = fixture();
  let aborted = false;
  lab.services.network = (_path, init) => new Promise((_resolve, reject) => {
    init.signal!.addEventListener("abort", () => {
      aborted = true;
      reject(new Error("aborted"));
    });
  });
  const page = lab.boot();
  page.fail();
  await lab.clock.advance(11_999);
  assertEquals(aborted, false);
  await lab.clock.advance(1);
  assertEquals(aborted, true);
  assertEquals(lab.navigations.length, 0);
  assert(page.screen().includes("Retry update"));
  lab.services.network = async (path) => ready(path);
  await lab.clock.advance(2_000);
  assertEquals(lab.navigations.length, 1);
});

test("a slow but available boot closure makes progress across bounded probe windows", async () => {
  const lab = fixture();
  const chunks = Array.from({ length: 18 }, (_, i) => `/assets/chunk-${i}.js`);
  lab.services.network = (path, init) => {
    if (path === "/") return Promise.resolve(new Response(
      `<script type="module" src="/assets/main-fresh.js"></script>
      <script id="cowboy-boot-assets" type="application/json">${JSON.stringify(chunks)}</script>`,
      { headers: { "content-type": "text/html" } },
    ));
    return new Promise((resolve, reject) => {
      if (init.signal!.aborted) {
        reject(new Error("aborted"));
        return;
      }
      const timer = lab.clock.set(() => resolve(ready(path)), 5_000);
      init.signal!.addEventListener("abort", () => {
        lab.clock.clear(timer);
        reject(new Error("aborted"));
      });
    });
  };
  const page = lab.boot();
  page.fail();
  await lab.clock.advance(12_000);
  assertEquals(lab.navigations.length, 0);
  // Two complete six-asset batches (including the entry) fit the first
  // window. Rechecking all of them would never leave the 12s deadline.
  await lab.clock.advance(12_000);
  assertEquals(lab.navigations.length, 1);
  assertEquals(lab.requests.filter((r) => r.path === chunks[0]).length, 1);
  assertEquals(lab.requests.filter((r) => r.path === "/assets/main-fresh.js").length, 2);
});

test("a different deployed entry starts a fresh readiness check", async () => {
  const lab = fixture();
  let nextBuild = false;
  lab.services.network = async (path) => {
    if (path === "/") return new Response(
      nextBuild ? bootDocument.replace("main-fresh.js", "main-next.js") : bootDocument,
      { headers: { "content-type": "text/html" } },
    );
    // In the first probe the cockpit blocks admission. In a different build
    // the shared preload must be checked again, not borrowed from that probe.
    if (path === (nextBuild ? "/assets/shared.js" : cockpit)) {
      return new Response("unavailable", { status: 502 });
    }
    return ready(path);
  };
  lab.boot().fail();
  await settle();
  nextBuild = true;
  await lab.clock.advance(2_000);
  assertEquals(lab.requests.filter((r) => r.path === "/assets/shared.js").length, 2);
  assertEquals(lab.navigations.length, 0);
});

test("a wedged service worker updater cannot hold a ready deployment's recovery open", async () => {
  const lab = fixture({ workerPending: true });
  lab.boot().fail();
  await settle();
  assertEquals(lab.navigations.length, 1);
});

test("socket, auth and network events do not start module recovery; Mobile keeps its own guard", async () => {
  const lab = fixture();
  const page = lab.boot();
  page.emit("error", { message: "WebSocket disconnected" });
  page.emit("unhandledrejection", { reason: new Error("HTTP 502") });
  for (const event of ["cowboy:product-auth-lost", "cowboy:product-auth-cookie-changed", "online", "focus", "pageshow"]) page.emit(event);
  await lab.clock.advance(30_000);
  assertEquals(lab.navigations.length, 0);
  assertEquals(lab.requests.length, 0);
  const mobile = fixture({ desktop: false }).boot();
  assertEquals(mobile.recover, undefined);
});

test("a page that started again too often stays, keeps its screen and waits for a press", async () => {
  for (const shown of [false, true]) {
    const lab = fixture({ held: true, shown });
    const page = lab.boot();
    page.fail();
    page.emit("online");
    await lab.clock.advance(120_000);
    assertEquals(lab.navigations.length, 0);
    assertEquals(page.screen().includes("Retry update"), !shown);
    if (shown) assertEquals(page.screen(), "the cockpit");
    else page.retry();
    await settle();
    assertEquals(lab.navigations.length, shown ? 0 : 1);
  }
});
