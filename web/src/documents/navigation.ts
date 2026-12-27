import { heldReason } from "../service/serviceFunctions";
import { productSyncPrincipal } from "../productSyncIdentity";
import { readDualStorage, removeDualStorage, writeDualStorage } from "../storageCompat";
import { useSyncExternalStore } from "react";

/** The Drafts address. A page that holds Drafts treats it like no address. */
export function isDraftsHash(hash: string): boolean {
  return !heldReason("page.drafts") && /^#drafts(?:\/|$)/.test(hash);
}

let restoredFor: string | undefined;
function selectionKeys(): { canonical: string; legacy: string } | undefined {
  const principal = productSyncPrincipal();
  return principal
    ? {
        canonical: `matrix.workspaceDocument.${principal}`,
        legacy: `cowboy.workspaceDocument.${principal}`,
      }
    : undefined;
}
function remember(id: string | null): void {
  const keys = selectionKeys();
  if (!keys) return;
  if (id) writeDualStorage(keys.canonical, id);
  else removeDualStorage(keys.canonical);
}
function restoreSelection(): void {
  if (heldReason("page.drafts")) return;
  const keys = selectionKeys();
  if (!keys || restoredFor === keys.canonical) return;
  restoredFor = keys.canonical;
  if (
    globalThis.location.hash ||
    new URLSearchParams(globalThis.location.search).has("session")
  ) return;
  const id = readDualStorage(keys.canonical, keys.legacy);
  if (id && /^[A-Za-z0-9_-]{1,128}$/.test(id)) {
    globalThis.location.hash = `drafts/${id}`;
  }
}

function subscribe(listener: () => void): () => void {
  const changed = (): void => {
    if (!isDraftsHash(globalThis.location.hash)) remember(null);
    listener();
  };
  globalThis.addEventListener("hashchange", changed);
  return () => globalThis.removeEventListener("hashchange", changed);
}
function route(): string {
  return globalThis.location?.hash ?? "";
}
export function useDraftRoute(): { active: boolean; id: string | null } {
  restoreSelection();
  const hash = useSyncExternalStore(subscribe, route, () => "");
  const match = isDraftsHash(hash) ? /^#drafts(?:\/([A-Za-z0-9_-]{1,128}))?$/.exec(hash) : null;
  return { active: match !== null, id: match?.[1] ?? null };
}
export function openDrafts(id?: string): void {
  if (heldReason("page.drafts")) return;
  if (id) remember(id);
  globalThis.location.hash = id ? `drafts/${id}` : "drafts";
}
export function leaveDrafts(): void {
  remember(null);
  globalThis.location.hash = "";
}
