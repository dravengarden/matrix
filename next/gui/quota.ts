import { isTruthy } from "./truth.ts";
import type { T_Meter, T_Quota, T_QuotaRefresh } from "../crates/service/account/contract.generated.ts";
import type { Account } from "./accounts.ts";
import type { Call } from "./service.ts";

function windowReport(m: T_Meter | undefined, minutes: number) {
  if (m == null) return undefined;
  return { windowDurationMins: minutes, usedPercent: m.used, resetsAt: m.reset };
}

// The page counts down to the next reading and marks an old one by its time.
const schedule = (r: T_QuotaRefresh | undefined) => r === undefined ? {} : { refresh: {
  last_attempt_at_ms: r.last_ms,
  manual_refresh_after_ms: r.next_ms,
  next_auto_refresh_at_ms: r.next_ms,
  stale: r.failed !== undefined,
} };

export function limits(q: T_Quota | undefined, provider = "codex", refresh?: T_QuotaRefresh): Record<string, unknown> | undefined {
  if (provider === "antigravity") {
    if (!isTruthy(q?.limits?.length)) return undefined;
    // The shape of the old service: one named bucket per limit of Google.
    return {
      provider,
      status: "available",
      source: "machine",
      observed_at_ms: q.read_ms,
      ...schedule(refresh),
      rate_limits: {
        rateLimitsByLimitId: Object.fromEntries(q.limits.map((l) => [l.id, {
          limitName: l.name,
          primary: { usedPercent: l.used, resetsAt: l.reset, windowDurationMins: l.minutes },
        }])),
      },
    };
  }
  if (q == null || (q.short == null && q.week == null)) return undefined;
  return {
    provider: "openai",
    status: "available",
    source: "worker",
    observed_at_ms: q.read_ms,
    ...schedule(refresh),
    rate_limits: {
      rateLimits: { primary: windowReport(q.short, 300), secondary: windowReport(q.week, 10080) },
    },
  };
}

export const emptyUsage: Record<string, unknown> = {
  providers: [],
  refreshed_at_ms: 0,
  next_refresh_at_ms: 0,
  refresh_interval_ms: 0,
};

// Why the last automatic or manual reading failed, in the words of the old page.
export function unread(r: T_QuotaRefresh | undefined): { reason: string; message: string } | undefined {
  switch (r?.failed) {
    case undefined: return undefined;
    case "authentication_required": return { reason: "native_usage_authentication_required",
      message: "This Machine's native login needs renewal. Sign in again to refresh usage." };
    case "throttled": return { reason: "native_usage_throttled",
      message: "The Provider asked Matrix to slow down. Usage will refresh later." };
    case "location_unsupported": return { reason: "native_usage_location_unsupported",
      message: "Google does not report quota for this account's location. Sessions may still work; Matrix checks again rarely." };
    case "busy": return { reason: "native_usage_busy",
      message: "This Machine is busy. Matrix will retry the usage query automatically." };
    case "sign_in_changed": return { reason: "native_usage_profile_changed",
      message: "This account's login changed. Matrix will query the current login." };
    default: return { reason: "native_usage_collector_failed",
      message: "The native quota query failed. Matrix will retry automatically." };
  }
}

// The Machine's fixed words for a reading that Google did not give.
const reasons: Record<string, string> = {
  authentication_required: "Google asks for a new sign-in.",
  sign_in_changed: "The sign-in or the provider changed. Sign in again.",
  throttled: "Google asked to slow down.",
  location_unsupported: "Google does not report limits for this location.",
  busy: "The account is busy on its Machine.",
  on_hold: "The account went on hold. Google was not asked.",
};
async function limitsRefusal(result: Response | undefined): Promise<string> {
  if (result?.status === 409) return "Account on hold or Machine unavailable.";
  const word = result?.status === 502 ? await result.text().catch(() => "") : "";
  return (Object.hasOwn(reasons, word) ? reasons[word] : undefined) ?? "No new reading confirmed.";
}

// Only the two manual Refresh actions reach this function. Ordinary GETs and
// reconnects use stored observations, which the service renews by itself.
export async function refreshWindows(
  path: string,
  placed: readonly Account[],
  owner: unknown,
  signal: AbortSignal,
  call: Call,
  name: (scope: string) => string,
  google = false,
): Promise<Response> {
  const all = path === "/api/usage";
  const labels = new Map(placed.filter((a) => (a.provider === "codex" || (google && a.provider === "antigravity")) &&
    (all || path === "/api/provider-accounts/bound-" + a.scope + "/usage")).map(a => [a.scope, a.provider]));
  if (labels.size === 0) return new Response("No account with readable limits is available.", { status: 409 });
  const errors: string[] = [];
  let changed = false;
  await Promise.all([...labels].map(async ([label, provider]) => {
    if (signal.aborted) return;
    const codex = provider === "codex";
    const result = await call((codex ? "/v1/settings/usage/" : "/v1/settings/limits/") + label, {
      method: "POST", signal, cache: "no-store", redirect: "error",
      headers: { "content-type": "application/json" }, body: "{}",
    }).catch(() => undefined);
    // Asked less than five minutes ago: the stored reading stays, as in the old service.
    if (result?.status === 429) return;
    if (result?.status === 204) changed = true;
    else if (!codex) errors.push(name(label) + " · " + (await limitsRefusal(result)) + " Last reading kept.");
    else errors.push(name(label) + " · " + (result?.status === 409
      ? "No Machine could be asked for this account. Last reading kept."
        : "No new reading confirmed. Last reading kept."));
  }));
  if (changed && all && typeof window !== "undefined")
    window.dispatchEvent(new CustomEvent("cowboy:account-usage-changed", { detail: owner }));
  if (errors.length > 0) return new Response(errors.join("\n"), { status: 409 });
  return all ? Response.json(emptyUsage) : new Response(null, { status: 204 });
}
