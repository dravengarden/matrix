import type { UsageAccountCard } from "../../usageAccounts";
import type { UsageCreditRow } from "../../usageCreditDetails";
import { num, record, type JsonRecord } from "../../usageLimits";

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
      value: retry.retry_after ? `${retry.retry_after} · ${retry.observed_at}` : String(retry.observed_at),
    });
  return headroom.length ? `Last observed remaining · ${headroom.join(" · ")}` : undefined;
}

export function passiveReading(account: UsageAccountCard) {
  const provider = account.providerId;
  if (
    !provider ||
    !["matrix-pi-anthropic", "matrix-pi-openai", "matrix-pi-gemini"].includes(provider)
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
