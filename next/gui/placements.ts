import { isTruthy } from "./truth.ts";
import { decodeSettingsSnapshot, Refusal as SnapshotError } from "../crates/service/account/contract.generated.ts";
import { extensionInventory, extensionTarget } from "./extensionManagement.ts";
// The creation form of the present GUI asks its server for agents, projects and
// a placement. These answers come from the choices of the service. An agent
// here is one account of one provider.
import {accountId, pageBackend, profiles, selectProfile} from "./profiles.ts";
import { array, decodeId, record, Refusal } from "../crates/service/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";
import type { Json } from "./wire.ts";
import { accountName, machineName, placeOf } from "./names.ts";

export interface Mode {
  readonly value: string;
  readonly name: string;
  readonly default: boolean;
}
interface Named {
  readonly value: string;
  readonly name: string;
}
export interface Model extends Named {
  readonly efforts: readonly Named[];
  /** The effort of the model that a new session starts with. */
  readonly default?: string;
}
function modelList(given: unknown): { models?: readonly Model[] } {
  const list = models(given);
  return list !== undefined ? { models: list } : {};
}
function named(raw: unknown): Named[] {
  if (!array(raw)) return [];
  return raw.flatMap((o) =>
    record(o) && typeof o["value"] === "string" && typeof o["name"] === "string"
      ? [{ value: o["value"], name: o["name"] }]
      : [],
  );
}
function models(raw: unknown): readonly Model[] | undefined {
  if (!array(raw)) return undefined;
  const list = raw.flatMap((m) =>
    named([m]).map((model) => {
      const more = record(m) ? m : {};
      const start = more["default"];
      return {
        ...model,
        efforts: named(more["efforts"]),
        ...(typeof start === "string" ? { default: start } : {}),
      };
    }),
  );
  return list.length === 0 ? undefined : list;
}

export interface Choice {
  readonly models?: readonly Model[];
  readonly provider: string;
  readonly account: string;
  /** The account that a person chose, where this Machine has its own scope of it. */
  readonly of?: string;
  /** Where the files and commands are. */
  readonly machine: string;
  /** Where the program of the provider runs, if that is another Machine. */
  readonly runtime?: string;
  readonly project: string;
  /** Absent when the service does not offer a choice for this account. */
  readonly modes?: readonly Mode[];
}
interface Account {
  readonly ready: boolean;
  readonly models: unknown;
  readonly provider: string;
  readonly scope: string;
  readonly of: string;
  readonly machine: string;
  /** The Machines with the files, for an account whose own Machine holds none. */
  readonly hands?: readonly string[];
  readonly modes?: readonly Mode[];
}
interface Offer {
  readonly accounts: readonly Account[];
  readonly projects: readonly { readonly name: string; readonly machine: string }[];
}

import { NAMES as names } from "./accounts.ts";
const providers = ["codex", "antigravity", "grok", "codex-deepseek", "deepseek-harness", "claude-deepseek", "matrix-pi-openai", "matrix-pi-deepseek", "claude-code"];
export const supported = (provider: string): boolean => providers.includes(provider);
const id = (x: unknown): x is string => typeof x === "string" && !(decodeId(x) instanceof Refusal);

function modes(raw: unknown): readonly Mode[] | undefined {
  if (!array(raw)) return undefined;
  const list: Mode[] = [];
  for (const m of raw) {
    if (!record(m) || !id(m["value"]) || typeof m["name"] !== "string") return undefined;
    list.push({ value: m["value"], name: m["name"], default: m["default"] === true });
  }
  return list.some((m) => m.default) ? list : undefined;
}

/** Nothing at all when one entry is unclear: a guess could start on the wrong account. */
function offer(raw: unknown): Offer {
  const nothing = { accounts: [], projects: [] };
  if (!record(raw) || !array(raw["projects"]) || !array(raw["accounts"])) return nothing;
  const projects = new Map<string, Offer["projects"][number]>();
  for (const p of raw["projects"]) {
    if (!record(p) || !id(p["name"]) || !id(p["machine"]) || projects.has(p["name"]))
      return nothing;
    projects.set(p["name"], { name: p["name"], machine: p["machine"] });
  }
  const accounts = new Map<string, Account>();
  for (const a of raw["accounts"]) {
    if (!record(a) || !id(a["provider"]) || !id(a["machine"])) return nothing;
    const scope = a["scope"];
    if (typeof scope !== "string" || !/^[A-Za-z0-9_-]{1,48}$/.test(scope) || accounts.has(scope))
      return nothing;
    const of = a["account"] ?? scope;
    if (typeof of !== "string") return nothing;
    const offered = modes(a["access_modes"]);
    const hands = a["hands"];
    if (hands !== undefined && !(array(hands) && hands.every(id))) return nothing;
    accounts.set(scope, {
      provider: a["provider"],
      ready: ["matrix-pi-openai", "matrix-pi-deepseek", "claude-deepseek"].includes(a["provider"]) ? a["ready"] === true : a["ready"] !== false,
      models: a["models"],
      scope,
      of,
      machine: a["machine"],
      ...(hands === undefined ? {} : { hands }),
      ...(offered === undefined ? {} : { modes: offered }),
    });
  }
  return { projects: [...projects.values()], accounts: [...accounts.values()].filter((a) => a.ready) };
}

export function accountProvider(raw: unknown, scope: unknown): string | undefined {
  return offer(raw).accounts.find(a => a.scope === scope)?.provider;
}

/** Whether an account can work in the projects of a Machine: on the Machine
 *  itself, or from elsewhere where the Machine has no ready account of it. */
const serves = (accounts: readonly Account[], a: Account, machine: string): boolean =>
  a.hands === undefined
    ? a.machine === machine
    : a.hands.includes(machine) &&
      !accounts.some((b) => b.hands === undefined && b.provider === a.provider && b.machine === machine);

/** The scope in which a project can use an account, as `choices` has it. */
export function placeIn(raw: unknown, account: string, project: unknown): string {
  const { accounts, projects } = offer(raw);
  const machine = projects.find((p) => p.name === project)?.machine;
  return accounts.find((a) => a.of === account && machine !== undefined && serves(accounts, a, machine))?.scope ??
    placeOf(raw, account, machine);
}

/** Every pair of an account and a project that it can work in. */
export function choices(raw: unknown, provider: string): Choice[] {
  const { accounts, projects } = offer(raw);
  return accounts
    .filter((a) => a.provider === provider)
    .flatMap((a) => {
      const { scope, of, ready: _ready, models: given, hands, ...account } = a;
      return projects
        .filter((p) => serves(accounts, a, p.machine))
        .map((p) => ({ ...account, machine: p.machine, ...(hands === undefined ? {} : { runtime: a.machine }), account: scope, ...(of === scope ? {} : { of }), project: p.name, ...modelList(given) }));
    });
}

const PREFIX = "service:";
const REVISION = 1;
const NAMES: Readonly<Record<string, string>> = names;

/** The agent of the creation form that stands for one account. */
export const agentId = (provider: string, account: string): string =>
  PREFIX + provider + ":" + account;

/** `GET /api/agents`, in the order of the providers. */
export function agents(raw: unknown): Json[] {
  const saved = profiles(raw);
  const { accounts, projects } = offer(raw);
  const base = providers.flatMap((provider) =>
    accounts
      .filter((a) => a.provider === provider && projects.some((p) => serves(accounts, a, p.machine)))
      // One agent for the account, on whichever of its Machines it can run.
      .filter((a, i, all) => all.findIndex((b) => b.of === a.of) === i)
      .map((a) => ({
        id: agentId(provider, a.of),
        revision: REVISION,
        name: NAMES[provider] ?? provider,
        runtime: provider,
        backend: pageBackend(raw, provider),
        account_id: accountId(raw, a.of),
        account_label: a.of,
        model: null,
        effort: null,
        allow_session_override: true,
        archived: false,
        usable: true,
        ...(a.modes === undefined ? {} : { access_modes: a.modes }),
      })),
  );
  if(saved == null)return base;
  return saved.map(p=>{
    const live=base.find(a=>a.runtime===p["runtime"]&&a.account_label===p["account_id"]);
    return {...p, backend: pageBackend(raw, String(p["runtime"])), account_id:accountId(raw,String(p["account_id"])), account_label:live?.account_label??null, usable:isTruthy(live)&&!isTruthy(p["archived"]),
        ...(live?.access_modes===undefined?{}:{access_modes:live.access_modes}),
        ...(live == null?{unusable_reason:"Account unavailable"}:{})};
  });
}

/** On which Machine a project is. */
export const places = (raw: unknown): ReadonlyMap<string, string> =>
  new Map(offer(raw).projects.map((p) => [p.name, p.machine]));

/** On which Machine an account is. A session without a project runs there. */
export const homes = (raw: unknown): ReadonlyMap<string, string> =>
  new Map(
    record(raw) && array(raw["accounts"])
      ? raw["accounts"].flatMap((a) =>
          record(a) && typeof a["scope"] === "string" && id(a["machine"])
            ? [[a["scope"], a["machine"]] as const]
            : [],
        )
      : [],
  );

/** The project names double as paths: the service tells no path of a Machine. */
export function machines(raw: unknown): Json[] {
  const { projects } = offer(raw);
  const runtimes = new Set(homes(raw).values());
  const namesWithWork = new Set([...runtimes, ...projects.map(p => p.machine)]);
  const names = new Set(namesWithWork);
  const snapshot = decodeSettingsSnapshot({ machines: record(raw) && raw["settings_machines"] === true ? raw["machine_rows"] : [] });
  const rows = snapshot instanceof SnapshotError ? [] : (snapshot.machines ?? []);
  for (const row of rows) names.add(row.machine);
  return Array.from(names, (name) => {
    const row = rows.find(r => r.machine === name);
    const connected = row?.connected ?? true;
    return ({
    id: name,
    display_name: machineName(raw, name),
    platform: "linux",
    architecture: "x86_64",
    status: connected ? "online" : "offline",
    local: false,
    connected,
    schedulable: connected && runtimes.has(name),
    runtime_target: runtimes.has(name),
    extension_target: namesWithWork.has(name) || extensionTarget(raw, name),
    workspaces: projects
      .filter((p) => p.machine === name)
      .map((p) => ({ id: p.name, display_name: p.name, canonical_path: p.name })),
    components: row?.version === undefined ? [] : [{
      id: { kind:"machine_host" }, state:connected?"active":"offline", version:row.version,
      generation:"", active_leases:row.used,
    }],
    plugins: [],
    ...extensionInventory(raw, name),
    ...(record(raw) && (raw["fork"] === true || raw["hibernate"] === true)
      ? { capabilities: {
          ...(raw["fork"] === true ? { native_fork: true } : {}),
          ...(raw["hibernate"] === true ? { hibernation: true } : {}),
        } }
      : {}),
    capacity: { max_sessions: row?.maximum ?? "—", draining: false },
    active_sessions: row?.used ?? "—",
  });});
}

/** The message of the Machine list, whose revision has to grow. */
export const inventory = (raw: unknown, revision: number): Json => ({
  type: "machines",
  revision,
  machines: machines(raw),
  resync: true,
});

export interface Told {
  readonly provider: string;
  readonly options: unknown;
}
interface Option {
  readonly now: string | undefined;
  readonly values: readonly string[];
}
function option(options: unknown, wanted: (name: string) => boolean): Option | undefined {
  if (!array(options)) return undefined;
  const found = options.filter(record).find((o) => wanted(String(o["id"])));
  if (found === undefined) return undefined;
  const now = found["currentValue"];
  const rows = array(found["options"]) ? found["options"] : [];
  return {
    now: typeof now === "string" ? now : undefined,
    values: rows
      .flatMap((row) => (record(row) && array(row["options"]) ? row["options"] : [row]))
      .flatMap((row) => (record(row) && typeof row["value"] === "string" ? [row["value"]] : [])),
  };
}
const effort = (name: string): boolean => /^((reasoning_)?effort|thought_level)$/.test(name);

/** `GET /api/agents/options`: what the workers of the known sessions named. A
 *  worker names the efforts of its current model only. */
export function options(raw: unknown, told: readonly Told[]): Json {
  const { accounts } = offer(raw);
  const offered = record(raw) && raw["session_options"] === true;
  return {
    runtimes: providers
      .filter((provider) => accounts.some((a) => a.provider === provider))
      .map((provider) => {
        const rows: { model: string | null; effort: string | null }[] = [];
        for (const account of accounts) {
          if (!offered || account.provider !== provider || !array(account.models)) continue;
          for (const item of account.models) {
            if (!record(item) || typeof item["value"] !== "string") continue;
            const model = item["value"];
            rows.push({ model, effort: null });
            if (array(item["efforts"]))
              for (const e of item["efforts"])
                if (record(e) && typeof e["value"] === "string") rows.push({ model, effort: e["value"] });
          }
        }
        for (const row of offered ? told : []) {
          if (row.provider !== provider) continue;
          const model = option(row.options, (name) => name === "model");
          for (const name of model?.values ?? []) rows.push({ model: name, effort: null });
          if (model?.now !== undefined && model.values.includes(model.now))
            for (const value of option(row.options, effort)?.values ?? [])
              rows.push({ model: model.now, effort: value });
        }
        const available=profiles(raw) != null?accounts.filter(a=>a.provider===provider&&a.scope===a.of).map(a=>({id:accountId(raw,a.scope),label:accountName(raw, a.scope)})):[];
        return { id: provider, backends: [{ id: pageBackend(raw, provider), accounts: available, choices: rows }] };
      }),
  };
}

function text(body: string): Json {
  const raw = strictJson(body, 8_388_608, 64);
  if (!record(raw)) throw new Error("Invalid request.");
  return raw;
}
function chosen(agent: unknown): { provider: string; account: string } | undefined {
  if (typeof agent !== "string" || !agent.startsWith(PREFIX)) return undefined;
  const [provider = "", account = ""] = agent.slice(PREFIX.length).split(":");
  return { provider, account };
}

/** `POST /api/agents/placement` */
export function placement(raw: unknown, body: string): Json {
  const asked = text(body);
  const selected=profiles(raw) != null?selectProfile(agents(raw),asked):asked;
  const agent = isTruthy(selected) ? chosen(selected["agent_id"]) : undefined;
  const found =
    agent !== undefined &&
    selected?.["agent_revision"] === REVISION &&
    choices(raw, agent.provider).find(
      (c) =>
        (c.of ?? c.account) === agent.account &&
        c.project === asked["cwd"] &&
        c.machine === asked["machine_id"],
    );
  return found === false || found === undefined
    ? { ready: false, reason: "This Agent runs on another Machine" }
    : {
        ready: true,
        agent_id: asked["agent_id"],
        agent_revision: asked["agent_revision"],
        machine_id: found.machine,
        runtime_machine_id: found.runtime ?? found.machine,
        cwd: found.project,
      };
}

/** The form's request in the words of the service. Another one stays as it is. */
export function wanted(body: Json): Json {
  const agent = chosen(body["agent_id"]);
  if (agent === undefined || body["agent_revision"] !== REVISION) return body;
  const changed = record(body["overrides"]) ? body["overrides"] : {};
  const { mode, initial_prompt, context_sources, folder_id } = body;
  return {
    provider: agent.provider,
    provider_account_id: agent.account,
    project: body["cwd"],
    machine_id: body["machine_id"],
    ...Object.fromEntries(
      Object.entries({
        mode,
        initial_prompt,
        context_sources,
        folder_id,
        model: changed["model"],
        effort: changed["effort"],
      }).filter(([, value]) => value !== undefined),
    ),
  };
}

/** Preview only settings supported on the target, without consulting a
 * different account's live worker or inventing a provider default. */
export function duplicateOptions(
  raw: unknown,
  body: unknown,
  source: { readonly provider: string; readonly project?: string; readonly options?: unknown },
): Json | undefined {
  if (!record(raw) || raw["fork_target"] !== true || !record(body)) return undefined;
  const { provider, provider_account_id, cwd, machine_id, runtime_machine_id, preset, inherit_settings } = body;
  if (typeof provider !== "string" || !supported(provider) || preset != null ||
      (inherit_settings !== undefined && typeof inherit_settings !== "boolean")) return undefined;
  // A copy cannot yet run away from its files.
  const found = choices(raw, provider).find(c => c.runtime === undefined &&
    accountId(raw,c.of ?? c.account) === provider_account_id &&
    c.project === (cwd ?? source.project) && (machine_id == null || machine_id === c.machine) &&
    (runtime_machine_id == null || runtime_machine_id === c.machine));
  if (found == null) return undefined;
  if (found.models == null || raw["session_options"] !== true) return { options: [] };
  const inherit = source.provider === provider && inherit_settings !== false ? source.options : [];
  const current = option(inherit, id => id === "model")?.now;
  const model = found.models.find(m => m.value === current);
  const options: Json[] = [{ id: "model", name: "Model", type: "select",
    currentValue: model?.value ?? "", options: found.models.map(({ value, name }) => ({ value, name })) }];
  if (isTruthy(model?.efforts.length)) {
    const prior = option(inherit, effort)?.now;
    const selected = model.efforts.find(e => e.value === prior) ?? model.efforts.find(e => e.value === model.default);
    options.push({ id: "effort", name: "Effort", type: "select",
      currentValue: selected?.value ?? "", options: model.efforts });
  }
  return { options };
}
