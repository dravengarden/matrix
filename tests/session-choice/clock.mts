// One clock for a browser case: the page, its service worker and the service of
// the test all follow it. It moves in small steps, and each step waits for the
// page, so a slow machine makes a case slower but never changes its order.
import type { BrowserContext, Page } from "playwright";

const STEP = 50;
/** The service answers this address at once and keeps no note of it. */
export const CLOCK = "/test-clock";
const begun = Date.now();
let at = begun;
let timers: { due: number; fire: () => void }[] = [];

export const time = (): number => at;
export const pause = (ms: number): Promise<void> =>
  new Promise(fire => { timers.push({ due: at + Math.max(0, ms), fire }); });
/** Calls `run` every `ms` until the returned function is called. */
export function every(ms: number, run: () => void): () => void {
  let on = true;
  const again = (): void => void pause(ms).then(() => { if (on) { run(); again(); } });
  again();
  return () => { on = false; };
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
  line.onmessage = e => {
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
 *  passes while a request is on its real way. A page without a worker, or a
 *  worker that was stopped, answers nothing. */
const moved = (page: Page, to: number): Promise<void> => page.evaluate(to => {
  const box = globalThis as unknown as { testClock?: BroadcastChannel };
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
  return navigator.serviceWorker.controller === null ? undefined : reached;
}, to);
const SILENT = 300;

/** Starts the clock for a browser. The returned function stops it. */
export async function follow(context: BrowserContext): Promise<() => Promise<void>> {
  timers = [];
  await context.clock.install({ time: at });
  await context.clock.pauseAt(at + 1);
  at++;
  let on = true;
  const running = (async () => {
    while (on) {
      await new Promise(resolve => { setImmediate(resolve); });
      const due = Math.min(...timers.map(timer => timer.due));
      const step = Math.max(1, Math.min(STEP, due - at));
      // A page on its way to another address cannot answer. The next step reaches it.
      await context.clock.runFor(step).catch(() => undefined);
      at += step;
      const page = context.pages()[0];
      if (page) {
        // Real, and only for a worker that is gone.
        const end = Promise.withResolvers<void>(), limit = setTimeout(end.resolve, SILENT);
        await Promise.race([moved(page, at).catch(() => undefined), end.promise]);
        clearTimeout(limit);
      }
      const ready = timers.filter(timer => timer.due <= at).sort((a, b) => a.due - b.due);
      timers = timers.filter(timer => timer.due > at);
      for (const timer of ready) timer.fire();
    }
  })();
  return async () => { on = false; await running; };
}
