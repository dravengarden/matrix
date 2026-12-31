// A line without the offers of the service is half a line: texts would not
// repeat after a cut, and uploads, folders and search would stay off until the
// next connection. So a refusal, a cut or a page of the edge is no answer, and
// the line is complete only with a good one.
import { record } from "../crates/service/contract.generated.ts";

const FIRST_MS = 500;
const PAUSE_MS = 15_000;
/** A slow line gets more time with every attempt. */
const LONGEST_MS = 60_000;

/** The network coming back ends the pause, so does the end of the line. */
export function rest(ms: number, end: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    const done = (): void => {
      clearTimeout(timer);
      end.removeEventListener("abort", done);
      globalThis.removeEventListener?.("online", done);
      resolve();
    };
    const timer = setTimeout(done, ms);
    end.addEventListener("abort", done, { once: true });
    globalThis.addEventListener?.("online", done);
    if (end.aborted) done();
  });
}

export interface Ask {
  readonly end: AbortSignal;
  readonly limit: number;
  /** Told before each attempt how long it may take. */
  began?(limit: number): void;
  /** Sees every answer first. True ends the asking without a list. */
  ends(reply: Response): boolean;
  pause?(ms: number, end: AbortSignal): Promise<void>;
}

/** Asks until a good list has arrived whole. Undefined only at the end of the
 *  line or when `ends` says so. */
export async function untilOffered(
  read: (signal: AbortSignal) => Promise<Response>,
  ask: Ask,
): Promise<{ reply: Response; list: unknown } | undefined> {
  for (let pause = FIRST_MS, { limit } = ask; !ask.end.aborted;
    pause = Math.min(pause * 2, PAUSE_MS), limit = Math.min(limit * 2, Math.max(ask.limit, LONGEST_MS))) {
    ask.began?.(limit);
    const reply = await read(AbortSignal.any([ask.end, AbortSignal.timeout(limit)])).catch(() => undefined);
    if (ask.end.aborted) return;
    if (reply != null) {
      if (ask.ends(reply)) return;
      const list: unknown = reply.ok ? await reply.json().catch(() => undefined) : undefined;
      if (ask.end.aborted) return;
      if (record(list)) return { reply, list };
    }
    ask.began?.(limit + pause);
    await (ask.pause ?? rest)(pause, ask.end);
  }
  return;
}
