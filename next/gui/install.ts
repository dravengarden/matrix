// Installed before the GUI bundle. Keep the original signed line and request
// bytes for the old service. The second login never authorizes that line.
import { record } from "../crates/service/contract.generated.ts";
import { away, Both, route, type Side, sides } from "./both.ts";
import { Creation, destination, refuse } from "./create.ts";
import { inspect } from "./paths.ts";
import { access, Saved, type Access } from "./shelf.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

import { installPlacements, supported } from "./placements.ts";
import { accountAction } from "./address.ts";
import { signedTransport } from "./proof.ts";
import { Archive, deviceDataset, validDataset, localTransport, locked, openMain } from "./off.ts";
const migrating = document.currentScript?.dataset["old"] !== "off";
const main = document.currentScript?.dataset["main"];
function archiveNotice(message: string): void {
  let notice = document.querySelector("[data-archive-notice]");
  if (notice === null) {
    const box = document.createElement("aside");
    box.dataset["archiveNotice"] = "";
    box.setAttribute("role", "status");
    box.style.cssText =
      "pointer-events:none;position:fixed;top:env(safe-area-inset-top,0px);left:50%;transform:translateX(-50%);width:min(90%,32rem);padding:10px;background:Canvas;color:CanvasText;z-index:2147483646;border:1px solid;border-radius:6px";
    const close = document.createElement("button");
    close.style.pointerEvents = "auto";
    close.textContent = "Dismiss";
    close.onclick = () => box.remove();
    box.append(document.createElement("div"), close);
    document.body.append(box);
    notice = box;
  }
  if (notice.firstElementChild !== null) notice.firstElementChild.textContent = message;
}
const archive = new Archive(archiveNotice);
let descriptor: Json | undefined;
if (!migrating) localTransport();
else signedTransport(() => principal() !== undefined && saved().read("old") !== undefined);
const network = globalThis.fetch.bind(globalThis);
const Native = globalThis.WebSocket;

const json = (error: string, status = 503): Response => Response.json({ error }, { status });
let active: Line | undefined;
function activate(line: Line): void {
  active = line;
}
let state: Access | undefined;
let expires = 0;
let timer: ReturnType<typeof setTimeout> | undefined;

let unmount: (() => void) | undefined;
let signOutGeneration = 0;
function signedOut(): void {
  signOutGeneration++;
  clearTimeout(timer);
  expires = 0;
  publish("signed-out");
}
function publish(next: Access, finishReply = false): void {
  if (next === state) return;
  state = next;
  unmount?.();
  unmount =
    next === "ready" && typeof MutationObserver !== "undefined"
      ? accountAction(network, signedOut)
      : undefined;
  Object.assign(globalThis, { matrixNewAccess: state });
  globalThis.dispatchEvent(new CustomEvent("matrix-new-access", { detail: { state } }));
  if (next !== "ready") {
    const line = active;
    // Block new work immediately. Let the command handler deliver its
    // definitive refusal before closing the socket it arrived on.
    if (finishReply) setTimeout(() => line?.expired(), 0);
    else line?.expired();
  }
  if (!migrating && next === "signed-out") locked(true);
}

// Use only the principal the GUI can still open offline. Never extend
// its idle, primary login or passkey deadline.
function principal(): string | undefined {
  const raw: unknown = JSON.parse(localStorage.getItem("cowboy:auth-status-cache") ?? "null");
  if (!record(raw) || !record(raw["me"])) return undefined;
  const until = raw["expiresAt"];
  const user = raw["me"]["user_id"];
  return (until === null || (typeof until === "number" && until > Date.now())) &&
    typeof user === "string"
    ? user
    : undefined;
}
const dataset = "/api/sync/dataset";
const cached = (path: string, user: string) => "matrix.boot." + JSON.stringify([user, path]);
const boot = new Set([dataset, "/api/plugins", "/api/auth/me"]);
let identity: string | undefined;
function bind(raw: unknown): void {
  if (!record(raw) || typeof raw["user_id"] !== "string" || typeof raw["dataset_id"] !== "string")
    return;
  identity = JSON.stringify([raw["user_id"], raw["dataset_id"]]);
}
function saved(): Saved {
  if (identity === undefined) {
    const user = principal();
    if (user !== undefined) {
      const key = cached(dataset, user);
      // A previously used GUI can open its database without another dataset GET.
      for (const source of ["matrix:sync-dataset:" + user, "cowboy:sync-dataset:" + user, key]) {
        const text = localStorage.getItem(source);
        if (text === null) continue;
        const row: unknown = JSON.parse(text);
        if (!validDataset(row, user)) break;
        bind(row);
        try {
          if (source !== key) localStorage.setItem(key, text);
        } catch {
          /* The GUI's existing record is still readable at quota. */
        }
        break;
      }
    }
  }
  if (identity === undefined) throw new Error("Waiting for the session dataset.");
  return new Saved(localStorage, identity);
}

async function old(req: Request): Promise<Response> {
  const path = new URL(req.url).pathname;
  if (!migrating) {
    if (state !== "ready" || descriptor === undefined || Date.now() >= expires)
      return state === "away" ? json(away("new")) : json("Sign in to open sessions.", 401);
    if (req.method === "GET") {
      const me = {
        user_id: descriptor["user_id"],
        account: "Signed in",
        role: "operator",
        auth_enabled: true,
        primary_reauth_due_at_ms: expires,
      };
      switch (path) {
        case "/api/auth/me":
          return Response.json(me);
        case "/api/auth/status":
          return Response.json({
            me,
            registration: { enabled: false, mode: "disabled", accepts_registration: false },
          });
        case "/api/sync/dataset":
          return Response.json(descriptor);
        case "/api/plugins":
          return Response.json({
            providers: [],
            authentications: [],
            authentication_executors: [],
            platform: { hosts: [] },
          });
      }
    }
    return archive.read(req, call);
  }
  const keep = req.method === "GET" && boot.has(path);
  const response = await network(req).catch(() => undefined);
  if (req.signal.aborted) req.signal.throwIfAborted();
  if (response !== undefined && response.status < 500) {
    if (path === "/api/auth/logout" || response.status === 401) identity = undefined;
    if (keep && response.ok) {
      try {
        const raw: unknown = await response.clone().json();
        if (path === dataset) bind(raw);
        const who = raw;
        const user =
          record(who) && typeof who["user_id"] === "string" ? who["user_id"] : principal();
        if (user !== undefined) localStorage.setItem(cached(path, user), JSON.stringify(raw));
      } catch {
        /* An uncached boot still has the server's answer. */
      }
    }
    return response;
  }
  if (keep) {
    const user = principal();
    if (user !== undefined) {
      const text = localStorage.getItem(cached(path, user));
      if (text !== null)
        return new Response(text, { headers: { "content-type": "application/json" } });
    }
  }
  return response ?? json(away("old"));
}

async function check(signal: AbortSignal): Promise<boolean> {
  const generation = signOutGeneration;
  const reply = await network("/v1/me", { cache: "no-store", redirect: "error", signal });
  const raw: unknown = reply.ok ? await reply.json() : reply.status === 401 ? null : undefined;
  if (signal.aborted || generation !== signOutGeneration) return false;
  if (!migrating && descriptor === undefined) {
    if (!record(raw) || typeof raw["person"] !== "string" || raw["person"] === "") {
      publish(raw === null ? "signed-out" : "away");
      return false;
    }
    descriptor = await deviceDataset(localStorage, raw["person"]);
    bind(descriptor);
  }
  const next = access(saved(), raw, Date.now());
  clearTimeout(timer);
  if (next === "ready" && record(raw) && typeof raw["expires_ms"] === "number") {
    expires = raw["expires_ms"];
    timer = setTimeout(() => publish("signed-out"), Math.min(2147483647, expires - Date.now()));
  }
  publish(next);
  return next === "ready";
}

async function call(path: string, init: RequestInit): Promise<Response> {
  if (path === "/api/agents") return migrating ? network(path, init) : json(away("old"));
  if (path === "/v1/projects" && !(await check(init.signal ?? AbortSignal.timeout(4000))))
    return json("Sign in to the new Matrix.", 401);
  if (
    (path === "/v1/projects" || path.startsWith("/accounts/")) &&
    active?.connected() === undefined
  )
    return json(away("new"));
  if (state !== "ready" || Date.now() >= expires)
    return json("New service unavailable.", state === "away" ? 503 : 401);
  const reply = await network(path, { ...init, cache: "no-store", redirect: "error" });
  if (reply.status === 401) publish("signed-out", true);
  return reply;
}

// A missing registration can also mean the service cannot read its ledger.
// Let the person leave the check without erasing or repeating the operation.
function stopChecking(session: string, signal: AbortSignal): Promise<boolean> {
  if (signal.aborted || state !== "ready") return Promise.resolve(false);
  return new Promise((resolve) => {
    const dialog = document.createElement("dialog");
    const text = document.createElement("p");
    text.textContent =
      "Creation of " +
      session +
      " is unconfirmed. It may still appear in Sessions. Stop checking to free this tab without sending again.";
    const keep = document.createElement("button"),
      stop = document.createElement("button");
    keep.textContent = "Keep checking";
    stop.textContent = "Stop checking";
    const cancel = () => dialog.close();
    keep.onclick = cancel;
    stop.onclick = () => dialog.close("stop");
    dialog.onclose = () => {
      signal.removeEventListener("abort", cancel);
      dialog.remove();
      resolve(!signal.aborted && dialog.returnValue === "stop");
    };
    signal.addEventListener("abort", cancel, { once: true });
    dialog.append(text, keep, stop);
    document.body.append(dialog);
    dialog.showModal();
  });
}

async function create(req: Request, onSaved?: () => void): Promise<Response> {
  let remember = onSaved;
  const scope = saved();
  const writer = new Creation({
    read: (k) => scope.load(k),
    write: (k, v) => {
      scope.save(k, v);
      // Link the dialog only after its receipt exists, before any send.
      remember?.();
      remember = undefined;
    },
    old,
    stopChecking,
    side: migrating ? destination : (p) => (supported(p) ? "new" : "old"),
    call,
  });
  if (typeof navigator === "undefined" || !("locks" in navigator))
    return refuse("Cannot safely save the creation. Open in a secure browser.");
  return navigator.locks.request(
    "matrix.create." + String(req.headers.get("idempotency-key")),
    () => writer.handle(req),
  );
}

async function intercepted(input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
  const url = new URL(input instanceof Request ? input.url : input, location.href);
  if (url.origin !== location.origin || !url.pathname.startsWith("/api/"))
    return network(input, init);
  const req = new Request(input instanceof Request ? input : url, init);
  // Helper IDs are opaque and may contain encoded slashes. Only R11
  // understands them. Archive.read verifies the parent and rebuilds the query.
  if (
    !migrating &&
    req.method === "GET" &&
    /^\/api\/sessions\/[^/]+\/subagents\/[^/]+\/transcript$/.test(url.pathname)
  )
    return old(req);
  switch (await inspect(req.clone())) {
    case "old":
      return old(req);
    case "refused":
      return json("This action is unavailable for new sessions.", 409);
    case "create":
      return create(req).catch(() => json("Cannot confirm creation."));
    case "new": {
      const matrix = active?.connected();
      if (matrix === undefined) return json(away("new"));
      const parts = decodeURIComponent(url.pathname).split("/");
      const session = parts[3] ?? "";
      try {
        const body =
          parts[2] === "history"
            ? await matrix.older(session, Number(url.searchParams.get("before_seq")))
            : await matrix.bootstrap(session);
        return body === undefined ? json("Conversation unavailable.", 404) : Response.json(body);
      } catch {
        return json(away("new"));
      }
    }
  }
}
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
  readonly #both = new Both(saved(), (message) => this.#emit(message));
  readonly #matrix = new Matrix(new Service(call));
  readonly #lostSides = new Set<Side>();
  connected(): Matrix | undefined {
    return this.#both.up.has("new") && state === "ready" ? this.#matrix : undefined;
  }
  expired(): void {
    if (this.#both.up.has("new")) this.#finish(1012, false);
  }
  #old: WebSocket | undefined;

  constructor(url: string, protocols: readonly string[]) {
    super();
    activate(this);
    this.url = url;
    this.protocol = protocols[0] ?? "";
    if (migrating && !protocols.includes("cowboy-device.offline")) this.#oldSide(protocols);
    else if (migrating) this.#lost("old");

    this.#newSide().catch(() => this.#lost("new"));
    // A side that stays silent must not keep the other one from working.
    setTimeout(() => {
      if (this.readyState === Line.CLOSED || this.#both.open) return;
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
    // No trustworthy old baseline yet. The first partial list would
    // delete the existing GUI's local drafts before we can cache them.
    if (side === "old" && saved().read("old") === undefined) return this.#finish(1012, false);
    if (this.#lostSides.has(side)) return;
    this.#lostSides.add(side);
    if (side === "old") this.#old?.close();
    else if (state !== "signed-out") publish("away");
    this.#both.missing(side);
    if (this.#both.open && this.#both.up.size === 0) return this.#finish(1006, false);
    if (side === "new" || migrating) this.#await(side).catch(() => this.#finish(1012, false));
  }

  async #await(side: Side): Promise<void> {
    while (!this.#end.signal.aborted) {
      await new Promise((resolve) => setTimeout(resolve, 5000));
      if (this.#end.signal.aborted) return;
      const signal = AbortSignal.any([this.#end.signal, AbortSignal.timeout(4000)]);
      const ok =
        side === "new"
          ? await check(signal).catch(() => false)
          : await network("/api/auth/status", { cache: "no-store", signal }).then(
              (r) => r.ok,
              () => false,
            );
      if (ok) return this.#finish(1012, false);
    }
  }

  #oldSide(protocols: readonly string[]): void {
    const socket = new Native(this.url, [...protocols]);
    this.#old = socket;
    socket.onmessage = (event: MessageEvent<unknown>): void => {
      if (this.#end.signal.aborted) return;
      const message: unknown = typeof event.data === "string" ? JSON.parse(event.data) : undefined;
      if (record(message)) this.#both.receive("old", message);
    };
    socket.onclose = (): void => this.#lost("old");
  }

  async #newSide(): Promise<void> {
    try {
      if (!(await check(this.#end.signal))) return this.#lost("new");
      if (!migrating) {
        await archive.load(call);
        if (this.#end.signal.aborted || state !== "ready") return this.#lost("new");
        this.#both.archive(archive.rows(saved().read("old") ?? []));
      }
      const notices = this.#matrix.watch(this.#end.signal);
      // The first line proves the connection. Notices start before the list is read.
      if ((await notices.next()).done === true) throw new Error("watch");
      await this.#matrix.connect((message) => {
        // While the old server exists, titles, order, folders and Machines come from there.
        const shared =
          message["type"] === "machines" ||
          (message["type"] === "sync_patch" && !String(message["state"]).startsWith("queue:"));
        if (!this.#end.signal.aborted && !(migrating && shared)) this.#both.receive("new", message);
      });
      for await (const session of notices) {
        if (session === null) this.#both.receive("new", { type: "ping" });
        else if (session.startsWith("n-")) await this.#matrix.changed(session);
      }
    } catch {
      // The missing side retains its shelf until the next complete connection.
    }
    this.#lost("new");
  }

  #finish(code: number, wasClean: boolean): void {
    if (this.readyState === Line.CLOSED) return;
    this.readyState = Line.CLOSED;
    if (active === this) {
      active = undefined;
      clearTimeout(timer);
    }
    this.#matrix.close();
    this.#end.abort();
    this.#old?.close();
    this.onclose?.(new CloseEvent("close", { code, wasClean }));
  }

  send(raw: string): void {
    if (this.readyState !== Line.OPEN) return;
    const message: unknown = JSON.parse(raw);
    if (!record(message)) return;
    if (message["type"] === "connection_probe") return this.#emit(message);
    const target = route(message, this.#both.up);
    if (
      !migrating &&
      target.tag === "refused" &&
      target.session !== undefined &&
      !target.session.startsWith("n-")
    )
      return this.#emit({
        type: "error",
        session_id: target.session,
        message: "This conversation is read only. Nothing was sent.",
      });
    if (target.tag === "refused")
      return this.#emit({
        type: "error",
        ...(target.session === undefined ? {} : { session_id: target.session }),
        message: target.reason,
      });
    if (target.side === "new") this.#matrix.receive(message).catch(() => this.#lost("new"));
    else this.#old?.send(raw);
  }

  close(): void {
    this.#finish(1000, true);
  }
}

Object.assign(globalThis, {
  WebSocket: new Proxy(Native, {
    construct(target, [url, protocols]: [string, string[] | string | undefined]): object {
      const address = new URL(url, location.href);
      if (
        address.pathname === "/ws" &&
        address.host === location.host &&
        address.protocol.replace(/^ws/, "http") === location.protocol
      )
        return new Line(url, typeof protocols === "string" ? [protocols] : (protocols ?? []));
      if (!migrating) throw new Error("This connection is unavailable.");
      return new target(url, protocols);
    },
  }),
});

// In the old-off shell this classic script owns loading the unchanged
// module. A missing or expired new sign-in must never boot a cached user.
if (!migrating) {
  const start = (): void => {
    check(AbortSignal.timeout(10000))
      .then((ok) => {
        if (!ok) {
          locked(state === "signed-out");
          return;
        }
        localStorage.removeItem("cowboy:auth-status-cache");
        window.addEventListener(
          "error",
          (event) => {
            if (event.target instanceof HTMLImageElement) {
              const url = new URL(event.target.src, location.href);
              if (url.origin === location.origin && url.pathname.startsWith("/api/artifacts/")) {
                event.target.alt = "Attachment unavailable in the archive.";
                archiveNotice(event.target.alt);
              }
            }
          },
          true,
        );
        installPlacements({ saved: saved(), call, create });
        openMain(main);
      })
      .catch(() => locked(false));
  };
  if (document.readyState === "loading")
    document.addEventListener("DOMContentLoaded", start, { once: true });
  else start();
}
