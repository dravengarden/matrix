import { apiFetchText, apiAcceptStatus } from "./api/httpClient";
import { moduleEntryFromHtml } from "./serviceWorkerUpdates";

const MODULE_LOAD_PATTERNS =
  /(?:importing a module script failed|failed to fetch dynamically imported module|error loading dynamically imported module|chunkloaderror|loading chunk \S+ failed|unable to preload css)/i;

export function isModuleLoadError(error: Error): boolean {
  return MODULE_LOAD_PATTERNS.test(`${error.name} ${error.message}`);
}

const RECOVERY_PARAMS = ["matrix-recover", "cowboy-recover"];

export function isBundleRecoveryUrl(currentUrl: string): boolean {
  const params = new URL(currentUrl).searchParams;
  return RECOVERY_PARAMS.some((name) => params.has(name));
}

/** The URL to keep once a recovery document has loaded its surface, or
 *  `undefined` when there is nothing to remove. The marker selects a distinct
 *  module identity and a network-first navigation for ONE document; left in
 *  place it would pin every later reload to that path. */
export function settledBundleRecoveryUrl(currentUrl: string): string | undefined {
  if (!isBundleRecoveryUrl(currentUrl)) return undefined;
  const target = new URL(currentUrl);
  for (const name of RECOVERY_PARAMS) target.searchParams.delete(name);
  return target.toString();
}

export function forcedBundleRecoveryUrl(
  currentUrl: string,
  now: () => number = Date.now,
): string {
  const target = new URL(currentUrl);
  target.searchParams.set("cowboy-recover", String(now()));
  return target.toString();
}

export async function latestBundleRecoveryUrl(
  currentUrl: string,
  origin: string,
  fetchRecovery: typeof fetch,
  now: () => number = Date.now,
): Promise<string | undefined> {
  const token = String(now());
  try {
    const indexUrl = new URL("/", origin);
    indexUrl.searchParams.set("cowboy-recover-probe", token);
    const index = await fetchRecovery(indexUrl, {
      cache: "no-store",
      headers: { "x-cowboy-recovery": "bundle-probe" },
    });
    if (!index.ok) return undefined;

    const entryPath = moduleEntryFromHtml(await apiFetchText(index));
    if (!entryPath) return undefined;
    const entryUrl = new URL(entryPath, origin);
    if (entryUrl.origin !== origin) return undefined;
    const entry = await fetchRecovery(entryUrl, {
      cache: "no-store",
      headers: { "x-cowboy-recovery": "entry-probe" },
    });
    apiAcceptStatus(entry);
    if (
      !entry.ok ||
      !/(?:javascript|ecmascript)/i.test(entry.headers.get("content-type") ?? "")
    ) return undefined;

    return forcedBundleRecoveryUrl(currentUrl, () => Number(token));
  } catch {
    return undefined;
  }
}
