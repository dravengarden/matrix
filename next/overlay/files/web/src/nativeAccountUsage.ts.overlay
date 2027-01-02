import { jsonValueEqual } from "./sessionIdentity";
import { apiFetchStatus } from "./api/httpClient";
import { useEffect, useSyncExternalStore } from "react";
import {
  type ClientFailure, classifyMutationFailure, controllerReadSignal, createRecoveringRead,
  expectRecoveryHttpOk, readControllerJson,
} from "./networkRecovery";
import { productSyncPrincipal } from "./productSyncIdentity";
import { productSessionSignal } from "./productSessionEnd";
import { lowPriorityInterval } from "./network/bandwidth";
import type { ProviderUsage } from "./usageLimits";

export interface NativeAccountUsage {
  passive?: unknown;
  verified_pools?: Record<string,string>;
  account_id: string;
  provider_id: string;
  machine_id?: string;
  available?: boolean;
  /** A verified native login exists, whether or not usage is collected. */
  signed_in?: boolean;
  usage?: ProviderUsage | null;
  refreshing: boolean;
  reason?: string;
  message?: string;
  next_refresh_at_ms?: number;
  /** The Service can spend this account's banked resets now (native
   * Claude, portable Codex with a verified identity). */
  resets_supported?: boolean;
  /** False where a reset is only used at once. Absent means it may be scheduled. */
  reset_scheduling?: false;
  /** Why it cannot, with a fixed message (only while it cannot). */
  reset_unavailable_reason?: string;
  reset_unavailable_message?: string;
  /** The owner's scheduled banked reset of this account. */
  reset_schedule?: { fire_at_ms: number };
  /** Why scheduled resets do not run now, or why the last one is gone. */
  reset_notice?: { kind: "paused" | "withdrawn"; message: string };
}

const empty: { accounts: NativeAccountUsage[]; error: string; issue: ClientFailure | undefined } = {
  accounts: [], error: "", issue: undefined,
};
let snapshot = empty;
let snapshotOwner: string | undefined;
let lastRevision: number | undefined;
let stopPolling: (() => void) | undefined;
let stopRecovery: (() => void) | undefined;
const listeners = new Set<() => void>();
function current() {
  return snapshotOwner === productSyncPrincipal() && !productSessionSignal().aborted ? snapshot : empty;
}
function publish() {
  for (const listener of listeners) listener();
}

// Recovering reads call accept and then onFailure(undefined) on success.
// Publish the result and the cleared error together, at most once.
let accepted: NativeAccountUsage[] | undefined;
function settleUsage(issue: ClientFailure | undefined) {
  const previous = current();
  const accounts = accepted ?? previous.accounts;
  accepted = undefined;
  if (snapshotOwner === productSyncPrincipal() && jsonValueEqual(previous.accounts, accounts) &&
    jsonValueEqual(previous.issue, issue)) return;
  snapshot = { accounts, error: issue?.message ?? "", issue };
  snapshotOwner = productSyncPrincipal();
  publish();
}

/** Every mounted surface shares one owner-scoped read and refresh state.
 * Failed reads retain the last observations (including their original times). */
const reader = createRecoveringRead({
  resource: "native_account_usage",
  fallback: "Could not load account usage",
  active: () => !!productSyncPrincipal() && !productSessionSignal().aborted,
  async read() {
    const value = await readControllerJson<{ accounts: NativeAccountUsage[] }>("/api/provider-accounts/usage", "Could not load account usage");
    if (!Array.isArray(value.accounts)) throw new Error("Account usage is not available from this Service.");
    return value.accounts;
  },
  accept(accounts) { accepted = accounts; },
  onFailure: settleUsage,
});

function changed(event: Event) {
  if ((event as CustomEvent<string>).detail === productSyncPrincipal()) void reader.invalidate();
}
function clear() {
  reader.reset();
  snapshot = empty;
  snapshotOwner = undefined;
  lastRevision = undefined;
  publish();
}
function subscribe(listener: () => void) {
  if (listeners.size === 0) {
    window.addEventListener("cowboy:account-usage-changed", changed);
    productSessionSignal().addEventListener("abort", clear, { once: true });
    stopRecovery = reader.watch();
    stopPolling = lowPriorityInterval(() => {
      // Failed reads have their own bounded recovery backoff, or a definite
      // refusal. Do not start a second retry lane on the periodic poll.
      if (!current().issue) void reader.load();
    }, 30_000);
  }
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) {
      stopPolling?.();
      stopRecovery?.();
      stopRecovery = undefined;
      window.removeEventListener("cowboy:account-usage-changed", changed);
      productSessionSignal().removeEventListener("abort", clear);
      lastRevision = undefined;
    }
  };
}
async function refresh(id: string): Promise<void> {
  const lifetime = productSessionSignal();
  try {
    const response = await apiFetchStatus(`/api/provider-accounts/${encodeURIComponent(id)}/usage`, {
      method: "POST", signal: controllerReadSignal(lifetime),
    });
    await expectRecoveryHttpOk(response, "Could not refresh account usage");
  } catch (cause) {
    const issue = classifyMutationFailure(cause, "Could not refresh account usage");
    // Recheck the Controller's state, not the mutation. A lost response may
    // follow an accepted collection request.
    if (!lifetime.aborted && issue.kind === "outcome_unknown") void reader.load();
    throw new Error(issue.message, { cause });
  }
  if (!lifetime.aborted) await reader.invalidate();
}

export function useNativeAccountUsage(revision?: number) {
  const value = useSyncExternalStore(subscribe, current, () => empty);
  useEffect(() => {
    if (revision !== undefined && (revision !== lastRevision || snapshotOwner !== productSyncPrincipal())) {
      lastRevision = revision;
      void reader.invalidate();
    }
  }, [revision]);
  return { ...value, read: reader.load, load: reader.invalidate, refresh };
}

const meta = import.meta;
if (import.meta.env?.NODE_ENV === "test" && "require" in meta && typeof meta.require === "function") {
  const { test } = meta.require("bun:test");
  const { assertEquals } = meta.require("../../tools/test-assert.ts");
  test("[ci-count] unchanged native usage polls emit no additional snapshots", () => {
    let emissions = 0;
    const observe = () => { emissions++; };
    const saved = snapshot, owner = snapshotOwner;
    listeners.add(observe);
    try {
      const account = { account_id: "test", provider_id: "fixture", refreshing: true };
      accepted = [account];
      settleUsage(undefined);
      const first = snapshot;
      accepted = [{ ...account }];
      settleUsage(undefined);
      assertEquals([emissions, snapshot === first], [1, true]);
      accepted = [{ ...account, refreshing: false }];
      settleUsage(undefined);
      assertEquals(emissions, 2);
    } finally {
      listeners.delete(observe);
      snapshot = saved;
      snapshotOwner = owner;
    }
  });
}
