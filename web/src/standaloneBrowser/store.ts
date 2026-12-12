// The owner's standalone browsers as the Desktop sees them: one list read
// shared by the Create dialog, the Sessions tree and the workspace tile,
// refreshed after every local mutation, on focus and every 30 s while visible.
import { useEffect, useSyncExternalStore } from "react";
import { documentNotice } from "../documents/DocumentNotifications";
import { type StandaloneBrowserList, listBrowsers } from "./api";

export type BrowserListState =
  | { readonly status: "unknown" }
  | { readonly status: "unavailable" }
  | { readonly status: "ready"; readonly list: StandaloneBrowserList };

let current: BrowserListState = { status: "unknown" };
const listeners = new Set<() => void>();
let inflight: Promise<void> | null = null;
let users = 0;
let timer: ReturnType<typeof setInterval> | undefined;

function publish(next: BrowserListState): void {
  current = next;
  for (const listener of listeners) listener();
}

export function refreshBrowsers(): Promise<void> {
  inflight ??= listBrowsers()
    .then(
      (list) => publish({ status: "ready", list }),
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
      timer = setInterval(refreshWhenVisible, 30_000);
    }
    return () => {
      users -= 1;
      if (users === 0) {
        globalThis.removeEventListener("focus", refreshWhenVisible);
        clearInterval(timer);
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
