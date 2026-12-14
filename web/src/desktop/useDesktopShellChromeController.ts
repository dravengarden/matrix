import { useVisibleClockMs } from "../cache/PromptCacheSections";
import { vendorBadge } from "../IdentityCards";
import { usageFreshness } from "../usageFreshness";
import { useEffect, useMemo } from "react";
import { DEFAULT_ABOUT_VALUES, useAboutPreferences } from "../aboutPreferences";
import { useProviderCatalog } from "../providerCatalog";
import { useStoreSelector } from "../store";
import { accountProviderLabel, usageRefreshing } from "../usageLimits";
import { registeredUsageAccounts, sameSessionQuotaInputs } from "../usageAccounts";
import { useSubscriptionAccounts } from "../subscriptionAccounts";
import { useNativeAccountUsage } from "../nativeAccountUsage";
import type { QuotaAccountReading } from "../ui/workbench/QuotaStrip";
import {
  usageWidgetForAccount,
  usageWidgetHasBalance,
  formatCompactCurrency,
  type UsageWidgetProvider,
  type UsageWidgetWindow,
} from "../usageWidget";
import { topBarWidgetProviders } from "./DesktopTopBarUsage";
import { usageCountdown } from "./topBarDensity";
import { loadUsageSnapshot } from "./useDesktopStoreControllers";
import type { UsageAccountCard } from "../usageAccounts";

function quotaWindow(window: UsageWidgetWindow, now: number) {
  return {
    windowLabel: window.periodLabel,
    remaining: window.remaining,
    resetIn: usageCountdown(window.resetsAt, now),
    expired: window.resetsAt !== undefined && window.resetsAt * 1000 <= now,
    ...(window.resetsAt !== undefined
      ? { resetAt: new Date(window.resetsAt * 1000).toLocaleString() }
      : {}),
  };
}

/** Keep the distinctive account identity, not the repeated provider branding. */
export function compactQuotaAccountName(title: string, providerLabel: string): string {
  const vendors = new Set([
    "anthropic",
    "claude",
    "claude code",
    "openai",
    "codex",
    "antigravity",
    "deepseek",
    "gemini",
    "xai",
    "grok",
    "google",
    providerLabel.trim().toLowerCase(),
  ]);
  const segments = title
    .split("·")
    .map((part) => part.trim())
    .filter(Boolean);
  const distinctive = segments.flatMap((segment) => {
    const parts = segment.split(/\s+(?:-|\/|—)\s+/);
    while (parts.length > 1 && vendors.has(parts[0]?.trim().toLowerCase() ?? "")) {
      segment = segment.replace(/^.*?\s+(?:-|\/|—)\s+/, "").trim();
      parts.shift();
    }
    return vendors.has(segment.toLowerCase()) ? [] : [segment];
  });
  return distinctive.join(" · ") || segments.at(-1) || providerLabel;
}

function quotaReadingFor(
  card: UsageAccountCard,
  widget: UsageWidgetProvider,
  now = Date.now(),
): QuotaAccountReading {
  const providerLabel = accountProviderLabel(card.usage.provider);
  const tooltipName = [providerLabel, ...card.title.split("·")]
    .map((part) => part.trim())
    .filter(Boolean)
    .filter((part, index, parts) => part.toLowerCase() !== parts[index - 1]?.toLowerCase())
    .join(" · ");
  const badge = card.identity && vendorBadge(card.identity.vendor);
  const fresh = usageFreshness(card.usage, now, false);
  const identity = {
    ...(badge
      ? { badge, stale: !fresh || fresh.tone === "stale" || card.usage.refresh?.stale === true }
      : {}),
    id: card.id,
    accountName: compactQuotaAccountName(card.identity?.name ?? card.title, providerLabel),
    tooltipName: badge
      ? [
          badge.name,
          tooltipName,
          widget.label,
          card.id,
          card.usage.refresh?.stale || fresh?.tone === "stale" ? "Stale" : fresh?.label,
          fresh?.exact ?? "Unknown freshness",
        ].join(" · ")
      : tooltipName,
  };
  if (usageWidgetHasBalance(widget)) {
    return { ...identity, balance: formatCompactCurrency(widget.balance, widget.currency) };
  }
  const rawGroups = widget.groups;
  if (card.usage.provider === "antigravity" && rawGroups && rawGroups.length > 0) {
    const gemini =
      rawGroups.find((group) => group.id === "gemini" || /^gemini\b/i.test(group.label)) ??
      rawGroups[0]!;
    return {
      ...identity,
      groups: [{ label: "", windows: gemini.windows.map((window) => quotaWindow(window, now)) }],
    };
  }
  return {
    ...identity,
    groups: rawGroups?.map((group) => ({
      label: group.label,
      windows: group.windows.map((window) => quotaWindow(window, now)),
    })) ?? [
      {
        label: "",
        windows: (widget.windows ?? [widget]).map((window) => quotaWindow(window, now)),
      },
    ],
  };
}

export function quotaReadings(
  cards: readonly UsageAccountCard[],
  now = Date.now(),
): QuotaAccountReading[] {
  return cards.flatMap((card): QuotaAccountReading[] => {
    const widget = usageWidgetForAccount(card.usage);
    return widget ? [quotaReadingFor(card, widget, now)] : [];
  });
}

/** Subscribe to the Controller-owned usage & catalog snapshots for the bottom status line. */
export function useDesktopShellChromeController(sessionId?: string) {
  const now = useVisibleClockMs(30_000);
  const current = useStoreSelector(
    (state) => state.sessions.find((s) => s.id === sessionId)?.provider_account_id,
  );
  const snapshot = useStoreSelector((state) => state.usage);
  const connected = useStoreSelector((state) => state.connected);
  const sessions = useStoreSelector((state) => state.sessions, sameSessionQuotaInputs);
  const accounts = useSubscriptionAccounts();
  const native = useNativeAccountUsage(accounts.data?.registry.revision);
  const { catalog } = useProviderCatalog();
  const layout = useAboutPreferences(connected);
  const layoutValues = layout.data?.preferences.values ?? DEFAULT_ABOUT_VALUES;
  useEffect(() => {
    if (snapshot !== null) return;
    void loadUsageSnapshot().catch(() => undefined);
  }, [snapshot]);
  const quota = useMemo(
    () =>
      topBarWidgetProviders(
        registeredUsageAccounts(snapshot, accounts.data, sessions, native.accounts),
        layoutValues,
        current,
      ).map(({ account, provider }) => quotaReadingFor(account, provider, now)),
    [catalog, snapshot, accounts.data, sessions, native.accounts, layoutValues, current, now],
  );
  return {
    quota,
    loading:
      snapshot === null ||
      usageRefreshing(snapshot) ||
      native.accounts.some((account) => account.refreshing),
  };
}

export type { ShellUpdate, UncertainEffect, HeldMessage } from "./shell/resilienceModel";

export { useDesktopAccountRecoveryController } from "./shell/useDesktopAccountRecoveryController";
export { useDesktopWebUpdateController } from "./shell/useDesktopWebUpdateController";
export {
  shellActionBinding,
  resolveShellAction,
  type ShellActionInputs,
  type ShellActionKey,
} from "./shell/shellActionBindings";
