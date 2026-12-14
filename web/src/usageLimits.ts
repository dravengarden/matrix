import { currentProviderEntry } from "./providerCatalogRegistry";
import { usageCreditDetails } from "./usageCreditDetails";
import {
  usageCardOrder,
  usageErrorAuth,
  usageErrorFetch,
  usageLimitLabel,
  usageLimitRowId,
  usageProductLabel,
  usageResetId,
  usageTopBarWindowMinutes,
} from "./usageHostMap";
export {
  applyUsageHostPlugins,
  usageAccountId,
  usageAvailableStatus,
  usageCardOrder,
  usageEmptyMessage,
  usageOmitEmptyLimits,
  usagePluginId,
  usageProductLabel,
  usageResetId,
  usageWidgetKind,
} from "./usageHostMap";

export type JsonRecord = Record<string, unknown>;

export interface ProviderRefreshState {
  last_attempt_at_ms: number;
  manual_refresh_after_ms: number;
  next_auto_refresh_at_ms: number;
  stale: boolean;
  /** Consecutive failed attempts; absent after a success. */
  failures?: number;
}

/**
 * The Service retries a failed collection quickly twice; a single transient
 * failure (a restart, a Machine reconnecting) is noise. Warn only once those
 * retries are exhausted.
 */
export const USAGE_WARN_AFTER_FAILURES = 3;

export function usageFailureIsPersistent(usage: ProviderUsage | undefined): boolean {
  return (usage?.refresh?.failures ?? 0) >= USAGE_WARN_AFTER_FAILURES;
}

export interface ProviderUsage {
  provider: string;
  status: string;
  source: string;
  observed_at_ms: number;
  account?: JsonRecord;
  rate_limits?: JsonRecord;
  activity?: JsonRecord;
  error?: string;
  refresh?: ProviderRefreshState;
}

export interface UsageSnapshot {
  refreshed_at_ms: number;
  next_refresh_at_ms: number;
  refresh_interval_ms: number;
  providers: ProviderUsage[];
  reset_schedules?: Record<string, { fire_at_ms: number }>;
  /** Accounts the Controller is collecting now; absent when idle. */
  refreshing?: string[];
}

/** Whether the Controller is refreshing `account`, or any account. */
export function usageRefreshing(
  snapshot: Pick<UsageSnapshot, "refreshing"> | null | undefined,
  account?: string,
): boolean {
  const refreshing = snapshot?.refreshing ?? [];
  return account === undefined
    ? refreshing.length > 0
    : refreshing.includes(account);
}

/** Display name for an account-usage provider id. Unknown ids pass through. */
export function accountProviderLabel(provider: string): string {
  return usageProductLabel(provider);
}

/** External page where an account's plan usage and any banked limit resets are
 * read (for example Claude's usage settings). The usage host schema has no
 * field for this yet; a Provider-owned `usage.manage_url` would replace this
 * table. */
const ACCOUNT_MANAGE_URLS = new Map<string, string>([
  ["anthropic", "https://claude.ai/settings/usage"],
]);

/** The account page of a registered Provider identity (`claude-code`). */
const PROVIDER_MANAGE_ACCOUNTS = new Map<string, string>([
  ["claude-code", "anthropic"],
]);

/** Vendor usage/reset pages opened exclusively inside the selected account's
 * isolated Machine browser (never as an un-isolated device-browser anchor),
 * for providers whose resets cannot run natively (for example Grok behind a
 * Cloudflare browser challenge). */
const ACCOUNT_BROWSER_MANAGE_URLS = new Map<string, string>([
  ["xai", "https://grok.com/?_s=usage"],
]);

const PROVIDER_BROWSER_MANAGE_ACCOUNTS = new Map<string, string>([
  ["grok", "xai"],
]);

export function providerManageUrl(providerId: string): string | undefined {
  const account = PROVIDER_MANAGE_ACCOUNTS.get(providerId);
  return account === undefined ? undefined : ACCOUNT_MANAGE_URLS.get(account);
}

/** Account page for a provider id, or undefined when none is published. */
export function accountManageUrl(provider: string): string | undefined {
  return ACCOUNT_MANAGE_URLS.get(provider);
}

export function providerBrowserManageUrl(providerId: string): string | undefined {
  const account = PROVIDER_BROWSER_MANAGE_ACCOUNTS.get(providerId);
  return account === undefined ? undefined : ACCOUNT_BROWSER_MANAGE_URLS.get(account);
}

/** Machine-browser-only usage/reset page for a usage provider id. */
export function accountBrowserManageUrl(provider: string): string | undefined {
  return ACCOUNT_BROWSER_MANAGE_URLS.get(provider);
}

/** Keep first-party account cards in product order and unknown cards stable. */
export function usageCardProviders(
  snapshot: UsageSnapshot | null,
): ProviderUsage[] {
  if (!snapshot) return [];
  return snapshot.providers
    .map((usage, index) => ({ usage, index }))
    .sort((left, right) =>
      usageCardOrder(left.usage.provider) -
        usageCardOrder(right.usage.provider) ||
      left.index - right.index
    )
    .map(({ usage }) => usage);
}

export type UsageResetProvider = string;

export function usageResetProvider(
  usage: ProviderUsage | undefined,
): UsageResetProvider | undefined {
  return usage ? usageResetId(usage.provider) : undefined;
}

export function usageResetSchedule(
  snapshot: UsageSnapshot | null,
  usage: ProviderUsage | undefined,
): { fire_at_ms: number } | undefined {
  const provider = usageResetProvider(usage);
  return provider ? snapshot?.reset_schedules?.[provider] : undefined;
}

/** The grant a reset would spend: the collector's canonical nearest ID when
 * it reports one among the available credits, otherwise the collector's own
 * order (expiry, then grant time, then ID). */
export function nearestAvailableResetCredit(
  usage: ProviderUsage,
): JsonRecord | undefined {
  const root = record(usage.rate_limits?.rateLimitResetCredits);
  if (!Array.isArray(root?.credits)) return undefined;
  const available = root.credits
    .map(record)
    .filter((credit): credit is JsonRecord =>
      credit?.status === "available" && typeof credit.id === "string"
    );
  const canonical = typeof root.nearestCreditId === "string"
    ? available.find((credit) => credit.id === root.nearestCreditId)
    : undefined;
  if (canonical) return canonical;
  const order = (value: unknown) => num(value) ?? Number.MAX_SAFE_INTEGER;
  return available.sort((left, right) =>
    order(left.expiresAt) - order(right.expiresAt) ||
    order(left.grantedAt) - order(right.grantedAt) ||
    // Locale-independent, exactly like the collectors.
    (String(left.id) < String(right.id) ? -1 : String(left.id) > String(right.id) ? 1 : 0)
  )[0];
}

export interface UsageLimit {
  id: string;
  label: string;
  remaining: number;
  resetsAt?: number;
  windowMinutes?: number;
}

function authenticationError(error: string): boolean {
  const normalized = error.toLowerCase();
  return normalized.includes("authentication required") ||
    normalized.includes("unauthorized") ||
    normalized.includes("not signed in") ||
    normalized.includes("401") || normalized.includes("403");
}

function transientError(error: string): boolean {
  const normalized = error.toLowerCase();
  return normalized.includes("service unavailable") ||
    normalized.includes("temporarily unavailable") ||
    normalized.includes("timed out") || normalized.includes("timeout") ||
    normalized.includes("429") || /\b5\d\d\b/.test(normalized);
}

/**
 * Extract useful text from a JSON-RPC-like command error without exposing its
 * encoded envelope. Command names and plugin error identifiers are opaque to
 * the host, so classification is based on the returned shape and content.
 */
function structuredErrorDetail(error: string): string | undefined {
  const objectStart = error.indexOf("{");
  if (objectStart < 0) return undefined;
  try {
    const payload = record(JSON.parse(error.slice(objectStart)));
    const detail = typeof payload?.data === "string"
      ? payload.data.trim()
      : typeof payload?.message === "string"
      ? payload.message.trim()
      : undefined;
    return detail || undefined;
  } catch {
    return undefined;
  }
}

function presentGenericError(
  usage: ProviderUsage,
  error: string,
  product: string,
  provider: string,
): string {
  if (error.startsWith(`${product} usage `)) return error;
  const detail = structuredErrorDetail(error);
  const classification = detail ?? error;
  if (authenticationError(classification)) {
    return usageErrorAuth(provider) ??
      `${product} usage authorization expired. Sign in again.`;
  }
  if (transientError(classification)) {
    return usage.refresh?.stale
      ? `${product} usage is temporarily unavailable. Showing the last update.`
      : `${product} usage is temporarily unavailable. Matrix will retry automatically.`;
  }
  if (detail) {
    const fetchCopy = usageErrorFetch(provider) ??
      `${product} usage could not be refreshed.`;
    return `${fetchCopy}: ${detail}`;
  }
  return error;
}

export function providerUsageErrorMessage(
  usage: ProviderUsage | undefined,
  fallback: string,
): string {
  if (!usage) return fallback;
  const error = usage.error?.trim();
  if (!error) return fallback;
  const provider = usage.provider;
  const product = provider ? usageProductLabel(provider) : "Provider";
  return presentGenericError(usage, error, product, provider);
}

export function providerUsageRefreshLabel(
  usage: ProviderUsage | undefined,
): string | undefined {
  return usage?.refresh?.stale && usageFailureIsPersistent(usage)
    ? "Cached · retrying automatically"
    : undefined;
}

export function record(value: unknown): JsonRecord | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as JsonRecord
    : undefined;
}

export function num(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value)
    ? value
    : undefined;
}

/** A reported reset instant in epoch seconds. Vendors send 0 (or omit it)
 *  for a window that has not started, which is no reset, not 1970. */
function resetEpoch(value: unknown): number | undefined {
  const seconds = num(value);
  return seconds !== undefined && seconds > 0 ? seconds : undefined;
}

export function windowLabel(minutes: number | undefined): string {
  if (minutes === undefined) return "Usage limit";
  if (minutes < 60) return `${String(minutes)}m`;
  if (minutes < 1440) return `${String(Math.round(minutes / 60))}h`;
  if (minutes >= 10080) return "Weekly";
  return `${String(Math.round(minutes / 1440))}d`;
}

function periodWindowMinutes(value: string | undefined): number | undefined {
  if (!value) return undefined;
  const normalized = value.toLowerCase();
  const count = Number(normalized.match(/\d+/)?.[0] ?? "1");
  if (!Number.isFinite(count) || count <= 0) return undefined;
  if (normalized.includes("minute")) return count;
  if (normalized.includes("hour")) return count * 60;
  if (normalized.includes("day")) return count * 1440;
  if (normalized.includes("week")) return count * 10080;
  if (normalized.includes("month")) return count * 43200;
  return undefined;
}

function periodWindowLabel(
  value: string | undefined,
  windowMinutes: number | undefined,
): string {
  const normalized = value?.toLowerCase() ?? "";
  if (normalized.includes("week")) return "Weekly";
  if (normalized.includes("month")) return "Monthly";
  return windowLabel(windowMinutes);
}

/** Parse a common percent/period credit document without a provider branch. */
function parseCreditWindow(usage: ProviderUsage): UsageLimit[] | undefined {
  const config = record(usage.rate_limits?.config);
  if (!config) return undefined;
  const period = record(config.currentPeriod);
  const periodType = typeof period?.type === "string"
    ? period.type.toUpperCase()
    : "";
  const monthly = record(config.monthlyLimit);
  const used = record(config.used);
  const monthlyLimit = num(monthly?.val);
  const derivedPercent = monthlyLimit !== undefined && monthlyLimit > 0
    ? ((num(used?.val) ?? 0) / monthlyLimit) * 100
    : undefined;
  // The unified credits response is protobuf-derived, so an exact 0%
  // scalar is omitted. A current unified period makes that omission an
  // authoritative zero, not an unavailable usage window.
  const unifiedZeroPercent = config.isUnifiedBillingUser === true &&
      typeof period?.end === "string" &&
      Number.isFinite(Date.parse(period.end))
    ? 0
    : undefined;
  const percent = num(config.creditUsagePercent) ?? derivedPercent ??
    unifiedZeroPercent;
  if (percent === undefined) return undefined;
  const reset = typeof period?.end === "string"
    ? Date.parse(period.end)
    : typeof config.billingPeriodEnd === "string"
    ? Date.parse(config.billingPeriodEnd)
    : Number.NaN;
  const windowMinutes = periodWindowMinutes(periodType);
  return [{
    id: `${usage.provider}-included-credits`,
    label: periodWindowLabel(periodType, windowMinutes),
    remaining: Math.round(100 - Math.min(100, Math.max(0, percent))),
    ...(reset > 0 ? { resetsAt: reset / 1000 } : {}),
    ...(windowMinutes === undefined ? {} : { windowMinutes }),
  }];
}

/** Parse utilization events emitted by any session/provider adapter. */
function parseUtilization(usage: ProviderUsage): UsageLimit[] | undefined {
  const rateRoot = record(usage.rate_limits?.rateLimits);
  if (!rateRoot) return undefined;
  const utilization = num(rateRoot.utilization);
  const kind = typeof rateRoot.rateLimitType === "string"
    ? rateRoot.rateLimitType
    : undefined;
  if (utilization === undefined || !kind) return undefined;
  const presentation = usageLimitLabel(usage.provider, kind);
  return [{
    id: usageLimitRowId(usage.provider, kind),
    label: presentation.label,
    remaining: Math.round(100 - Math.min(100, Math.max(0, utilization))),
    ...(resetEpoch(rateRoot.resetsAt) === undefined
      ? {}
      : { resetsAt: resetEpoch(rateRoot.resetsAt) as number }),
    ...(presentation.windowMinutes === undefined
      ? {}
      : { windowMinutes: presentation.windowMinutes }),
  }];
}

function parseGenericBuckets(usage: ProviderUsage): UsageLimit[] {
  const rateRoot = record(usage.rate_limits?.rateLimits);
  const buckets = record(usage.rate_limits?.rateLimitsByLimitId);
  const source = buckets
    ? Object.entries(buckets).flatMap(([id, value]) => {
      const bucket = record(value);
      return bucket ? [{ id, bucket }] : [];
    })
    : rateRoot
    ? [{ id: "default", bucket: rateRoot }]
    : [];
  const bucketsResult = source.flatMap(({ id, bucket }) => {
    const prefix = typeof bucket.limitName === "string"
      ? bucket.limitName
      : undefined;
    return [record(bucket.primary), record(bucket.secondary)]
      .flatMap((value, index) => {
        if (!value) return [];
        const windowMinutes = num(value.windowDurationMins);
        const percent=num(value.usedPercent);
        if(percent===undefined)return [];
        const used = Math.min(100, Math.max(0, percent));
        return [{
          id: `${id}-${String(index)}`,
          label: `${prefix ? `${prefix} · ` : ""}${windowLabel(windowMinutes)}`,
          remaining: Math.round(100 - used),
          ...(resetEpoch(value.resetsAt) === undefined
            ? {}
            : { resetsAt: resetEpoch(value.resetsAt) as number }),
          ...(windowMinutes === undefined ? {} : { windowMinutes }),
        }];
      });
  }).sort((left, right) =>
    (left.windowMinutes ?? Number.MAX_SAFE_INTEGER) -
    (right.windowMinutes ?? Number.MAX_SAFE_INTEGER)
  );

  if (bucketsResult.length > 0) return bucketsResult;
  return parseUtilization(usage) ?? parseCreditWindow(usage) ?? [];
}

export function usageLimits(usage: ProviderUsage | undefined): UsageLimit[] {
  if (!usage) return [];
  return parseGenericBuckets(usage);
}

/** Compact account summary for the Desktop top bar.
 *
 * Provider/model buckets remain available in the detailed Usage sheet, but the
 * persistent bar only shows stable account windows. Codex currently exposes a
 * 5-hour and a weekly account bucket; either may be absent, and a schema change
 * must degrade to fewer cards rather than guessing from model-specific limits.
 */
export function topBarUsageLimits(
  usage: ProviderUsage | undefined,
): UsageLimit[] {
  const account = usageLimits(usage).filter((limit) =>
    !limit.label.includes(" · ")
  );
  const windows = usage?.provider
    ? usageTopBarWindowMinutes(usage.provider)
    : undefined;
  if (windows) {
    return windows.flatMap((windowMinutes: number) => {
      const limit = account.find((candidate) =>
        candidate.windowMinutes === windowMinutes
      );
      return limit ? [limit] : [];
    });
  }
  return account.slice(0, 2);
}

/** Account windows that currently have no capacity left.
 *
 * A reset timestamp in the past means the cached observation has expired; it
 * must not keep warning (or block) the user while the next collector refresh is
 * in flight. Model-scoped rows stay in the detailed Usage surface because the
 * active agent model cannot be inferred from an account quota document. */
export function exhaustedAccountUsageLimits(
  usage: ProviderUsage | undefined,
  now = Date.now(),
): UsageLimit[] {
  return topBarUsageLimits(usage).filter((limit) =>
    limit.remaining <= 0 &&
    (limit.resetsAt === undefined || limit.resetsAt * 1000 > now)
  );
}

/** Compact quota line for choosing a subscription. Informational only: it
 *  never disables a choice or selects another account. Windows whose reset
 *  time has passed are omitted until the next observation. */
export function subscriptionQuotaHint(
  usage: ProviderUsage | null | undefined,
  now = Date.now(),
): string | undefined {
  const limits = topBarUsageLimits(usage ?? undefined).filter((limit) =>
    limit.resetsAt === undefined || limit.resetsAt * 1000 > now
  );
  const exhausted = limits.filter((limit) => limit.remaining <= 0);
  if (exhausted.length > 0) {
    return exhausted.map((limit) =>
      `${limit.label} limit reached · resets ${shortResetTime(limit.resetsAt)}`
    ).join(" · ");
  }
  return limits.length === 0 ? undefined : limits.map((limit) =>
    `${limit.label} ${String(Math.round(limit.remaining))}% left`
  ).join(" · ");
}

export interface ProviderUsageLimitView extends UsageLimit {
  resetsLabel?: string;
}

export interface ProviderUsageSlotContext {
  kind: "provider.usage";
  provider: string;
  title: string;
  showTitle: boolean;
  showDetails?: boolean;
  usage?: ProviderUsage;
  refreshLabel?: string;
  emptyMessage: string;
  limits: ProviderUsageLimitView[];
  creditDetails?: import("./usageCreditDetails").UsageCreditRow[];
}

/** Host-owned presentation payload for a `provider.usage` plugin slot. */
export function providerUsageSlotContext(
  usage: ProviderUsage,
  options: {
    showTitle: boolean;
    showDetails?: boolean;
    limits?: UsageLimit[];
    resetsLabel: (resetsAt: number | undefined) => string | undefined;
    emptyMessage: string;
  },
): ProviderUsageSlotContext {
  const limits = options.limits ?? usageLimits(usage);
  const refreshLabel = providerUsageRefreshLabel(usage);
  const creditDetails = usageCreditDetails(usage.rate_limits);
  return {
    kind: "provider.usage",
    provider: usage.provider,
    title: accountProviderLabel(usage.provider),
    showTitle: options.showTitle,
    ...(creditDetails.length ? { creditDetails } : {}),
    ...(options.showDetails ? { showDetails: true, usage } : {}),
    ...(refreshLabel === undefined ? {} : { refreshLabel }),
    emptyMessage: options.emptyMessage,
    limits: limits.map((limit) => {
      const resetsLabel = options.resetsLabel(limit.resetsAt);
      return resetsLabel === undefined
        ? { ...limit }
        : { ...limit, resetsLabel };
    }),
  };
}

export function fullResetTime(epochSeconds: number | undefined): string {
  if (epochSeconds === undefined) return "Reset not reported";
  const date = new Date(epochSeconds * 1000);
  const pad = (value: number): string => String(value).padStart(2, "0");
  return `${String(date.getFullYear())}-${pad(date.getMonth() + 1)}-${
    pad(date.getDate())
  } ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/** Locale date with year and minute time, e.g. "6 Oct 2026 at 12:00". */
export function fullDateTime(epochSeconds: number): string {
  return new Intl.DateTimeFormat(undefined, {
    year: "numeric",
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  }).format(new Date(epochSeconds * 1000));
}

/** Countdown plus absolute time, e.g. "in 2h 3m · 6 Oct 2026 at 12:00".
 *  Callers supply the "Resets" wording as a prefix or a sibling row label. */
export function resetCountdown(
  epochSeconds: number,
  now = Date.now(),
): string {
  const mins = Math.ceil(Math.max(0, epochSeconds * 1000 - now) / 60_000);
  const relative = mins < 60
    ? `${String(mins)}m`
    : mins < 1440
    ? `${String(Math.floor(mins / 60))}h ${String(mins % 60)}m`
    : `${String(Math.floor(mins / 1440))}d ${
      String(Math.floor((mins % 1440) / 60))
    }h`;
  return `in ${relative} · ${fullDateTime(epochSeconds)}`;
}

export function shortResetTime(epochSeconds: number | undefined): string {
  if (epochSeconds === undefined) return "No reset";
  const date = new Date(epochSeconds * 1000);
  const time = new Intl.DateTimeFormat(undefined, {
    hour: "2-digit",
    minute: "2-digit",
  }).format(date);
  const today = new Date();
  return date.toDateString() === today.toDateString()
    ? time
    : `${
      date.toLocaleString(undefined, { month: "short", day: "numeric" })
    } ${time}`;
}

export function relativeUpdateTime(ms: number, now = Date.now()): string {
  if (!Number.isFinite(ms) || ms <= 0) return "Not updated";
  const seconds = Math.max(0, Math.round((now - ms) / 1000));
  if (seconds < 5) return "Just now";
  if (seconds < 60) return `${String(seconds)}s ago`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${String(minutes)}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${String(hours)}h ago`;
  return `${String(Math.floor(hours / 24))}d ago`;
}

/**
 * iOS may emit the current minute when an empty datetime-local picker opens.
 * Treat that native provisional value as no selection; a scheduled reset must
 * be deliberately placed at least one minute in the future.
 */
export function acceptedScheduleTime(value: string, now = Date.now()): string {
  const timestamp = new Date(value).getTime();
  return Number.isFinite(timestamp) && timestamp >= now + 60_000 ? value : "";
}

export function scheduledResetCountdown(
  fireAtMs: number,
  now = Date.now(),
): string {
  const minutes = Math.max(0, Math.ceil((fireAtMs - now) / 60_000));
  if (minutes === 0) return "Due now";
  if (minutes < 60) return `Runs in ${String(minutes)}m`;
  const hours = Math.floor(minutes / 60);
  const remainder = minutes % 60;
  if (hours < 24) {
    return `Runs in ${String(hours)}h${
      remainder === 0 ? "" : ` ${String(remainder)}m`
    }`;
  }
  const days = Math.floor(hours / 24);
  const remainingHours = hours % 24;
  return `Runs in ${String(days)}d${
    remainingHours === 0 ? "" : ` ${String(remainingHours)}h`
  }`;
}

export function providerUsage(
  snapshot: UsageSnapshot | null,
  provider: string | undefined,
  providerVersion?: string | undefined,
  providerDigest?: string | undefined,
): ProviderUsage | undefined {
  return accountProviderUsage(
    snapshot,
    providerUsageAccount(provider, providerVersion, providerDigest),
  );
}

export function providerUsageAccount(
  provider: string | undefined,
  providerVersion?: string | undefined,
  providerDigest?: string | undefined,
): string | undefined {
  if (!provider) return undefined;
  return currentProviderEntry(
    provider,
    providerVersion,
    providerDigest,
  )
    ?.manifest.host.account_usage?.provider;
}

export function accountProviderUsage(
  snapshot: UsageSnapshot | null,
  accountProvider: string | undefined,
): ProviderUsage | undefined {
  if (!accountProvider) return undefined;
  return snapshot?.providers.find((candidate) =>
    candidate.provider === accountProvider
  );
}
