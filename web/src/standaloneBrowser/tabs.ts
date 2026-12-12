// Standalone browsers (chg-9c8gx3) in the Desktop workspace tabs: the
// routed browser, its tab title and whether a `browser:` tab still exists.
import { useCallback, useMemo } from "react";
import { browserIdOf, browserKey, useBrowserRoute } from "./route";
import { useStandaloneBrowsers } from "./store";

export function useStandaloneBrowserTabs(surface: "desktop" | "touch") {
  const route = useBrowserRoute();
  const browsers = useStandaloneBrowsers(surface === "desktop");
  const titles = useMemo(
    () =>
      new Map(
        browsers.status === "ready"
          ? browsers.list.browsers.map((row) => [browserKey(row.browser_id), row.label] as const)
          : [],
      ),
    [browsers],
  );
  /** `undefined` for a key that names no browser. */
  const exists = useCallback(
    (key: string): boolean | undefined => {
      const id = browserIdOf(key);
      if (!id) return undefined;
      return (
        browsers.status !== "ready" || browsers.list.browsers.some((row) => row.browser_id === id)
      );
    },
    [browsers],
  );
  return { active: surface === "desktop" ? route : null, titles, exists };
}
