// Machine browsers (chg-9c8gx3) as Desktop workspace items: the
// `browser:<id>` tab key and the `#browser/<id>` route, like Evals and
// sidebar Docs. Never a Session id, `draft:` or `pinned_doc:` key.
import { useSyncExternalStore } from "react";

export const BROWSER_KEY_PREFIX = "browser:";
const HASH_PREFIX = "#browser/";
const ID =
  /^(?:brw-[0-9a-hjkmnp-tv-z]{6}|(?:account|shared)\/[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12})$/;

export function workspaceId(row: { origin: "account" | "shared" | "general"; id: string }): string {
  return row.origin === "general" ? row.id : `${row.origin}/${row.id}`;
}

export const OPEN_CARD_BROWSER = "cowboy:open-card-browser";

/** Desktop consumes the request. Mobile keeps the card's sheet. */
export function openCardBrowser(account: string, share?: string): boolean {
  const id = share
    ? workspaceId({ origin: "shared", id: share })
    : workspaceId({ origin: "account", id: account });
  return !globalThis.dispatchEvent(
    new CustomEvent(OPEN_CARD_BROWSER, { cancelable: true, detail: { id } }),
  );
}

export function browserKey(id: string): string {
  return `${BROWSER_KEY_PREFIX}${id}`;
}

/** The browser id a workspace key names, else `null`. */
export function browserIdOf(key: string | null | undefined): string | null {
  if (!key?.startsWith(BROWSER_KEY_PREFIX)) return null;
  const id = key.slice(BROWSER_KEY_PREFIX.length);
  return ID.test(id) ? id : null;
}

export function browserHashId(hash: string): string | null {
  if (!hash.startsWith(HASH_PREFIX)) return null;
  const id = hash.slice(HASH_PREFIX.length);
  return ID.test(id) ? id : null;
}

export function isBrowserHash(hash: string): boolean {
  return browserHashId(hash) !== null;
}

const readHash = () => globalThis.location?.hash ?? "";
function subscribeHash(listener: () => void) {
  globalThis.addEventListener("hashchange", listener);
  return () => globalThis.removeEventListener("hashchange", listener);
}

/** The browser on screen, from the route. */
export function useBrowserRoute(): string | null {
  return browserHashId(useSyncExternalStore(subscribeHash, readHash, () => ""));
}

export function openBrowserWorkspace(id: string): void {
  if (browserHashId(readHash()) !== id) globalThis.location.hash = `browser/${id}`;
}

export function leaveBrowserWorkspace(): void {
  if (isBrowserHash(readHash())) globalThis.location.hash = "";
}
