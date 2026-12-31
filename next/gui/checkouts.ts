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
  return raw.map((row:unknown) => {
    if (!record(row) || typeof row["session"] !== "string") return "Checkout removal unconfirmed.";
    if (row["absent"] === true) return row["session"] + " — session removed. The Machine confirmed the checkout is gone.";
    return row["session"] + " — session removed. Checkout removal unconfirmed. " +
      (typeof row["reason"] === "string" ? row["reason"]
        .replace(/^1 commits outside /u, "1 commit outside ")
        .replace(/^1 changed, untracked or ignored paths:/u, "1 changed, untracked or ignored path:") : "");
  }).join(" ");

}

// A visible Trash subscribes through the same list item as its count.
// No paths or names are cached on disk or after sign-out.
export class CheckoutReport {
  #timer: ReturnType<typeof setTimeout> | undefined;
  #request = 0;
  #enabled = false;
  #text = "";
  readonly #listeners = new Set<() => void>();
  readonly #call: Call;

  constructor(call: Call) { this.#call = call; }

  readonly read = (): string => this.#text;
  readonly confirmation = (text: string): string => this.#enabled ? confirmation(text) : text;
  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    if (this.#listeners.size === 1) this.refresh();
    return () => {
      this.#listeners.delete(listener);
      if (this.#listeners.size === 0) this.#clear();
    };
  };

  enable(on: boolean): void {
    if (this.#enabled === on) return;
    this.#enabled = on;
    if (on) this.refresh();
    else this.#clear();
  }

  #clear(): void {
    ++this.#request;
    clearTimeout(this.#timer);
    this.#update("");
  }

  #update(text: string): void {
    if (text === this.#text) return;
    this.#text = text;
    for (const listener of this.#listeners) listener();
  }

  refresh(): void {
    clearTimeout(this.#timer);
    const at = ++this.#request;
    if (!this.#enabled || this.#listeners.size === 0) return;
    void this.#call("/v1/trash/checkouts", {signal:AbortSignal.timeout(5000)})
      .then(async (r):Promise<unknown> => r.ok ? await r.json() : undefined).catch(() => undefined)
      .then(data => {
        if (at !== this.#request) return;
        const text = pending(data);
        this.#update(text);
        this.#timer = setTimeout(() => this.refresh(), text.includes("Waiting") ? 2400 : 30000);
      }).catch(error => globalThis.reportError(error));
  }
}
