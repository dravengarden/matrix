// Approval answers live in the card, outside the editor draft store. A new
// ledger can reuse both IDs. Offer a copy only, never fill or submit a card.
const key = (owner: string) => "matrix.approval-copy." + owner;
let showing: HTMLDialogElement | undefined;

export function keepApproval(owner: string | undefined): void {
  showing?.remove();
  showing = undefined;
  if (!owner) return;
  const text = [...document.querySelectorAll<HTMLTextAreaElement>("[data-approval-session] textarea")]
    .filter(field => !field.disabled && field.getAttribute("aria-hidden") !== "true" && field.value.trim())
    .map(field => field.value);
  if (!text.length) return;
  const name = key(owner);
  try {
    const previous = sessionStorage.getItem(name);
    sessionStorage.setItem(name, [...new Set([...(previous ? [previous] : []), ...text])].join("\n\n"));
  } catch { /* Unavailable storage must never block sign-out. */ }
}

export function offerApproval(owner: string): void {
  if (showing || !document.body) return;
  let text: string | null;
  try { text = sessionStorage.getItem(key(owner)); } catch { return; }
  if (!text) return;
  const dialog = document.createElement("dialog");
  const label = document.createElement("p");
  label.textContent = "You were writing an approval reply before the page reloaded. Copy any text you still need. Check the request before answering.";
  const copy = document.createElement("textarea");
  copy.setAttribute("aria-label", "Recovered approval text");
  copy.readOnly = true;
  copy.value = text;
  copy.rows = 5;
  copy.style.width = "100%";
  const dismiss = document.createElement("button");
  dismiss.textContent = "Dismiss recovered text";
  dismiss.onclick = () => {
    sessionStorage.removeItem(key(owner));
    dialog.close();
  };
  dialog.style.maxWidth = "min(30rem, 80vw)";
  dialog.append(label,copy,dismiss);
  dialog.addEventListener("close", () => {
    dialog.remove();
    if (showing === dialog) showing = undefined;
  });
  document.body.append(dialog);
  showing = dialog;
  dialog.showModal();
}
