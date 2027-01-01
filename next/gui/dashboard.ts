import { nonEmpty, isTruthy } from "./truth.ts";
// Project only the signed-in person's named accounts. The old quota reader
// also asks about default accounts. This service has no default credential.
import { cacheMetrics, identityUsage, supply } from "./observed.ts";
import { record } from "../crates/service/contract.generated.ts";
import {
  decodeSettingsSnapshot,
  Refusal,
  type T_SettingsSnapshot,
  type T_ProviderRow,
  type T_TurnReading,
} from "../crates/service/account/contract.generated.ts";
import { accountActionForPerson } from "./settings.ts";
import { limits, refreshWindows, emptyUsage, unread } from "./quota.ts";
import { agentUse, resets } from "./accountRights.ts";
import { accounts } from "./accounts.ts";
import { accountName, machineName } from "./names.ts";
import { homes } from "./placements.ts";
import { NO_SERVICE_ACCOUNT } from "./providerMarks.ts";
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

export async function snapshot<K extends keyof T_SettingsSnapshot>(
  key: K,
  call: Call,
  signal: AbortSignal,
  observed?: string,
  windows = false,
): Promise<NonNullable<T_SettingsSnapshot[K]>> {
  const response = await call("/v1/settings/" + key, {
    cache: "no-store",
    redirect: "error",
    ...(key === "usage" ? { headers: {
      "matrix-coverage": "since",
      ...(windows ? { "matrix-reads": "windows", "matrix-quota": "limits", "matrix-refresh": "state" } : (observed != null && observed !== "") ? { "matrix-reads": "observed:" + observed } : {}),
    } } : {}),
    signal,
  });
  if (!response.ok) throw new Error("Unavailable");
  const data = decodeSettingsSnapshot(await response.json());
  if (data instanceof Refusal || data[key] === undefined) throw new Error("Missing reading");
  return data[key];
}

const id = (name: string) => "bound-" + name;
const withResets = (usage: Record<string, unknown> | undefined, credits: unknown) =>
  usage === undefined || credits === undefined ? usage
    : { ...usage, rate_limits: { ...(record(usage["rate_limits"]) ? usage["rate_limits"] : {}), rateLimitResetCredits: credits } };
const answer = (data: unknown) => Response.json(data, { headers: { "cache-control": "no-store" } });
// The page marks an old reading only on an account with an identity. There is
// one per account here, and nothing to link.
const VENDORS: Readonly<Record<string, string>> = { codex: "openai", antigravity: "google" };
const identityGroup = (account: string, provider: string, handle: string) =>
  VENDORS[provider] === undefined ? {} : { group: {
    linkable: false, identity_id: account, primary_identity_id: null, revision: 1,
    vendor: VENDORS[provider], handle, entitlement_id: account, kind: "subscription", quota_pool_ids: [],
  } };
const refusal = () => Response.json({ error: { code: "unavailable" } }, { status: 409 });
export function hold(row: T_ProviderRow): string | undefined {
  return row.uncertain
    ? "Outcome unconfirmed"
    : row.pending
      ? "Sign-in pending"
      : row.holds.length > 0
        ? "On hold · " + row.holds.join(" · ")
        : undefined;
}
export function reading(t: T_TurnReading): string {
  const count =
    t.context_size === undefined
      ? t.total + " tokens"
      : t.total + " of " + t.context_size + " context tokens";
  return [
    count,
    ...(["input", "output", "cached", "reasoning"] as const).flatMap((k) =>
      t[k] === undefined ? [] : [t[k] + " " + k],
    ),
    "Read " + new Date(t.read_ms).toISOString(),
  ].join(" · ");
}
// A renewed hold has a different number even when its reason is unchanged.
// A single old Clear action cannot choose among several independent holds.
function clearable(row: T_ProviderRow) {
  const item = row.release?.[0];
  if (
    row.uncertain ||
    row.pending ||
    row.holds.length !== 1 ||
    row.release?.length !== 1 ||
    item?.releasable !== true ||
    !Number.isSafeInteger(Number(item.id)) ||
    String(Number(item.id)) !== item.id
  )
    return undefined;
  return item;
}

// Keep the visible hold within its signed-in dataset and consume the offer
// before sending. A lost reply never causes another release on its own.
const presented = new WeakMap<Json, Map<string, string>>();
function identity(row: T_ProviderRow): string {
  return JSON.stringify([row.provider, row.generation, clearable(row)]);
}

// The Machines that did not confirm yet, a removed or unreachable one too.
const signedOut = (raw: unknown, waiting: readonly string[], signedIn: boolean) => ({
  operation_id: "sign-out",
  revision: 0,
  requested_at_ms: 0, // not in the account snapshot
  // Signed in: only a Machine without a place is to lose its copy.
  state: signedIn ? "removing" : waiting.length > 0 ? "pending" : "signed_out",
  targets: waiting.map((machine) => ({ machine_id: machineName(raw, machine), state: "pending" })),
});

const paidKey = (provider: string) =>
  ["matrix-pi-openai", "codex-deepseek", "deepseek-harness", "claude-deepseek"].includes(provider);

function registry(raw: unknown, dataset: Json, rows: readonly T_ProviderRow[]) {
  presented.set(dataset, new Map(rows.filter(row => clearable(row) != null).map((row) => [row.label, identity(row)])));
  const defaults = Object.fromEntries(
    rows.filter((r) => r.primary).map((r) => [r.provider, id(r.label)]),
  );
  // These Machine receipts belong to the local operator. Expose only status.
  // The display catalog has no secret_input method, so the field stays disabled.
  const keys = rows.filter(r => paidKey(r.provider));
  return answer({
    dataset,
    session_admission: "enabled",
    ...(keys.length > 0 ? {
      portable_providers: [...new Set(keys.map(r => r.provider))],
      portable_credentials: keys.flatMap(r => {
        if ((r.generation === 0 || Number.isNaN(r.generation)) && !r.pending && !r.uncertain) return [];
        const current = r.generation > 0 && r.signed_in && !r.pending && !r.uncertain;
        return [{
          account_id: id(r.label), provider_id: r.provider,
          authentication_state: current ? "ready" : "unknown",
          distribution_state: current ? "current" : "unknown",
          auth_generation: r.generation,
          updated_at_ms: 0, // no timestamp in the account snapshot
        }];
      }),
    } : {}),
    // Only then does each session name its account.
    ...(record(raw) && raw["session_login"] === true
      ? { retired_default_providers: NO_SERVICE_ACCOUNT }
      : {}),
    registry: {
      revision: 0,
      defaults,
      accounts: rows.map((r) => ({
        id: id(r.label),
        label: accountName(raw, r.label),
        provider_id: r.provider,
        enabled: true,
        ...identityGroup(id(r.label), r.provider, accountName(raw, r.label)),
      })),
    },
    account_controls: {
      loaded: true,
      accounts: rows.map((r) => ({
        account_id: id(r.label),
        provider_id: r.provider,
        admitted: !r.holds.some((reason) => reason === "Account not admitted"),
        requires_admission: false,
        supports_logout: r.can_logout,
        ...(r.sign_out === undefined ? {} : { shared_sign_in: true }),
        ...(r.sign_out?.waiting === undefined ? {} : { logout: signedOut(raw, r.sign_out.waiting, r.signed_in) }),
        state: isTruthy(hold(r)) ? "needs_attention" : "ok",
        reason: hold(r),
        revision: Number(clearable(r)?.id ?? 0),
        fences: [],
        stop_confirmed: false,
        uncertain_effects: [],
      })),
    },
  });
}
export function dashboardPath(path: string): boolean {
  return (
    [
      "/api/metrics",
      "/api/provider-accounts",
      "/api/provider-accounts/usage",
      "/api/usage",
      "/api/supply/overview",
      "/api/usage/executors",
      "/api/preferences/about",
      "/api/preferences/context_rollover",
      "/api/preferences",
    ].includes(path) || /^\/api\/provider-accounts\/bound-[\w-]+\/(usage|controls|cache-metrics|identity-usage)$/.test(path)
  );
}
export async function dashboard(
  req: Request,
  path: string,
  raw: unknown,
  dataset: Json,
  call: Call,
): Promise<Response | undefined> {
  if (!record(raw) || !dashboardPath(path)) return undefined;
  if (path === "/api/metrics") {
    if (req.method !== "GET" || raw["settings_about"] !== true) return undefined;
    const response = await call("/v1/settings/metrics", {
      cache: "no-store",
      signal: req.signal,
      redirect: "error",
    });
    if (!response.ok) throw Error("Unavailable");
    const data: unknown = await response.json();
    if (!record(data)) throw Error("Invalid metrics");
    // This service has no telemetry batch exporter or backlog.
    const result: Record<string, number> = {
      observability_pending: 0,
      observability_accepted_batches: 0,
      observability_dropped_batches: 0,
      observability_failed_log_batches: 0,
      observability_failed_metric_batches: 0,
    };
    for (const key of [
      "db_bytes",
      "events_rows",
      "sessions_live",
      "sessions_deleted",
      "daemon_rss_bytes",
    ]) {
      const n = data[key];
      if (typeof n !== "number" || !Number.isSafeInteger(n) || n < 0) throw Error("Invalid metric");
      result[key] = n;
    }
    return answer(result);
  }
  if (path === "/api/preferences/context_rollover") {
    if (req.method !== "GET" || raw["settings_agents"] !== true) return undefined;
    // No renewal engine or eligible providers. Keep the old editor's default
    // token threshold inert and never acknowledge an edit as saved.
    return answer({
      dataset,
      preferences: {
        scope: "context_rollover",
        revision: 0,
        values: { enabled: false, min_context_tokens: 80_000, idle_minutes: {} },
      },
      providers: [],
    });
  }
  const layout = "/v1/settings/layout";
  if (path === "/api/preferences") {
    if (req.method !== "PUT") return undefined;
    const input: unknown = await req
      .clone()
      .json()
      .catch(() => undefined);
    if (!record(input)) return undefined;
    if (input["scope"] === "context_rollover" && raw["settings_agents"] === true) {
      const code =
        req.headers.get("x-cowboy-dataset") === dataset["dataset_id"]
          ? "This service does not renew prompt caches"
          : "dataset_changed";
      return Response.json({ error: { code } }, { status: 409 });
    }
    if (
      input["scope"] !== "about" ||
      raw["settings_layout"] !== true ||
      raw["settings_about"] !== true
    )
      return undefined;
    if (req.headers.get("x-cowboy-dataset") !== dataset["dataset_id"]) return refusal();
    const { scope: _, ...edit } = input;
    return call(layout, {
      method: "PUT",
      signal: req.signal,
      redirect: "error",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(edit),
    });
  }
  return providerDashboard(req,path,raw,dataset,call,layout);
}

async function providerDashboard(req:Request,path:string,raw:Json,dataset:Json,call:Call,layout:string):Promise<Response|undefined>{
  const placed = accounts(raw);
  const quota = raw["settings_quota"] === true;
  const google = quota && raw["settings_limits"] === true;
  const providers = async () => {
    const rows =
      raw["settings_providers"] === true ? await snapshot("providers", call, req.signal) : [];
    if (new Set(rows.map((r) => r.label)).size !== rows.length)
      throw new Error("Ambiguous account");
    return rows.filter((r) => r.provider === "codex" || r.provider === "antigravity" ||
      (["grok", "claude-code", "codex-deepseek", "deepseek-harness", "claude-deepseek", "matrix-pi-openai"].includes(r.provider) &&
        placed.some(a => a.scope === r.label && a.provider === r.provider)));
  };
  if (req.method === "POST" && path.endsWith("/controls")) {
    const body: unknown = await req.json();
    const out = record(body) && body["action"] === "logout" && body["confirm"] === true;
    if (!record(body) || (!out && (body["action"] !== "clear" || Object.keys(body).length !== 2)))
      return refusal();
    const row = (await providers()).find(
      (r) => path === "/api/provider-accounts/" + id(r.label) + "/controls",
    );
    if (out) {
      if (row?.can_logout !== true || req.signal.aborted) return refusal();
      await accountActionForPerson(row, { tag: "logout", operation: crypto.randomUUID(), generation: row.generation }, call);
      return new Response(null, { status: 204 });
    }
    const item = isTruthy(row) ? clearable(row) : undefined;
    if (row == null || item == null || body["expected_revision"] !== Number(item.id) || req.signal.aborted)
      return refusal();
    const visible = presented.get(dataset);
    if (visible?.get(row.label) !== identity(row)) return refusal();
    visible.delete(row.label);
    await accountActionForPerson(row, { tag: "release", id: item.id, reason: item.reason });
    return new Response(null, { status: 204 });
  }
  if (req.method === "GET" && path === "/api/preferences/about" && raw["settings_about"] === true) {
    return about(req,raw,dataset,call,layout,placed,google);
  }
  if (req.method === "GET" && path === "/api/provider-accounts") {
    if (raw["settings_providers"] !== true) return undefined;
    return registry(raw, dataset, await providers());
  }
  if (
    req.method === "GET" &&
    path === "/api/provider-accounts/usage" &&
    (raw["settings_usage"] === true || raw["settings_providers"] === true)
  ) {
    const rows = await providers();
    const usage = raw["settings_usage"] === true ? await snapshot("usage", call, req.signal, undefined, quota) : [];
    const labels = new Set([...rows.map((r) => r.label), ...usage.map((r) => r.label)]);
    const spare = await resets(raw, call, req.signal);
    return answer({
      accounts: [...labels].map((label) => {
        const row = rows.find((r) => r.label === label);
        const provider = row?.provider ?? "codex";
        const read = usage.find((r) => r.label === label);
        const report = provider === "codex" ? read : undefined;
        const failed = isTruthy(row?.holds.length) ? undefined : unread(read?.refresh);
        const t = report?.turn;
        const since = report?.since_ms;
        const coverage = since !== undefined && Number.isFinite(new Date(since).getTime())
          ? "Counting since " + new Date(since).toISOString() + " · Today uses UTC · No earlier history"
          : "Only turns recorded since accounting began for this sign-in · Today uses UTC";
        const machine = placed.find((a) => a.scope === label && a.provider === provider)?.machine;
        const left = spare.get(label);
        const figures = quota && provider === "codex" ? limits(report?.quota, provider, report?.refresh) : undefined;
        return {
          account_id: id(label),
          provider_id: provider,
          machine_id: machine,
          refreshing: read?.refresh?.busy === true,
          ...(read?.refresh != null && row?.signed_in === true && !isTruthy(hold(row)) &&
            ((quota && provider === "codex") || (google && provider === "antigravity"))
            ? { next_refresh_at_ms: read.refresh.next_ms } : {}),
          ...(quota && provider === "codex" ? { available: true, usage: withResets(figures, left?.credits) } : {}),
          ...(left === undefined ? {} : left.why === undefined
            ? { resets_supported: true, reset_scheduling: false }
            : { resets_supported: false, reset_unavailable_message: left.why }),
          ...(google && provider === "antigravity" ? { available: true, usage: limits(read?.quota, provider, read?.refresh) } : {}),
          signed_in: row != null && !row.uncertain && !row.pending ? row.signed_in : undefined,
          reason: row?.pending === true
            ? "native_login_pending"
            : row != null && !row.signed_in && !row.uncertain
              ? "native_login_required"
              : failed?.reason,
          message: nonEmpty([
            isTruthy(row) ? hold(row) : undefined, failed?.message, isTruthy(t) ? reading(t) : undefined, isTruthy(report) ? coverage : undefined,
            paidKey(provider) && "Set a spending limit with your provider before using this key.",
          ].filter(Boolean).join(" · ")),
        };
      }),
    });
  }
  if (path === "/api/supply/overview" && req.method === "GET" && raw["settings_providers"] === true) {
    const filter = new URL(req.url).searchParams.get("provider_id");
    const choices = await agentUse(raw, call);
    return answer(supply((await providers()).filter(r => (r.provider === "codex" || r.provider === "antigravity") && ((filter == null || filter === "") || r.provider === filter)), (scope) => accountName(raw, scope), (scope) => choices?.accounts.get(scope)?.use === "allow"));
  }
  if (raw["settings_usage"] !== true) return undefined;
  const match = /^\/api\/provider-accounts\/bound-([\w-]{1,48})\/(cache-metrics|identity-usage)$/.exec(path);
  if (req.method === "GET" && (match?.[1] != null && match?.[1] !== "")) {
    const label = match[1];
    const window = new URL(req.url).searchParams.get("window") ?? "7d";
    if (!["24h", "7d", "30d"].includes(window)) return refusal();
    const rows = (await snapshot("usage", call, req.signal, label)).filter(r => r.label === label);
    const data = rows.length === 1 ? rows[0]?.observed : undefined;
    if (data == null) return new Response("No worker history for this sign-in.", { status: 404 });
    return answer(match[2] === "identity-usage" ? identityUsage(id(label), data) : cacheMetrics(label, accountName(raw, label), data, window, rows[0]?.since_ms));
  }
  if (quota && req.method === "POST" && (path === "/api/usage" || path.endsWith("/usage")))
    return refreshWindows(path, placed, dataset["user_id"], req.signal, call, (scope) => accountName(raw, scope), google);
  if (path === "/api/usage" && req.method === "POST")
    return new Response("This service receives worker reports only. It cannot request fresh provider limits.", { status: 409 });
  if (path === "/api/usage/executors" && req.method === "GET") {
    const inventory =
      raw["settings_machines"] === true ? await snapshot("machines", call, req.signal) : [];
    return answer({
      providers: {},
      machines: inventory.map((m) => ({
        id: m.machine,
        name: machineName(raw, m.machine),
        status: m.connected ? "online" : "offline",
      })),
    });
  }
  if (path === "/api/usage" && req.method === "GET")
    return answer(emptyUsage);
  if (
    req.method === "POST" &&
    path.endsWith("/usage") &&
    path.startsWith("/api/provider-accounts/")
  ) {
    // Refresh is a read of an existing worker report, never a provider call.
    const usage = await snapshot("usage", call, req.signal);
    return usage.some((r) => path === "/api/provider-accounts/" + id(r.label) + "/usage")
      ? new Response(null, { status: 204 })
      : refusal();
  }
  return undefined;
}

async function about(req:Request,raw:Json,dataset:Json,call:Call,layout:string,placed:ReturnType<typeof accounts>,google:boolean):Promise<Response>{
  const machines = [...new Set(homes(raw).values())];
  const usage_order = placed
    .filter((a) => a.provider === "codex" || (google && a.provider === "antigravity"))
    .map((a) => ({
      id: id(a.scope),
      name: accountName(raw, a.scope),
      // Same identity as registry(). An old service without layout writes
      // must not acquire editable Status Bar controls.
      ...(raw["settings_layout"] === true ? { identity_id: id(a.scope) } : {}),
    }));
  const machine_order = machines.map((id) => ({ id, name: machineName(raw, id) }));
  let preferences: unknown = {
    scope: "about",
    revision: 0,
    values: {
      usage_order: usage_order.map((r) => r.id),
      machine_order: machines,
      usage_top_bar_hidden: [],
    },
  };
  if (raw["settings_layout"] === true) {
    const response = await call(layout, {
      signal: req.signal,
      cache: "no-store",
      redirect: "error",
    });
    if (!response.ok) throw Error("Layout unavailable");
    const result: unknown = await response.json();
    if (!record(result) || !record(result["preferences"])) throw Error("Invalid layout");
    const saved = result["preferences"];
    const values = saved["values"];
    if (
      saved["scope"] !== "about" ||
      typeof saved["revision"] !== "number" ||
      !Number.isSafeInteger(saved["revision"]) ||
      saved["revision"] < 0 ||
      !record(values) ||
      Object.entries(values).some(
        ([k, v]) =>
          !["usage_order", "machine_order", "usage_windows", "usage_top_bar_hidden"].includes(
            k,
          ) ||
          !Array.isArray(v) ||
          v.some((x: unknown) => typeof x !== "string"),
      )
    )
      throw Error("Invalid layout");
    if (saved["revision"] !== 0) preferences = saved;
  }
  return answer({ dataset, choices: { usage_order, machine_order }, preferences });
}
