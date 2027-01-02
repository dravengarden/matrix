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

/** The offers are the largest answer of an opening and seldom change. The
 *  device keeps the last ones. The service says when they still hold, for this
 *  person, and only then they are used. */
export async function readOffers(
  network: (path: string, init: RequestInit) => Promise<Response>,
  store: () => { load(key: string): string | null; save(key: string, text: string): void },
  init: RequestInit,
): Promise<Response> {
  let known: string | null = null;
  // Before the first sign-in of this device there is no store.
  try { known = store().load("offers"); } catch { /* asked in full */ }
  const version = known?.slice(0, 64);
  const reply = await network("/v1/projects", {
    ...init, headers: { "matrix-reads": "versions", ...(version === undefined ? {} : { "matrix-known": version }) },
  });
  const named = reply.headers.get("matrix-version");
  if (known !== null && reply.status === 204 && named === version)
    return new Response(known.slice(64), { headers: reply.headers });
  if (reply.status === 200 && named?.length === 64)
    void reply.clone().text().then(text => { store().save("offers", named + text); }).catch(() => undefined);
  return reply;
}
