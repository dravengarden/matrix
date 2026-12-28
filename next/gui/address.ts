import { mountPush } from "./push.ts";
import { mountAccounts } from "./accounts.ts";
// The existing account controls belong to the original service. Keep
// this action separate. The service owns the sign-in refusal page.
import type { Call } from "./service.ts";

export const scopeNote =
  "This ends your new-service sign-in only at this address. Other addresses and your original Matrix sign-in stay active.";

export async function endHere(call: Call): Promise<boolean> {
  try {
    const reply = await call("/auth/sign-out", {
      method: "POST",
      credentials: "same-origin",
      redirect: "error",
      cache: "no-store",
    });
    return reply.status === 204;
  } catch {
    return false;
  }
}

const panels = "[data-mobile-account-sections], [data-section-8-account]";
export function accountAction(call: Call, ended: () => void): () => void {
  const controls = new Map<Element, HTMLElement>();
  let busy = false;
  function mount(panel: Element): void {
    if (controls.has(panel)) return;
    const box = document.createElement("section");
    const note = document.createElement("p");
    note.textContent = scopeNote;
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = "Sign out of new sessions";
    button.style.cssText =
      "font:inherit;color:inherit;background:transparent;border:1px solid currentColor;border-radius:8px;min-height:44px;padding:0 12px;cursor:pointer";
    const status = document.createElement("p");
    status.setAttribute("role", "status");
    button.onclick = () => {
      if (busy) return;
      busy = true;
      button.disabled = true;
      status.textContent = "Signing out…";
      endHere(call)
        .then((ok) => {
          busy = false;
          if (ok) {
            ended();
            return;
          }
          button.disabled = false;
          status.textContent =
            "Sign-out could not be confirmed. Check your connection and try again.";
        })
        .catch(() => {
          busy = false;
          button.disabled = false;
        });
    };
    box.append(note, button, status);
    panel.append(box);
    mountAccounts(box, call, ended).catch(() => undefined);
    mountPush(box, call).catch(() => undefined);
    controls.set(panel, box);
  }
  function scan(root: Element): void {
    if (root.matches(panels)) mount(root);
    root.querySelectorAll(panels).forEach(mount);
  }
  scan(document.documentElement);
  const observer = new MutationObserver((changes) => {
    for (const [panel, box] of controls)
      if (!panel.isConnected) {
        box.remove();
        controls.delete(panel);
      }
    for (const change of changes)
      for (const node of change.addedNodes)
        if (node instanceof Element && node.isConnected) scan(node);
  });
  observer.observe(document.documentElement, { childList: true, subtree: true });
  return () => {
    observer.disconnect();
    for (const box of controls.values()) box.remove();
    controls.clear();
  };
}
