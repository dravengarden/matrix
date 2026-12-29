import { record } from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";

const CHECK = "The Machine checks each checkout separately. It keeps work that is still needed or unsaved.";
export function confirmation(text: string): string {
  const end = " This cannot be undone.";
  if (text === "Its transcript, worktree and agent history are deleted now." + end)
    return "The session is permanently removed. " + CHECK + end;
  if (/^The session and its .* are permanently deleted with their transcripts, worktrees and agent history\. This cannot be undone\.$/.test(text))
    return text.split(" with their transcripts")[0] + ". " + CHECK + end;
  if (/^(The folder, its subfolders and the \d+ items inside|\d+ sessions, \d+ drafts, \d+ pinned documents and \d+ folders) are deleted now\. This cannot be undone\.$/.test(text))
    return text.replace(end, " " + CHECK + end);
  return text;
}

export function pending(raw: unknown): string {
  if (!Array.isArray(raw)) return "Checkout status unavailable. Removal is unconfirmed.";
  return raw.map((row:unknown) => record(row) && typeof row["session"] === "string" && typeof row["reason"] === "string"
    ? row["session"] + " — session removed. Checkout removal unconfirmed. " + row["reason"]
    : "Checkout removal unconfirmed.").join("\n");
}

// Only the new service with the deletion offer. React owns the row, so
// append status beside it and leave the confirmation controls untouched.
export class CheckoutReport {
  #watch?: MutationObserver;
  #timer: ReturnType<typeof setTimeout> | undefined;
  #status: HTMLElement | undefined;
  #request = 0;
  readonly #call: Call;

  constructor(call: Call) { this.#call = call; }

  enable(on: boolean): void {
    this.#watch?.disconnect();
    this.#clear();
    if (!on || typeof document === "undefined") return;
    const scan = () => {
      for (const p of document.querySelectorAll('[role="dialog"] p')) {
        const node = p.firstChild;
        if (node instanceof Text) {
          const text = confirmation(node.data);
          if (text !== node.data) node.data = text;
        }
      }
      const trash = document.querySelector('[data-session-trash-root][aria-expanded="true"]');
      if (!trash) {
        if (this.#status) this.#clear();
        return;
      }
      if (this.#status?.previousElementSibling === trash) return;
      this.#clear();
      const status = document.createElement("div");
      status.setAttribute("role", "status");
      status.setAttribute("data-checkout-status", "");
      status.style.cssText = "white-space:pre-line;overflow-wrap:anywhere;font-size:0.875rem;padding-inline:1rem";
      trash.after(status);
      this.#status = status;
      this.refresh();
    };
    this.#watch = new MutationObserver(scan);
    this.#watch.observe(document, {subtree:true,childList:true,attributes:true,attributeFilter:["aria-expanded"]});
    scan();
  }

  #clear(): void {
    ++this.#request;
    clearTimeout(this.#timer);
    this.#status?.remove();
    this.#status = undefined;
  }

  refresh(): void {
    clearTimeout(this.#timer);
    const at = ++this.#request;
    const status = this.#status;
    if (!status) return;
    void this.#call("/v1/trash/checkouts", {signal:AbortSignal.timeout(5000)})
      .then(async r => r.ok ? await r.json() : undefined).catch(() => undefined)
      .then(data => {
        if (at !== this.#request) return;
        const text = pending(data);
        if (status.textContent !== text) status.textContent = text;
        this.#timer = setTimeout(() => this.refresh(), text.includes("Waiting") ? 2400 : 30000);
      });
  }
}
