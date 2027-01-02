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
import signIn from "../crates/service/account/sign-in.json";
import { array, record } from "../crates/service/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";
import type { Call } from "./service.ts";

export interface Account {
  readonly scope: string;
  readonly provider: "matrix-pi-openai" | "matrix-pi-deepseek" | "grok" | "codex-deepseek" | "deepseek-harness" | "claude-deepseek" | "codex" | "antigravity" | "claude-code";
  readonly machine: string;
}
export type Outcome =
  | { readonly tag: "view"; readonly view: T_AccountView }
  | { readonly tag: "refused" | "signed_out" | "unknown" };

export const NAMES = {
  "claude-code": "Claude",
  grok: "Grok Build",
  "matrix-pi-openai": "Matrix Pi · OpenAI",
  "matrix-pi-deepseek": "Matrix Pi · DeepSeek",
  "codex-deepseek": "Codex · DeepSeek",
  "deepseek-harness": "DeepSeek Harness",
  "claude-deepseek": "Claude Code · DeepSeek",
  codex: "Codex",
  antigravity: "Antigravity",
} as const;
const NO_REPEAT = "Nothing is sent again by itself.";

export function accounts(raw: unknown): Account[] {
  if (!record(raw) || !array(raw["accounts"])) return [];
  return raw["accounts"].flatMap((a): Account[] => {
    if (!record(a)) return [];
    const { scope, provider, machine, account } = a;
    // A further Machine of an account has no sign-in of its own.
    if (account !== undefined && account !== scope) return [];
    return typeof scope === "string" &&
      /^[A-Za-z0-9_-]{1,48}$/.test(scope) &&
      (provider === "grok" || provider === "matrix-pi-openai" || provider === "matrix-pi-deepseek" ||
        provider === "codex-deepseek" ||
        provider === "deepseek-harness" || provider === "claude-deepseek" ||
        provider === "codex" ||
        provider === "antigravity" || provider === "claude-code") &&
      typeof machine === "string"
      ? [{ scope, provider, machine }]
      : [];
  });
}

/** The accounts that a person opens with a key instead of a sign-in. */
export const paidKey = (provider: string): boolean =>
  ["matrix-pi-openai", "matrix-pi-deepseek", "codex-deepseek", "deepseek-harness", "claude-deepseek"].includes(provider);

/** One request, one answer. A lost answer is unknown and stays so. */
export async function operate(call: Call, scope: string, raw: unknown, named: Readonly<Record<string, string>> = {}): Promise<Outcome> {
  const command = decodeAccountCommand(raw);
  if (command instanceof Refusal) return { tag: "refused" };
  try {
    const reply = await call("/v1/account/" + scope, {
      method: "POST",
      headers: { "content-type": "application/json", ...named },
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
  grok: /^https:\/\/accounts\.x\.ai\/oauth2\/device$/,
  "matrix-pi-openai": /^https:\/\/platform\.openai\.com\/api-keys$/,
  "matrix-pi-deepseek": /^https:\/\/platform\.deepseek\.com\/api_keys$/,
  "codex-deepseek": /^https:\/\/platform\.deepseek\.com\/api_keys$/,
  "deepseek-harness": /^https:\/\/platform\.deepseek\.com\/api_keys$/,
  "claude-deepseek": /^https:\/\/platform\.deepseek\.com\/api_keys$/,
  codex: /^https:\/\/auth\.openai\.com\/(codex\/)?device$/,
} as const;
/** A page with a query, from the list that the service reads too. */
const official = (provider: keyof typeof signIn, url: string): boolean => {
  const end = url.indexOf("?");
  return end > 0 && signIn[provider].includes(url.slice(0, end)) && /^\?[!-~]+$/.test(url.slice(end));
};

export function challenge(
  provider: Account["provider"],
  login: T_LoginView | undefined,
  now: number,
  own = false,
): Challenge | undefined {
  const url = login?.verification_url;
  if (
    !signsIn(provider, own) ||
    login?.state !== "sent" ||
    url === undefined ||
    !(provider === "claude-code" || provider === "antigravity"
      ? official(provider, url)
      : ADDRESS[provider].test(url)) ||
    /[#\\]/.test(url) ||
    login.expires_at_ms <= now ||
    (provider !== "codex" && provider !== "grok") !== (login.input_required === true) ||
    (provider === "codex" || provider === "grok") !== (login.user_code !== undefined)
  )
    return undefined;
  return {
    url,
    until: login.expires_at_ms,
    ...(login.user_code === undefined ? {} : { code: login.user_code }),
  };
}

/** Moved subscriptions can only use the receipt of their handover. */
export const signsIn = (provider: Account["provider"], own = false): boolean =>
  provider !== "claude-code" || own;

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

const ELSEWHERE =
  " Stop using this account everywhere else too, then look at it with the provider.";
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
