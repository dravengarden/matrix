import { isTruthy } from "./truth.ts";
// Unlike a composer submit, the original page sends a fork question without
// an outbox entry. Record it synchronously before the page can navigate.
// Only the originating document may post. Recovery may only look up a posted question.
import { record } from "../crates/service/contract.generated.ts";
import { waitForNoticeSlot } from "../install/prompt-guard.ts";
import type { Matrix } from "./line.ts";
import type { Json } from "./wire.ts";

const prefix = (identity: string) => "matrix.fork-question." + identity + ".";
export const submitKey = (session: string, operation: string): string =>
  "matrix.submit." + JSON.stringify([session, operation]);

interface Page {
  identity(): string | undefined;
  connected(): Matrix | undefined;
  tell(reason: string): void;
}

export class ReviewSubmit {
  readonly #page: Page;
  #noticeAfter = 0;
  constructor(page: Page) { this.#page = page; }

  // The same device can have several tabs. A reconnect or another tab
  // must not turn a live wait into a draft while its owner can still post.
  async #run(identity: string, key: string, submit?: () => Promise<boolean>): Promise<void> {
    const current = () => identity === this.#page.identity() && this.#page.connected();
    try {
      await navigator.locks.request(key, async () => {
        const raw: unknown = JSON.parse(localStorage.getItem(key) ?? "null");
        if (!record(raw)) return;
        const { session, operation, text } = raw;
        if (typeof session !== "string" || typeof operation !== "string" || typeof text !== "string") return;
        const finish = () => {
          localStorage.removeItem(key);
          localStorage.removeItem(submitKey(session, operation));
        };
        const posted = () => localStorage.getItem(submitKey(session, operation)) === "1";
        if (!posted() && isTruthy(current()) && (await submit?.()) === true) return finish();
        const matrix = current();
        if (!isTruthy(matrix)) return;
        // The marker is written before fetch. A replacement connection
        // must check the same operation, even if it never saw the POST.
        if (posted()) {
          const outcome = await matrix.reviewOutcome(session, operation);
          if (outcome === "unknown") return;
          if (outcome === "confirmed" || outcome === "deleted") return finish();
          if (current() !== matrix) return;
        }
        if (await matrix.deletedFork(session)) return finish();
        if (current() !== matrix) return;
        const saved = await matrix.keepReview(session, "draft-" + operation, text);
        // The original page has one global toast. Its startup messages
        // can replace a recovery notice before the first visible paint.
        const startup = this.#noticeAfter - performance.now();
        if (startup > 0) await new Promise(resolve => setTimeout(resolve, startup));
        await waitForNoticeSlot();
        if (current() !== matrix) return;
        if (saved) {
          this.#page.tell("Not sent. Saved to the fork’s Drafts.");
          finish();
        } else {
          this.#page.tell("Not sent. The fork question stays on this device until Drafts is available.");
        }
      });
    } catch {
      if (isTruthy(current())) this.#page.tell("Check the fork. Saving the question could not be confirmed.");
    }
  }

  async take(message: Json, submit: () => Promise<boolean>): Promise<void> {
    const identity = this.#page.identity();
    const session = message["session_id"];
    const operation = message["cmid"];
    const text = message["text"];
    if ((identity == null || identity === "") || typeof session !== "string" || typeof operation !== "string" || typeof text !== "string") return;
    const key = prefix(identity) + operation;
    try {
      localStorage.setItem(key, JSON.stringify({ session, operation, text }));
    } catch {
      void (this.#page.connected()?.keepReview(session, "draft-" + operation, text).catch(() => false)
        .then(saved => this.#page.tell(saved ? "Not sent. Saved to the fork’s Drafts." :
          "Not sent. Cannot save the fork question. Check device storage.")) ?? Promise.resolve()).catch(error => globalThis.reportError(error));
      return;
    }
    await this.#run(identity, key, submit);
  }

  recover(): void {
    const identity = this.#page.identity();
    if ((identity == null || identity === "")) return;
    this.#noticeAfter = performance.now() + 2000;
    for (const key of Object.keys(localStorage)) {
      if (key.startsWith(prefix(identity))) void this.#run(identity, key).catch(error => globalThis.reportError(error));
    }
  }
}
