// The owner's browser index and standalone controls on Desktop and Mobile: one refresh
// shared by the Create dialog, the Sessions tree and the workspace tile,
// refreshed after every local mutation, on focus and every 30 s while visible.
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

export function refreshBrowsers(): Promise<void> {
  inflight ??= Promise.all([
    listBrowsers(),
    browserIndex().catch(() => (current.status === "ready" ? current.index : undefined)),
  ])
    .then(
      ([list, index]) => publish({ status: "ready", list, index }),
      // A Controller without the routes (404) or a closed session: no entry points.
      () => publish(current.status === "ready" ? current : { status: "unavailable" }),
    )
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
  return state.status === "ready" && state.list.gate === "enabled";
}
