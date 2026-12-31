import { record } from "../crates/service/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";
import {
  decodeServerKey,
  decodeChoices,
  decodeRequest,
  decodeChosen,
  decodeStored,
  fromService,
  Refusal,
  type T_Choices,
} from "../crates/push/contract.generated.ts";
import type { Call } from "./service.ts";

const path = "/v1/push";
const init = (): RequestInit => ({
  cache: "no-store",
  redirect: "error",
  credentials: "same-origin",
  signal: AbortSignal.timeout(10000),
});
/** The key when the service offers push, undefined when it does not, and
 * `away` when no answer says which. */
export async function sender(call: Call): Promise<{ key: string } | "away" | undefined> {
  try {
    const response = await call(path, init());
    if (response.status === 404) return undefined;
    if (!response.ok) return "away";
    const raw: unknown = await response.json();
    const key = fromService(() => decodeServerKey(raw));
    return key instanceof Refusal ? undefined : { key: key.public_key };
  } catch {
    return "away";
  }
}
export async function updateSubscription(
  call: Call,
  tag: "subscribe" | "remove",
  sub: PushSubscriptionJSON,
  operation: string,
): Promise<boolean> {
  const request = decodeRequest({
    tag,
    operation,
    endpoint: sub.endpoint,
    ...(tag === "subscribe" ? { keys: sub.keys } : {}),
  });
  if (request instanceof Refusal) return false;
  try {
    const reply = await call(path, {
      ...init(),
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(request),
    });
    if (!reply.ok) return false;
    const raw: unknown = await reply.json();
    const result = fromService(() => decodeStored(raw));
    return !(result instanceof Refusal) && result.operation === operation;
  } catch {
    return false;
  }
}

async function ask(call: Call, body: unknown): Promise<unknown> {
  const request = decodeRequest(body);
  if (request instanceof Refusal) return undefined;
  try {
    const reply = await call(path, {
      ...init(),
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(request),
    });
    return reply.ok ? await reply.json() : undefined;
  } catch {
    return undefined;
  }
}
/** What this browser gets, or undefined when the service offers no choice. */
export async function choices(call: Call, endpoint: string): Promise<T_Choices | undefined> {
  const raw = await ask(call, { tag: "chosen", endpoint });
  const found = fromService(() => decodeChosen(raw));
  return found instanceof Refusal ? undefined : found.choices;
}
/** An unconfirmed write may only be reconciled by reading the choices. */
export async function choose(call: Call, endpoint: string, wish: T_Choices): Promise<boolean> {
  const operation = crypto.randomUUID();
  const raw = await ask(call, { tag: "choose", operation, endpoint, choices: wish });
  const stored = fromService(() => decodeStored(raw));
  if (!(stored instanceof Refusal)) return stored.operation === operation;
  const current = await choices(call, endpoint);
  return current?.input === wish.input && current.error === wish.error && current.completed === wish.completed;
}
function sameSender(sub: PushSubscription, key: Uint8Array): boolean {
  const actual = sub.options.applicationServerKey;
  if (actual === null || actual.byteLength !== key.length) return false;
  const bytes = new Uint8Array(actual);
  return key.every((byte, i) => byte === bytes[i]);
}

/** `other`: this browser already receives notices of another sender. `denied`:
 *  a person or the device refused them. `install`: an iPhone gives them only to
 *  an app on its Home Screen. */
export type Notices = "later" | "unable" | "install" | "denied" | "away" | "other" | "off" | "on";
export type Changed = "done" | "unclear" | "failed";

/** Kept while a person wants notices here, so that a lost subscription can be
 *  told from one that was turned off. */
const WANTED = "matrix.push.wanted";
/** The address this browser last had. WebKit can keep the question for it open
 *  for ever, and a sign-out needs the address at once. */
const ADDRESS = "matrix.push.address";
/** Kept from a sign-out until this browser has dropped its subscription. The
 *  value is an address the service has not confirmed to have forgotten, or
 *  nothing. */
const LEAVING = "matrix.push.leaving";
/** Nothing that a person waits for waits longer for an answer of the browser. */
const BROWSER_MS = 5000;
export const within = <T>(answer: PromiseLike<T>, ms: number): Promise<T> => {
  let timer: ReturnType<typeof setTimeout>;
  return Promise.race([
    answer,
    new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error("The browser did not answer.")), ms);
    }),
  ]).finally(() => clearTimeout(timer));
};
const granted = (): boolean =>
  typeof Notification !== "undefined" && Notification.permission === "granted";
/** Without the permission a browser holds no subscription. A WebKit without a
 *  push service stops the whole page at the question, so it is not asked. */
const mayHold = (): boolean => typeof Notification === "undefined" || granted();

/** The notices of this browser. Never replaces the subscription of another
 *  sender. The browser asks for its permission only after an explicit press. */
export class Subscription {
  readonly #call: Call;
  #manager: PushManager | undefined;
  #key: Uint8Array<ArrayBuffer> | undefined;
  #sub: PushSubscription | null = null;
  readonly #browserMs: number;
  constructor(call: Call, browserMs: number = BROWSER_MS) {
    this.#call = call;
    this.#browserMs = browserMs;
  }

  /** The subscription of now, or an error when the browser does not say. */
  async #current(manager?: PushManager): Promise<PushSubscription | null> {
    const sub = await within((async () => {
      this.#manager = manager ?? (await navigator.serviceWorker.ready).pushManager;
      return this.#manager.getSubscription();
    })(), this.#browserMs);
    if (sub === null) localStorage.removeItem(ADDRESS);
    else localStorage.setItem(ADDRESS, sub.endpoint);
    return sub;
  }

  async read(): Promise<Notices> {
    if (!("PushManager" in window && "serviceWorker" in navigator))
      return Reflect.get(navigator, "standalone") === false ? "install" : "unable";
    const offer = await sender(this.#call);
    if (offer === "away") return "away";
    if (offer === undefined) return "later";
    const key = Uint8Array.from(atob(offer.key.replaceAll("-", "+").replaceAll("_", "/")), (c) =>
      c.charCodeAt(0),
    );
    if (key.length !== 65 || key[0] !== 4) return "later";
    this.#key = key;
    try {
      this.#sub = await this.#current();
    } catch {
      return "away";
    }
    // A subscription without the permission shows nothing. It is no "on".
    if (typeof Notification !== "undefined" && Notification.permission === "denied")
      return "denied";
    if (this.#sub === null) return "off";
    return sameSender(this.#sub, key) ? "on" : "other";
  }

  // The legacy page only updates existing subscriptions. Verify the sender
  // and use this browser's endpoint, never keys supplied by an HTTP caller.
  async existing(req: Request): Promise<Response> {
    const failed = () => Response.json({ error: "Notification change unconfirmed" }, { status: 409 });
    if (req.method !== "PUT" && req.method !== "DELETE") return failed();
    try {
      const body = strictJson(await req.text(), 1048576, 8);
      if (!record(body) || await this.read() !== "on" || this.#sub == null ||
          body["endpoint"] !== this.#sub.endpoint || req.signal.aborted) return failed();
      const endpoint = this.#sub.endpoint;
      if (req.method === "DELETE") {
        // The caller removes the browser endpoint after this response.
        localStorage.removeItem(WANTED);
        if (!await updateSubscription(this.#call, "remove", this.#sub.toJSON(), crypto.randomUUID())) return failed();
        this.#sub = null;
      } else {
        const prefs = body["preferences"];
        if (!record(prefs) || prefs["schema"] !== 2 || !record(prefs["categories"])) return failed();
        const { input, error, completed } = prefs["categories"];
        const wish = decodeChoices({ input, error, completed });
        if (wish instanceof Refusal || !await choose(this.#call, endpoint, wish)) return failed();
      }
      return new Response(null, { status: 204 });
    } catch {
      return failed();
    }
  }

  async preferences(): Promise<T_Choices | undefined> {
    if (this.#sub != null && this.#key != null && sameSender(this.#sub, this.#key))
      return choices(this.#call, this.#sub.endpoint);
    return undefined;
  }

  async select(wish: T_Choices): Promise<boolean> {
    if (this.#sub != null && this.#key != null && sameSender(this.#sub, this.#key))
      return choose(this.#call, this.#sub.endpoint, wish);
    return false;
  }

  /** Called from the press itself: a browser asks for permission only then. */
  async change(tag: "subscribe" | "remove"): Promise<Changed> {
    const key = this.#key;
    const manager = this.#manager;
    if (key === undefined || manager === undefined) return "failed";
    try {
      if (this.#sub === null && tag === "subscribe")
        this.#sub = await manager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
      const sub = this.#sub;
      if (sub === null || !sameSender(sub, key)) return "failed";
      const endpoint = await crypto.subtle.digest(
        "SHA-256",
        new TextEncoder().encode(sub.endpoint),
      );
      const prefix = "matrix.push." + Array.from(new Uint8Array(endpoint)).join(".") + ".";
      const operation = sessionStorage.getItem(prefix + tag) ?? crypto.randomUUID();
      sessionStorage.setItem(prefix + tag, operation);
      if (!(await updateSubscription(this.#call, tag, sub.toJSON(), operation))) return "unclear";
      sessionStorage.removeItem(prefix + "subscribe");
      sessionStorage.removeItem(prefix + "remove");
      if (tag === "remove") {
        await sub.unsubscribe();
        this.#sub = await this.#current(manager);
      }
      if (tag === "subscribe") {
        localStorage.setItem(WANTED, String(Date.now()));
        localStorage.setItem(ADDRESS, sub.endpoint);
        // The person of now wants what an earlier sign-out had left over.
        localStorage.removeItem(LEAVING);
      } else localStorage.removeItem(WANTED);
      return "done";
    } catch {
      return "failed";
    }
  }

  /** Browsers replace or drop a subscription, and the service forgets one that
   *  failed. Once a day, or when it is missing, it is told to the service anew. */
  async renew(): Promise<void> {
    await this.finishLeaving();
    const wanted = Number(localStorage.getItem(WANTED) ?? "0");
    if (!granted()) return;
    const state = await this.read();
    if (state === "on" && Date.now() < wanted + 86_400_000) return;
    if (state !== "on" && wanted === 0) return;
    // The service has another key now, and this subscription was made for it.
    if (state === "other") {
      await this.#sub?.unsubscribe();
      this.#sub = null;
    } else if (state !== "on" && state !== "off") return;
    await this.change("subscribe");
  }

  /** What the sign-out tells the service, so that it forgets this device in the
   *  same step. The browser is not asked: a sign-out never waits for it. */
  leaving(): string | undefined {
    const endpoint = this.#sub?.endpoint ?? localStorage.getItem(ADDRESS);
    if ((endpoint == null || endpoint === "")) return undefined;
    const request = decodeRequest({ tag: "remove", operation: crypto.randomUUID(), endpoint });
    return request instanceof Refusal ? undefined : JSON.stringify(request);
  }

  /** After it: only a new press turns them on again. `told`: the service ended
   *  the sign-in with the address in hand. */
  signedOut(told: boolean): void {
    const endpoint = this.#sub?.endpoint ?? localStorage.getItem(ADDRESS) ?? "";
    this.#sub = null;
    localStorage.removeItem(WANTED);
    localStorage.removeItem(ADDRESS);
    if (!("serviceWorker" in navigator)) return;
    if (endpoint === "" && !mayHold()) return;
    localStorage.setItem(LEAVING, told ? "" : endpoint);
    void this.finishLeaving().catch(() => undefined);
  }

  /** Drops what a sign-out left in this browser, now or at a later start. A
   *  dropped address is gone at its push service, and the service forgets it
   *  after the next notice. With a sign-in it is told as well. */
  async finishLeaving(): Promise<void> {
    const endpoint = localStorage.getItem(LEAVING);
    if (endpoint === null) return;
    const told = endpoint === "" ||
      await updateSubscription(this.#call, "remove", { endpoint }, crypto.randomUUID());
    if (told && localStorage.getItem(LEAVING) === endpoint) localStorage.setItem(LEAVING, "");
    const sub = !mayHold() ? null : await within((async () =>
      (await navigator.serviceWorker?.getRegistration())?.pushManager?.getSubscription())(), this.#browserMs);
    // The browser may answer after another sign-in and a new wish.
    if (localStorage.getItem(LEAVING) === null) return;
    if (sub != null && !(await sub.unsubscribe())) return;
    if (told) localStorage.removeItem(LEAVING);
  }
}

/** Keep the original page's lease, including DELETE on blur/pagehide. */
export async function presence(call: Call, req: Request): Promise<Response> {
  const value: unknown = await req.json().catch(() => undefined);
  if (!record(value) || typeof value["device_id"] !== "string" ||
      (req.method === "PUT" ? typeof value["session_id"] !== "string" :
        req.method !== "DELETE" || "session_id" in value))
    return new Response(null, { status: 400 });
  return call("/v1/push/presence", {
    ...init(), method: "POST", keepalive: true,
    headers: { "content-type": "application/json" }, body: JSON.stringify(value),
  });
}
