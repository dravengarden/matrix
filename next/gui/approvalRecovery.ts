import { offer } from "./recovery.ts";
// Approval answers live in the card, outside the editor draft store. A new
// ledger can reuse both IDs. Offer a copy only, never fill or submit a card.
const key = (owner: string) => "matrix.approval-copy." + owner;
let showing: (() => void) | undefined;

export function keepApproval(owner: string | undefined): void {
  showing?.();
  showing = undefined;
  if ((owner == null || owner === "")) return;
  const text: string[] = [];
  window.dispatchEvent(new CustomEvent("matrix-keep-approval", { detail: text }));
  if (text.length === 0) return;
  const name = key(owner);
  try {
    const previous = sessionStorage.getItem(name);
    sessionStorage.setItem(name, [...new Set([...((previous != null && previous !== "") ? [previous] : []), ...text])].join("\n\n"));
  } catch { /* Unavailable storage must never block sign-out. */ }
}

export function offerApproval(owner: string): void {
  if (showing != null) return;
  let text: string | null;
  try { text = sessionStorage.getItem(key(owner)); } catch { return; }
  if ((text == null || text === "")) return;
  const hide = offer("approval", {
    text,
    close(dismiss) {
      if (showing !== hide) return;
      if (dismiss) sessionStorage.removeItem(key(owner));
      showing = undefined;
      hide();
    },
  });
  showing = hide;
}
