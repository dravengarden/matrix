import { isTruthy } from "./truth.ts";
import type {
  T_ObservedTotals as Totals,
  T_ObservedWindows as Windows,
  T_ProviderRow as Provider,
} from "../crates/service/account/contract.generated.ts";

function share(t: Totals) {
  if ((t.hits_known === 0 || Number.isNaN(t.hits_known)) || !isTruthy(t.covered_input) || t.cached === undefined || t.cached > t.covered_input)
    return null;
  return t.cached / t.covered_input;
}

function observed(t: Totals) {
  const complete = t.measured > 0 && t.measured === t.turns;
  const ratio = share(t);
  return {
    turns: t.turns,
    input: complete ? t.input : undefined,
    output: complete ? t.output : undefined,
    cache_share_pct: ratio !== null && t.hits_known === t.turns ? ratio * 100 : undefined,
  };
}

export function identityUsage(account: string, data: Windows): Record<string, unknown> {
  const all = {
    today: observed(data.today),
    days_7: observed(data.week),
    days_30: observed(data.month),
  };
  // No historical agent attribution is implied by the current session owner.
  return { all, agents: {}, unattributed: all, credentials: { [account]: {} } };
}

export function cacheMetrics(label: string, provider: string, name: string, data: Windows, window: string, since?: number): Record<string, unknown> {
  const days = window === "24h" ? 1 : window === "7d" ? 7 : 30;
  const t = days === 1 ? data.day : days === 7 ? data.week : data.month;
  const ratio = share(t);
  const cached = (t.hits_known !== 0 && !Number.isNaN(t.hits_known)) ? t.cached ?? null : null;
  const input = (t.hits_known !== 0 && !Number.isNaN(t.hits_known)) ? t.covered_input ?? null : null;
  return {
    account_id: "bound-" + label, account_label: name, provider,
    provider_account_id: "bound-" + label, window,
    from_ms: Math.max(data.at - days * 86400000, since ?? 0), to_ms: data.at,
    totals: {
      total_turns: t.turns, eligible_turns: t.turns,
      observed_usage_turns: t.measured, observed_cache_turns: t.hits_known,
      observed_cache_write_turns: 0, renewed_turns: 0, compacted_turns: 0,
      inclusive_input_tokens: (t.measured !== 0 && !Number.isNaN(t.measured)) ? t.input ?? null : null,
      output_tokens: (t.measured !== 0 && !Number.isNaN(t.measured)) ? t.output ?? null : null,
      observed_cache_input_tokens: input, cached_read_tokens: cached,
      uncached_input_tokens: input !== null && cached !== null && input >= cached ? input - cached : null,
      cache_write_tokens: null, other_uncached_input_tokens: null, reasoning_tokens: null,
      cached_input_share: ratio, uncached_input_share: ratio === null ? null : 1 - ratio,
    },
    by_model: [],
    coverage: {
      accounting_source: "worker", granularity: "turn", backfill_complete: false,
      oldest_fact_ms: since ?? null, newest_fact_ms: null,
      usage_coverage_ratio: (t.turns !== 0 && !Number.isNaN(t.turns)) ? t.measured / t.turns : null,
      cache_coverage_ratio: (t.turns !== 0 && !Number.isNaN(t.turns)) ? t.hits_known / t.turns : null,
    },
    capabilities: {
      telemetry_level: "turn", observed_cache_read: t.hits_known > 0, observed_cache_write: false,
      supports_idle_rollover: false, supports_gateway_keepalive: null,
      keepalive_capability_status: "unknown",
      rollover_restriction: "Includes only turns recorded for the current sign-in since accounting began. Earlier history will not be imported.",
    },
  };
}

// Native subscriptions are not custom endpoints or priced gateway offerings.
export function supply(rows: readonly Provider[], name: (scope: string) => string,
  agents: (scope: string) => boolean = () => false): Record<string, unknown> {
  return {
    accounts: rows.map(r => ({
      account_id: "bound-" + r.label, label: name(r.label), provider_id: r.provider,
      provider_key: r.provider, billing_mode: "subscription", entitlement_id: null,
      credential_generation: r.generation, agent_initiated_allowed: agents(r.label),
      ready: r.signed_in && !r.pending && !r.uncertain && r.holds.length === 0,
    })),
    providers: [], models: [], offerings: [], offerings_page: { limit: 100, has_more: false, next_cursor: null },
    custom_endpoints: [], agents: [], tool_grants: [], serving_host_pins: [],
  };
}
