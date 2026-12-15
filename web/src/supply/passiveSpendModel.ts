/**
 * Layer 0 pure TypeScript model for passive spend attribution (req-v2p907).
 *
 * - Deduplicates retries by (receiptId, contributionKey).
 * - Keeps Subscription windows separate from API USD spend.
 * - Reconciles tool charges separately from turn counts.
 * - Prefers Reported cost, else Estimated, else Unknown (never $0).
 * - Preserves missing historical dimensions as Unattributed.
 * - Defaults grouping to billing Account with Accounts / Providers / Models / Agents switches.
 */

export type CostProvenance = "reported" | "estimated" | "unknown";
export type BillingMode = "api_usd" | "subscription";
export type ChargeKind = "turn" | "tool";
export type UsageGroupBy = "accounts" | "providers" | "models" | "agents";

export interface PassiveSpendEntry {
  readonly receiptId: string;
  readonly contributionKey: string;
  readonly accountId: string;
  readonly accountLabel: string;
  readonly entitlementId?: string | undefined;
  readonly providerKey?: string | undefined;
  readonly providerLabel?: string | undefined;
  readonly offeringId?: string | undefined;
  readonly offeringRevision?: number | undefined;
  readonly modelId?: string | undefined;
  readonly modelLabel?: string | undefined;
  readonly runtime?: string | undefined;
  readonly agentId?: string | undefined;
  readonly agentLabel?: string | undefined;
  readonly pricingRevision?: number | undefined;
  readonly downstreamHost?: string | undefined;
  readonly costProvenance: CostProvenance;
  /** USD micros (1 USD = 1_000_000 micros). Must be null when costProvenance === "unknown". */
  readonly costUsdMicros: number | null;
  readonly billingMode: BillingMode;
  readonly chargeKind: ChargeKind;
  readonly inputTokens?: number | undefined;
  readonly outputTokens?: number | undefined;
  /** Number of ledger rows represented by this entry (defaults to 1; >1 for SQL-aggregated buckets). */
  readonly entryCount?: number | undefined;
  readonly recordedAtMs: number;
}

export interface PassiveSpendGroupSummary {
  readonly key: string;
  readonly label: string;
  readonly turns: number;
  readonly toolCalls: number;
  readonly apiReportedUsdMicros: number;
  readonly apiReportedCount: number;
  readonly apiEstimatedUsdMicros: number;
  readonly apiEstimatedCount: number;
  readonly apiUnknownCount: number;
  readonly toolUsdMicros: number;
  readonly toolKnownCount: number;
  readonly toolUnknownCount: number;
  readonly subscriptionTurns: number;
  readonly subscriptionToolCalls: number;
  readonly servingHosts: readonly { readonly host: string; readonly count: number }[];
}

export interface PassiveSpendRollup {
  readonly groupBy: UsageGroupBy;
  readonly deduplicatedCount: number;
  readonly duplicateDroppedCount: number;
  readonly groups: readonly PassiveSpendGroupSummary[];
}

export const DEFAULT_USAGE_GROUP_BY: UsageGroupBy = "accounts";

export const USAGE_GROUP_SWITCHES: readonly {
  readonly key: UsageGroupBy;
  readonly label: string;
}[] = [
  { key: "accounts", label: "Accounts" },
  { key: "providers", label: "Providers" },
  { key: "models", label: "Models" },
  { key: "agents", label: "Agents" },
];

export function formatUsdMicros(micros: number): string {
  const dollars = micros / 1_000_000;
  if (dollars > 0 && dollars < 0.01) return "<$0.01";
  return `$${dollars.toFixed(2)}`;
}

/**
 * Format an API spend summary preferring Reported, then Estimated, else Unknown.
 * Renders reported "$0.00" when receipts have known $0 cost; never renders "$0"
 * when cost is unknown.
 */
export function formatGroupApiCost(group: PassiveSpendGroupSummary): string {
  const knownCount = group.apiReportedCount + group.apiEstimatedCount;
  if (knownCount === 0 && group.apiUnknownCount > 0) {
    return "Unknown";
  }
  if (knownCount === 0 && group.turns === 0 && group.toolCalls === 0) {
    return "No API spend";
  }
  if (knownCount === 0) {
    return "Unknown";
  }
  const totalKnown = group.apiReportedUsdMicros + group.apiEstimatedUsdMicros;
  const tag =
    group.apiReportedCount > 0 && group.apiEstimatedCount === 0
      ? "reported"
      : group.apiReportedCount > 0
        ? "reported + est."
        : "est.";
  const base = `${tag} ${formatUsdMicros(totalKnown)}`;
  return group.apiUnknownCount > 0 ? `${base} (+${group.apiUnknownCount} unknown)` : base;
}

export function formatToolCharges(group: PassiveSpendGroupSummary): string {
  if (group.toolCalls === 0) return "No tool charges";
  if (group.toolKnownCount === 0 && group.toolUnknownCount > 0) {
    return `${group.toolCalls} tool ${group.toolCalls === 1 ? "call" : "calls"} · Unknown cost`;
  }
  const cost = formatUsdMicros(group.toolUsdMicros);
  const suffix = group.toolUnknownCount > 0 ? ` (+${group.toolUnknownCount} unknown)` : "";
  return `${group.toolCalls} tool ${group.toolCalls === 1 ? "call" : "calls"} · ${cost}${suffix}`;
}

function groupIdentity(
  entry: PassiveSpendEntry,
  groupBy: UsageGroupBy,
): { key: string; label: string } {
  switch (groupBy) {
    case "accounts":
      return { key: entry.accountId, label: entry.accountLabel || entry.accountId };
    case "providers":
      return entry.providerKey
        ? { key: entry.providerKey, label: entry.providerLabel || entry.providerKey }
        : { key: "__unattributed__", label: "Unattributed Provider" };
    case "models":
      return entry.modelId
        ? { key: entry.modelId, label: entry.modelLabel || entry.modelId }
        : { key: "__unattributed__", label: "Unattributed Model" };
    case "agents":
      return entry.agentId
        ? { key: entry.agentId, label: entry.agentLabel || entry.agentId }
        : { key: "__unattributed__", label: "Unattributed Agent" };
  }
}

export function deduplicateSpendEntries(entries: readonly PassiveSpendEntry[]): {
  readonly unique: PassiveSpendEntry[];
  readonly dropped: number;
} {
  const seen = new Set<string>();
  const unique: PassiveSpendEntry[] = [];
  let dropped = 0;
  for (const entry of entries) {
    const dedupKey = `${entry.receiptId}\u0000${entry.contributionKey}`;
    if (seen.has(dedupKey)) {
      dropped += 1;
      continue;
    }
    seen.add(dedupKey);
    unique.push(entry);
  }
  return { unique, dropped };
}

export function aggregatePassiveSpend(
  entries: readonly PassiveSpendEntry[],
  groupBy: UsageGroupBy = DEFAULT_USAGE_GROUP_BY,
): PassiveSpendRollup {
  const { unique, dropped } = deduplicateSpendEntries(entries);
  const buckets = new Map<
    string,
    {
      label: string;
      turns: number;
      toolCalls: number;
      apiReportedUsdMicros: number;
      apiReportedCount: number;
      apiEstimatedUsdMicros: number;
      apiEstimatedCount: number;
      apiUnknownCount: number;
      toolUsdMicros: number;
      toolKnownCount: number;
      toolUnknownCount: number;
      subscriptionTurns: number;
      subscriptionToolCalls: number;
      hosts: Map<string, number>;
    }
  >();

  for (const entry of unique) {
    const { key, label } = groupIdentity(entry, groupBy);
    let bucket = buckets.get(key);
    if (!bucket) {
      bucket = {
        label,
        turns: 0,
        toolCalls: 0,
        apiReportedUsdMicros: 0,
        apiReportedCount: 0,
        apiEstimatedUsdMicros: 0,
        apiEstimatedCount: 0,
        apiUnknownCount: 0,
        toolUsdMicros: 0,
        toolKnownCount: 0,
        toolUnknownCount: 0,
        subscriptionTurns: 0,
        subscriptionToolCalls: 0,
        hosts: new Map(),
      };
      buckets.set(key, bucket);
    }

    const count =
      entry.entryCount !== undefined && Number.isFinite(entry.entryCount) && entry.entryCount > 0
        ? Math.floor(entry.entryCount)
        : 1;

    if (entry.downstreamHost) {
      bucket.hosts.set(entry.downstreamHost, (bucket.hosts.get(entry.downstreamHost) ?? 0) + count);
    }

    if (entry.billingMode === "subscription") {
      if (entry.chargeKind === "turn") bucket.subscriptionTurns += count;
      else bucket.subscriptionToolCalls += count;
      continue;
    }

    // API USD billing mode
    if (entry.chargeKind === "turn") bucket.turns += count;
    else bucket.toolCalls += count;

    const knownCost =
      entry.costProvenance !== "unknown" &&
      entry.costUsdMicros !== null &&
      Number.isFinite(entry.costUsdMicros) &&
      entry.costUsdMicros >= 0
        ? entry.costUsdMicros
        : null;

    if (knownCost === null) {
      bucket.apiUnknownCount += count;
      if (entry.chargeKind === "tool") bucket.toolUnknownCount += count;
    } else {
      if (entry.costProvenance === "reported") {
        bucket.apiReportedUsdMicros += knownCost;
        bucket.apiReportedCount += count;
      } else {
        bucket.apiEstimatedUsdMicros += knownCost;
        bucket.apiEstimatedCount += count;
      }
      if (entry.chargeKind === "tool") {
        bucket.toolUsdMicros += knownCost;
        bucket.toolKnownCount += count;
      }
    }
  }

  const groups: PassiveSpendGroupSummary[] = [...buckets.entries()]
    .sort(([aKey, a], [bKey, b]) => {
      if (aKey === "__unattributed__") return 1;
      if (bKey === "__unattributed__") return -1;
      return a.label.localeCompare(b.label) || aKey.localeCompare(bKey);
    })
    .map(([key, bucket]) => ({
      key,
      label: bucket.label,
      turns: bucket.turns,
      toolCalls: bucket.toolCalls,
      apiReportedUsdMicros: bucket.apiReportedUsdMicros,
      apiReportedCount: bucket.apiReportedCount,
      apiEstimatedUsdMicros: bucket.apiEstimatedUsdMicros,
      apiEstimatedCount: bucket.apiEstimatedCount,
      apiUnknownCount: bucket.apiUnknownCount,
      toolUsdMicros: bucket.toolUsdMicros,
      toolKnownCount: bucket.toolKnownCount,
      toolUnknownCount: bucket.toolUnknownCount,
      subscriptionTurns: bucket.subscriptionTurns,
      subscriptionToolCalls: bucket.subscriptionToolCalls,
      servingHosts: [...bucket.hosts.entries()]
        .sort(([a], [b]) => a.localeCompare(b))
        .map(([host, count]) => ({ host, count })),
    }));

  return {
    groupBy,
    deduplicatedCount: unique.length,
    duplicateDroppedCount: dropped,
    groups,
  };
}
