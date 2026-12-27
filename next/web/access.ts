import { account, accountPanel, Unavailable } from "./account.ts";
import { command as request, Refused } from "./api.ts";
import { el } from "./dom.ts";
import { loginPanel } from "./login-panel.ts";
import type { Reply } from "./worker.ts";

const access = el("access");
const signIn = el("signIn");
const login = loginPanel(el);
let scope = "";
export class Expired extends Refused {}

export function owner(): string {
  return scope;
}

export function signedOut(): boolean {
  return signIn.hidden === false;
}

function lock() {
  login("");
  access.hidden = false;
  signIn.hidden = false;
  el("accessMessage").textContent = "Sign in to view your sessions or start a new one.";
}

function check(current: string, confirmed: boolean) {
  if (current === "" || (scope !== "" && current !== scope)) {
    lock();
    return;
  }
  scope = current;
  el("needsLogin").hidden = confirmed;
  el("person").textContent = ["new", "old", "unknown", "moving"].includes(scope)
    ? "Signed in as the configured owner"
    : "Signed in as " + scope;
  warn();
  login(current);
}

export const refreshAccount: () => Promise<void> = accountPanel(el("account"), check);

export function showSessions(): boolean {
  if (signedOut() || scope === "") return false;
  access.hidden = true;
  return true;
}

async function verify() {
  try {
    const status = await account();
    check(status.owner, status.login_confirmed);
  } catch (error) {
    if (error instanceof Unavailable) lock();
    else throw new Refused("Could not check sign-in. Try again.");
  }
  if (signedOut()) throw new Expired("Sign in again.");
}

export function command(raw: unknown): Promise<Reply> {
  return request(raw, async (url, options) => {
    if (typeof raw === "object" && raw !== null && "operation" in raw)
      await verify();
    const response = await fetch(url, options);
    if (response.status === 401) {
      lock();
      throw new Expired("Sign in again.");
    }
    return response;
  });
}

// The single-owner service keeps the cookie HttpOnly. Use the start of the
// browser round trip for an early estimate, never as evidence of access.
const began = "matrix.signin.started";
signIn.onclick = () => {
  try {
    localStorage.setItem(began, String(Date.now()));
  } catch {
    // Sign-in still works without storage.
  }
};
function warn() {
  let start = 0;
  try {
    start = Number(localStorage.getItem(began));
  } catch {
    // No local estimate.
  }
  const notice = el("expiry");
  notice.hidden = start > 0 && Date.now() - start < 55 * 60_000;
  notice.textContent = start > 0
    ? "Your one-hour sign-in may end soon. Drafts stay in this tab."
    : "Sign-in lasts one hour. Drafts stay in this tab.";
}

let probing = false;
async function probe() {
  if (!signedOut() || document.hidden || probing) return;
  probing = true;
  try {
    await account();
    if (signedOut()) location.reload();
  } catch {
    // A missing session or a failed read keeps the page locked.
  } finally {
    probing = false;
  }
}
function checkAgain() {
  probe().catch(() => lock());
}
window.addEventListener("focus", checkAgain);
document.addEventListener("visibilitychange", checkAgain);
window.setInterval(checkAgain, 5000);

const exit = el<HTMLButtonElement>("signOut");
exit.onclick = async () => {
  exit.disabled = true;
  try {
    const response = await fetch("/auth/sign-out", {
      method: "POST",
      mode: "same-origin",
      credentials: "same-origin",
      redirect: "error",
      signal: AbortSignal.timeout(8000),
    });
    if (response.status !== 204) throw new Error();
    lock();
  } catch {
    el("person").textContent = "Sign-out unconfirmed. Try again.";
  } finally {
    exit.disabled = false;
  }
};
