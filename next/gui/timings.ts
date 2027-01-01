// What a person waited for, as numbers: the stages of an opening, of a line and
// of each request. Off unless the service offers it. It holds IDs, templates of
// addresses and fixed words, never a text, a title or a whole address. It goes
// out only while nobody waits for anything, and nothing here ever waits.
import { decodeBatch, Refusal } from "../crates/timings/contract.generated.ts";
import { record } from "../crates/service/contract.generated.ts";
import { ways } from "./place.ts";

const PATH = "/v1/timings";
const STORE = "matrix:timings";
/** Kept in memory, and on the device while the page is hidden or closed. */
const ROWS = 300;
const STORED = 48 * 1024;
/** One report, and all of an hour. */
const REPORT = 12 * 1024;
const HOUR = 128 * 1024;
const QUIET_MS = 2000;
const PAUSE_MS = 30_000;
const LONGEST_MS = 600_000;
/** A quick good read outside of any opening is in the records of the service. */
const SLOW_MS = 1000;
/** The conversation can follow the live list, or there is none. */
const CONVERSATION_MS = 10_000;

type Net = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;
type Told = RequestInit & { waited?: number };
/** Tells the end of a body that is read elsewhere, with a reason if it failed. */
export const bodies: WeakMap<Response, (bytes: number, reason?: string) => void> = new WeakMap();

type Event = Record<string, unknown>;
interface Report {
  readonly page: string;
  readonly build: string;
  readonly engine: string;
  readonly platform: string;
  events: Event[];
}
interface Asked {
  readonly path: string;
  readonly key: string;
  readonly from: number;
  readonly quiet: boolean;
  readonly event: Event;
  timer?: ReturnType<typeof setTimeout>;
}
interface Action {
  readonly name: string;
  readonly trace: string;
  readonly at: number;
  readonly from: number;
  readonly session: string | undefined;
  readonly stages: Map<string, number>;
  source?: string;
  outcome?: string;
  after?: string | undefined;
  paints?: boolean;
  timer?: ReturnType<typeof setTimeout>;
}
const MILESTONES: Readonly<Record<string, string>> = {
  transcript_shell_committed: "shell", first_screen_rows_committed: "first_screen",
  history_committed: "history", paint: "paint",
};
/** The answers that a line waits for. */
const ANSWERS: Readonly<Record<string, string>> = { watch: "proved", me: "signed_in", projects: "offers" };
const WORD = /^[a-z][a-z_]{0,31}$/;
const ID = /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/;
/** The second and later parts of an address that are fixed words. */
const PARTS = new Set("library mutations history time order move lease list read stop dismiss follow search clocks checkouts usage limits providers skills layout agents translation metrics security upgrades experiments commit patch log explain".split(" "));

const now = (): number => performance.now();
const whole = (ms: number): number => Math.max(0, Math.min(86_400_000, Math.round(ms)));
const id = (bytes: number): string =>
  Array.from(crypto.getRandomValues(new Uint8Array(bytes)), (b) => b.toString(16).padStart(2, "0")).join("");

/** The template of an address, or undefined for what is not of the service. */
export function template(path: string): string | undefined {
  const parts = /^\/v1\/([^?#]*)/.exec(path)?.[1]?.split("/");
  if (parts?.[0] === undefined || !/^[a-z][a-z-]{0,23}$/.test(parts[0])) return undefined;
  return parts.map((part, i) => i === 0 || PARTS.has(part) ? part : "id").join("/").slice(0, 48);
}

/** The kind and the IDs of a request. Its text can be long and is not parsed: a
 *  quote inside a text is escaped, so none of these can come from one. */
export function about(route: string, body: unknown): { kind?: string; session?: string; operation?: string } {
  if (typeof body !== "string") return {};
  const text = body.length > 1024 ? body.slice(0, 512) + "\n" + body.slice(-512) : body;
  const named = (name: string): string | undefined => {
    const value = new RegExp(`[{,]"${name}":"([^"\\\\]{1,128})"`).exec(text)?.[1];
    return value !== undefined && ID.test(value) ? value : undefined;
  };
  const tag = named("tag");
  const kind = route === "transcript"
    ? text.includes(',"after":') ? "newer" : text.includes(',"before":') ? "older" : "newest"
    : tag !== undefined && WORD.test(tag) ? tag : undefined;
  const session = named("session"), operation = named("operation");
  return { ...((kind != null && kind !== "") ? { kind } : {}), ...((session != null && session !== "") ? { session } : {}), ...((operation != null && operation !== "") ? { operation } : {}) };
}

function why(signal: AbortSignal | null | undefined): readonly [outcome: string, reason: string] {
  if (signal?.aborted !== true) return ["failed", "network"];
  const reason: unknown = signal.reason;
  if (!(reason instanceof Error)) return ["aborted", "aborted"];
  return ["aborted", reason.name === "TimeoutError" ? "timeout" : WORD.test(reason.message) ? reason.message : "aborted"];
}

function browser(): { engine: string; platform: string } {
  const agent = navigator.userAgent;
  const ios = /iPad|iPhone|iPod/.test(agent) || (/Macintosh/.test(agent) && navigator.maxTouchPoints > 1);
  return {
    platform: ios ? "ios" : /Macintosh/.test(agent) ? "macos" : "web",
    engine: !ios && /Chrom(e|ium)\//.test(agent) ? "blink" : /Firefox\//.test(agent) ? "gecko" : /AppleWebKit/.test(agent) ? "webkit" : "other",
  };
}

export class Timings {
  readonly #net: Net;
  readonly #build: string;
  readonly #page = id(8);
  readonly #trace = id(16);
  #on = false;
  #n = 0;
  #rows: Event[] = [];
  #dropped = 0;
  /** Of pages that ended before they could report. */
  #kept: Report[] = [];
  readonly #open = new Set<Asked>();
  readonly #failures = new Map<string, number>();
  #line: Action | undefined;
  #switch: Action | undefined;
  /** Whether the line is up, so that a report would arrive. */
  #ready = false;
  #busyUntil = 0;
  #pause = PAUSE_MS;
  #next = 0;
  #hour = { from: 0, bytes: 0 };
  #sending: AbortController | undefined;
  #timer: ReturnType<typeof setTimeout> | undefined;

  constructor(net: Net, build: string) {
    this.#net = net;
    this.#build = /^[a-z0-9][a-z0-9.-]{0,63}$/.test(build) ? build : "unknown";
    try {
      const raw: unknown = JSON.parse(localStorage.getItem(STORE) ?? "null");
      if (!record(raw)) return;
      const kept: unknown = raw["kept"];
      if (Array.isArray(kept)) this.#kept = kept.filter((r: unknown): r is Report => record(r) && Array.isArray(r["events"]));
      this.#start();
    } catch { /* Without a store nothing is measured before the next offer. */ }
  }

  get on(): boolean { return this.#on; }

  /** What the service says now. The device remembers it for the next start,
   *  which begins before the service can say anything. */
  offer(on: boolean): void {
    if (on === this.#on) return;
    if (!on) return this.clear();
    this.#start();
    this.#save();
  }
  /** Signed out, or no longer wanted. */
  clear(): void {
    this.#on = false;
    this.#rows = [];
    this.#kept = [];
    this.#dropped = 0;
    this.#line = this.#switch = undefined;
    for (const row of this.#open) clearTimeout(row.timer);
    this.#open.clear();
    clearTimeout(this.#timer);
    this.#timer = undefined;
    this.#sending?.abort();
    try { localStorage.removeItem(STORE); } catch { /* It holds nothing that is needed. */ }
  }

  #started = false;
  #start(): void {
    this.#on = true;
    if (this.#started) return;
    this.#started = true;
    const change = (name: string): void => { if (this.#on) this.#push({ tag: "change", at: Date.now(), trace: this.#current(), name }); };
    document.addEventListener("visibilitychange", () => {
      if (!this.#on) return;
      change(document.hidden ? "hidden" : "shown");
      if (!document.hidden) return;
      if (this.#line?.name === "app_open") this.#close(this.#line, "hidden");
      this.#save();
    });
    globalThis.addEventListener("online", () => change("online"));
    globalThis.addEventListener("offline", () => change("offline"));
    if (typeof PerformanceObserver !== "function") return;
    try {
      new PerformanceObserver((list) => {
        for (const entry of list.getEntries())
          if (entry instanceof PerformanceResourceTiming) this.#seen(entry);
      }).observe({ type: "resource" });
    } catch { /* The page's own clock remains. */ }
  }

  /** Names a row in its page. A row that comes twice counts once. */
  #number(): number { return this.#n++ % 1_000_000; }

  #push(event: Event): void {
    this.#rows.push({ n: this.#number(), ...event });
    if (this.#rows.length > ROWS) {
      this.#rows.shift();
      this.#dropped++;
    }
    this.#arm();
  }

  // Requests

  /** The network, with a note of each request to the service. */
  readonly fetch: Net = (input, init) => {
    const route = this.#on && typeof input === "string" && input !== PATH ? template(input) : undefined;
    return route === undefined || typeof input !== "string" ? this.#net(input, init) : this.#ask(input, route, init ?? {});
  };

  async #ask(path: string, route: string, init: Told): Promise<Response> {
    // A person comes first, also before a report that is on its way.
    this.#sending?.abort();
    const told = about(route, init.body);
    const action = this.#switch != null && this.#switch.session === told.session ? this.#switch : this.#line;
    const span = id(8);
    const trace = action?.trace ?? this.#trace;
    const key = [route, told.kind, told.session].join(" ");
    const failed = this.#failures.get(key);
    const row: Asked = {
      path, key, from: now(), quiet: action === undefined,
      event: {
        n: this.#number(), tag: "asked", at: Date.now(), trace, span, route, ...told,
        ...(failed === undefined ? {} : { attempt: failed + 1 }),
        ...(init.waited === undefined ? {} : { waited: whole(init.waited) }),
      },
    };
    this.#open.add(row);
    // Without this mark a slow opening looks the same as one that never asked.
    if (route === "transcript" && told.kind === "newest") this.#stage(action ?? this.#line, "asked");
    const headers = new Headers(init.headers);
    headers.set("traceparent", `00-${trace}-${span}-01`);
    try {
      const reply = await this.#net(path, { ...init, headers });
      row.event["first"] = whole(now() - row.from);
      row.event["status"] = reply.status;
      const way = ways.get(reply);
      if (way !== undefined) row.event["way"] = way;
      const stage = reply.ok && action !== undefined && action === this.#line ? ANSWERS[route] : undefined;
      if ((stage != null && stage !== "")) this.#stage(action, stage);
      if (route === "watch" || route === "transcript/follow") {
        // It lasts as long as the line. The service knows when it ended.
        this.#end(row, reply.ok ? "ok" : "refused");
        return reply;
      }
      // Who reads the body tells its end first, with the bytes that came in vain.
      init.signal?.addEventListener("abort", () => setTimeout(() => {
        if (row.event["ms"] === undefined) this.#end(row, ...why(init.signal));
      }, 50), { once: true });
      bodies.set(reply, (bytes, reason) => {
        row.event["bytes"] ??= bytes;
        row.event["ms"] ??= whole(now() - row.from);
        if (reason !== undefined) return this.#end(row, "aborted", reason);
        clearTimeout(row.timer);
        // The browser's own times follow at once, where it has them.
        row.timer = setTimeout(() => this.#end(row, reply.ok ? "ok" : "refused"), 300);
      });
      row.timer = setTimeout(() => this.#end(row, reply.ok ? "ok" : "refused"), 30_000);
      return reply;
    } catch (error) {
      this.#end(row, ...why(init.signal));
      throw error;
    }
  }

  /** The browser knows how long a request waited for a connection. */
  #seen(entry: PerformanceResourceTiming): void {
    let found: Asked | undefined;
    for (const row of this.#open)
      if (row.event["first"] !== undefined && entry.name.endsWith(row.path) && Math.abs(entry.startTime - row.from) < 100 &&
          (found === undefined || Math.abs(entry.startTime - row.from) < Math.abs(entry.startTime - found.from))) found = row;
    if (found === undefined || entry.responseEnd === 0) return;
    const { event } = found;
    if (entry.requestStart > 0) event["stalled"] = whole(entry.requestStart - entry.startTime);
    if (entry.connectEnd > entry.connectStart) event["connecting"] = whole(entry.connectEnd - entry.connectStart);
    if (entry.encodedBodySize > 0) event["bytes"] = Math.min(entry.encodedBodySize, 2 ** 30);
    if (entry.responseStart > 0) event["first"] = whole(entry.responseStart - entry.startTime);
    event["ms"] = whole(entry.responseEnd - entry.startTime);
    this.#end(found, Number(event["status"]) < 400 ? "ok" : "refused");
  }

  #end(row: Asked, outcome: string, reason?: string): void {
    clearTimeout(row.timer);
    if (!this.#open.delete(row)) return;
    this.#busyUntil = now() + QUIET_MS;
    row.event["ms"] ??= outcome === "ok" ? row.event["first"] ?? 0 : whole(now() - row.from);
    if (outcome === "ok") this.#failures.delete(row.key);
    else {
      if (this.#failures.size > 64) this.#failures.clear();
      this.#failures.set(row.key, (this.#failures.get(row.key) ?? 0) + 1);
    }
    if (row.quiet && outcome === "ok" && Number(row.event["ms"]) < SLOW_MS && row.event["attempt"] === undefined) return this.#arm();
    this.#push({ ...row.event, outcome, ...(reason === undefined ? {} : { reason }) });
  }

  // Openings

  #current(): string { return (this.#switch ?? this.#line)?.trace ?? this.#trace; }

  #begin(name: string, session?: string, from = now(), at = Date.now()): Action {
    return { name, session, from, at, trace: id(16), stages: new Map() };
  }
  #stage(action: Action | undefined, name: string, at = now()): void {
    if (action != null && !action.stages.has(name) && action.stages.size < 16) action.stages.set(name, whole(at - action.from));
  }
  #close(action: Action, outcome: string, reason?: string): void {
    clearTimeout(action.timer);
    if (action === this.#line) this.#line = undefined;
    if (action === this.#switch) this.#switch = undefined;
    if (!this.#on) return;
    const { name, trace, at, session, source, stages } = action;
    this.#push({
      tag: "action", at, trace, name, ms: whole(now() - action.from), outcome,
      ...(session !== undefined && ID.test(session) ? { session } : {}),
      ...(reason === undefined ? {} : { reason }), ...(source === undefined ? {} : { source }),
      stages: [...stages].map(([stage, ms]) => ({ name: stage, ms })),
    });
  }

  /** The start of this page, from the moment the browser left for it. */
  appOpens(): void {
    if (!this.#on) return;
    const action = this.#line = this.#begin("app_open", undefined, 0, Math.round(performance.timeOrigin));
    const [document] = performance.getEntriesByType("navigation");
    if (document instanceof PerformanceNavigationTiming) this.#stage(action, "document", document.responseEnd);
    this.#stage(action, "adapter");
  }
  lineOpens(): void {
    this.#ready = false;
    if (!this.#on || this.#line?.name === "app_open") return;
    this.#line = this.#begin("line_open");
    this.#line.after = this.#lost;
  }
  /** The list of now is there, and the person can send. */
  lineOpened(): void {
    this.#ready = true;
    const action = this.#line;
    // A session that is not saved waits for this.
    this.#stage(this.#switch, "listed");
    if (!this.#on || action === undefined) return;
    this.#stage(action, "connected");
    if (action.name === "line_open" || action.stages.has("conversation")) return this.#finish(action);
    action.timer = setTimeout(() => this.#finish(action), CONVERSATION_MS);
  }
  #finish(action: Action): void {
    const [paint] = performance.getEntriesByName("first-contentful-paint");
    if (paint != null && action.name === "app_open") this.#stage(action, "first_paint", paint.startTime);
    this.#close(action, "ok", action.after);
  }
  /** Why the line before was closed: a return, a lost line, a time limit. */
  #lost: string | undefined;
  lineCloses(reason: string, lived: number): void {
    const opened = this.#ready;
    this.#ready = false;
    this.#lost = reason;
    if (!this.#on) return;
    const trace = this.#current();
    // The page goes on opening with its next line.
    if (this.#line?.name === "line_open") this.#close(this.#line, "failed", reason);
    this.#push({ tag: "change", at: Date.now(), trace, name: "line_closed", reason: opened ? reason : "unopened_" + reason, ms: whole(lived) });
  }

  /** The page's own marks of a session switch (web/src/services/performanceMonitor.ts). */
  readonly monitor: {
    readonly enabled:boolean;
    begin(operation:string,surface:string,target?:string):object|null;
    mark(handle:object,stage:string):void;
    attributeSource(handle:object,source:string):void;
    trail(handle:object):(()=>void)|undefined;
    end(handle:object,outcome:string):void;
    presented(target:string,source?:string):void;
    reset():void;
  } = (() => {
    const enabled = () => this.#on;
    const known = (handle: unknown): Action | undefined => handle === this.#switch ? this.#switch : handle === this.#ended ? this.#ended : undefined;
    return {
      get enabled(): boolean { return enabled(); },
      begin: (operation: string, _surface: string, target?: string): object | null => {
        if (!this.#on || operation !== "session.switch") return null;
        return this.#switch = this.#begin("session_switch", target);
      },
      mark: (handle: object, milestone: string): void => {
        const stage = MILESTONES[milestone];
        if ((stage != null && stage !== "")) this.#stage(known(handle), stage);
      },
      attributeSource: (handle: object, source: string): void => {
        const action = known(handle);
        if (action != null && WORD.test(source)) action.source ??= source;
      },
      // The frame that shows it comes after the end.
      trail: (handle: object): (() => void) | undefined => {
        const action = known(handle);
        if (action == null) return;
        action.paints = true;
        return () => {
          if (this.#ended !== action) return;
          this.#stage(action, "paint");
          this.#settle();
        };
      },
      end: (handle: object, outcome: string): void => {
        const action = known(handle);
        if (action == null || action !== this.#switch) return;
        this.#settle();
        this.#switch = undefined;
        action.outcome = outcome === "completed" ? "ok" : outcome;
        this.#ended = action;
        if (action.paints !== true) return this.#settle();
        action.timer = setTimeout(() => this.#settle(), 1000);
      },
      presented: (_target: string, source?: string): void => {
        const line = this.#line;
        if (!this.#on || line?.name !== "app_open") return;
        line.source ??= source === "replica" ? "replica" : "network";
        this.#stage(line, "conversation");
        if (line.stages.has("connected")) this.#finish(line);
      },
      reset: (): void => { this.#switch = this.#ended = undefined; },
    };
  })();
  #ended: Action | undefined;
  #settle(): void {
    const action = this.#ended;
    this.#ended = undefined;
    if (action != null) this.#close(action, action.outcome ?? "ok");
  }

  // Reports

  #stored = false;
  #save(): void {
    if (!this.#on) return;
    // What still runs may never end: a phone can drop the page from here on.
    const running = [...this.#open].map((row) => ({ ...row.event, ms: whole(now() - row.from), outcome: "unfinished" }));
    const events = [...this.#rows, ...running];
    const kept = [...this.#kept, ...(events.length === 0 ? [] : [this.#report(events)])];
    let text = JSON.stringify({ on: true, kept });
    while (text.length > STORED && kept[0] !== undefined) {
      kept[0].events = kept[0].events.slice(Math.ceil(kept[0].events.length / 2));
      if (kept[0].events.length < 2) kept.shift();
      text = JSON.stringify({ on: true, kept });
    }
    this.#stored = this.#rows.length > 0;
    try { localStorage.setItem(STORE, text); } catch { /* The page's own data needs the room. */ }
  }
  #report(events: Event[]): Report { return { page: this.#page, build: this.#build, ...browser(), events }; }

  #arm(): void {
    if (this.#timer !== undefined || !this.#on) return;
    this.#timer = setTimeout(() => {
      this.#timer = undefined;
      this.#send().catch(() => undefined).finally(() => {
        if (this.#rows.length > 0 || this.#kept.length > 0) this.#arm();
      });
    }, 5000);
  }
  /** Nobody waits for anything, and the line has room. */
  #idle(): boolean {
    return this.#on && this.#ready && this.#open.size === 0 && this.#line === undefined && this.#switch === undefined &&
      now() > this.#busyUntil && now() > this.#next && !document.hidden && navigator.onLine;
  }
  async #send(): Promise<void> {
    if (!this.#idle()) return;
    if (Date.now() - this.#hour.from > 3_600_000) this.#hour = { from: Date.now(), bytes: 0 };
    const kept = this.#kept[0];
    const source = kept?.events ?? this.#rows;
    let count = Math.min(source.length, 64), body = "";
    const dropped = kept != null ? 0 : this.#dropped;
    for (; count > 0; count = Math.floor(count / 2)) {
      const batch = { ...(kept ?? this.#report([])), events: source.slice(0, count), sent: Date.now(), dropped: Math.min(dropped, 1_000_000) };
      body = JSON.stringify(batch);
      if (body.length > REPORT) continue;
      // A row that the service would refuse must not hold back the others.
      if (!(decodeBatch(batch) instanceof Refusal)) break;
      if (count === 1) { source.shift(); return; }
    }
    if (count === 0) { if(kept != null) this.#kept.shift(); else source.shift(); return; }
    if (this.#hour.bytes + body.length > HOUR) return;
    this.#hour.bytes += body.length;
    const sending = this.#sending = new AbortController();
    const limit = setTimeout(() => sending.abort(), 20_000);
    const sent = source.slice(0, count);
    try {
      const reply = await this.#net(PATH, {
        method: "POST", headers: { "content-type": "application/json" }, credentials: "same-origin",
        cache: "no-store", redirect: "error", priority: "low", body, signal: sending.signal,
      });
      // A service of before, after a way back.
      if (reply.status === 404) return this.clear();
      if (!reply.ok && ![400, 413, 422].includes(reply.status)) throw new Error("later");
      const rest = source.filter((row) => !sent.includes(row));
      if (kept == null) { this.#rows = rest; this.#dropped -= dropped; }
      else if (rest.length > 0) kept.events = rest;
      else this.#kept.shift();
      this.#pause = PAUSE_MS;
      if (kept != null || this.#stored) this.#save();
    } catch {
      if (!sending.signal.aborted) this.#pause = Math.min(this.#pause * 2, LONGEST_MS);
    } finally {
      clearTimeout(limit);
      this.#sending = undefined;
      this.#next = now() + this.#pause;
    }
  }
}
