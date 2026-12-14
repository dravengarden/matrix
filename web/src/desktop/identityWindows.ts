import {
  type AboutValues,
  identityWindows,
  orderedItems,
  topBarUsageItems,
  topBarUsageGroups,
} from "../aboutPreferences";
import type { UsageAccountCard } from "../usageAccounts";
import {
  usageWidgetForAccount,
  usageWidgetHasBalance,
  type UsageWidgetProvider,
  type UsageWidgetWindow,
} from "../usageWidget";

export function preferredWindows(windows: UsageWidgetWindow[], first: string) {
  const label = (w: UsageWidgetWindow) =>
    /^(weekly|7d|w)$/i.test(w.periodLabel) ? "W" : w.periodLabel;
  return windows
    .map((w) => ({ ...w, periodLabel: label(w) }))
    .sort((a, b) => Number(b.periodLabel === first) - Number(a.periodLabel === first));
}

export function visibleIdentities(
  accounts: readonly UsageAccountCard[],
  values: AboutValues,
  current?: string,
) {
  const key = (a: UsageAccountCard) => a.identity?.id ?? a.id;
  const session = accounts.find((a) => a.id === current);
  const visible = topBarUsageItems(accounts, values, (a) => a.id);
  const result = new Map<string, { account: UsageAccountCard; provider: UsageWidgetProvider }>();
  for (const account of visible) {
    const id = key(account);
    if (values.usage_top_bar_hidden.includes(id)) continue;
    let provider = usageWidgetForAccount(account.usage, !!account.identity);
    if (!provider) continue;
    const pref = identityWindows(values, id, account.identity?.name ?? account.title);
    if (pref.meter !== "auto" && (usageWidgetHasBalance(provider) || !provider.groups)) continue;
    if (!usageWidgetHasBalance(provider)) {
      if (provider.groups) {
        const groups = topBarUsageGroups(account.id, provider.groups, values);
        if (!groups.length) continue;
        const preferred =
          pref.meter === "auto"
            ? groups.find((g) => g.id === "gemini")
            : groups.find((g) => g.id === pref.meter);
        if (pref.meter !== "auto" && !preferred) continue;
        if (account.identity) {
          const active = preferred ?? groups[0]!;
          const { groups: _, ...rest } = provider;
          provider = {
            ...rest,
            label: active.label,
            windows: preferredWindows(active.windows, pref.first),
          };
        } else provider = { ...provider, groups };
      } else if (account.identity) {
        provider = {
          ...provider,
          windows: preferredWindows(provider.windows ?? [provider], pref.first),
        };
      }
    }
    const old = result.get(id);
    if (
      !old ||
      (usageWidgetHasBalance(old.provider) && !usageWidgetHasBalance(provider)) ||
      (usageWidgetHasBalance(old.provider) === usageWidgetHasBalance(provider) &&
        old.account.usage.observed_at_ms < account.usage.observed_at_ms)
    )
      result.set(id, { account, provider });
  }
  const active = session ? key(session) : undefined;
  const order = values.usage_order.map((id) => {
    const row = accounts.find((a) => a.id === id);
    return row ? key(row) : id;
  });
  return orderedItems([...result.values()], [...new Set(order)], (row) => key(row.account)).sort(
    (a, b) => Number(key(b.account) === active) - Number(key(a.account) === active),
  );
}
