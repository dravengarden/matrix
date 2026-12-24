import { useState } from "react";
import { openAppSettings } from "../../appSettings";
import { accountBrowserEntry } from "../../machineBrowser/entryRules";
import { inventoryBrowserIdentity, sharedBrowser } from "../../machineBrowser/shareRules";
import type { SubscriptionSnapshot } from "../../subscriptionAccounts";
import {
  type UsageAccountCard,
  usageCardBrowserManageLink,
  usageCardManageUrl,
  usageCardResetSchedule,
  usageResetNotice,
  usageResetTarget,
  usageResetUnavailableMessage,
} from "../../usageAccounts";
import { nearestAvailableResetCredit } from "../../usageLimits";
import { useUsageResetFlow } from "../../UsageResetFlow";

export type UsageQuotaAccountActionProps = {
  account: UsageAccountCard;
  snapshot: SubscriptionSnapshot | undefined;
  now: number;
  refreshing: boolean;
  onRefresh: (() => Promise<void>) | undefined;
  onUsageChanged: () => Promise<void>;
};

export function useUsageQuotaAccountActions({
  account,
  snapshot,
  refreshing,
  onRefresh,
  onUsageChanged,
}: UsageQuotaAccountActionProps) {
  const [requesting, setRequesting] = useState(false);
  const [error, setError] = useState<string>();
  const [telemetryOpen, setTelemetryOpen] = useState(false);
  const [browserTarget, setBrowserTarget] = useState<{
    url?: string;
    expectedBrowser?: string | undefined;
  } | null>(null);
  const browser = accountBrowserEntry(snapshot, account.id, account.title);
  const shared = browser.kind !== "none" ? sharedBrowser(snapshot, browser.account.id) : undefined;
  const page = usageCardBrowserManageLink(account);
  const manageUrl = usageCardManageUrl(account);
  const schedule = usageCardResetSchedule(account);
  const resetTarget = usageResetTarget(account);
  const nearest = nearestAvailableResetCredit(account.usage);
  const nearestId = typeof nearest?.id === "string" ? nearest.id : undefined;
  const reset = useUsageResetFlow(resetTarget, nearestId, onUsageChanged);
  // A pending schedule stays cancellable even when the account cannot
  // currently spend resets. Never substitute this lane into the confirmed
  // spend flow: loss of reset support must invalidate that confirmation.
  const cancellation = useUsageResetFlow(
    schedule ? { kind: "account", accountId: account.id } : undefined,
    undefined,
    onUsageChanged,
  );
  const refreshBusy = requesting || refreshing;
  const refresh = async () => {
    if (!onRefresh || refreshBusy) return;
    setRequesting(true);
    setError(undefined);
    try {
      await onRefresh();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "Could not refresh account usage");
    } finally {
      setRequesting(false);
    }
  };
  return {
    browser,
    shared,
    page,
    browserTarget,
    openBrowser: () => {
      if (browser.kind === "ready") setBrowserTarget({});
    },
    openPage: () => {
      if (browser.kind === "ready" && page)
        setBrowserTarget({
          url: page.url,
          expectedBrowser: inventoryBrowserIdentity(snapshot, shared),
        });
    },
    closeBrowser: () => setBrowserTarget(null),
    manageAccounts: () => openAppSettings({ tab: "providers" }),
    refresh: onRefresh ? refresh : undefined,
    refreshBusy,
    error,
    reset,
    cancellation,
    schedule,
    canReset: resetTarget !== undefined && nearestId !== undefined,
    resetUnavailable: usageResetUnavailableMessage(account),
    resetNotice: usageResetNotice(account),
    manageUrl,
    openManagePage: () => {
      if (manageUrl) window.open(manageUrl, "_blank", "noopener,noreferrer");
    },
    telemetryOpen,
    toggleTelemetry: () => setTelemetryOpen((open) => !open),
  };
}

export type UsageQuotaAccountControls = ReturnType<typeof useUsageQuotaAccountActions>;
