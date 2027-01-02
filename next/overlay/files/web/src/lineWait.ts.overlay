// What the loading screen says while the first list has not come. A page never
// starts again because of it: a new start throws away what has come so far, and
// the line under the page asks again by itself.
import { useEffect, useState } from "react";

export const SLOW_MS = 8_000;
export const SILENT_MS = 25_000;
export type LineWait = "short" | "slow" | "silent";

/** `heardAt` is when the last part of a list or a conversation came. */
export function lineWait(since: number, now: number, heardAt: unknown): LineWait {
  const heard = typeof heardAt === "number" ? Math.max(since, heardAt) : since;
  if (now - heard >= SILENT_MS) return "silent";
  return now - since >= SLOW_MS ? "slow" : "short";
}

export function useLineWait(): LineWait {
  const [wait, setWait] = useState<LineWait>("short");
  useEffect(() => {
    const since = Date.now();
    const timer = globalThis.setInterval(
      () => setWait(lineWait(since, Date.now(), Reflect.get(globalThis, "matrixHeardAt"))), 1_000);
    return () => globalThis.clearInterval(timer);
  }, []);
  return wait;
}
