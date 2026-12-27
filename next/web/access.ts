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

function check(current: string) {
  if (current === "" || (scope !== "" && current !== scope)) {
    lock();
    return;
  }
  scope = current;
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
    check((await account()).owner);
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
