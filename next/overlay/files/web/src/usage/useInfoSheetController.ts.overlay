import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DEFAULT_ABOUT_VALUES, useAboutPreferences } from "../aboutPreferences";
import { useNativeAccountUsage } from "../nativeAccountUsage";
import {
  type ClientFailure,
  classifyMutationFailure,
  clientNetworkRecovery,
  groupReadFailures,
  isTransientFailure,
} from "../networkRecovery";
import { productSessionSignal } from "../productSessionEnd";
import { useProviderCatalog } from "../providerCatalog";
import { loadUsageSnapshot, useStoreSelector } from "../store";
import { useSubscriptionAccounts } from "../subscriptionAccounts";
import { registeredUsageAccounts } from "../usageAccounts";
import { readUsageExecutors, type UsageExecutionSettings } from "../usageApi";
import { usageRefreshing } from "../usageLimits";
import { refreshAllUsage } from "../usageRefresh";
import { usageWidgetForAccount, usageWidgetHasBalance } from "../usageWidget";
import { createUsageSync, usageScheduleStatus } from "./usageRecovery";

export function useUsageInfoController(accounts: ReturnType<typeof useSubscriptionAccounts>) {
  const snapshot = useStoreSelector((state) => state.usage);
  const sessions = useStoreSelector((state) => state.sessions);
  const native = useNativeAccountUsage(accounts.data?.registry.revision);
  useProviderCatalog();
  const [execution, setExecution] = useState<UsageExecutionSettings | null>(null);
  const [snapshotIssue, setSnapshotIssue] = useState<ClientFailure>();
  const [executorsIssue, setExecutorsIssue] = useState<ClientFailure>();
  const [refreshIssue, setRefreshIssue] = useState<ClientFailure>();
  const [reportRefresh, setReportRefresh] = useState(0);
  const [clock, setClock] = useState(() => Date.now());
  const alive = useRef(false);
  const manualPending = useRef<Promise<void> | undefined>(undefined);
  const sync = useMemo(
    () =>
      createUsageSync({
        active: () => alive.current && !productSessionSignal().aborted,
        readSnapshot: loadUsageSnapshot,
        readExecutors: readUsageExecutors,
        acceptExecutors: setExecution,
        snapshotFailure: (issue) => {
          setSnapshotIssue(issue);
          // Only a failed, unsent refresh request is an ordinary transient
          // connection error. An unknown write outcome has its own notice.
          if (!issue) setRefreshIssue((old) => (isTransientFailure(old) ? undefined : old));
        },
        executorsFailure: setExecutorsIssue,
      }),
    [],
  );
  useEffect(() => {
    alive.current = true;
    const stop = sync.watch();
    const tick = () => {
      if (document.visibilityState !== "hidden") setClock(Date.now());
    };
    const unsubscribe = clientNetworkRecovery.subscribe(tick);
    const timer = window.setInterval(tick, 30_000);
    return () => {
      alive.current = false;
      stop();
      unsubscribe();
      window.clearInterval(timer);
    };
  }, [sync]);

  // A read retry can run during another read. A confirmed usage-changing
  // action invalidates the old read so its result can't hide new progress.
  const retryReads = useCallback(async () => {
    await Promise.all([sync.read(), accounts.read(), native.read()]);
  }, [sync, accounts.read, native.read]);
  const load = useCallback(
    (manual: boolean): Promise<void> => {
      if (manualPending.current) return manualPending.current;
      if (!manual) return Promise.all([sync.invalidate(), native.load()]).then(() => undefined);
      const active = () => alive.current && !productSessionSignal().aborted;
      const run = (async () => {
        if (!active()) return;
        setRefreshIssue(undefined);
        try {
          await refreshAllUsage();
        } catch (cause) {
          if (active()) setRefreshIssue(classifyMutationFailure(cause, "Could not refresh usage"));
        }
        // Regardless of the action response, read the Controller's state.
        // Never replay an uncertain POST as part of network recovery.
        if (active()) await Promise.all([sync.invalidate(), accounts.read(), native.load()]);
      })().finally(() => {
        if (active()) setReportRefresh((v) => v + 1);
        manualPending.current = undefined;
      });
      manualPending.current = run;
      return run;
    },
    [accounts.read, native.load, sync],
  );

  const refreshing =
    (!snapshotIssue && usageRefreshing(snapshot)) ||
    (!native.issue && native.accounts.some((account) => account.refreshing));
  const schedule = usageScheduleStatus(
    snapshot,
    refreshing,
    [snapshotIssue, accounts.issue, native.issue],
    clock,
    native.accounts,
  );
  const observedAccounts = useMemo(
    () =>
      native.issue
        ? native.accounts.map((account) => ({ ...account, refreshing: false }))
        : native.accounts,
    [native.accounts, native.issue],
  );

  return {
    snapshot,
    sessions,
    native,
    observedAccounts,
    reportRefresh,
    refreshAccount: (id: string) => native.refresh(id).finally(() => {
      if (alive.current && !productSessionSignal().aborted) setReportRefresh((v) => v + 1);
    }),
    refreshing,
    execution,
    clock,
    load,
    retryReads,
    schedule,
    snapshotIssue,
    executorsIssue,
    refreshIssue,
    dismissRefreshIssue: () => setRefreshIssue(undefined),
  };
}

export function useInfoContentController() {
  const connected = useStoreSelector((state) => state.connected);
  const layout = useAboutPreferences(connected);
  const accounts = useSubscriptionAccounts(connected);
  const usage = useUsageInfoController(accounts);
  const [editing, setEditing] = useState(false);
  const values = layout.data?.preferences.values ?? DEFAULT_ABOUT_VALUES;
  const choices = useMemo(
    () =>
      layout.data
        ? {
            ...layout.data.choices,
            usage_order: registeredUsageAccounts(
              usage.snapshot,
              accounts.data,
              [],
              usage.observedAccounts,
            ).map((item) => {
              const widget = usageWidgetForAccount(item.usage);
              const groups = widget && !usageWidgetHasBalance(widget) ? widget.groups : undefined;
              return {
                id: item.id,
                ...(item.identity ? {identity_id:item.identity.id, identity_name:item.identity.name}:{}),
                name: item.title,
                ...(groups
                  ? { groups: groups.map((group) => ({ id: group.id, name: group.label })) }
                  : {}),
              };
            }),
          }
        : undefined,
    [layout.data, usage.snapshot, accounts.data, usage.observedAccounts],
  );
  const transientRefresh = isTransientFailure(usage.refreshIssue) ? usage.refreshIssue : undefined;
  const issues = groupReadFailures([
    { source: "layout", failure: layout.loadIssue },
    { source: "accounts", failure: accounts.issue },
    { source: "native", failure: usage.native.issue },
    { source: "snapshot", failure: usage.snapshotIssue },
    { source: "executors", failure: usage.executorsIssue },
    { source: "refresh", failure: transientRefresh },
  ]);
  const retryReads = async () => {
    await Promise.all([layout.read(), usage.retryReads()]);
  };
  return { layout, accounts, usage, issues, retryReads, editing, setEditing, values, choices };
}
