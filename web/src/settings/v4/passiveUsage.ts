import type { UsageAccountCard } from "../../usageAccounts";
import type { UsageCreditRow } from "../../usageCreditDetails";
import { num, record, type JsonRecord } from "../../usageLimits";
import type { PassiveSpendEntry } from "../../supply/passiveSpendModel";

const compact = new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 });
const windows = [
  ["today", "Today (UTC)"],
  ["days_7", "7 days"],
  ["days_30", "30 days"],
] as const;

function summary(window: JsonRecord, api: boolean) {
  const turns = num(window.turns);
  if (turns === undefined) return "Usage unavailable";
  if (turns === 0) return "No turns observed";
  const input = num(window.input);
  const output = num(window.output);
  const share = num(window.cache_share_pct);
  const usd = api ? num(window.estimated_usd) : undefined;
  const items = [];
  if (usd !== undefined)
    items.push(`est. ${usd > 0 && usd < 0.01 ? "<$0.01" : "$" + usd.toFixed(2)}`);
  if (input !== undefined && output !== undefined)
    items.push(`${compact.format(input + output)} tokens`);
  else items.push(`${turns} ${turns === 1 ? "turn" : "turns"} observed`);
  if (share !== undefined) items.push(`${Number(share.toFixed(1))}% cached`);
  return items.join(" · ");
}

function breakdown(window: JsonRecord) {
  const items = [];
  for (const [key, label] of [
    ["input", "input"],
    ["cached_read", "read"],
    ["uncached_input", "uncached"],
    ["cache_write", "written"],
    ["write_5m", "5m"],
    ["write_1h", "1h"],
    ["output", "output"],
  ] as const) {
    const value = num(window[key]);
    if (value !== undefined) items.push(`${value.toLocaleString()} ${label}`);
  }
  return items.join(" · ");
}

function budgets(data: JsonRecord, facts: UsageCreditRow[]) {
  const limit = record(data.rate_limit);
  const headers = record(limit?.headers);
  const headroom = [];
  if (limit && headers) {
    facts.push({ label: `Observed HTTP ${limit.status}`, value: String(limit.observed_at) });
    for (const [budget, label] of [
      ["requests", "requests"],
      ["tokens", "tokens"],
      ["input-tokens", "input tokens"],
      ["output-tokens", "output tokens"],
    ] as const) {
      const field = (name: string) =>
        headers[`anthropic-ratelimit-${budget}-${name}`] ??
        headers[`x-ratelimit-${name}-${budget}`];
      const remaining = field("remaining");
      const max = field("limit");
      const reset = field("reset");
      const parts = [];
      if (typeof remaining === "string") {
        headroom.push(`${compact.format(Number(remaining))} ${label}`);
        parts.push(`${remaining} remaining`);
      }
      if (typeof max === "string") parts.push(`limit ${max}`);
      if (typeof reset === "string") parts.push(`reset ${reset}`);
      if (parts.length) facts.push({ label: `Observed ${label}`, value: parts.join(" · ") });
    }
    if (limit.status !== 429 && typeof headers["retry-after"] === "string")
      facts.push({ label: "Retry-After", value: headers["retry-after"] });
  }
  const retry = record(data.last_429);
  if (retry)
    facts.push({
      label: retry.retry_after ? "Last 429 · Retry-After" : "Last 429",
      value: retry.retry_after
        ? `${retry.retry_after} · ${retry.observed_at}`
        : String(retry.observed_at),
    });
  return headroom.length ? `Last observed remaining · ${headroom.join(" · ")}` : undefined;
}

export function passiveReading(account: UsageAccountCard) {
  const provider = account.providerId;
  if (
    !provider ||
    !["matrix-pi", "matrix-pi-anthropic", "matrix-pi-openai", "matrix-pi-gemini"].includes(provider)
  )
    return;
  const api = provider !== "matrix-pi-gemini";
  const data = record(record(account.native)?.passive);
  const month = record(data?.days_30);
  if (account.native?.reason === "passive_usage_unavailable") {
    return {
      summary: "Usage unavailable",
      facts: [{ label: "Observed usage", value: "Could not load observed turns." }],
      failed: true,
    };
  }
  if (!month || data?.source !== "passive_observed") return;
  const facts: UsageCreditRow[] = [];
  for (const [key, label] of windows) {
    const window = record(data[key]);
    if (!window) continue;
    const turns = num(window.turns);
    facts.push({
      label: turns ? `${label} · ${turns} ${turns === 1 ? "turn" : "turns"}` : label,
      value: summary(window, api),
    });
    const tokens = breakdown(window);
    if (tokens) facts.push({ label: "Tokens", value: tokens });
  }
  const remaining = api ? budgets(data, facts) : undefined;
  return { summary: `30d · ${summary(month, api)}`, facts, remaining, api, failed: false };
}

function parseSpendEntry(
  row: JsonRecord,
  fallback: {
    readonly accountId?: string | undefined;
    readonly accountLabel?: string | undefined;
    readonly group?: string | undefined;
    readonly observedAtMs?: number | undefined;
  },
): PassiveSpendEntry | undefined {
  if (typeof row.receipt_id !== "string" || typeof row.contribution_key !== "string") {
    return undefined;
  }
  const accountId =
    typeof row.account_id === "string" && row.account_id.trim()
      ? row.account_id
      : (fallback.accountId ?? "");
  if (!accountId) return undefined;
  const accountLabel =
    typeof row.account_label === "string" && row.account_label.trim()
      ? row.account_label
      : (fallback.accountLabel ?? accountId);
  const provenance =
    row.cost_provenance === "reported" || row.cost_provenance === "estimated"
      ? row.cost_provenance
      : "unknown";
  const micros = num(row.cost_usd_micros);
  return {
    receiptId: row.receipt_id,
    contributionKey: row.contribution_key,
    accountId,
    accountLabel,
    entitlementId: typeof row.entitlement_id === "string" ? row.entitlement_id : undefined,
    providerKey: typeof row.provider_key === "string" ? row.provider_key : fallback.group,
    providerLabel: typeof row.provider_label === "string" ? row.provider_label : undefined,
    offeringId: typeof row.offering_id === "string" ? row.offering_id : undefined,
    offeringRevision: num(row.offering_revision),
    modelId: typeof row.model_id === "string" ? row.model_id : undefined,
    modelLabel: typeof row.model_label === "string" ? row.model_label : undefined,
    runtime: typeof row.runtime === "string" ? row.runtime : undefined,
    agentId: typeof row.agent_id === "string" ? row.agent_id : undefined,
    agentLabel: typeof row.agent_label === "string" ? row.agent_label : undefined,
    pricingRevision: num(row.pricing_revision),
    downstreamHost: typeof row.downstream_host === "string" ? row.downstream_host : undefined,
    costProvenance: provenance,
    costUsdMicros: provenance === "unknown" ? null : (micros ?? null),
    billingMode: row.billing_mode === "subscription" ? "subscription" : "api_usd",
    chargeKind: row.charge_kind === "tool" ? "tool" : "turn",
    inputTokens: num(row.input_tokens),
    outputTokens: num(row.output_tokens),
    entryCount: num(row.entry_count),
    recordedAtMs: num(row.recorded_at_ms) ?? fallback.observedAtMs ?? 0,
  };
}

/** Project passive spend ledger entries carried on Usage cards or Usage snapshot without inventing $0 for unknown costs. */
export function passiveSpendEntriesFromCards(
  cards: readonly UsageAccountCard[],
  snapshot?: unknown,
): PassiveSpendEntry[] {
  const out: PassiveSpendEntry[] = [];
  const cardById = new Map(cards.map((card) => [card.id, card]));
  for (const card of cards) {
    const passive = record(record(card.native)?.passive);
    const rawEntries = passive?.spend_entries;
    if (!Array.isArray(rawEntries)) continue;
    for (const item of rawEntries) {
      const row = record(item);
      if (!row) continue;
      const parsed = parseSpendEntry(row, {
        accountId: card.id,
        accountLabel: card.title,
        group: card.group,
        observedAtMs: card.usage.observed_at_ms,
      });
      if (parsed) out.push(parsed);
    }
  }
  const snapshotPassive = record(record(snapshot)?.passive);
  const snapshotEntries = snapshotPassive?.spend_entries;
  if (Array.isArray(snapshotEntries)) {
    for (const item of snapshotEntries) {
      const row = record(item);
      if (!row) continue;
      const accountId = typeof row.account_id === "string" ? row.account_id : undefined;
      const card = accountId ? cardById.get(accountId) : undefined;
      const parsed = parseSpendEntry(row, {
        accountId,
        accountLabel: card?.title,
        group: card?.group,
        observedAtMs: card?.usage.observed_at_ms,
      });
      if (parsed) out.push(parsed);
    }
  }
  return out;
}

export function passiveSpendMetaFromSnapshot(snapshot?: unknown): {
  readonly truncated: boolean;
  readonly totalRows: number | undefined;
} {
  const passive = record(record(snapshot)?.passive);
  return {
    truncated: passive?.truncated === true,
    totalRows: num(passive?.total_rows),
  };
}
