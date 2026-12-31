import { isTruthy } from "./truth.ts";
import {
  decodeHandoffView,
  record,
  Refusal,
  type T_Request,
} from "../crates/service/contract.generated.ts";

// A browser cookie on a background POST looks just like a fresh press to the
// service. Only prompt has continuing permission independent of the provider.
type Rule = "read" | "message" | "session" | "create" | "fork";
export const commands: Record<T_Request["tag"], Rule> = {
  drafts: "read",
  info: "read",
  reply: "read",
  lookup: "read",
  list: "read",
  history: "read",
  reasons: "read",
  prompt: "message",
  create: "create",
  fork: "fork",
  clear_conversation: "session",
  save_draft: "session",
  drop_draft: "session",
  send_now: "session",
  clear: "session",
  pause: "session",
  mute: "session",
  hibernate: "session",
  trash: "session",
  restore: "session",
  restore_shown: "session",
  rename: "session",
  set_option: "session",
  steer: "session",
  end_anyway: "session",
  end_worker: "session",
  dismiss: "session",
  reevaluate: "session",
  resume: "session",
  withdraw: "session",
  replace: "session",
  reorder: "session",
  stop: "session",
  approve: "session",
};

type Body = Record<string, unknown>;
const known = (value: unknown) => value === "codex" || value === "antigravity";

// Only provider names are needed after a reload. Never use the active tab's
// selection as evidence about a command's session or destination.
export interface Providers {
  source?: string | undefined;
  account?: string | undefined;
  staged?: string | undefined;
}

export class Resends {
  session?: (id: string) => string | undefined;
  account?: (scope: string) => string | undefined;
  readonly #staged = new Map<string, { revision: number; provider?: string; account?: string }>();

  async observe(q: Body, reply: Response): Promise<void> {
    if (typeof q["session"] !== "string" || !reply.ok) return;
    const view = decodeHandoffView(await reply.clone().json());
    if (!(view instanceof Refusal)) {
      const { revision, target } = view;
      this.#staged.set(
        q["session"],
        (target?.provider != null && target?.provider !== "") && (target.account != null && target.account !== "")
          ? { revision, provider: target.provider, account: target.account }
          : { revision },
      );
    }
  }

  capture(path: string, q: Body, headers: Headers): Providers {
    const id = q["tag"] === "fork" ? q["source"] : q["session"];
    const source = typeof id === "string" ? this.session?.(id) : undefined;
    if (path === "/v1/handoff") {
      const staged = this.#staged.get(String(id));
      if ((staged?.account == null || staged?.account === "") || staged.revision !== q["revision"]) return {};
      return { source, staged: staged.provider, account: this.account?.(staged.account) };
    }
    const target = path === "/v1/reviews" ? q["request"] : q["target"];
    const scopes = [
      path.match(/^\/accounts\/([\w-]+)\//u)?.[1],
      headers.get("x-matrix-account"),
      record(target) ? target["account"] : undefined,
    ].filter((scope) => scope != null);
    if (scopes.length === 0) return { source };
    const scope = scopes[0];
    if (typeof scope !== "string" || scope === "" || scopes.some((s) => s !== scope))
      return { account: undefined };
    const account = this.account?.(scope);
    return known(account) ? { source, account } : { account: undefined };
  }
}

// An unverified account must not look like an omitted account.
function commandTag(tag:unknown):tag is T_Request["tag"] {return typeof tag==="string" && Object.hasOwn(commands,tag);}
export function mayRepeat(path: string, q: Body, p: Providers = {}): boolean {
  const target = (t: unknown) => record(t) && known(t["provider"]) && p.account === t["provider"];
  if (path === "/v1/handoff")
    return q["action"] === "send" && known(p.source) && known(p.staged) && p.staged === p.account;
  if (path === "/v1/reviews") {
    const request = q["request"];
    return (
      known(p.source) &&
      record(request) &&
      (request["account"] === undefined ? known(request["provider"]) : target(request))
    );
  }
  const tag = q["tag"];
  if (tag === "close") return true;
  if (!commandTag(tag)) return false;
  switch (commands[tag]) {
    case "message":
      return true;
    case "session":
      return known(p.source);
    case "create":
      return (
        known(q["provider"]) &&
        ((path === "/v1/commands" && !Object.hasOwn(p, "account")) || p.account === q["provider"])
      );
    case "fork": {
      const t = q["target"];
      const native =
        t === undefined ||
        (record(t) && !isTruthy(t["linked"]) && !isTruthy(t["provider"]) && !isTruthy(t["account"]) && !isTruthy(t["agent"]));
      return known(p.source) && (native || target(t));
    }
    case "read":
      return false;
  }
}
