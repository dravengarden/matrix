// Two ways to the one service: straight, and through a place near the phone.
// Every answer comes from the same service and ledger on both, so a way never
// changes what is true, only how long it takes. Without an offer of the service
// this file passes each call on as it is.
//
// A read may be asked on both ways. Anything that could change something leaves
// this file once: when its answer is lost it fails like a broken line, and the
// journal of the page finds out by the same operation ID.
import { record } from "../crates/service/contract.generated.ts";

type Net = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;
type Store = Pick<Storage, "getItem" | "setItem" | "removeItem">;
/** Runs `go` later. The answer takes it back. */
type Later = (go: () => void, ms: number) => () => void;
interface Kept {
  readonly origin: string;
  readonly up: boolean;
  /** When to look again, and how long the next wait is. */
  readonly at: number;
  readonly pause: number;
  /** Since when the place is in use. */
  readonly since: number;
}
type Kind = "read" | "stream" | "write" | "upload";

export const STORE = "matrix.place";
const MARK = "matrix-ledger";
/** A read without an answer is asked straight as well. */
export const HEDGE_MS = 1500;
/** A change without an answer: is the place still there? */
export const WRITE_MS = 2000;
/** The service says something on the watch every ten seconds, and an answer that
 *  has begun does not pause that long either. */
const SILENT_MS = 12_000;
const DOUBT_MS = 2500;
/** To come back. One in twenty answers of a good line needs more than a second. */
const PROBE_MS = 2000;
const AGAIN_MS = 5000;
const PAUSE_MS = 30_000;
const LONGEST_MS = 300_000;
/** In use for this long, the place counts as steady again. */
const STEADY_MS = 600_000;

/** Which way an answer came, for the timings. */
export const ways: WeakMap<Response, "place" | "direct"> = new WeakMap();

// The sign-in and its proof stay with the service itself.
const OWN = /^\/v1\/(me|place|sign-out-all)$/;
const STREAMS = new Set(["/v1/watch", "/v1/transcript/follow"]);
const READS = new Set(["/v1/transcript", "/v1/transcript/search", "/v1/files", "/v1/pins/list", "/v1/reviews/read",
  "/v1/repository/patch", "/v1/repository/log", "/v1/repository/file-blob", "/v1/repository/commit", "/v1/translation/cached"]);
const ASKS = /^\{"tag":"(list|history|lookup)"[,}]/;

/** Only what is known to change nothing is a read. */
export function kindOf(path: string, init: RequestInit = {}): Kind {
  const [name = ""] = path.split("?");
  if (STREAMS.has(name)) return "stream";
  const method = (init.method ?? "GET").toUpperCase();
  if (method === "GET" || method === "HEAD" || READS.has(name)) return "read";
  if (name === "/v1/commands" && typeof init.body === "string" && ASKS.test(init.body)) return "read";
  return name.startsWith("/v1/uploads/") ? "upload" : "write";
}

function origin(offer: unknown): string | undefined {
  const named = record(offer) ? offer["origin"] : undefined;
  if (typeof named !== "string" || !named.startsWith("https://")) return undefined;
  try { return new URL(named).origin === named ? named : undefined; } catch { return undefined; }
}

/** These report by what they change. */
const ignore = (): void => undefined;
const later: Later = (go, ms) => { const timer = setTimeout(go, ms); return () => clearTimeout(timer); };

export class Place {
  readonly #net: Net;
  readonly #store: Store;
  readonly #later: Later;
  readonly #now: () => number;
  readonly #seen: () => boolean;
  #kept: Kept | undefined;
  /** Calls through the place without an answer yet, and its streams. */
  readonly #held = new Set<AbortController>();
  #slow = 0;
  #doubt: Promise<boolean> | undefined;
  #passing: Promise<boolean> | undefined;
  #looking = false;
  #wake: (() => void) | undefined;

  constructor(net: Net, store: Store = localStorage, wait: Later = later, now: () => number = Date.now,
    seen: () => boolean = () => document.visibilityState !== "hidden") {
    this.#net = net;
    this.#store = store;
    this.#later = wait;
    this.#now = now;
    this.#seen = seen;
    this.reload();
  }

  /** Another tab changed the way, or this page starts. */
  reload(): void {
    let kept: Kept | undefined;
    try {
      const raw: unknown = JSON.parse(this.#store.getItem(STORE) ?? "null");
      const named = origin(raw);
      if (named !== undefined && record(raw)) {
        const number = (name: string, most: number): number => {
          const value = raw[name];
          return typeof value === "number" && value >= 0 ? Math.min(value, most) : 0;
        };
        const now = this.#now();
        kept = { origin: named, up: raw["up"] === true, at: number("at", now + LONGEST_MS), pause: Math.max(PAUSE_MS, number("pause", LONGEST_MS)), since: number("since", now) };
      }
    } catch { /* Without a note the calls go straight. */ }
    this.#take(kept);
  }
  get up(): boolean { return this.#kept?.up === true && this.#doubt === undefined; }

  /** What the service names now, after each good reading of its offers. */
  offer(raw: unknown): void {
    const named = origin(raw);
    if (named === this.#kept?.origin) return;
    this.#save(named === undefined ? undefined : { origin: named, up: false, at: 0, pause: PAUSE_MS, since: 0 });
  }
  /** Signed out. */
  clear(): void { this.#save(undefined); }

  /** The page is looked at again, or the phone has a line again. */
  returned(): void {
    if (this.#kept?.up === false) this.#plan(Math.max(0, Math.min(this.#kept.at - this.#now(), AGAIN_MS)));
  }

  #save(kept: Kept | undefined): void {
    try {
      if (kept === undefined) this.#store.removeItem(STORE);
      else this.#store.setItem(STORE, JSON.stringify(kept));
    } catch { /* This tab still knows it. */ }
    this.#take(kept);
  }
  #take(kept: Kept | undefined): void {
    const was = this.#kept;
    this.#kept = kept;
    if (was?.up === true && kept?.up !== true) {
      // What still waits there fails now instead of at its own long limit.
      for (const one of this.#held) one.abort(new TypeError("The place does not answer."));
      this.#held.clear();
    }
    this.#wake?.();
    this.#wake = undefined;
    if (kept?.up === false) this.#plan(kept.at - this.#now());
  }
  #plan(ms: number): void {
    this.#wake?.();
    this.#wake = this.#later(() => { this.#wake = undefined; this.#look().catch(ignore); }, Math.max(0, ms));
  }

  readonly fetch: Net = (input, init) => {
    const kept = this.#kept;
    if (kept === undefined || typeof input !== "string" || !input.startsWith("/v1/") || OWN.test(input)) return this.#net(input, init);
    if (!this.up) return this.#straight(input, init);
    const kind = kindOf(input, init);
    return kind === "read" || kind === "stream" ? this.#read(kept.origin, input, init ?? {}, kind) : this.#write(kept.origin, input, init ?? {}, kind);
  };

  async #straight(path: string, init?: RequestInit): Promise<Response> {
    const reply = await this.#net(path, init);
    ways.set(reply, "direct");
    return reply;
  }
  async #through(home: string, path: string, init: RequestInit, held: AbortController): Promise<Response> {
    const signal = init.signal == null ? held.signal : AbortSignal.any([init.signal, held.signal]);
    this.#held.add(held);
    try {
      const reply = await this.#net(home + path, { ...init, credentials: "include", signal });
      ways.set(reply, "place");
      return reply;
    } finally {
      this.#held.delete(held);
    }
  }
  /** An answer of the place alone. The service marks each of its own. */
  static #lost(reply: Response): boolean { return [502, 503, 504].includes(reply.status) && !reply.headers.has(MARK); }

  async #read(home: string, path: string, init: RequestInit, kind: "read" | "stream"): Promise<Response> {
    const held = new AbortController(), other = new AbortController();
    const end = init.signal;
    const left = (): boolean => end?.aborted === true;
    type Found = { readonly way: "place" | "direct"; readonly reply?: Response; readonly error?: unknown };
    const near: Promise<Found> = this.#through(home, path, init, held).then(
      (reply): Found => ({ way: "place", reply }), (error: unknown): Found => ({ way: "place", error }));
    const ask = (): Promise<Found> =>
      this.#straight(path, { ...init, signal: end == null ? other.signal : AbortSignal.any([end, other.signal]) }).then(
        (reply): Found => ({ way: "direct", reply }), (error: unknown): Found => ({ way: "direct", error }));
    let cancel = (): void => undefined;
    const slow = new Promise<undefined>((done) => { cancel = this.#later(() => done(undefined), HEDGE_MS); });
    let found = await Promise.race([near, slow]);
    cancel();
    if (found === undefined && !left()) {
      const far = ask();
      found = await Promise.race([near, far]);
      // The one that came first may have failed.
      if (found.way === "direct" && found.reply === undefined) found = await near;
      else if (found.way === "place" && (found.reply === undefined || Place.#lost(found.reply) || found.reply.status === 401)) {
        if (!left()) this.#failed(found.reply);
        found = await far;
      }
      if (found.way === "direct") {
        held.abort();
        if (found.reply !== undefined && ++this.#slow >= 2) { this.#slow = 0; this.#ask().catch(ignore); }
      } else other.abort();
    } else found ??= await near;
    if (found.way === "place") {
      const { reply } = found;
      if (reply !== undefined && !Place.#lost(reply) && reply.status !== 401) {
        this.#slow = 0;
        return this.#listen(reply, held, kind === "read" || path === "/v1/watch");
      }
      if (left()) throw found.error ?? end?.reason;
      this.#failed(reply);
      found = await ask();
    }
    if (found.reply === undefined) throw found.error;
    return found.reply;
  }

  async #write(home: string, path: string, init: RequestInit, kind: "write" | "upload"): Promise<Response> {
    const held = new AbortController();
    // Slow is not lost. Only a place that is gone ends the wait early.
    const cancel = kind === "upload" ? () => undefined : this.#later(() => { this.#ask().catch(ignore); }, WRITE_MS);
    try {
      const reply = await this.#through(home, path, init, held);
      // The guard of the service refused before anything was read.
      if (reply.status === 401) {
        this.#failed(reply);
        return await this.#straight(path, init);
      }
      if (!Place.#lost(reply)) return reply;
      this.#failed(reply);
      throw new TypeError("The answer was lost.");
    } catch (error) {
      if (init.signal?.aborted !== true) this.#ask().catch(ignore);
      throw error;
    } finally {
      cancel();
    }
  }

  /** What is still coming ends with the place. Where something must come, its
   *  silence makes us ask whether the place is still there. */
  #listen(reply: Response, held: AbortController, beats: boolean): Response {
    if (reply.body === null) return reply;
    this.#held.add(held);
    let cancel = (): void => undefined;
    const arm = (): void => {
      cancel();
      if (beats) cancel = this.#later(() => { this.#ask().catch(ignore); arm(); }, SILENT_MS);
    };
    const over = (): void => { cancel(); beats = false; this.#held.delete(held); };
    const reader = reply.body.getReader();
    arm();
    const body = new ReadableStream<Uint8Array>({
      pull: async (out) => {
        try {
          const { done, value } = await reader.read();
          if (done) { over(); out.close(); return; }
          arm();
          out.enqueue(value);
        } catch (error) { over(); out.error(error); }
      },
      cancel: async (reason) => { over(); held.abort(); await reader.cancel(reason).catch(() => undefined); },
    }, { highWaterMark: 0 });
    const same = new Response(body, { status: reply.status, headers: reply.headers });
    ways.set(same, "place");
    return same;
  }

  #failed(reply?: Response): void {
    if (reply?.status === 401) this.#pass().then((good) => { if (!good) this.#down(); }).catch(ignore);
    else this.#ask().catch(ignore);
  }

  /** Is the place still good? Calls go straight until that is known. */
  #ask(): Promise<boolean> {
    if (this.#kept?.up !== true) return Promise.resolve(false);
    return this.#doubt ??= this.#probe(DOUBT_MS).then((good) => {
      this.#doubt = undefined;
      if (!good) this.#down();
      return good;
    });
  }
  #down(): void {
    const kept = this.#kept;
    if (kept?.up !== true) return;
    const now = this.#now();
    const pause = now - kept.since >= STEADY_MS ? PAUSE_MS : kept.pause;
    this.#save({ ...kept, up: false, at: now + pause, pause: Math.min(LONGEST_MS, pause * 2) });
  }

  /** Who the person is, asked through the place. It changes nothing. */
  async #probe(ms: number): Promise<boolean> {
    const home = this.#kept?.origin;
    if (home === undefined) return false;
    const look = async (): Promise<number> => {
      const end = new AbortController();
      const cancel = this.#later(() => end.abort(), ms);
      try {
        const reply = await this.#net(home + "/v1/me", { cache: "no-store", redirect: "error", credentials: "include", signal: end.signal });
        await reply.text();
        return reply.status;
      } catch { return 0; } finally { cancel(); }
    };
    const status = await look();
    return status === 401 ? await this.#pass() && await look() === 200 : status === 200;
  }
  /** Lets this browser sign in at the place with the session it has here. */
  #pass(): Promise<boolean> {
    return this.#passing ??= this.#net("/v1/place", { method: "POST", cache: "no-store", redirect: "error", credentials: "same-origin", signal: AbortSignal.timeout(15_000) })
      .then((reply) => reply.status === 204, () => false).finally(() => { this.#passing = undefined; });
  }

  async #look(): Promise<void> {
    const before = this.#kept;
    // `returned` looks when somebody looks.
    if (before?.up !== false || this.#looking || !this.#seen()) return;
    this.#looking = true;
    let good = false;
    try {
      good = await this.#probe(PROBE_MS);
      if (good) {
        await new Promise<void>((done) => this.#later(done, AGAIN_MS));
        good = await this.#probe(PROBE_MS);
      }
    } finally { this.#looking = false; }
    const kept = this.#kept;
    if (kept?.up !== false || kept.origin !== before.origin) return;
    const now = this.#now();
    this.#save(good ? { ...kept, up: true, since: now } : { ...kept, at: now + kept.pause, pause: Math.min(LONGEST_MS, kept.pause * 2) });
  }
}
