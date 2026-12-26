import { useCallback, useEffect, useMemo, useState } from "react";
import { sessionAccountIdentity } from "./accountIdentity";
import { MissingResultStatus } from "./MissingResultStatus";
import { useNativeAccountUsage } from "./nativeAccountUsage";
import { lowPriorityInterval } from "./network/bandwidth";
import type { Status } from "./protocol";
import { useProviderCatalog } from "./providerCatalog";
import { providerName } from "./providerPresentation";
import { HeldPromptsStatus } from "./HeldPromptsStatus";
import { AccountParkedStatus } from "./SessionAccountControl";
import { loadUsageSnapshot, requestUsageRefresh, useProviderQuotaSlice } from "./useSessionMetaStore";
import { useSubscriptionAccounts } from "./subscriptionAccounts";
import { sessionAccountQuota } from "./usageAccounts";
import {
  exhaustedAccountUsageLimits,
  providerUsageAccount,
  shortResetTime,
  type UsageLimit,
  usageRefreshing,
} from "./usageLimits";

const USAGE_POLL_MS = 60_000;

function limitDetail(limit: UsageLimit): string {
  return limit.resetsAt === undefined
    ? `${limit.label} limit`
    : `${limit.label} resets ${shortResetTime(limit.resetsAt)}`;
}

/**
 * Persistent, session-local explanation for the otherwise silent native retry
 * that follows an exhausted subscription window. The surface is paint-only:
 * the Mobile composer already rides the workspace swipe compositor, so this
 * must not add its own transform, filter, or shadow layer.
 */
export function ProviderQuotaStatus({
  sessionId,
  provider,
  providerVersion,
  providerDigest,
  status,
  desktop = false,
}: {
  sessionId: string;
  provider: string;
  providerVersion?: string;
  providerDigest?: string;
  status: Status;
  desktop?: boolean;
}): React.JSX.Element | null {
  const { catalog } = useProviderCatalog();
  // Shared Controller-owned usage: a refresh from any device updates it.
  const { snapshot, sessions, session } = useProviderQuotaSlice(sessionId, provider);
  const serviceAccount = Boolean(
    session && (!session.provider_account_id || session.provider_account_id === "default"),
  );
  const { data: accounts } = useSubscriptionAccounts();
  const native = useNativeAccountUsage(accounts?.registry.revision);
  const snapshotLoaded = snapshot !== null;

  useEffect(() => {
    if (!serviceAccount) return;
    const controller = new AbortController();
    const load = (): void => {
      if (document.visibilityState === "hidden") return;
      void loadUsageSnapshot(controller.signal).catch(() => undefined);
    };
    if (!snapshotLoaded) load();
    const stop = lowPriorityInterval(load, USAGE_POLL_MS);
    document.addEventListener("visibilitychange", load);
    return (): void => {
      controller.abort();
      stop();
      document.removeEventListener("visibilitychange", load);
    };
  }, [provider, providerDigest, providerVersion, serviceAccount, snapshotLoaded]);
  const [tick, setTick] = useState(0);
  useEffect(() => {
    const timer = globalThis.setInterval(() => setTick((value) => value + 1), 30_000);
    return (): void => globalThis.clearInterval(timer);
  }, []);

  const usage = useMemo(
    () => sessionAccountQuota(snapshot, accounts, sessions, session, native.accounts),
    [catalog, accounts, session, sessions, snapshot, native.accounts],
  );
  // Read the clock with each reading and each tick, not in a later commit.
  const clock = useMemo(() => Date.now(), [snapshot, tick]);
  const exhausted = useMemo(() => exhaustedAccountUsageLimits(usage, clock), [clock, usage]);
  const account = serviceAccount
    ? providerUsageAccount(provider, providerVersion, providerDigest)
    : undefined;
  const named = native.accounts.find((item) => item.account_id === session?.provider_account_id);
  const refreshing =
    account !== undefined ? usageRefreshing(snapshot, account) : (named?.refreshing ?? false);
  const refresh = useCallback(async (): Promise<void> => {
    if (named?.available) {
      await native.refresh(named.account_id);
      return;
    }
    if (!account) {
      throw new Error("Usage is unavailable for this session's Provider.");
    }
    await requestUsageRefresh(account);
  }, [account, named, native.refresh]);

  // A governed (Antigravity) session's parked queue explains itself here.
  const parked = (
    <>
      <AccountParkedStatus sessionId={sessionId} desktop={desktop} />
      <HeldPromptsStatus sessionId={sessionId} desktop={desktop} />
      <MissingResultStatus sessionId={sessionId} status={status} desktop={desktop} />
    </>
  );
  if (exhausted.length === 0) return parked;
  const activeTurn = status === "busy";
  const details = exhausted.map(limitDetail).join(" · ");
  const identity = session && sessionAccountIdentity(accounts, session);
  const displayName = identity?.label ?? providerName(provider, providerVersion, providerDigest);

  return (
    <>
      {parked}
      <ProviderQuotaStatusRow
        displayName={displayName}
        details={details}
        activeTurn={activeTurn}
        desktop={desktop}
        refreshing={refreshing}
        {...(serviceAccount || named?.available ? { refresh } : {})}
      />
    </>
  );
}

/**
 * One line in the BackgroundTasksBar's register: a quota wait is context for
 * the turn, not a decision, so it must not outweigh an approval. Colour stays
 * on the glyph; the row carries no fill or border of its own.
 */
import { ProviderQuotaStatusRow } from "./ProviderQuotaStatusRow";
export { ProviderQuotaStatusRow } from "./ProviderQuotaStatusRow";
