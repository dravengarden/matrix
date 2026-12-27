// Machine browsers (chg-9c8gx3) as Desktop workspace items: the
// `browser:<id>` tab key and the `#browser/<id>` route, like Evals and
// sidebar Docs. Never a Session id, `draft:` or `pinned_doc:` key.
import { heldReason } from "../service/serviceFunctions";
import { useSyncExternalStore } from "react";
import type { SharedBrowser } from "../machineBrowser/shareRules";
import type { BrowserIndexRow } from "./api";

export const BROWSER_KEY_PREFIX = "browser:";
const HASH_PREFIX = "#browser/";
const ID =
  /^(?:brw-[0-9a-hjkmnp-tv-z]{6}|(?:account|shared)\/[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12})$/;

export function workspaceId(row: { origin: "account" | "shared" | "general"; id: string }): string {
  return row.origin === "general" ? row.id : `${row.origin}/${row.id}`;
}

export const OPEN_CARD_BROWSER = "cowboy:open-card-browser";

export interface SharedCard {
  account: string;
  revision: number;
}

/** Keep one workspace key per share. Only a card navigation carries a
 * particular member and revision, including through history traversal. */
export function cardRoute(account: string, share?: Pick<SharedBrowser, "share_id" | "revision">) {
  return share
    ? `shared/${share.share_id}?member=${account}&revision=${share.revision}`
    : `account/${account}`;
}

/** Desktop consumes the request. Mobile keeps the card's sheet. */
export function openCardBrowser(account: string, share?: SharedBrowser): boolean {
  return !globalThis.dispatchEvent(
    new CustomEvent(OPEN_CARD_BROWSER, {
      cancelable: true,
      detail: { route: cardRoute(account, share) },
    }),
  );
}

export function parseBrowserRoute(route: string): { id: string; card?: SharedCard } | null {
  if (ID.test(route)) return { id: route };
  const match = /^(shared\/[^?]+)\?member=([^&]+)&revision=([0-9]+)$/.exec(route);
  if (!match) return null;
  const [, id, account, version] = match;
  const revision = Number(version);
  if (
    !id ||
    !account ||
    !ID.test(id) ||
    !ID.test(`account/${account}`) ||
    !Number.isSafeInteger(revision)
  )
    return null;
  return { id, card: { account, revision } };
}

export function cardMatches(row: BrowserIndexRow, card: SharedCard): boolean {
  return (
    row.origin === "shared" &&
    row.revision === card.revision &&
    row.accounts.some((member) => member.id === card.account)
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
  return parseBrowserRoute(hash.slice(HASH_PREFIX.length))?.id ?? null;
}

export function isBrowserHash(hash: string): boolean {
  return !heldReason("page.browsers") && browserHashId(hash) !== null;
}

const readHash = () => globalThis.location?.hash ?? "";
function subscribeHash(listener: () => void) {
  globalThis.addEventListener("hashchange", listener);
  return () => globalThis.removeEventListener("hashchange", listener);
}

/** The browser on screen, from the route. */
export function useBrowserRoute(): string | null {
  const id = browserHashId(useSyncExternalStore(subscribeHash, readHash, () => ""));
  return heldReason("page.browsers") ? null : id;
}

export function useSharedCard(id: string): SharedCard | undefined {
  const hash = useSyncExternalStore(subscribeHash, readHash, () => "");
  const route = hash.startsWith(HASH_PREFIX)
    ? parseBrowserRoute(hash.slice(HASH_PREFIX.length))
    : null;
  return route?.id === id ? route.card : undefined;
}

export function openBrowserWorkspace(route: string): void {
  if (heldReason("page.browsers")) return;
  if (readHash() !== HASH_PREFIX + route) globalThis.location.hash = `browser/${route}`;
}

export function leaveBrowserWorkspace(): void {
  if (isBrowserHash(readHash())) globalThis.location.hash = "";
}
