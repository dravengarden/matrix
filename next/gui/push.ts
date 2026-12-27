import {
  decodeServerKey,
  decodeRequest,
  decodeStored,
  fromService,
  Refusal,
} from "../crates/push/contract.generated.ts";
import { heldButton, LATER } from "./held.ts";
import type { Call } from "./service.ts";

const path = "/v1/push";
const ENABLE = "Enable new session notifications";
export const AWAY =
  "Connection problem: the new Matrix did not answer. Open this page again when it is back.";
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

function sameSender(sub: PushSubscription, key: Uint8Array): boolean {
  const actual = sub.options.applicationServerKey;
  if (actual === null || actual.byteLength !== key.length) return false;
  const bytes = new Uint8Array(actual);
  return key.every((byte, i) => byte === bytes[i]);
}

// Never replace the original service's subscription on a shared origin.
// Browser permission is requested only by an explicit press.
export async function mountPush(box: HTMLElement, call: Call): Promise<void> {
  const able = "PushManager" in window && "serviceWorker" in navigator;
  const offer = able ? await sender(call) : undefined;
  if (!box.isConnected) return;
  if (offer === "away") {
    if (Reflect.get(globalThis, "matrixOnlyNew") === true) {
      const lost = document.createElement("p");
      lost.setAttribute("role", "status");
      lost.textContent = AWAY;
      box.append(heldButton(ENABLE, AWAY), lost);
    }
    return;
  }
  if (offer === undefined) {
    // Beside the old server its own notification settings are still there.
    if (Reflect.get(globalThis, "matrixOnlyNew") === true)
      box.append(heldButton(ENABLE, able ? LATER : "This browser cannot receive notifications"));
    return;
  }
  const key = Uint8Array.from(atob(offer.key.replaceAll("-", "+").replaceAll("_", "/")), (c) =>
    c.charCodeAt(0),
  );
  if (key.length !== 65 || key[0] !== 4) return;
  const worker = await navigator.serviceWorker.ready;
  const manager = worker.pushManager;
  let sub = await manager.getSubscription();
  const status = document.createElement("p");
  status.setAttribute("role", "status");
  if (sub !== null && !sameSender(sub, key)) {
    status.textContent =
      "This browser already receives notifications from another sender. Its subscription has been kept.";
    box.append(status);
    return;
  }
  const enable = document.createElement("button"),
    remove = document.createElement("button");
  const buttons = [enable, remove];
  for (const b of buttons) {
    b.type = "button";
    b.style.cssText = "font:inherit;min-height:44px";
  }
  enable.textContent = ENABLE;
  remove.textContent = "Turn off new session notifications";
  remove.hidden = sub === null;
  box.append(enable, remove, status);
  async function change(tag: "subscribe" | "remove"): Promise<void> {
    for (const b of buttons) b.disabled = true;
    try {
      if (sub === null && tag === "subscribe")
        sub = await manager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
      if (sub === null || !sameSender(sub, key)) return;
      if (!box.isConnected) return;
      remove.hidden = false;
      const endpoint = await crypto.subtle.digest(
        "SHA-256",
        new TextEncoder().encode(sub.endpoint),
      );
      const prefix = "matrix.push." + Array.from(new Uint8Array(endpoint)).join(".") + "." + tag;
      const operation = sessionStorage.getItem(prefix) ?? crypto.randomUUID();
      sessionStorage.setItem(prefix, operation);
      if (!(await updateSubscription(call, tag, sub.toJSON(), operation))) {
        status.textContent = "Change unconfirmed. Try the same action again to check.";
        return;
      }
      sessionStorage.removeItem(prefix);
      sessionStorage.removeItem(
        prefix.slice(0, -tag.length) + (tag === "subscribe" ? "remove" : "subscribe"),
      );
      if (tag === "remove") {
        await sub.unsubscribe();
        sub = await manager.getSubscription();
        remove.hidden = sub === null;
      }
      status.textContent =
        tag === "subscribe"
          ? "New session notifications enabled."
          : "New session notifications turned off.";
    } catch {
      status.textContent =
        "Could not confirm the change. Check notification permissions and the connection.";
    } finally {
      for (const b of buttons) b.disabled = false;
    }
  }
  enable.onclick = () => {
    change("subscribe").catch(() => undefined);
  };
  remove.onclick = () => {
    change("remove").catch(() => undefined);
  };
}
