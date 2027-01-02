// One clock for a browser case: the page, its service worker and the service of
// the test all follow it. It runs as fast as it can while the test waits, by
// `pause` or for an element, and looks every 50 ms of its own time. Otherwise,
// while Playwright works, it is never faster than real time. So nothing that
// shows for a moment is missed. Each step waits for the page and for its
// requests: a slow machine makes a case slower but does not change its order.
import { AsyncLocalStorage } from "node:async_hooks";
import { errors, type BrowserContext, type Locator, type Page, type Request } from "playwright";

const STEP = 50;
/** The service answers this address at once and keeps no note of it. */
export const CLOCK = "/test-clock";
const begun = Date.now();
let at = begun;
/** `wanted`: the test itself waits for it, so the clock may hurry. */
let timers: { due: number; wanted: boolean; fire: () => void }[] = [];
/** A page on its way to another address waits for the service and answers nothing. */
let opening = false;
/** Events that the test waits for. They are told, so none of them is missed. */
let events = 0;
/** The page stopped answering. The case ends, and its next wait says so. */
let stuck: Error | undefined;
/** A program beside the browser has its own time. Meanwhile nobody hurries. */
let apart = false;
export const withProgram = (on: boolean): void => { apart = on; };
const beside = new AsyncLocalStorage<true>();
/** What the service does takes its time, but nobody hurries for it. */
export const serving = <T,>(run: () => T): T => beside.run(true, run);

export const time = (): number => at;
/** In whole milliseconds, like every clock. The page refuses times with a fraction. */
export const pause = (ms: number): Promise<void> => new Promise((fire, fail) => {
  if (stuck !== undefined) return void fail(stuck);
  timers.push({ due: at + Math.max(0, Math.ceil(ms)), wanted: beside.getStore() !== true, fire });
});
/** Calls `run` every `ms` until the returned function is called. */
export function every(ms: number, run: () => void): () => void {
  let on = true;
  const again = (): void => void pause(ms).then(() => { if (on) { run(); again(); } });
  serving(again);
  return () => { on = false; };
}

async function reached(what: string, limit: number | undefined, check: () => Promise<boolean>): Promise<void> {
  const end = at + (limit ?? 30_000);
  while (!await check()) {
    if (at >= end) throw new errors.TimeoutError(`Timeout ${String(limit ?? 30_000)}ms exceeded.\n  - waiting for ${what}`);
    await pause(STEP);
  }
}
/** Playwright looks for an element in real time. These look on this clock. */
function waitHere(page: Page): void {
  const locator: object = Object.getPrototypeOf(page.locator("html"));
  const own: object = Object.getPrototypeOf(page);
  if (Reflect.has(locator, "onThisClock")) return;
  Reflect.set(locator, "onThisClock", true);
  type Limit = { readonly timeout?: number; readonly state?: string };
  const limit = (given: readonly unknown[]): number | undefined => {
    const last = given.at(-1);
    const named: unknown = typeof last === "object" && last !== null ? Reflect.get(last, "timeout") : undefined;
    return typeof named === "number" ? named : undefined;
  };
  const is = (of: Locator, state: string): Promise<boolean> =>
    state === "visible" ? of.isVisible() : state === "hidden" ? of.isHidden()
      : of.count().then(count => state === "attached" ? count > 0 : count === 0);
  // Under a navigation there is no answer. The next look has one.
  const look = (run: () => Promise<boolean>) => (): Promise<boolean> => run().catch((error: unknown) => {
    if (/strict mode|closed/.test(String(error))) throw error;
    return false;
  });
  Reflect.set(locator, "waitFor", function (this: Locator, given: Limit = {}): Promise<void> {
    return reached(`${String(this)} to be ${given.state ?? "visible"}`, given.timeout, look(() => is(this, given.state ?? "visible")));
  });
  const before = (name: string, ready: (of: Locator) => Promise<boolean>): void => {
    const run: unknown = Reflect.get(locator, name);
    if (typeof run !== "function") throw new Error("Playwright has no " + name);
    Reflect.set(locator, name, async function (this: Locator, ...given: unknown[]): Promise<unknown> {
      await reached(`${String(this)} for ${name}`, limit(given), look(() => ready(this)));
      return Reflect.apply(run, this, given);
    });
  };
  const usable = async (of: Locator): Promise<boolean> => await of.isVisible() && await of.isEnabled();
  for (const name of ["click", "tap", "fill", "hover"]) before(name, usable);
  for (const name of ["press", "focus", "dispatchEvent", "evaluate", "innerText", "textContent", "getAttribute", "inputValue", "boundingBox",
    "isChecked", "isEnabled", "isDisabled", "scrollIntoViewIfNeeded"]) {
    const attached = Reflect.get(locator, "count") as (this: Locator) => Promise<number>;
    before(name, async of => await attached.call(of) > 0);
  }
  Reflect.set(own, "waitForFunction", function (this: Page, run: string, given: unknown, options: Limit = {}): Promise<void> {
    return reached("a condition in the page", options.timeout, look(async () => Boolean(await this.evaluate(run, given))));
  });  const event: unknown = Reflect.get(own, "waitForEvent");
  if (typeof event !== "function") throw new Error("Playwright has no waitForEvent");
  Reflect.set(own, "waitForEvent", async function (this: Page, ...given: unknown[]): Promise<unknown> {
    events++;
    try { return await Reflect.apply(event, this, given); } finally { events--; }
  });

}

/** Goes before the source of the worker. Playwright's clock does not reach it.
 *  Always the same text: another one would be an update of the page. */
export const workerClock = `(() => {
  let at = ${String(begun)}, next = 1, told = false;
  const timers = new Map(), Real = Date;
  self.Date = class extends Real { constructor(...a) { a.length ? super(...a) : super(at); } static now() { return at; } };
  const add = (run, ms = 0, again) => { timers.set(next, { due: at + Math.max(1, ms), run, again }); return next++; };
  self.setTimeout = (run, ms, ...a) => add(() => run(...a), ms);
  self.setInterval = (run, ms, ...a) => add(() => run(...a), ms, Math.max(1, ms));
  self.clearTimeout = self.clearInterval = id => { timers.delete(id); };
  AbortSignal.timeout = ms => { const c = new AbortController(); add(() => c.abort(new DOMException("signal timed out", "TimeoutError")), ms); return c.signal; };
  const line = new BroadcastChannel("test-clock"), ask = self.fetch.bind(self);
  line.onmessage = self.testMove = e => {
    if (typeof e.data !== "number") return;
    if (!told) { // A new worker learns the time. None of it passed for its timers.
      told = true;
      for (const t of timers.values()) t.due += e.data - at;
      at = e.data;
    }
    while (true) {
      const [id, t] = [...timers].filter(([, t]) => t.due <= e.data).sort((a, b) => a[1].due - b[1].due)[0] ?? [];
      if (!t) break;
      at = Math.max(at, t.due);
      if (t.again) t.due += t.again; else timers.delete(id);
      t.run();
    }
    at = Math.max(at, e.data);
    ask("${CLOCK}").catch(() => undefined).then(() => line.postMessage({ reached: e.data }));
  };
})();
`;

/** Moves the worker, and waits until its question reached the service and came
 *  back. What the page asked before is there by then, so no limit of the page
 *  passes while a request is on its real way. A page without a worker asks
 *  itself, and so does one (`alone`) whose worker was stopped or is out of reach
 *  since the network process of WebKit ended. */
const moved = (page: Page, to: number, alone: boolean): Promise<void> => page.evaluate(([to, address, alone]) => {
  const box = globalThis as unknown as { testClock?: BroadcastChannel; testAsk?: typeof fetch; testIdle?: () => Promise<void> | undefined };
  const line = box.testClock ??= new BroadcastChannel("test-clock");
  const reached = new Promise<void>(resolve => {
    const hear = (event: MessageEvent<{ reached?: number }>): void => {
      if (event.data.reached !== to) return;
      line.removeEventListener("message", hear);
      resolve();
    };
    line.addEventListener("message", hear);
  });
  line.postMessage(to);
  return (alone || navigator.serviceWorker.controller === null ? box.testAsk?.(address).then(() => undefined) ?? Promise.resolve() : reached)
    .then(() => box.testIdle?.());
}, [to, CLOCK, alone] as const);
/** Playwright's clock goes from timer to timer over a MessageChannel. In WebKit
 *  every channel is dead once the network process ended (start-guard.js). The
 *  one of the clock goes on by itself then, and only that one. */
function ownChannel(): void {
  const Channel = MessageChannel, later = setTimeout.bind(globalThis), stop = clearTimeout.bind(globalThis);
  globalThis.MessageChannel = new Proxy(Channel, {
    construct(target) {
      const real = new target();
      if (!/postTask/.test(new Error().stack ?? "")) return real;
      const port1: { onmessage?: () => void } = {}, sent: (() => void)[] = [];
      let alive = true;
      real.port1.onmessage = () => sent[0]?.();
      const postMessage = (): void => {
        const limit = later(() => { alive = false; run(); }, alive ? 500 : 0);
        const run = (): void => {
          const place = sent.indexOf(run);
          if (place < 0) return;
          sent.splice(place, 1);
          stop(limit);
          port1.onmessage?.();
        };
        sent.push(run);
        if (alive) real.port2.postMessage(undefined);
      };
      return { port1, port2: { postMessage } };
    },
  });
}
/** What a page stores, reads or computes beside its own program takes real time.
 *  `testIdle` waits for it, so none of it meets a limit of the page that passed
 *  meanwhile. */
function countWork(): void {
  let open = 0, waiting: (() => void)[] = [];
  const begin = (): (() => void) => {
    let over = false;
    open++;
    return () => {
      if (over) return;
      over = true;
      if (--open === 0) { for (const go of waiting) go(); waiting = []; }
    };
  };
  Object.assign(globalThis, { testIdle: () => open === 0 ? undefined : new Promise<void>(resolve => { waiting.push(resolve); }) });
  const around = (on: object, names: readonly string[], ends: readonly string[]): void => {
    for (const name of names) {
      const run: unknown = Reflect.get(on, name);
      if (typeof run !== "function") continue;
      Reflect.set(on, name, function (this: unknown, ...given: unknown[]): unknown {
        const done = begin();
        try {
          const work: unknown = Reflect.apply(run, this, given);
          if (work instanceof Promise) work.then(done, done);
          else for (const end of ends) (work as EventTarget).addEventListener(end, done);
          return work;
        } catch (error) {
          done();
          throw error;
        }
      });
    }
  };
  around(IDBFactory.prototype, ["open", "deleteDatabase"], ["success", "error", "blocked"]);
  around(IDBDatabase.prototype, ["transaction"], ["complete", "abort"]);
  if (!globalThis.isSecureContext) return;
  around(CacheStorage.prototype, ["open", "match", "has", "keys", "delete"], []);
  around(Cache.prototype, ["match", "matchAll", "put", "delete", "keys"], []);
  around(SubtleCrypto.prototype, ["digest", "sign", "verify", "importKey", "generateKey"], []);
}
/** Real, and only for a page that is on its way to another address or a worker
 *  that is gone. Neither answers. */
async function atMost(ms: number, work: Promise<unknown>): Promise<boolean> {
  const end = Promise.withResolvers<boolean>(), limit = setTimeout(() => { end.resolve(false); }, ms);
  const done = await Promise.race([work.then(() => true, () => true), end.promise]);
  clearTimeout(limit);
  return done;
}

/** Starts the clock for a browser. The returned function stops it. */
export async function follow(context: BrowserContext): Promise<() => Promise<void>> {
  timers = [];
  opening = false;
  events = 0;
  apart = false;
  stuck = undefined;
  await context.addInitScript(ownChannel);
  await context.addInitScript(countWork);
  await context.clock.install({ time: at });
  await context.clock.pauseAt(at + 1);
  // The page puts its own fetch in place of this one.
  await context.addInitScript(() => { Object.assign(globalThis, { testAsk: fetch.bind(globalThis) }); });
  let missed = 0, asks = 0;
  // A window that is only being opened has no frame yet.
  const main = (asked: Request): boolean => { try { return asked.frame().parentFrame() === null; } catch { return false; } };
  context.on("request", asked => { if (asked.isNavigationRequest() && main(asked)) opening = true; });
  context.on("requestfailed", asked => { if (asked.isNavigationRequest()) opening = false; });
  const watch = (page: Page): void => void page.on("framenavigated", frame => { if (frame.parentFrame() === null) { opening = false; missed = 0; } });
  context.pages().forEach(watch);
  context.on("page", watch);
  waitHere(context.pages()[0] ?? await context.newPage());
  at++;
  let on = true, last = performance.now();
  const running = (async () => {
    while (on) {
      await new Promise(resolve => { setImmediate(resolve); });
      const hurry = !apart && (opening || events > 0 || timers.some(timer => timer.wanted));
      if (!hurry) await new Promise(resolve => { setTimeout(resolve, 5); });
      const since = performance.now() - last;
      const due = Math.min(...timers.map(timer => timer.due));
      const step = Math.max(1, Math.floor(Math.min(STEP, due - at, hurry ? STEP : since)));
      last = performance.now();
      const moves = context.clock.runFor(step);
      const patient = !opening;
      if (!await atMost(patient ? 30_000 : 20, moves) && patient && !opening) {
        stuck = new Error("the page gave no answer for 30 s");
        for (const timer of timers.splice(0)) timer.fire();
        return;
      }
      at += step;
      const page = context.pages()[0];
      // A worker that only was slow is awaited again: one step in twenty asks it.
      const alone = missed > 2 && ++asks % 20 !== 0;
      if (page) {
        const heard = await atMost(opening ? 20 : 300, moved(page, at, alone));
        if (!opening && !alone) missed = heard ? 0 : missed + 1;
      }
      // The page cannot move the worker that it waits for. Chromium lets the test do it.
      if (opening) await Promise.all(context.serviceWorkers().map(worker => atMost(20, worker.evaluate(to => {
        (globalThis as unknown as { testMove?: (told: { data: number }) => void }).testMove?.({ data: to });
      }, at))));
      const ready = timers.filter(timer => timer.due <= at).sort((a, b) => a.due - b.due);
      timers = timers.filter(timer => timer.due > at);
      for (const timer of ready) timer.fire();
    }
  })();
  return async () => { on = false; await running; };
}
