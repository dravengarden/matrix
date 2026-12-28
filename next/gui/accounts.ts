// Sign-in of the provider accounts and what holds them. A person does all of
// this. Nothing here is saved, and no command is sent twice.
import {
  decodeAccountCommand,
  decodeAccountView,
  Refusal,
  type T_AccountHold,
  type T_AccountView,
  type T_LoginView,
} from "../crates/service/account/contract.generated.ts";
import { array, record } from "../crates/service/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";
import { plainButton } from "./held.ts";
import type { Call } from "./service.ts";

export interface Account {
  readonly scope: string;
  readonly provider: "codex" | "antigravity" | "claude-code";
  readonly machine: string;
}
export type Outcome =
  | { readonly tag: "view"; readonly view: T_AccountView }
  | { readonly tag: "refused" | "signed_out" | "unknown" };

const NAMES = { codex: "Codex", antigravity: "Antigravity", "claude-code": "Claude" } as const;
const NO_REPEAT = "Nothing is sent again by itself.";

export function accounts(raw: unknown): Account[] {
  if (!record(raw) || !array(raw["accounts"])) return [];
  return raw["accounts"].flatMap((a): Account[] => {
    if (!record(a)) return [];
    const { scope, provider, machine } = a;
    return typeof scope === "string" &&
      /^[A-Za-z0-9_-]{1,48}$/.test(scope) &&
      (provider === "codex" || provider === "antigravity" || provider === "claude-code") &&
      typeof machine === "string"
      ? [{ scope, provider, machine }]
      : [];
  });
}

/** One request, one answer. A lost answer is unknown and stays so. */
export async function operate(call: Call, scope: string, raw: unknown): Promise<Outcome> {
  const command = decodeAccountCommand(raw);
  if (command instanceof Refusal) return { tag: "refused" };
  try {
    const reply = await call("/v1/account/" + scope, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(command),
      credentials: "same-origin",
      cache: "no-store",
      redirect: "error",
      signal: AbortSignal.timeout(10_000),
    });
    if (reply.status === 401) return { tag: "signed_out" };
    if (reply.status === 409) return { tag: "refused" };
    if (reply.status !== 200) return { tag: "unknown" };
    const body = strictJson(await reply.text(), 1_048_576, 8);
    const view = decodeAccountView(body);
    return view instanceof Refusal ? { tag: "unknown" } : { tag: "view", view };
  } catch {
    // An error could name the address or the code, so nothing of it is shown.
    return { tag: "unknown" };
  }
}

export interface Challenge {
  readonly url: string;
  /** The person types this at the provider. Without it a code comes back from there. */
  readonly code?: string;
  readonly until: number;
}
/** The same addresses that the service lets through. */
const ADDRESS = {
  codex: /^https:\/\/auth\.openai\.com\/(codex\/)?device$/,
  antigravity: /^https:\/\/accounts\.google\.com\/o\/oauth2\/(v2\/)?auth\?[!-~]+$/,
} as const;

export function challenge(
  provider: Account["provider"],
  login: T_LoginView | undefined,
  now: number,
): Challenge | undefined {
  const url = login?.verification_url;
  if (
    provider === "claude-code" ||
    login?.state !== "sent" ||
    url === undefined ||
    !ADDRESS[provider].test(url) ||
    /[#\\]/.test(url) ||
    login.expires_at_ms <= now ||
    (provider === "antigravity") !== (login.input_required === true) ||
    (provider === "codex") !== (login.user_code !== undefined)
  )
    return undefined;
  return {
    url,
    until: login.expires_at_ms,
    ...(login.user_code === undefined ? {} : { code: login.user_code }),
  };
}

/**
 * Claude keeps the login it was moved with. Its card shows what holds the
 * account and lets a person release it, and never offers a sign-in.
 */
export const signsIn = (provider: Account["provider"]): boolean => provider !== "claude-code";

export const pending = (login: T_LoginView | undefined): boolean =>
  login?.state === "sending" || login?.state === "sent";

/** What the person reads about the last sign-in. */
export function progress(login: T_LoginView | undefined, shown: boolean): string {
  const detail = login?.detail === undefined ? "" : " " + login.detail + ".";
  const step = login?.state ?? "";
  switch (step) {
    case "sending":
      return "The sign-in request is unconfirmed. Check it or cancel it.";
    case "sent":
      return shown ? "" : "Waiting for the sign-in." + detail;
    case "failed":
      return "The sign-in failed." + detail + " " + NO_REPEAT;
    case "cancelled":
      return "The sign-in was cancelled.";
    case "":
    default:
      return "";
  }
}

const ELSEWHERE = " Stop using this account everywhere else too, then look at it with the provider.";
const NO_NEW_LOGIN = " Nothing signs in again by itself.";
const REASONS: Readonly<Record<string, string>> = {
  verification_required: "The provider asks for a verification." + ELSEWHERE,
  suspended: "The provider suspended the account." + ELSEWHERE,
  policy_violation: "The provider reported a violation of its rules." + ELSEWHERE,
  location_unsupported: "The provider refuses the location of this connection.",
  rate_limited: "The provider limits the account without saying for how long.",
  unknown_refusal: "The provider refused, and the reason is not known.",
  unlisted_signal: "The provider refused, and the reason is not known.",
  account_on_hold: "The provider put the account on hold." + ELSEWHERE,
  login_rejected: "The provider did not accept the login." + NO_NEW_LOGIN,
  authentication_failed: "The provider did not accept the login." + NO_NEW_LOGIN,
  overloaded: "The provider could not be reached. This ends by itself.",
};
const GROUPS: Readonly<Record<string, string>> = {
  gemini: "Gemini models",
  claude_gpt: "Claude and GPT models",
};
export const reason = (hold: T_AccountHold): string =>
  (REASONS[hold.reason] ?? "Held: " + hold.reason.replaceAll("_", " ") + ".") +
  (hold.group === undefined
    ? ""
    : " It closes only the " + (GROUPS[hold.group] ?? hold.group) + ".");

const LINE = "margin:0;overflow-wrap:anywhere";
const FIELD =
  "display:block;box-sizing:border-box;width:100%;min-height:44px;font-size:16px;padding:8px;border-radius:6px";
function line(text: string, role?: string): HTMLElement {
  const p = document.createElement("p");
  p.style.cssText = LINE;
  p.textContent = text;
  if (role !== undefined) p.setAttribute("role", role);
  return p;
}
/** The first press explains, only the second one acts. */
function twice(name: string, ask: string, act: () => void): HTMLButtonElement {
  const button = plainButton(name);
  button.onclick = () => {
    if (button.dataset["asked"] === "1") return act();
    button.dataset["asked"] = "1";
    button.textContent = ask;
  };
  return button;
}

/** What to do at the provider, with the field for the code that comes back. */
function invitation(open: Challenge, scope: string, submit: (code: string) => void): Node[] {
  const link = document.createElement("a");
  link.href = open.url;
  link.target = "_blank";
  link.rel = "noopener noreferrer";
  link.referrerPolicy = "no-referrer";
  link.textContent = "Open " + new URL(open.url).hostname;
  link.style.cssText = "display:inline-flex;align-items:center;min-height:44px;color:inherit";
  const until = "Until " + new Date(open.until).toLocaleTimeString() + ".";
  if (open.code !== undefined) {
    const code = document.createElement("code");
    code.style.cssText = "font-size:20px;user-select:all";
    code.textContent = open.code;
    return [line("Open the address and type this code there. " + until), link, code];
  }
  const form = document.createElement("form");
  form.style.cssText = "display:grid;gap:8px;justify-items:start;width:100%";
  const label = document.createElement("label");
  label.style.cssText = "width:100%";
  label.textContent = "Code from the sign-in page";
  const input = document.createElement("input");
  input.style.cssText = FIELD;
  input.autocomplete = "off";
  input.autocapitalize = "none";
  input.spellcheck = false;
  input.maxLength = 4096;
  label.append(input);
  const button = plainButton("Send code");
  button.type = "submit";
  form.append(label, button);
  form.onsubmit = (event) => {
    event.preventDefault();
    event.stopPropagation();
    const code = input.value.trim();
    if (code === "") return;
    input.value = "";
    submit(code);
  };
  // The shortcuts of the page must not see what is typed here.
  form.onkeydown = (event) => event.stopPropagation();
  return [
    line(
      `Open the address and choose the Google account that belongs to ${scope}. ` +
        "Matrix cannot check which one you choose. " +
        until,
    ),
    link,
    form,
  ];
}

// One card is one state, so it stays in one place.
// oxlint-disable-next-line max-lines-per-function
function card(account: Account, call: Call, ended: () => void): HTMLElement {
  const name = NAMES[account.provider];
  const box = document.createElement("section");
  box.dataset["providerAccount"] = account.scope;
  box.setAttribute("aria-label", name + " account " + account.scope);
  box.style.cssText = "display:grid;gap:10px;margin:16px 0;justify-items:start";
  const title = document.createElement("h3");
  title.style.cssText = "margin:0;font:inherit;font-weight:600";
  title.textContent = `${name} · ${account.scope} · ${account.machine}`;
  const state = line("Checking the account…", "status");
  const holds = document.createElement("div");
  holds.style.cssText = "display:grid;gap:8px;justify-items:start";
  const steps = document.createElement("div");
  steps.style.cssText = "display:grid;gap:8px;justify-items:start;width:100%";
  const actions = document.createElement("div");
  actions.style.cssText = "display:flex;flex-wrap:wrap;gap:8px";
  box.append(title, state, holds, steps, actions);

  let view: T_AccountView | undefined;
  let sending = false;
  let codeSent = "";
  let revision = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let drawn = "";
  let asked: string | undefined;
  function erase(): void {
    asked = undefined;
    steps.replaceChildren();
  }

  const waits = () => pending(view?.login);
  const look = () => {
    send({ tag: signsIn(account.provider) ? "login_status" : "status" }).catch(() => undefined);
  };
  function later(): void {
    clearTimeout(timer);
    if (box.isConnected && waits() && !document.hidden) timer = setTimeout(look, 2000);
  }
  async function send(command: Readonly<Record<string, unknown>>): Promise<void> {
    if (sending) return;
    const change = command["tag"] !== "login_status" && command["tag"] !== "status";
    const token = ++revision;
    clearTimeout(timer);
    if (change) {
      sending = true;
      drawn = "";
      erase();
      for (const b of box.querySelectorAll("button")) b.disabled = true;
      state.textContent = "Sending…";
    }
    let answer = await operate(call, account.scope, command);
    // Somebody else began the last sign-in. The account itself can still be read.
    if (command["tag"] === "login_status" && answer.tag === "refused")
      answer = await operate(call, account.scope, { tag: "status" });
    // A release answers without the sign-in.
    if (
      change &&
      signsIn(account.provider) &&
      answer.tag === "view" &&
      answer.view.login === undefined
    )
      answer = await operate(call, account.scope, { tag: "login_status" });
    if (change) sending = false;
    if (token !== revision) return;
    if (!box.isConnected) return forget();
    if (answer.tag === "signed_out") return ended();
    if (answer.tag === "view") {
      view = answer.view;
      draw();
    } else
      draw(
        answer.tag === "refused"
          ? "Not accepted. The account or the Machine is not ready for this. " + NO_REPEAT
          : "No confirmation. Check the state before you act again.",
      );
    later();
  }
  function forget(): void {
    clearTimeout(timer);
    view = undefined;
    erase();
  }

  function submit(code: string): void {
    const id = view?.login?.request_id;
    if (id === undefined) return;
    codeSent = id;
    send({ tag: "submit_login_code", request_id: id, code }).catch(() => undefined);
  }

  function draw(message?: string): void {
    const open = challenge(account.provider, view?.login, Date.now());
    const login = view?.login;
    const key = JSON.stringify([view, open, message]);
    if (key === drawn) return;
    drawn = key;
    // Never replace a field in which somebody types.
    const next = JSON.stringify(open);
    if (next !== asked) {
      asked = next;
      steps.replaceChildren();
      if (open !== undefined) steps.append(...invitation(open, account.scope, submit));
    }
    holds.replaceChildren();
    actions.replaceChildren();
    const button = (label: string, act: () => void) => {
      const made = plainButton(label);
      made.onclick = act;
      actions.append(made);
    };
    if (view === undefined) {
      erase();
      state.textContent = message ?? "The account cannot be read.";
      button("Check again", look);
      return;
    }
    const sent = codeSent !== "" && codeSent === login?.request_id && login.state === "sent";
    const text = [
      message ?? "",
      view.owner === "new"
        ? view.login_confirmed
          ? "Signed in."
          : "Not signed in."
        : "This account is not open in the new Matrix yet.",
      sent ? "Code sent. Waiting for the confirmation." : progress(login, open !== undefined),
    ];
    state.textContent = text.filter((part) => part !== "").join(" ");
    for (const hold of view.holds) {
      holds.append(line(reason(hold), "alert"));
      if (hold.releasable)
        holds.append(
          twice("Release", "Release now. You have looked at the account.", () => {
            send({ tag: "release", id: hold.id, reason: hold.reason }).catch(() => undefined);
          }),
        );
    }
    if (view.brake_unseen)
      holds.append(
        line("The service restarted several times. Sessions wait until you confirm.", "alert"),
        twice("Go on", "Go on now", () => {
          send({ tag: "brake_seen" }).catch(() => undefined);
        }),
      );
    if (!signsIn(account.provider)) {
      button("Check again", look);
      return;
    }
    const begin = () => {
      codeSent = "";
      send({ tag: "begin_login", operation: crypto.randomUUID() }).catch(() => undefined);
    };
    if (login !== undefined && waits()) {
      button("Check sign-in", look);
      button("Cancel sign-in", () => {
        send({ tag: "cancel_login", request_id: login.request_id }).catch(() => undefined);
      });
    } else if (view.owner === "new") {
      if (view.login_confirmed)
        actions.append(
          twice("Sign in again", "Sign in again. Its sessions have to restart.", begin),
        );
      else button("Sign in", begin);
    }
  }
  function visible(): void {
    if (!box.isConnected) {
      document.removeEventListener("visibilitychange", visible);
      return forget();
    }
    if (!document.hidden && !sending) look();
    else clearTimeout(timer);
  }
  document.addEventListener("visibilitychange", visible);
  look();
  return box;
}

export async function mountAccounts(box: HTMLElement, call: Call, ended: () => void): Promise<void> {
  const place = document.createElement("div");
  box.append(place);
  const reply = await call("/v1/projects", {
    credentials: "same-origin",
    cache: "no-store",
    redirect: "error",
    signal: AbortSignal.timeout(10_000),
  }).catch(() => undefined);
  if (reply?.ok !== true || !place.isConnected) return;
  const raw: unknown = await reply.json();
  for (const account of accounts(raw)) place.append(card(account, call, ended));
}
