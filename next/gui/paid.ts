import { isTruthy } from "./truth.ts";
import { offer } from "./recovery.ts";
import { isNotice } from "./notices.ts";
import type { T_Entry } from "../crates/service/contract.generated.ts";
import { acknowledged, type Service } from "./service.ts";

export const paidReturn = (item: T_Entry): boolean =>
  item.state.tag === "kept" && item.state.reason === "Paid prompt not sent." &&
  !isNotice(item) && item.moved === undefined;

// Same operation as the history reader. Two tabs may choose differently,
// but the draft and prompt writers exclude one another under this number.
export async function decide(service: Pick<Service, "command">, session: string, item: T_Entry,
  send: boolean, visible: () => boolean): Promise<string> {
  const key = new TextEncoder().encode(JSON.stringify([session, item.prompt]));
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", key));
  const base = "paid-" + Array.from(hash, n => n.toString(16).padStart(2, "0")).join("");
  if (!paidReturn(item) || !visible()) return "Check the open session. Nothing changed.";
  // A refusal closes the attempted number against late copies. Only a
  // new press can walk past that fence. Never advance on a missing reply
  // or in response to a write from this press.
  let operation = base;
  for (let n = 1; ; n++) {
    const prior = await service.command({ tag: "lookup", session, operation });
    if (!visible()) return "Check the open session. Nothing changed.";
    if (prior.tag !== "refused") return "Check the conversation and Drafts before continuing.";
    if (prior.reason === "never accepted") break;
    if (prior.reason !== "operation closed") return prior.reason;
    operation = base + "-" + n;
  }
  const answer = await service.command({ tag: send ? "prompt" : "save_draft", session, operation,
    text: item.text, ...(item.content != null ? { content: item.content } : {}) });
  if (acknowledged(answer, send ? "accepted" : "stored", session, operation))
    return send ? "Accepted." : "Saved in Drafts.";
  return answer.tag === "refused" ? answer.reason : "Result unclear. Check the conversation and Drafts.";
}

export class PaidReturns {
  readonly #rows = new Map<string, readonly T_Entry[]>();
  #timer: ReturnType<typeof setInterval> | undefined;
  #hide: (() => void) | undefined;
  #shown: T_Entry | undefined;
  #busy = false;
  readonly current: () => string | undefined;
  readonly choose: (session: string, item: T_Entry, send: boolean, valid: () => boolean) => Promise<void>;
  constructor(current: PaidReturns["current"], choose: PaidReturns["choose"]) {
    this.current = current;
    this.choose = choose;
  }

  update(session: string, items: readonly T_Entry[]): void {
    if (items.length > 0) {
      this.#rows.set(session, items);
      this.#timer ??= setInterval(() => this.#sync(), 200);
    } else this.#rows.delete(session);
    if (this.#rows.size === 0) this.close();
    else this.#sync();
  }

  close(): void {
    clearInterval(this.#timer);
    this.#timer = undefined;
    this.#rows.clear();
    this.#hide?.();
    this.#shown = undefined;
  }

  #sync() {
    const session = this.current();
    const item = isTruthy(session) ? this.#rows.get(session)?.[0] : undefined;
    if (this.#shown === item) return;
    this.#hide?.();
    this.#shown = undefined;
    if (item == null || session == null || session === "") return;
    this.#shown = item;
    const valid = () => this.current() === session && this.#rows.get(session)?.[0]?.prompt === item.prompt;
    this.#hide = offer("paid", {
      text: item.text,
      files: item.content?.length ?? 0,
      choose: async (send) => {
        if (this.#busy || !valid()) return;
        this.#busy = true;
        try { await this.choose(session, item, send, valid); }
        finally { this.#busy = false; }
      },
    });
  }
}
