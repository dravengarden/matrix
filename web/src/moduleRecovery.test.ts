import { readFile } from "node:fs/promises";
import { test } from "../../next/gui/fixture/time.ts";
import { loadSurface } from "./surfaceLoad";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import {
  forcedBundleRecoveryUrl,
  isBundleRecoveryUrl,
  isModuleLoadError,
  latestBundleRecoveryUrl,
  settledBundleRecoveryUrl,
} from "./moduleRecovery.ts";

test("recognizes browser module and lazy chunk load failures", () => {
  for (const message of [
    "Importing a module script failed.",
    "Failed to fetch dynamically imported module: /assets/DesktopApp-old.js",
    "error loading dynamically imported module",
    "Loading chunk 42 failed",
    "Unable to preload CSS for /assets/cockpit.css",
  ]) {
    assertEquals(isModuleLoadError(new TypeError(message)), true, message);
  }
});

test("does not treat ordinary render failures as stale bundles", () => {
  assertEquals(isModuleLoadError(new Error("Cannot read properties of undefined")), false);
});

test("mobile recovery probes the deployed entry before cache-busting navigation", async () => {
  const requests: { url: string; init?: RequestInit }[] = [];
  const recoveryUrl = await latestBundleRecoveryUrl(
    "https://cowboy.example/?session=one",
    "https://cowboy.example",
    (input, init) => {
      const url = String(input);
      requests.push({ url, init });
      if (url.includes("cowboy-recover-probe")) {
        return Promise.resolve(
          new Response('<script type="module" src="/assets/index-fresh.js"></script>', {
            status: 200,
            headers: { "content-type": "text/html" },
          }),
        );
      }
      return Promise.resolve(
        new Response("export {};", {
          status: 200,
          headers: { "content-type": "text/javascript" },
        }),
      );
    },
    () => 1234,
  );

  assertEquals(recoveryUrl, "https://cowboy.example/?session=one&cowboy-recover=1234");
  assertEquals(
    requests.map((request) => request.url),
    [
      "https://cowboy.example/?cowboy-recover-probe=1234",
      "https://cowboy.example/assets/index-fresh.js",
    ],
  );
  assertEquals(
    requests.every((request) => request.init?.cache === "no-store"),
    true,
  );
});

test("mobile recovery stays put when the deployed entry is unavailable", async () => {
  const recoveryUrl = await latestBundleRecoveryUrl(
    "https://cowboy.example/",
    "https://cowboy.example",
    (input) =>
      Promise.resolve(
        String(input).includes("cowboy-recover-probe")
          ? new Response('<script type="module" src="/assets/index-missing.js"></script>', {
              status: 200,
            })
          : new Response("missing", { status: 404 }),
      ),
    () => 5678,
  );
  assertEquals(recoveryUrl, undefined);
});

test("manual recovery always cache-busts the current top-level URL", () => {
  assertEquals(
    forcedBundleRecoveryUrl(
      "https://cowboy.example/?session=one&cowboy-recover=old#drafts",
      () => 9012,
    ),
    "https://cowboy.example/?session=one&cowboy-recover=9012#drafts",
  );
});

test("recovery navigation is visible to the module loader", () => {
  assertEquals(isBundleRecoveryUrl("https://cowboy.example/?cowboy-recover=9012"), true);
  assertEquals(isBundleRecoveryUrl("https://cowboy.example/?session=one"), false);
});

test("a loaded recovery document drops its marker and keeps the rest of the URL", () => {
  const page = "https://matrix.example/?session=one#drafts";
  assertEquals(settledBundleRecoveryUrl(forcedBundleRecoveryUrl(page)), page);
  assertEquals(
    settledBundleRecoveryUrl(forcedBundleRecoveryUrl("https://matrix.example/?matrix-recover=1")),
    "https://matrix.example/",
  );
  assertEquals(settledBundleRecoveryUrl(page), undefined);
});

test("mobile settles the recovery marker only after its surface module loaded", async () => {
  const entry = await readFile(new URL("./main.tsx", import.meta.url), "utf8");
  const mobile = entry.slice(entry.indexOf("function loadMobile("), entry.indexOf("function Root()"));
  assertEquals(mobile.includes('import("./mobile/MobileApp")'), true);
  assertEquals(
    mobile.indexOf("settledBundleRecoveryUrl(") > mobile.indexOf('import("./mobile/MobileApp")'),
    true,
  );
});

test("mobile error recovery replaces the URL instead of reloading stale WKWebView HTML", async () => {
  const boundary =
    (await readFile(new URL("./AppErrorBoundary.tsx", import.meta.url), "utf8")) +
    "\n" +
    (await readFile(new URL("./bundleRecovery.ts", import.meta.url), "utf8"));
  assertEquals(boundary.includes("completeStoredShell("), true);
  assertEquals(boundary.includes("if (force)"), true);
  assertEquals(boundary.includes("forcedBundleRecoveryUrl("), true);
  assertEquals(boundary.includes('markClientReloadIntent("module_error_manual_retry")'), true);
  assertEquals(boundary.includes("globalThis.location.replace(target)"), true);
  assertEquals(boundary.includes("globalThis.location.reload()"), false);
  assertEquals(boundary.includes("Checking update…"), true);
  assertEquals(boundary.includes("Retry update"), true);
});

test("mobile recovery uses a distinct Vite module identity", async () => {
  const entry = await readFile(new URL("./main.tsx", import.meta.url), "utf8");
  assertEquals(entry.includes('import("./mobile/MobileApp?bundle-recovery")'), true);
  assertEquals(entry.includes("isBundleRecoveryUrl(globalThis.location.href)"), true);
});

test("Desktop recovery selects distinct outer and cockpit Vite identities and settles from the cockpit", async () => {
  const [entry, app, desktop, cockpit] = await Promise.all(
    ["main.tsx", "App.tsx", "desktop/DesktopApp.tsx", "desktop/tiling/DesktopCockpitShell.tsx"].map((path) =>
      readFile(new URL(path, import.meta.url), "utf8")
    ),
  );
  assertEquals(entry!.includes('import("./desktop/DesktopApp?bundle-recovery")'), true);
  assertEquals(app!.includes('import("./desktop/tiling/DesktopCockpitShell?bundle-recovery")'), true);
  assertEquals(app!.includes("isBundleRecoveryUrl(globalThis.location.href)"), true);
  assertEquals(desktop!.includes("__cowboyDesktopBootReady"), false);
  assertEquals(cockpit!.includes('"__matrixDesktopBootReady"'), true);
  assertEquals(cockpit!.includes('"__cowboyDesktopBootReady"'), true);
});

test("an import that never settles fails once the stored app is complete", async () => {
  const answers = [false, false, true];
  const error = await loadSurface(() => new Promise<string>(() => undefined), () => Promise.resolve(answers.shift() === true), 1, 1)
    .catch((error: Error) => error);
  assert(error instanceof Error && isModuleLoadError(error));
  assertEquals(answers, []);
});
test("a slow import is not given up while files are missing", async () => {
  let asked = 0;
  const slow = new Promise<string>((resolve) => setTimeout(() => resolve("app"), 40));
  assertEquals(await loadSurface(() => slow, () => { asked++; return Promise.resolve(false); }, 1, 1), "app");
  assert(asked > 1);
});
