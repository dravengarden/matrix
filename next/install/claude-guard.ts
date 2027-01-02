// Only for a service offering a moved account. The original page has no
// command to release an individual provider hold or retry an unsent start.
import type { T_Summary } from "../crates/service/contract.generated.ts";
import type { Call, Service } from "../gui/service.ts";
import { type Held, unsent, retry } from "../gui/retry.ts";
import { array, record } from "../crates/service/contract.generated.ts";
import { accounts, operate, reason } from "../gui/accounts.ts";

function plainButton(name: string): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = name;
  button.style.cssText =
    "font:inherit;color:inherit;background:transparent;border:1px solid currentColor;min-height:44px;padding:6px 12px;border-radius:8px";
  return button;
}

export class Retry {
  readonly #service: Service;
  readonly #held = new Map<string, Held>();
  #bar: HTMLElement | undefined;
  #at = "";
  #offered = false;
  constructor(service: Service) {
    this.#service = service;
  }
  reset(raw?: unknown): void {
    this.#offered = accounts(raw).some(a => a.provider === "claude-code");
    this.#held.clear();
    this.#draw();
  }
  forget(session: string): void {
    if (this.#held.delete(session)) this.#draw();
  }
  see(row: T_Summary): void {
    if (!this.#offered) return;
    const held = unsent(row);
    if (held === undefined) this.#held.delete(row.session);
    else this.#held.set(row.session, held);
    this.#draw();
  }
  #draw(): void {
    if (typeof document === "undefined") return;
    // The longest waiting one first. The next follows when it is done.
    const [held] = this.#held.values();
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
    text.textContent = `${held.title}: ${held.reason}`;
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

// Do not watch the page at all unless a moved provider is actually offered.
let stop: (() => void) | undefined;
let current = "";
export function movedAccounts(raw: unknown, call: Call): void {
  if (typeof document === "undefined") return;
  const scopes = accounts(raw).filter(a => a.provider === "claude-code").map(a => a.scope);
  // Accounts shows one with its own sign-in like every other. Here it only
  // appears while something has to be released.
  const own = new Set(record(raw) && array(raw["accounts"])
    ? raw["accounts"].filter(record).filter(a => a["fresh_subscription"] === true).map(a => a["scope"]) : []);
  const key = scopes.join(" ");
  if (key === current) return;
  stop?.();
  current = key;
  if (key === "" || new Set(scopes).size !== scopes.length) return;
  const panel = document.createElement("div");
  const show = () => {
    const section = document.querySelector("[data-mobile-account-sections], [data-section-8-account]");
    if (section == null || section.getClientRects().length === 0) {
      panel.remove();
      return;
    }
    if (panel.isConnected) return;
    panel.replaceChildren();
    section.prepend(panel);
    for (const scope of scopes) showAccount(panel, call, scope, own.has(scope));
  };
  const observer = new MutationObserver(show);
  observer.observe(document.body, { subtree: true, childList: true });
  stop = () => { observer.disconnect(); panel.remove(); };
  show();
}

function showAccount(panel: HTMLElement, call: Call, scope: string, quiet: boolean): void {
  const card = document.createElement("section");
  card.dataset["providerAccount"] = scope;
  card.hidden = quiet;
  panel.append(card);
  const look = () => { void send({tag: "status"}).catch(error=>globalThis.reportError(error)); };
  const twice = (label: string, confirmation: string, command: unknown) => {
    const button = plainButton(label);
    button.onclick = () => {
      button.textContent = confirmation;
      button.onclick = () => { void send(command).catch(error=>globalThis.reportError(error)); };
    };
    card.append(button);
  };
  function alertLine(message: string): void {
    const line = document.createElement("div");
    line.setAttribute("role", "alert");
    line.textContent = message;
    card.append(line);
  }
  async function send(command: unknown): Promise<void> {
    if (!card.isConnected) return;
    card.replaceChildren("Claude · " + scope + " …");
    const result = await operate(call, scope, command);
    if (!card.isConnected) return;
    card.replaceChildren("Claude · " + scope);
    if (result.tag !== "view") {
      alertLine("Account status unconfirmed. Check again before acting.");
    } else {
      const view = result.view;
      card.hidden = quiet && view.holds.length === 0 && !view.brake_unseen;
      card.append(view.owner !== "new" ? " Not open yet." : view.login_confirmed ? " Signed in." : " Not signed in.");
      for (const hold of view.holds) {
        alertLine(reason(hold));
        if (hold.releasable) twice("Release", "Release now. You have looked at the account.",
          {tag:"release", id:hold.id, reason:hold.reason});
      }
      if (view.brake_unseen) {
        alertLine("The service restarted several times. Sessions wait until you confirm.");
        twice("Go on", "Go on now", {tag:"brake_seen"});
      }
    }
    const check = plainButton("Check again");
    check.onclick = look;
    card.append(check);
  }
  look();
}
