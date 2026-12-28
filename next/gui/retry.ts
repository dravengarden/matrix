// A command that the service holds back until a person repeats it. Its text
// is safe. Nothing sends it by itself, so the button is the only way on.
import type { T_Summary } from "../crates/service/contract.generated.ts";
import type { Service } from "./service.ts";
import { plainButton } from "./held.ts";

const PREFIX = "unsent:";
interface Held {
  readonly session: string;
  readonly input: string;
  readonly reason: string;
}

export function unsent(row: T_Summary): Held | undefined {
  const issue = row.issue;
  return issue?.state === "held" && issue.input_id.startsWith(PREFIX)
    ? { session: row.session, input: issue.input_id, reason: issue.reason }
    : undefined;
}

/** One operation for one press. An unclear answer never presses again. */
export async function retry(service: Pick<Service, "command">, held: Held): Promise<string> {
  const operation = "r-" + crypto.randomUUID();
  const answer = await service.command({
    tag: "reevaluate",
    session: held.session,
    operation,
    input_id: held.input,
  });
  if (answer.tag === "refused") return answer.reason;
  return answer.tag === "ok" && answer.response.tag === "accepted"
    ? ""
    : "Retry unconfirmed. Check the conversation before you press again.";
}

const shown = (): string | null => new URLSearchParams(location.search).get("session");

export class Retry {
  readonly #service: Service;
  readonly #held = new Map<string, Held>();
  #bar: HTMLElement | undefined;
  #at = "";
  #timer: ReturnType<typeof setInterval> | undefined;
  constructor(service: Service) {
    this.#service = service;
  }
  reset(): void {
    this.#held.clear();
    this.#draw();
  }
  see(row: T_Summary): void {
    const held = unsent(row);
    if (held === undefined) this.#held.delete(row.session);
    else this.#held.set(row.session, held);
    this.#draw();
  }
  #draw(): void {
    if (typeof document === "undefined") return;
    // The page changes its conversation without telling anybody.
    if (this.#held.size === 0) {
      clearInterval(this.#timer);
      this.#timer = undefined;
    } else this.#timer ??= setInterval(() => this.#draw(), 400);
    const held = this.#held.get(shown() ?? "");
    const at = held === undefined ? "" : held.session + " " + held.input;
    if (at === this.#at) return;
    this.#at = at;
    this.#bar?.remove();
    this.#bar = held === undefined ? undefined : this.#build(held);
  }
  #build(held: Held): HTMLElement {
    const bar = document.createElement("div");
    bar.dataset["serviceUnsent"] = "";
    bar.setAttribute("role", "alert");
    bar.style.cssText =
      "position:fixed;z-index:9999;left:50%;transform:translateX(-50%);box-sizing:border-box;" +
      "width:min(calc(100% - 16px),36rem);top:calc(var(--cowboy-system-top-clearance,0px) + 56px);" +
      "display:flex;align-items:center;gap:12px;padding:10px 12px;border-radius:12px;" +
      "background:#424f52;color:#fff;font:14px/1.4 system-ui,sans-serif";
    const text = document.createElement("span");
    text.style.flex = "1";
    text.textContent = held.reason;
    const button = plainButton("Retry");
    button.style.minWidth = "64px";
    button.onclick = () => {
      button.disabled = true;
      retry(this.#service, held).then(
        (problem) => {
          if (problem === "") bar.remove();
          else text.textContent = problem;
          button.disabled = false;
        },
        () => {
          text.textContent = "Retry unconfirmed. Check the conversation before you press again.";
          button.disabled = false;
        },
      );
    };
    bar.append(text, button);
    document.body.append(bar);
    return bar;
  }
}
