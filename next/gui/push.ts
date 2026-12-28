import {
  decodeServerKey,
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
/** True once the service confirmed it. A lost answer is asked for once more. */
export async function choose(call: Call, endpoint: string, wish: T_Choices): Promise<boolean> {
  const operation = crypto.randomUUID();
  for (let i = 0; i < 2; i++) {
    const raw = await ask(call, { tag: "choose", operation, endpoint, choices: wish });
    const stored = fromService(() => decodeStored(raw));
    if (!(stored instanceof Refusal)) return stored.operation === operation;
  }
  return false;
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
/** A sign-out does not wait longer for the service to forget this device. */
const FORGET_MS = 4000;
const granted = (): boolean =>
  typeof Notification !== "undefined" && Notification.permission === "granted";

/** The notices of this browser. Never replaces the subscription of another
 *  sender. The browser asks for its permission only after an explicit press. */
export class Subscription {
  readonly #call: Call;
  #manager: PushManager | undefined;
  #key: Uint8Array<ArrayBuffer> | undefined;
  #sub: PushSubscription | null = null;
  constructor(call: Call) {
    this.#call = call;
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
    this.#manager = (await navigator.serviceWorker.ready).pushManager;
    this.#sub = await this.#manager.getSubscription();
    // A subscription without the permission shows nothing. It is no "on".
    if (typeof Notification !== "undefined" && Notification.permission === "denied")
      return "denied";
    if (this.#sub === null) return "off";
    return sameSender(this.#sub, key) ? "on" : "other";
  }

  async preferences(): Promise<T_Choices | undefined> {
    if (this.#sub && this.#key && sameSender(this.#sub, this.#key))
      return choices(this.#call, this.#sub.endpoint);
    return undefined;
  }

  async select(wish: T_Choices): Promise<boolean> {
    if (this.#sub && this.#key && sameSender(this.#sub, this.#key))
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
        this.#sub = await manager.getSubscription();
      }
      if (tag === "subscribe") localStorage.setItem(WANTED, String(Date.now()));
      else localStorage.removeItem(WANTED);
      return "done";
    } catch {
      return "failed";
    }
  }

  /** Browsers replace or drop a subscription, and the service forgets one that
   *  failed. Once a day, or when it is missing, it is told to the service anew. */
  async renew(): Promise<void> {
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

  /** Before a sign-out: this device gets no more notices. It never stops the
   *  sign-out. A device the service could not forget is gone at its push
   *  service, and the service drops it after the next notice. */
  async forget(): Promise<void> {
    try {
      const worker = await navigator.serviceWorker?.getRegistration();
      const sub = await worker?.pushManager?.getSubscription();
      if (sub === null || sub === undefined) return;
      const removed = updateSubscription(this.#call, "remove", sub.toJSON(), crypto.randomUUID());
      await Promise.race([removed, new Promise((resolve) => setTimeout(resolve, FORGET_MS))]);
      await sub.unsubscribe();
      this.#sub = null;
    } catch {
      /* The sign-out goes on. */
    }
  }
  /** After it: only a new press turns them on again. */
  signedOut(): void {
    localStorage.removeItem(WANTED);
  }
}
