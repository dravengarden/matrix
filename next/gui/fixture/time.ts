// Time in tests is simulated. The body of a test runs on the fake clock of
// bun:test, which setTimeout, setInterval, Date, performance.now and
// AbortSignal.timeout all follow. Whenever the program is at rest, the clock
// jumps to the next timer that is due. So a wait costs nothing, and the same
// start gives the same order every time.
import { jest, test as real } from "bun:test";

const DAY = 86_400_000;
/** Each test begins a day after the one before, so what a module remembers of it is old. */
let today = Date.UTC(2027, 0, 1);
// Taken before any test replaces them.
const soon = globalThis.setImmediate;
const turn = (): Promise<void> => new Promise(resolve => { soon(resolve); });
/** Turns without a timer, a few seconds. They only end a test in which nothing
 *  moves any more: outside work such as an import may take some. */
const STUCK = 200_000;
let busy = 0;

/** Digests are computed beside the event loop. The clock stands until they are here. */
function counted(): () => void {
  busy = 0;
  const { subtle } = crypto;
  const digest = subtle.digest.bind(subtle);
  subtle.digest = (...args) => {
    busy++;
    return digest(...args).finally(() => { busy--; });
  };
  return () => { Reflect.deleteProperty(subtle, "digest"); };
}

async function simulated(run: () => unknown): Promise<void> {
  jest.useFakeTimers({ now: today += DAY });
  const end = counted();
  let over = false;
  const body = (async () => { await run(); })().finally(() => { over = true; });
  body.catch(() => undefined);
  try {
    for (let idle = 0; ; ) {
      await turn();
      await turn();
      if (over) break;
      if (busy > 0) continue;
      if (jest.getTimerCount() > 0) {
        idle = 0;
        jest.advanceTimersToNextTimer();
      } else if (++idle > STUCK) throw new Error("The test stands still: it waits, and no timer is due.");
    }
    await body;
  } finally {
    end();
    jest.useRealTimers();
  }
}
/** `test` of bun:test on simulated time. `limit` is real and only ends a broken test. */
export const test = (name: string, run: () => unknown, limit?: number): void => {
  real(name, () => simulated(run), limit);
};

/** Lets the program do all that it can while the clock stands. */
export async function rest(): Promise<void> {
  busy++;
  for (let i = 0; i < 20; i++) await turn();
  busy--;
}
/** Lets simulated time pass. */
export const sleep = (ms: number): Promise<void> => {
  if (!jest.isFakeTimers()) throw new Error("No test waits for real time. Take `test` from fixture/time.ts.");
  return new Promise(resolve => { setTimeout(resolve, ms); });
};
