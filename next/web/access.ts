import { accountPanel } from "./account.ts";
import { command as request } from "./api.ts";
import { el } from "./dom.ts";
import { loginPanel } from "./login-panel.ts";
import type { Reply } from "./worker.ts";

const access = el("access");
const signIn = el("signIn");
const login = loginPanel(el);
export const refreshAccount: () => Promise<void> = accountPanel(el("account"), login);

export function signedOut(): boolean {
  return signIn.hidden === false;
}

// Keep the session UI hidden until the service accepts the list request.
// After expiry only a new page load can reveal a session again.
export function showSessions(): void {
  if (!signedOut()) access.hidden = true;
}

export function command(raw: unknown): Promise<Reply> {
  return request(raw, async (url, options) => {
    const response = await fetch(url, options);
    if (response.status === 401) {
      login("");
      access.hidden = false;
      signIn.hidden = false;
      el("accessMessage").textContent =
        "Sign in to view your sessions or start a new one.";
    }
    return response;
  });
}
