import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import config from "./vite.config";

test("new-only copy covers both startup errors and both system session layouts", () => {
  const plugin = config.plugins?.flat().find((p) => p && "name" in p && p.name === "matrix-product-name");
  if (!plugin || !("transform" in plugin) || typeof plugin.transform !== "function")
    throw Error("missing Matrix display name transform");
  const root = resolve(import.meta.dir, "src");
  const counts = new Map([
    ["auth/ProductAuthGate.tsx", 2],
    ["setup/MachineSetupPage.tsx", 1],
    ["auth/DeviceAuthorizationPage.tsx", 1],
    ["app/AppMainPaneBody.tsx", 2],
    ["MachineProjects.tsx", 1],
    ["settings/v4/OperationalSections.tsx", 1],
    ["integration/CowboyIntegrationSettings.tsx", 1],
  ]);
  for (const file of new Bun.Glob("**/*.tsx").scanSync({ cwd: root })) {
    if (/Browser|Fixture|\.test\./.test(file)) continue;
    const path = resolve(root, file);
    const source = readFileSync(path, "utf8");
    if (!/cowboy/i.test(source)) continue;
    const result = Reflect.apply(plugin.transform, {}, [source, path]) ?? source;
    const guards = /globalThis\.matrixOnlyNew === true \? ("[^"]*") : ("[^"]*")/g;
    const original = result.replace(guards, "$2");
    const current = result.replace(guards, "$1");
    if (counts.has(file)) {
      expect([...result.matchAll(guards)].length, file).toBe(counts.get(file));
      expect(original, file).toMatch(/"[^"]*cowboy/i);
      counts.delete(file);
    }
    // Check literal JSX and accessible labels even on newly added pages.
    const copy = current.replaceAll("cowboy register", "").replaceAll(".cowboy-plugin", "");
    expect(copy, file).not.toMatch(/>[^<>{}"\x60]*\bcowboy\b[^<>{}"\x60]*<|(?:aria-label|title|alt|placeholder|label)="[^"]*\bcowboy\b/i);
    if (file === "setup/MachineSetupPage.tsx") expect(current).toContain("cowboy register {globalThis.location.origin}");
    if (file === "auth/ProductAuthGate.tsx") {
      expect(current.match(/\{"Matrix"\}/g)).toHaveLength(2);
      expect(current).toContain("cowboy-passkey-setup-dismissed:");
    }
  }
  expect([...counts.keys()]).toEqual([]);
});
