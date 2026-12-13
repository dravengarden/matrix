// Standalone browsers (chg-9c8gx3) in the Desktop workspace tabs: the
// routed browser, its tab title and whether a `browser:` tab still exists.
import { useCallback, useMemo } from "react";
import { browserIdOf, browserKey, useBrowserRoute } from "./route";
import { sidebarBrowsers } from "./sidebar";
import { type BrowserListState, useStandaloneBrowsers } from "./store";

/** Only the read responsible for this origin can confirm deletion. */
export function browserTabExists(
  key: string,
  browsers: BrowserListState,
  titles: ReadonlyMap<string, string>,
): boolean | undefined {
  const id = browserIdOf(key);
  if (!id) return undefined;
  if (browsers.status !== "ready" || (!id.startsWith("brw-") && !browsers.indexReady)) return true;
  return titles.has(key);
}

export function useStandaloneBrowserTabs(surface: "desktop" | "touch") {
  const route = useBrowserRoute();
  const browsers = useStandaloneBrowsers(surface === "desktop");
  const titles = useMemo(
    () =>
      new Map(
        browsers.status === "ready"
          ? sidebarBrowsers(browsers).map((row) => [browserKey(row.browser_id), row.label] as const)
          : [],
      ),
    [browsers],
  );
  /** `undefined` for a key that names no browser. */
  const exists = useCallback(
    (key: string) => browserTabExists(key, browsers, titles),
    [browsers, titles],
  );
  return { active: surface === "desktop" ? route : null, titles, exists };
}
