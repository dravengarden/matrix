import { readDualStorage, writeDualStorage } from "../storageCompat";
import {
  activityAvailableAgents,
  activityCacheProtectionStats,
  activityCacheStats,
  type ActivityCostStats,
  activityCostStats,
  activityVisibleAgents,
} from "../activityUsage";
import { type FilterChipOption } from "../ObservabilityFilters";
import {
  type ObservabilityTimeRange,
  validTimeRange,
} from "../observabilityTimeRange";
import {
  usageActivityAgentLabel,
  usageActivityAgents,
  usageActivityModels,
} from "../usageHostMap";
import {
  type JsonRecord,
  num,
  type ProviderUsage,
  record,
} from "../usageLimits";

export function str(value: unknown): string | undefined {
  return typeof value === "string" && value !== "" ? value : undefined;
}

export function formatTokens(value: number | undefined): string {
  return value === undefined ? "—" : value.toLocaleString();
}

export function formatBytes(value: number): string {
  if (!Number.isFinite(value) || value < 0) return "—";
  if (value < 1024) return `${Math.round(value).toLocaleString()} B`;
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KiB`;
  return `${(value / (1024 * 1024)).toFixed(1)} MiB`;
}

/** Keep cache-hit-heavy Provider spends readable in the declared currency. */
export function formatCurrency(value: number, currency: string | undefined): string {
  if (!currency || !/^[A-Z]{3}$/.test(currency)) return "—";
  const digits = value < 0.01 ? 4 : 2;
  try {
    return new Intl.NumberFormat(undefined, {
      style: "currency",
      currency,
      minimumFractionDigits: digits,
      maximumFractionDigits: digits,
    }).format(value);
  } catch {
    return `${currency} ${value.toFixed(digits)}`;
  }
}

export function formatEstimatedCost(
  cost: ActivityCostStats | undefined,
  currency: string | undefined,
  value: number | undefined = cost?.estimatedCost,
): string {
  if (!cost || value === undefined || cost.totalTokens === 0) return "—";
  const partial = cost.priceCoverageRate === undefined ||
    cost.priceCoverageRate < 99.999;
  return `${partial ? "≥" : ""}${formatCurrency(value, currency)}`;
}

export function formatProtectionSpend(
  cost: ActivityCostStats | undefined,
  attempts: number,
  currency: string | undefined,
): string {
  if (!cost || !currency) return "—";
  if (attempts === 0) return formatCurrency(0, currency);
  if (cost.totalTokens === 0) return "—";
  const partial = cost.priceCoverageRate === undefined ||
    cost.priceCoverageRate < 99.999;
  const value = formatCurrency(cost.estimatedCost, currency);
  return `${partial ? "≥" : ""}${value}`;
}

export function fullyPriced(cost: ActivityCostStats | undefined): boolean {
  return cost?.priceCoverageRate !== undefined &&
    cost.priceCoverageRate >= 99.999;
}

export function formatDurationMs(value: number): string {
  if (value < 1000) return `${Math.round(value)} ms`;
  if (value < 60_000) return `${(value / 1000).toFixed(1)} s`;
  return `${(value / 60_000).toFixed(1)} min`;
}

export function agentName(agent: string, provider: string): string {
  return usageActivityAgentLabel(agent, provider);
}

export const DEFAULT_ACTIVITY_TIME_RANGE: ObservabilityTimeRange = {
  mode: "relative",
  amount: 24,
  unit: "hour",
};

const ACTIVITY_OPTION_COLORS = ["info", "secondary", "primary"] as const;

export function activityOptions(
  entries: { id: string; label: string }[],
): FilterChipOption<string>[] {
  return entries.map((entry, index) => ({
    value: entry.id,
    label: entry.label,
    color: ACTIVITY_OPTION_COLORS[index % ACTIVITY_OPTION_COLORS.length]!,
  }));
}

export function activityAgentOptions(provider: string): FilterChipOption<string>[] {
  return activityOptions(usageActivityAgents(provider));
}

export function activityModelOptions(provider: string): FilterChipOption<string>[] {
  return activityOptions(usageActivityModels(provider));
}

function legacyProviderActivityStorageKey(key: string): string {
  return key.startsWith("matrix.provider-activity.")
    ? `cowboy.provider-activity.${key.slice("matrix.provider-activity.".length)}`
    : key;
}

export function storedProviderMultiFilter<T extends string>(
  key: string,
  values: readonly T[],
): T[] {
  try {
    const stored = readDualStorage(key, legacyProviderActivityStorageKey(key));
    if (!stored || stored === "all") return [];
    const parsed: unknown = stored.startsWith("[")
      ? JSON.parse(stored)
      : [stored];
    return Array.isArray(parsed)
      ? [
        ...new Set(parsed.filter((value): value is T =>
          typeof value === "string" && values.includes(value as T)
        )),
      ]
      : [];
  } catch {
    return [];
  }
}

export function providerActivityStorageKey(provider: string, field: string): string {
  return `matrix.provider-activity.${provider}.${field}`;
}

export function storedProviderTimeRange(provider: string): ObservabilityTimeRange {
  try {
    const key = providerActivityStorageKey(provider, "window");
    const stored = readDualStorage(key, legacyProviderActivityStorageKey(key));
    if (!stored) return { ...DEFAULT_ACTIVITY_TIME_RANGE };
    if (stored.startsWith("{")) {
      const parsed = JSON.parse(stored) as Partial<ObservabilityTimeRange>;
      if (
        parsed.mode === "relative" && typeof parsed.amount === "number" &&
        (parsed.unit === "minute" || parsed.unit === "hour" ||
          parsed.unit === "day")
      ) {
        const candidate = {
          mode: parsed.mode,
          amount: parsed.amount,
          unit: parsed.unit,
        } as const;
        if (validTimeRange(candidate, 30 * 86_400_000)) return candidate;
      }
      if (
        parsed.mode === "absolute" && typeof parsed.fromMs === "number" &&
        typeof parsed.toMs === "number"
      ) {
        const candidate = {
          mode: parsed.mode,
          fromMs: parsed.fromMs,
          toMs: parsed.toMs,
        } as const;
        if (validTimeRange(candidate, 30 * 86_400_000)) return candidate;
      }
    }
    const match = /^(\d+)(h|d)$/.exec(stored);
    if (match) {
      const candidate = {
        mode: "relative",
        amount: Number(match[1]),
        unit: match[2] === "h" ? "hour" : "day",
      } as const;
      if (validTimeRange(candidate, 30 * 86_400_000)) return candidate;
    }
  } catch {
    // Fall through to the bounded default.
  }
  return { ...DEFAULT_ACTIVITY_TIME_RANGE };
}

export function persistProviderFilter(key: string, value: unknown): void {
  writeDualStorage(key, JSON.stringify(value));
}

export function lowHitCauseName(cause: string): string {
  const names: Record<string, string> = {
    first_session_observation: "First observed request",
    model_changed: "Model changed",
    model_revision_changed: "Provider model revision changed",
    request_role_changed: "Request role changed",
    protocol_changed: "Protocol changed",
    translation_changed: "Gateway translation changed",
    reasoning_configuration_changed: "Reasoning configuration changed",
    static_prefix_changed: "Static prefix changed",
    client_compaction: "Client compaction",
    history_rewrite: "History rewritten",
    compatibility_rewrite: "Compatibility rewrite",
    unexpected_exact_prefix_miss: "Exact prefix unexpectedly missed",
    probable_cache_eviction: "Probable provider eviction",
    post_gateway_restart: "After gateway restart",
    gateway_build_changed: "Gateway build changed",
    session_lineage_unavailable: "Session lineage unavailable",
    prefix_lineage_ambiguous: "Prefix lineage is ambiguous",
    unexplained_low_hit: "Unexplained low hit",
    legacy_unattributed: "Legacy telemetry",
    unattributed: "Session unattributed",
  };
  return names[cause] ?? cause;
}


function deriveKeepaliveStats(summary: JsonRecord | undefined) {
  const cacheKeepaliveRequests = num(summary?.cacheKeepaliveRequests) ?? 0;
  const cacheKeepaliveMisses = num(summary?.cacheKeepaliveMisses) ?? 0;
  const cacheKeepalivePartials = num(summary?.cacheKeepalivePartials) ?? 0;
  const cacheKeepaliveRetryableErrors =
    num(summary?.cacheKeepaliveRetryableErrors) ?? 0;
  const cacheKeepaliveTerminalErrors =
    num(summary?.cacheKeepaliveTerminalErrors) ?? 0;
  const cacheKeepalivePreemptions = num(summary?.cacheKeepalivePreemptions) ??
    0;
  const cacheProtection = activityCacheProtectionStats(summary);
  const cacheKeepaliveIntervalObservations =
    num(summary?.cacheKeepaliveIntervalObservations) ?? 0;
  const cacheKeepaliveSourceAgeObservations =
    num(summary?.cacheKeepaliveSourceAgeObservations) ?? 0;
  const averageKeepaliveIntervalMs = cacheKeepaliveIntervalObservations > 0
    ? (num(summary?.cacheKeepaliveIntervalMs) ?? 0) /
      cacheKeepaliveIntervalObservations
    : undefined;
  const averageKeepaliveSourceAgeMs = cacheKeepaliveSourceAgeObservations > 0
    ? (num(summary?.cacheKeepaliveSourceAgeMs) ?? 0) /
      cacheKeepaliveSourceAgeObservations
    : undefined;

  return {
    cacheKeepaliveRequests,
    cacheKeepaliveMisses,
    cacheKeepalivePartials,
    cacheKeepaliveRetryableErrors,
    cacheKeepaliveTerminalErrors,
    cacheKeepalivePreemptions,
    cacheProtection,
    averageKeepaliveIntervalMs,
    averageKeepaliveSourceAgeMs,
  };
}

function deriveLineageStats(activity: JsonRecord | undefined) {
  const bySchemaVersion = record(activity?.bySchemaVersion);
  const byResolvedModel = record(activity?.byResolvedModel);
  const byModelRevision = record(activity?.byModelRevision);
  const byGatewayBuild = record(activity?.byGatewayBuild);
  const byRequestRole = record(activity?.byRequestRole);
  const bySessionAttribution = record(activity?.bySessionAttribution);
  const v3Requests = num(record(bySchemaVersion?.["3"])?.requests) ?? 0;
  const v4Requests = num(record(bySchemaVersion?.["4"])?.requests) ?? 0;
  const lineageRequests = v3Requests + v4Requests;
  const attributedRoleRequests = byRequestRole
    ? Object.entries(byRequestRole)
      .filter(([role]) => role !== "unknown")
      .reduce(
        (total, [, value]) => total + (num(record(value)?.requests) ?? 0),
        0,
      )
    : 0;

  return {
    byResolvedModel,
    byModelRevision,
    byGatewayBuild,
    byRequestRole,
    bySessionAttribution,
    lineageRequests,
    attributedRoleRequests,
  };
}

export function deriveProviderActivityStats({
  usage,
  activity,
  activityError,
  agentFilters,
  activityAgentIds,
}: {
  usage: ProviderUsage;
  activity: JsonRecord | undefined;
  activityError: string | null | undefined;
  agentFilters: string[];
  activityAgentIds: readonly string[];
}) {
  const summary = record(activity?.summary);
  const byAgent = record(activity?.byAgent);
  const byAgentOperation = record(activity?.byAgentOperation);
  const byMachine = record(activity?.byMachine);
  const pricing = record(activity?.pricing);
  const costView = record(activity?.cost);
  const costByAgent = record(costView?.byAgent);
  const totalCost = activityCostStats(record(costView?.summary));
  const cacheProtectionCostView = record(costView?.cacheProtection);
  const cacheProtectionCost = activityCostStats(
    record(cacheProtectionCostView?.summary),
  );
  const coverage = record(activity?.coverage);
  const producers = Array.isArray(coverage?.producers)
    ? coverage.producers.map(record).filter((value): value is JsonRecord =>
      value !== undefined
    )
    : [];
  const machineCount =
    new Set(producers.map((producer) => str(producer.machine)).filter(Boolean))
      .size;
  const availableAgents = activityAvailableAgents(
    usage.activity,
    activityAgentIds,
  );
  const agentLanes = activityVisibleAgents(
    availableAgents,
    agentFilters,
    byAgent ? Object.keys(byAgent) : [],
    activityAgentIds,
  ).map((agent) => {
    const totals = record(byAgent?.[agent]);
    if (!totals) return { agent };
    const durationObservations = num(totals.durationObservations) ?? 0;
    return {
      agent,
      totals,
      cache: activityCacheStats(totals),
      cost: activityCostStats(record(costByAgent?.[agent])),
      avgGatewayMs: durationObservations > 0
        ? (num(totals.durationMs) ?? 0) / durationObservations
        : undefined,
    };
  });
  const pricingCurrency = str(pricing?.currency);
  const totalSpend = totalCost?.estimatedCost ?? 0;
  const pricingAsOf = str(pricing?.asOf);
  const timeline = Array.isArray(activity?.timeline)
    ? activity.timeline.map(record).filter((value): value is JsonRecord =>
      value !== undefined
    ).slice(-7)
    : [];
  const requests = num(summary?.requests);
  const errors = num(summary?.errors);
  const blockingErrors = num(summary?.blockingErrors);
  const transientErrors = num(summary?.transientErrors);
  const {
    cacheKeepaliveRequests,
    cacheKeepaliveMisses,
    cacheKeepalivePartials,
    cacheKeepaliveRetryableErrors,
    cacheKeepaliveTerminalErrors,
    cacheKeepalivePreemptions,
    cacheProtection,
    averageKeepaliveIntervalMs,
    averageKeepaliveSourceAgeMs,
  } = deriveKeepaliveStats(summary);
  const hasTelemetryActivity = (requests ?? 0) > 0 ||
    cacheKeepaliveRequests > 0;
  const cache = activityCacheStats(summary);
  const blockingErrorRate = requests !== undefined && requests > 0
    ? (blockingErrors ?? 0) * 100 / requests
    : undefined;
  const telemetryError = activityError ?? str(activity?.telemetryError);
  const lowHit = record(activity?.lowHit);
  const lowHitByCause = record(lowHit?.byCause);
  const lowHitCostByCause = record(costView?.byLowHitCause);
  const lineage = deriveLineageStats(activity);
  return {
    summary,
    byAgent,
    byAgentOperation,
    byMachine,
    pricing,
    costView,
    costByAgent,
    totalCost,
    cacheProtectionCost,
    machineCount,
    agentLanes,
    pricingCurrency,
    totalSpend,
    pricingAsOf,
    timeline,
    requests,
    errors,
    blockingErrors,
    transientErrors,
    cacheKeepaliveRequests,
    cacheKeepaliveMisses,
    cacheKeepalivePartials,
    cacheKeepaliveRetryableErrors,
    cacheKeepaliveTerminalErrors,
    cacheKeepalivePreemptions,
    cacheProtection,
    averageKeepaliveIntervalMs,
    averageKeepaliveSourceAgeMs,
    hasTelemetryActivity,
    cache,
    blockingErrorRate,
    telemetryError,
    lowHitByCause,
    lowHitCostByCause,
    ...lineage,
  };
}

export type ProviderActivityStats = ReturnType<typeof deriveProviderActivityStats>;
