// The owner's browser index and standalone controls on Desktop and Mobile: one refresh
// shared by the Create dialog, the Sessions tree and the workspace tile,
// refreshed after every local mutation, on focus and every 30 s while visible.
import { heldReason } from "../service/serviceFunctions";
import { useEffect, useSyncExternalStore } from "react";
import { lowPriorityPoll } from "../network/bandwidth";
import { PREFERENCES_CHANGED } from "../aboutPreferences";
import { documentNotice } from "../documents/DocumentNotifications";
import {
  type BrowserIndexRow,
  browserIndex,
  type StandaloneBrowserList,
  listBrowsers,
} from "./api";

export type BrowserListState =
  | { readonly status: "unknown" }
  | { readonly status: "unavailable" }
  | {
      readonly status: "ready";
      readonly list: StandaloneBrowserList;
      readonly index?: BrowserIndexRow[] | undefined;
      readonly indexReady?: boolean;
    };

let current: BrowserListState = { status: "unknown" };
const listeners = new Set<() => void>();
let inflight: Promise<void> | null = null;
let users = 0;
let stopPolling: (() => void) | undefined;

function publish(next: BrowserListState): void {
  current = next;
  for (const listener of listeners) listener();
}

/** The standalone list owns general membership, labels and lifecycle state.
 * Only reuse index metadata for the same browser on the same Machine. */
export function browserReads(
  list: StandaloneBrowserList,
  index: BrowserIndexRow[] | undefined,
  previous: BrowserListState,
): Extract<BrowserListState, { status: "ready" }> {
  const metadata = index ?? (previous.status === "ready" ? previous.index : undefined) ?? [];
  const accounts = metadata.filter((item) => item.origin !== "general");
  const general = new Map(
    metadata.filter((item) => item.origin === "general").map((item) => [item.id, item]),
  );
  const rows = list.browsers.map((row): BrowserIndexRow => {
    const machine_id = row.machine_id;
    const guarded =
      list.capable_machines.find((m) => m.machine_id === machine_id)?.guarded ??
      general.get(row.browser_id)?.machines.find((m) => m.machine_id === machine_id)?.guarded ??
      false;
    return {
      origin: "general",
      id: row.browser_id,
      label: row.label,
      machines: [{ machine_id, guarded }],
      folder_id: row.folder_id,
      state: row.state?.state ?? null,
      deleting: row.deleting,
      pinned: false,
      pinned_machine: null,
      accounts: [],
    };
  });
  return { status: "ready", list, index: [...accounts, ...rows], indexReady: index !== undefined };
}

export function refreshBrowsers(): Promise<void> {
  inflight ??= Promise.allSettled([listBrowsers(), browserIndex()])
    .then(([list, index]) => {
      if (list.status === "rejected") {
        publish(current.status === "ready" ? current : { status: "unavailable" });
        return;
      }
      publish(
        browserReads(list.value, index.status === "fulfilled" ? index.value : undefined, current),
      );
    })
    .finally(() => {
      inflight = null;
    });
  return inflight;
}

/** Refresh without awaiting it (the read itself never rejects). */
export function refreshBrowsersSoon(): void {
  refreshBrowsers().catch((error: Error) => documentNotice(error.message));
}

function accountInventoryChanged(event: Event): void {
  const scopes = (event as CustomEvent<Record<string, number> | undefined>).detail;
  if (
    !scopes ||
    Object.hasOwn(scopes, "provider_accounts") ||
    Object.hasOwn(scopes, "subscriptions")
  ) {
    // A read already started before the mutation cannot confirm its effect.
    if (inflight)
      inflight.then(refreshWhenVisible).catch((error: Error) => documentNotice(error.message));
    else refreshWhenVisible();
  }
}

function refreshWhenVisible(): void {
  if (globalThis.document?.visibilityState !== "hidden") refreshBrowsersSoon();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** The shared list; mounting the first user starts its refresh. */
export function useStandaloneBrowsers(enabled = true): BrowserListState {
  useEffect(() => {
    if (!enabled) return undefined;
    users += 1;
    if (users === 1) {
      refreshBrowsersSoon();
      globalThis.addEventListener("focus", refreshWhenVisible);
      globalThis.addEventListener(PREFERENCES_CHANGED, accountInventoryChanged);
      stopPolling = lowPriorityPoll(refreshBrowsers, 30_000);
    }
    return () => {
      users -= 1;
      if (users === 0) {
        globalThis.removeEventListener("focus", refreshWhenVisible);
        globalThis.removeEventListener(PREFERENCES_CHANGED, accountInventoryChanged);
        stopPolling?.();
      }
    };
  }, [enabled]);
  return useSyncExternalStore(
    subscribe,
    () => current,
    () => current,
  );
}

/** Creating is offered only when the Service gate is open. */
export function browsersCreatable(state: BrowserListState): boolean {
  // Held in its place while the new Matrix has no browsers.
  if (heldReason("page.browsers")) return true;
  return state.status === "ready" && state.list.gate === "enabled";
}
