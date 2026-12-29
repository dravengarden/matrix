import type { T_Entry } from "../crates/service/contract.generated.ts";
import { acknowledged, type Service } from "./service.ts";

export const paidReturn = (item: T_Entry): boolean =>
  item.state.tag === "kept" && item.state.reason === "Paid prompt not sent." &&
  item.origin === undefined && item.moved === undefined;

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
    text: item.text, ...(item.content ? { content: item.content } : {}) });
  if (acknowledged(answer, send ? "accepted" : "stored", session, operation))
    return send ? "Accepted." : "Saved in Drafts.";
  return answer.tag === "refused" ? answer.reason : "Result unclear. Check the conversation and Drafts.";
}

export class PaidReturns {
  readonly #rows = new Map<string, readonly T_Entry[]>();
  #timer: ReturnType<typeof setInterval> | undefined;
  #panel?: HTMLElement;
  #shown: T_Entry | undefined;
  #busy = false;
  readonly current: () => string | undefined;
    readonly choose: (session: string, item: T_Entry, send: boolean, valid: () => boolean) => Promise<void>;
  constructor(current: PaidReturns["current"], choose: PaidReturns["choose"]) {
    this.current = current;
    this.choose = choose;
  }

  update(session: string, items: readonly T_Entry[]): void {
    if (items.length) {
      this.#rows.set(session, items);
      this.#timer ??= setInterval(() => this.#draw(), 200);
    } else this.#rows.delete(session);
    if (!this.#rows.size) this.close();
    else this.#draw();
  }

  close(): void {
    clearInterval(this.#timer);
    this.#timer = undefined;
    this.#rows.clear();
    this.#panel?.remove();
    this.#shown = undefined;
  }

  #draw() {
    const session = this.current();
    const item = session && this.#rows.get(session)?.[0];
    if (this.#shown === item) return;
    this.#panel?.remove();
    this.#shown = undefined;
    if (!item || !session) return;
    this.#shown = item;
    const panel = document.createElement("aside");
    this.#panel = panel;
    panel.setAttribute("role","status");
    panel.style.cssText = "position:fixed;bottom:22%;left:5%;max-width:90%;z-index:1200;background:Canvas;color:CanvasText;padding:10px;border:1px solid;border-radius:8px";
    const body = document.createElement("div");
    body.style.cssText = "white-space:pre-wrap;overflow-wrap:anywhere;max-height:20vh;overflow:auto";
    body.textContent = item.text;
    panel.append("Not sent" + (item.content?.length ? " · Attachments " + item.content.length : ""), body);
    for (const label of ["Send again","Take back"]) {
      const button = document.createElement("button");
      button.textContent = label;
      const valid = () => this.current() === session && this.#rows.get(session)?.[0]?.prompt === item.prompt;
      button.onclick = async () => {
        if (this.#busy || !valid()) return;
        this.#busy = true;
        try { await this.choose(session, item, label === "Send again", valid); }
        finally { this.#busy = false; }
      };
      panel.append(button);
    }
    document.body.append(panel);
  }
}
