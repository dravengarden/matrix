import type { T_Meter, T_Quota } from "../crates/service/account/contract.generated.ts";
import type { Account } from "./accounts.ts";
import type { Call } from "./service.ts";

function windowReport(m: T_Meter | undefined, minutes: number) {
  if (!m) return undefined;
  return { windowDurationMins: minutes, usedPercent: m.used, resetsAt: m.reset };
}

export function limits(q: T_Quota | undefined): Record<string, unknown> | undefined {
  if (!q || (!q.short && !q.week)) return undefined;
  return {
    provider: "openai",
    status: "available",
    source: "worker",
    observed_at_ms: q.read_ms,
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

// Only the two manual Refresh actions reach this function. Ordinary GETs
// and reconnects always use stored observations.
export async function refreshWindows(
  path: string,
  placed: readonly Account[],
  owner: unknown,
  signal: AbortSignal,
  call: Call,
  name: (scope: string) => string,
): Promise<Response> {
  const all = path === "/api/usage";
  const labels = new Set(placed.filter((a) => a.provider === "codex" &&
    (all || path === "/api/provider-accounts/bound-" + a.scope + "/usage")).map(a => a.scope));
  if (!labels.size) return new Response("No Codex account is available.", { status: 409 });
  const errors: string[] = [];
  let changed = false;
  for (const label of labels) {
    if (signal.aborted) break;
    const result = await call("/v1/settings/usage/" + label, {
      method: "POST", signal, cache: "no-store", redirect: "error",
      headers: { "content-type": "application/json" }, body: "{}",
    }).catch(() => undefined);
    if (result?.status === 204) changed = true;
    else errors.push(name(label) + " · " + (result?.status === 409
      ? "No compatible Codex worker is running. Last reading kept."
      : result?.status === 429
        ? "Refresh is limited to once per minute. Last reading kept."
        : "No new reading confirmed. Last reading kept."));
  }
  if (changed && all && typeof window !== "undefined")
    window.dispatchEvent(new CustomEvent("cowboy:account-usage-changed", { detail: owner }));
  if (errors.length) return new Response(errors.join("\n"), { status: 409 });
  return all ? Response.json(emptyUsage) : new Response(null, { status: 204 });
}
