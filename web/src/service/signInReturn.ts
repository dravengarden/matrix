/** The session of a tapped notice, kept while the window is at the sign-in. The
 * answer always comes back to `/`, so the server never takes an address. */
const KEY = "matrix:sign-in-return";
const PLACE = /^\?session=[A-Za-z0-9_-]{1,160}(?:#(?:input|task)=[A-Za-z0-9%._~-]{1,512})?$/;

/** The part of an address that opens a session, or null when it names none. */
function place(search: string, hash: string): string | null {
  const session = new URLSearchParams(search).get("session");
  if (session === null) return null;
  const at = `?session=${session}`;
  return [at + hash, at].find((one) => PLACE.test(one)) ?? null;
}

export function rememberSignInReturn(
  current: Pick<Location, "search" | "hash"> = location,
  storage?: Pick<Storage, "setItem" | "removeItem">,
): void {
  try {
    const target = storage ?? sessionStorage;
    const at = place(current.search, current.hash);
    if (at === null) target.removeItem(KEY);
    else target.setItem(KEY, at);
  } catch {
    // Without storage the sign-in still works and opens the start page.
  }
}

/** Once per load, before the app reads its address. */
export function restoreSignInReturn(
  current: Pick<Location, "pathname" | "search" | "hash"> = location,
  navigation: Pick<History, "state" | "replaceState"> = history,
  storage?: Pick<Storage, "getItem" | "removeItem">,
): void {
  try {
    const target = storage ?? sessionStorage;
    const at = target.getItem(KEY);
    target.removeItem(KEY);
    if (at === null || !PLACE.test(at)) return;
    if (current.pathname === "/" && current.search === "" && current.hash === "")
      navigation.replaceState(navigation.state, "", "/" + at);
  } catch {
    // The start page opens.
  }
}
