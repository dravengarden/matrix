import {
  type ClientFailure,
  createRecoveringRead,
  isTransientFailure,
  type NetworkRecovery,
  type RecoveryClock,
} from "../networkRecovery";
import type { UsageExecutionSettings } from "../usageApi";
import { type UsageFreshness, usageFreshness } from "../usageFreshness";
import type { ProviderUsage, UsageSnapshot } from "../usageLimits";

interface UsageSyncPorts {
  active(): boolean;
  readSnapshot(): Promise<void>;
  readExecutors(): Promise<UsageExecutionSettings>;
  acceptExecutors(value: UsageExecutionSettings): void;
  snapshotFailure(issue: ClientFailure | undefined): void;
  executorsFailure(issue: ClientFailure | undefined): void;
  clock?: RecoveryClock;
  recovery?: NetworkRecovery;
}

/** About recovery has only read ports. Provider collection is an explicit
 * user action, never part of foreground recovery or a retry timer. The
 * shared store owns the snapshot and its broadcast/read ordering. */
export function createUsageSync(ports: UsageSyncPorts) {
  const environment = {
    active: ports.active,
    ...(ports.clock ? { clock: ports.clock } : {}),
    ...(ports.recovery ? { recovery: ports.recovery } : {}),
  };
  const snapshot = createRecoveringRead({
    ...environment,
    resource: "usage_snapshot",
    fallback: "Could not load usage.",
    read: ports.readSnapshot,
    accept: () => {},
    onFailure: ports.snapshotFailure,
  });
  const executors = createRecoveringRead({
    ...environment,
    resource: "usage_executors",
    fallback: "Could not load usage Machines.",
    read: ports.readExecutors,
    accept: ports.acceptExecutors,
    onFailure: ports.executorsFailure,
  });
  return {
    snapshot,
    executors,
    watch() {
      const stopSnapshot = snapshot.watch();
      const stopExecutors = executors.watch();
      return () => {
        stopSnapshot();
        stopExecutors();
        snapshot.reset();
        executors.reset();
      };
    },
    async read() {
      await Promise.all([snapshot.load(), executors.load()]);
    },
    async invalidate() {
      await Promise.all([snapshot.invalidate(), executors.invalidate()]);
    },
  };
}

/** Show a schedule only when the Controller reported a future time. A stale
 * copy of refresh progress or an overdue timestamp is not a live countdown. */
export function usageScheduleStatus(
  snapshot: UsageSnapshot | null,
  refreshing: boolean,
  issues: readonly (ClientFailure | undefined)[],
  now: number,
  accounts: readonly {next_refresh_at_ms?: number}[] = [],
): string | undefined {
  if (issues.some(isTransientFailure)) return "Waiting for connection";
  if (issues.some(Boolean)) return "Could not read current usage";
  if (refreshing) return "Refreshing…";
  // Named accounts have independent schedules. A legacy aggregate still
  // takes precedence when present. Never extrapolate from the last reading.
  let next = snapshot?.next_refresh_at_ms;
  if (!next) {
    for (const account of accounts) {
      const at = account.next_refresh_at_ms;
      if (at && Number.isSafeInteger(at) && at > 0 && (!next || at < next)) next = at;
    }
  }
  if (next === undefined || !Number.isSafeInteger(next) || next <= 0) return undefined;
  if (next <= now) return "Refresh delayed";
  return `Next refresh in ${Math.ceil((next - now) / 60_000)}m`;
}

/** A failed HTTP read must not relabel the saved observation as fresh even
 * if it was recent. Keep its actual observation time and the account's own
 * collection error, separate from the global connectivity notice. */
export function receivedUsageFreshness(
  usage: ProviderUsage,
  now: number,
  refreshing: boolean,
  historical: boolean,
): UsageFreshness | undefined {
  const value = usageFreshness(usage, now, refreshing && !historical);
  return value && historical
    ? { ...value, label: `Cached · ${value.label}`, tone: "stale" }
    : value;
}
