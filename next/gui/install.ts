// Loaded by index.html before the unchanged GUI bundle. The GUI has two ways out:
// fetch for /api and one WebSocket for /ws. Both end here.
import { array, record } from "../crates/service/contract.generated.ts";
import { away, Both, owner, route, type Shelf, type Side, sides } from "./both.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const network = globalThis.fetch.bind(globalThis);
const Native = globalThis.WebSocket;
// Set by the page that carries this script, for as long as the old server exists.
const migrating = document.currentScript?.dataset["old"] === "on";
const matrix = new Matrix(new Service((path, init) => network(path, init)));
const json = (body: unknown, status = 200): Response => Response.json(body, { status });
const person = { account: "owner", user_id: "owner", role: "owner", auth_enabled: false };
const missing = new Map<string, number>();
Object.assign(globalThis, { matrixMissing: missing });

const fixed: Readonly<Record<string, unknown>> = {
  "/api/auth/status": {
    registration: { enabled: false, mode: "disabled", accepts_registration: false },
    me: person,
  },
  "/api/auth/me": person,
  "/api/sync/dataset": {
    schema: "dravengarden.cowboy.product-sync-dataset/v1",
    dataset_id: `dataset-${"0".repeat(64)}`,
    user_id: "owner",
    database_version: 2,
    outbox_contract: "atomic-delta-v1",
  },
  "/api/plugins": { providers: [], authentications: [], authentication_executors: [], platform: { hosts: [] } },
};

// Lists survive a start without one of the two sides.
const shelf: Shelf = {
  read(side) {
    const text = localStorage.getItem(`matrix.sessions.${side}`);
    const raw: unknown = text === null ? undefined : JSON.parse(text);
    return array(raw) ? raw.filter(record) : undefined;
  },
  write: (side, rows) => localStorage.setItem(`matrix.sessions.${side}`, JSON.stringify(rows)),
};

// What the GUI must know before it opens its line. Kept, so the old side may be away.
const boot: ReadonlySet<string> = new Set(Object.keys(fixed));
async function old(path: string, input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
  const reply = await network(input, init).catch(() => undefined);
  if (reply !== undefined && reply.status < 500) {
    if (boot.has(path) && reply.ok) localStorage.setItem(`matrix.old.${path}`, await reply.clone().text());
    return reply;
  }
  const kept = boot.has(path) ? localStorage.getItem(`matrix.old.${path}`) : null;
  return kept === null ? json({ error: away("old") }, 503) : json(JSON.parse(kept));
}

async function api(path: string, query: URLSearchParams): Promise<Response> {
  const known = fixed[path];
  if (known !== undefined) return json(known);
  const session = /^\/api\/sessions\/([^/]+)\/bootstrap$/.exec(path)?.[1];
  if (session !== undefined) {
    const body = await matrix.bootstrap(decodeURIComponent(session));
    return body === undefined ? json({}, 404) : json(body);
  }
  const history = /^\/api\/history\/([^/]+)$/.exec(path)?.[1];
  if (history !== undefined)
    return json(await matrix.older(decodeURIComponent(history), Number(query.get("before_seq"))));
  if (path.startsWith("/api/telemetry/") || path.startsWith("/api/observability/"))
    return new Response(null, { status: 204 });
  // Every function without a counterpart answers the same way, so its screen is hidden or says so.
  missing.set(path, (missing.get(path) ?? 0) + 1);
  return json({ error: "Not available in the new system yet." }, 404);
}

const intercepted = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
  const url = new URL(input instanceof Request ? input.url : input, location.href);
  if (url.origin !== location.origin || !url.pathname.startsWith("/api/")) return await network(input, init);
  const mine = url.pathname.split("/").some((part) => owner(decodeURIComponent(part)) === "new");
  return migrating && !mine
    ? await old(url.pathname, input, init)
    : await api(url.pathname, url.searchParams);
};
Object.assign(globalThis, { fetch: intercepted });

class Line extends EventTarget {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;
  readonly url: string;
  readonly protocol: string;
  readyState = 0;
  onopen: ((event: Event) => void) | null = null;
  onmessage: ((event: MessageEvent<string>) => void) | null = null;
  onclose: ((event: CloseEvent) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  readonly #end = new AbortController();
  readonly #both = new Both(shelf, (message) => this.#emit(message));
  #old: WebSocket | undefined;

  constructor(url: string, protocols: readonly string[]) {
    super();
    this.url = url;
    this.protocol = protocols[0] ?? "";
    if (migrating) this.#oldSide(protocols);
    else this.#both.missing("old");
    void this.#newSide();
    // A side that stays silent must not keep the other one from working.
    setTimeout(() => {
      if (this.#both.open) return;
      if (this.#both.up.size === 0) return this.#finish(1006, false);
      for (const side of sides) if (!this.#both.up.has(side)) this.#lost(side);
    }, 4000);
  }

  #emit(message: Json): void {
    if (this.readyState === Line.CONNECTING) {
      this.readyState = Line.OPEN;
      this.onopen?.(new Event("open"));
    }
    if (this.readyState === Line.OPEN)
      this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(message) }));
  }

  // A change of either side opens the GUI's line anew. Its own recovery then reads
  // everything again and repeats unconfirmed texts under their first IDs.
  #lost(side: Side): void {
    if (this.readyState === Line.CLOSED) return;
    if (this.#both.up.has(side)) return this.#finish(1012, false);
    this.#both.missing(side);
    if (this.#both.open && this.#both.up.size === 0) return this.#finish(1006, false);
    if (side === "new" || migrating) void this.#await(side);
  }

  async #await(side: Side): Promise<void> {
    const path = side === "new" ? "/v1/watch" : "/api/auth/status";
    while (!this.#end.signal.aborted) {
      await new Promise((resolve) => setTimeout(resolve, 5000));
      const probe = new AbortController();
      const reply = await network(path, { signal: probe.signal, cache: "no-store" }).catch(() => undefined);
      probe.abort();
      if (reply?.ok === true) return this.#finish(1012, false);
    }
  }

  #oldSide(protocols: readonly string[]): void {
    const socket = new Native(this.url, [...protocols]);
    this.#old = socket;
    socket.onmessage = (event: MessageEvent<unknown>): void => {
      const message: unknown = typeof event.data === "string" ? JSON.parse(event.data) : undefined;
      if (record(message)) this.#both.receive("old", message);
    };
    socket.onclose = (): void => this.#lost("old");
  }

  async #newSide(): Promise<void> {
    try {
      const notices = matrix.watch(this.#end.signal);
      // The first line proves the connection. Notices start before the list is read.
      if ((await notices.next()).done === true) throw new Error("watch");
      await matrix.connect((message) => {
        // While the old server exists, titles, order, folders and Machines come from there.
        const shared = message["type"] === "machines" || (message["type"] === "sync_patch" && !String(message["state"]).startsWith("queue:"));
        if (!(migrating && shared)) this.#both.receive("new", message);
      });
      for await (const session of notices) {
        if (session === null) this.#both.receive("new", { type: "ping" });
        else await matrix.changed(session);
      }
    } catch (error) {
      if (!this.#end.signal.aborted) console.warn("matrix line", error);
    }
    this.#lost("new");
  }

  #finish(code: number, wasClean: boolean): void {
    if (this.readyState === Line.CLOSED) return;
    this.readyState = Line.CLOSED;
    matrix.close();
    this.#end.abort();
    this.#old?.close();
    this.onclose?.(new CloseEvent("close", { code, wasClean }));
  }

  send(raw: string): void {
    const message: unknown = JSON.parse(raw);
    if (!record(message)) return;
    if (message["type"] === "connection_probe") return this.#emit(message);
    const target = route(message, this.#both.up);
    if (target.tag === "refused" && target.session === undefined && message["type"] !== "sync") return;
    if (target.tag === "refused")
      return this.#emit({ type: "error", ...(target.session === undefined ? {} : { session_id: target.session }), message: target.reason });
    if (target.side === "new") void matrix.receive(message);
    else this.#old?.send(raw);
  }

  close(): void {
    this.#finish(1000, true);
  }
}

Object.assign(globalThis, {
  WebSocket: new Proxy(Native, {
    construct(target, [url, protocols]: [string, string[]]): object {
      return new URL(url, location.href).pathname === "/ws"
        ? new Line(url, protocols)
        : new target(url, protocols);
    },
  }),
  // Sign-in is the cookie of the new service. The device signature has no reader there.
  CowboyDeviceProof: {
    proof: (): Promise<string> => Promise.resolve("none"),
    resetChallenge: (): void => undefined,
    clearChallengeCooldown: (): void => undefined,
    install: (): void => undefined,
  },
});
