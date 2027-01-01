// What a person decides about an account and its browser, in the requests of
// the page. What this service has no notion of is refused with its reason, and
// nothing is sent for it.
import { array, record } from "../crates/service/contract.generated.ts";
import { accountName } from "./names.ts";
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

const USE = "/v1/settings/agent-use";
const LONGEST_MS = 20_000;
export const CHANGED = "cowboy:preferences-changed";

export const NO_REMOVAL =
  "An account cannot be removed in the new Matrix. Sign out ends its sign-in on every Machine.";
const CLOSED = "Agents cannot use this provider in the new Matrix. Only a person starts its sessions.";
const SET_UP = "Accounts are set up with the service in the new Matrix. This change was not made.";
const NO_SHARES = "The new Matrix has no shared browsers. Each account keeps its own.";
const NO_RESET = "Resets cannot be used in the new Matrix. Nothing was sent to the provider.";
const NO_GENERAL = "The new Matrix has only the browsers of accounts.";

const offers = (raw: unknown, name: string): boolean => record(raw) && raw[name] === true;
const fresh = (data: unknown, status = 200) =>
  Response.json(data, { status, headers: { "cache-control": "no-store" } });

export interface AgentUse { readonly use: "allow" | "deny"; readonly closed: boolean }
interface Choices { readonly revision: number; readonly accounts: ReadonlyMap<string, AgentUse> }

function decode(data: unknown): Choices | undefined {
  if (!record(data) || !record(data["accounts"])) return undefined;
  const revision = data["revision"];
  if (typeof revision !== "number" || !Number.isSafeInteger(revision) || revision < 0) return undefined;
  const accounts = new Map<string, AgentUse>();
  for (const [scope, row] of Object.entries(data["accounts"])) {
    if (!record(row) || (row["use"] !== "allow" && row["use"] !== "deny")) return undefined;
    accounts.set(scope, { use: row["use"], closed: row["closed"] === true });
  }
  return { revision, accounts };
}

/** Undefined where the service does not offer the choice or cannot be read. */
export async function agentUse(raw: unknown, call: Call): Promise<Choices | undefined> {
  if (!offers(raw, "settings_agent_use")) return undefined;
  try {
    const reply = await call(USE, { cache: "no-store", redirect: "error", signal: AbortSignal.timeout(LONGEST_MS) });
    return reply.ok ? decode(await reply.json()) : undefined;
  } catch {
    return undefined;
  }
}

// The revision that the page shows, for each signed-in dataset. The registry
// of the page keeps its own number, which a release without this choice shares.
const shown = new WeakMap<Json, number>();

/** Adds the switch to each account of the inventory. */
export async function withAgentUse(raw: unknown, reply: Response, dataset: Json, call: Call): Promise<Response> {
  if (!reply.ok) return reply;
  const choices = await agentUse(raw, call);
  if (choices === undefined) return reply;
  const data: unknown = await reply.json();
  if (!record(data)) throw new Error("Invalid inventory");
  shown.set(dataset, choices.revision);
  return fresh({ ...data, agent_initiated_use:
    Object.fromEntries([...choices.accounts].map(([scope, row]) => ["bound-" + scope, row.use])) });
}

/** Marks each agent of an account that is closed to agents, for its owner. */
export function markInitiated(list: readonly Json[], choices: Choices | undefined): readonly Json[] {
  if (choices === undefined) return list;
  return list.map(agent => ({ ...agent, agent_initiated:
    choices.accounts.get(String(agent["account_id"]).replace(/^bound-/, ""))?.use !== "deny" }));
}

export interface Ask {
  readonly req: Request;
  readonly path: string;
  readonly raw: unknown;
  readonly dataset: Json;
  readonly call: Call;
  readonly tell: (text: string) => void;
}

const REVOKE = /^\/api\/provider-accounts\/bound-[\w-]{1,48}\/revocation(?:\/reconcile)?$/;
const RESET = /^\/api\/(?:usage\/[\w-]+|provider-accounts\/bound-[\w-]{1,48}\/usage)\/reset$/;
const GENERAL = /^\/api\/browsers(?:\/|$)/;
const INDEX = "/api/browser-index";

export const rightsPath = (path: string): boolean => path === "/api/provider-accounts" ||
  path === INDEX || REVOKE.test(path) || RESET.test(path) || GENERAL.test(path);

export async function accountRights(ask: Ask): Promise<Response | undefined> {
  const { req, path } = ask;
  const refuse = (status: number, code: string, reason: string): Response => {
    ask.tell(reason);
    return fresh({ error: { code, message: reason } }, status);
  };
  if (path === "/api/provider-accounts") return req.method === "PUT" ? change(ask, refuse) : undefined;
  if (REVOKE.test(path)) return refuse(409, "account_removal_unavailable", NO_REMOVAL);
  // This code alone tells the page that nothing was spent.
  if (RESET.test(path)) return req.method === "POST" ? refuse(409, "reset_failed", NO_RESET) : undefined;
  if (path === INDEX) return req.method === "GET" ? index(ask) : undefined;
  if (path !== "/api/browsers" || req.method !== "GET") return refuse(409, "standalone_browser_disabled", NO_GENERAL);
  return offers(ask.raw, "machine_browser_index")
    ? fresh({ gate: "not_enabled", limit: 0, default_machine: null, capable_machines: [], browsers: [] })
    : undefined;
}

type Refuse = (status: number, code: string, reason: string) => Response;

async function change(ask: Ask, refuse: Refuse): Promise<Response> {
  const { dataset, call } = ask;
  const input: unknown = await ask.req.json().catch(() => undefined);
  const wish = record(input) ? input["change"] : undefined;
  if (!record(input) || !record(wish) || typeof input["operation"] !== "string")
    return fresh({ error: { code: "invalid_argument" } }, 422);
  if (input["dataset"] !== dataset["dataset_id"]) return fresh({ error: { code: "dataset_changed" } }, 409);
  const type = wish["type"];
  if (type !== "set_agent_initiated_use")
    return typeof type === "string" && type.includes("browser_share")
      ? refuse(422, "invalid_browser_share", NO_SHARES)
      : refuse(422, "account_unavailable", SET_UP);
  const id = wish["id"];
  if (!offers(ask.raw, "settings_agent_use") || typeof id !== "string" || !id.startsWith("bound-"))
    return refuse(422, "account_unavailable", SET_UP);
  const reply = await call(USE, {
    method: "PUT", cache: "no-store", redirect: "error", signal: AbortSignal.timeout(LONGEST_MS),
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ operation: input["operation"], expected_revision: shown.get(dataset) ?? 0,
      account: id.slice("bound-".length), value: wish["value"] }),
  });
  const data: unknown = await reply.json().catch(() => undefined);
  if (!reply.ok) {
    const code = record(data) && record(data["error"]) ? data["error"]["code"] : undefined;
    if (code === "account_unavailable") ask.tell(CLOSED);
    return fresh({ error: { code: typeof code === "string" ? code : "unavailable" } }, reply.status);
  }
  const choices = decode(data);
  if (choices === undefined) throw new Error("Invalid choice");
  shown.set(dataset, choices.revision);
  globalThis.dispatchEvent?.(new CustomEvent(CHANGED, { detail: { provider_accounts: choices.revision } }));
  return fresh({ status: "committed" });
}

/** The browsers of the accounts, as the service last heard of them. */
async function index(ask: Ask): Promise<Response | undefined> {
  const { raw } = ask;
  if (!offers(raw, "machine_browser_index")) return undefined;
  const reply = await ask.call("/v1/machine-browser/index", { cache: "no-store", redirect: "error",
    signal: AbortSignal.any([ask.req.signal, AbortSignal.timeout(LONGEST_MS)]) });
  if (!reply.ok) return reply;
  const data: unknown = await reply.json();
  if (!record(data) || !array(data["browsers"])) throw new Error("Invalid browsers");
  const providers = new Map((record(raw) && array(raw["accounts"]) ? raw["accounts"] : [])
    .flatMap(a => record(a) ? [["bound-" + String(a["scope"]), a["provider"]] as const] : []));
  return fresh({ browsers: data["browsers"].flatMap((row) => {
    if (!record(row) || typeof row["account"] !== "string") throw new Error("Invalid browsers");
    const account = row["account"];
    const label = accountName(raw, account.slice("bound-".length));
    return [{
      origin: "account", id: row["id"], label, machines: row["machines"], state: row["state"],
      pinned: false, pinned_machine: null, deleting: false,
      accounts: [{ id: account, label, provider: providers.get(account) ?? "", browser_enabled: true }],
    }];
  }) });
}
