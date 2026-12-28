import {
  decodeServerKey,
  decodeRequest,
  decodeChosen,
  decodeStored,
  fromService,
  Refusal,
  type T_Choices,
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

const KINDS = [
  ["input", "Needs your input", "A tool or an agent call is waiting for your decision"],
  ["error", "Failures", "A task failed or a session cannot continue normally"],
  ["completed", "Turns finished", "A session finished its turn"],
] as const;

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
/** Shown only while this browser is subscribed and the service offers it. */
function kinds(call: Call): { readonly box: HTMLElement; show(endpoint?: string): Promise<void> } {
  const box = document.createElement("fieldset");
  box.hidden = true;
  box.style.cssText = "border:0;margin:12px 0 0;padding:0";
  const said = document.createElement("p");
  said.setAttribute("role", "status");
  let endpoint: string | undefined;
  let now: T_Choices | undefined;
  const switches = KINDS.map(([kind, name, about]) => {
    const label = document.createElement("label");
    label.style.cssText = "display:flex;align-items:center;gap:10px;min-height:44px;cursor:pointer";
    const input = document.createElement("input");
    input.type = "checkbox";
    input.setAttribute("role", "switch");
    input.setAttribute("aria-label", name);
    const text = document.createElement("span");
    const detail = document.createElement("small");
    detail.style.cssText = "display:block;opacity:.7";
    detail.textContent = about;
    text.append(name, detail);
    label.append(input, text);
    box.append(label);
    input.onchange = () => {
      if (endpoint !== undefined && now !== undefined)
        store(endpoint, { ...now, [kind]: input.checked }).catch(() => undefined);
    };
    return { kind, input };
  });
  box.append(said);
  const paint = (): void => {
    box.hidden = now === undefined;
    for (const { kind, input } of switches) input.checked = now?.[kind] === true;
  };
  async function store(target: string, wish: T_Choices): Promise<void> {
    for (const { input } of switches) input.disabled = true;
    const ok = await choose(call, target, wish);
    if (ok) now = wish;
    // Shows what is true, or keeps the last known choices.
    else now = (await choices(call, target)) ?? now;
    said.textContent = ok ? "" : "Not confirmed. Check the choices before you try again.";
    paint();
    for (const { input } of switches) input.disabled = false;
  }
  return {
    box,
    async show(next) {
      endpoint = next;
      now = next === undefined ? undefined : await choices(call, next);
      paint();
    },
  };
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
  const wanted = kinds(call);
  box.append(enable, remove, status, wanted.box);
  await wanted.show(sub?.endpoint);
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
      await wanted.show(sub?.endpoint);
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
