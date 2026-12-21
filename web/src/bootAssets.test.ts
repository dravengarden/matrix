import { test } from "bun:test";
import { assertEquals, assertThrows } from "../../tools/test-assert.ts";
import { bootAssetPaths, checkedBootAssets } from "../bootAssets";

test("boot closure includes Desktop cockpit, recovery facades and their JS/CSS dependencies", () => {
  const chunk = (name: string, facadeModuleId: string | null, imports: string[] = [], css: string[] = [], modules: Record<string, unknown> = {}) => ({
    fileName: `assets/${name}.js`,
    facadeModuleId,
    imports: imports.map((dependency) => `assets/${dependency}.js`),
    modules,
    viteMetadata: { importedCss: new Set(css.map((style) => `assets/${style}.css`)) },
  });
  assertEquals(bootAssetPaths([
    chunk("Desktop", "/src/desktop/DesktopApp.tsx", ["shared"]),
    chunk("Mobile", "/src/mobile/MobileApp.tsx", ["shared"]),
    // The nested lazy chunk is not in DesktopApp's static imports.
    chunk("cockpit", "/src/desktop/tiling/DesktopCockpitShell.tsx", ["shared", "stage"], ["cockpit"]),
    chunk("renamed-recovery-facade", "/src/desktop/tiling/DesktopCockpitShell.tsx?bundle-recovery", ["stage"]),
    chunk("shared", null),
    chunk("stage", null, [], ["stage"]),
    chunk("merged-desktop-recovery", null, ["stage"], [], { "/src/desktop/DesktopApp.tsx?bundle-recovery": {} }),
    chunk("optional-review", "/src/desktop/DesktopReviewView.tsx"),
  ]), [
    "/assets/Desktop.js",
    "/assets/Mobile.js",
    "/assets/cockpit.css",
    "/assets/cockpit.js",
    "/assets/merged-desktop-recovery.js",
    "/assets/renamed-recovery-facade.js",
    "/assets/shared.js",
    "/assets/stage.css",
    "/assets/stage.js",
  ]);
});

const facade = (name: string, facadeModuleId: string | null, imports: string[] = []) => ({
  fileName: `assets/${name}.js`,
  facadeModuleId,
  imports: imports.map((dependency) => `assets/${dependency}.js`),
  modules: {},
});

test("the emitted boot list carries the lazy recovery facades an offline retry imports", () => {
  assertEquals(checkedBootAssets([
    facade("main-1", "/index.html", ["core"]),
    facade("core", null),
    facade("Mobile", "/src/mobile/MobileApp.tsx", ["core"]),
    facade("MobileRecovery", "/src/mobile/MobileApp.tsx?bundle-recovery", ["core"]),
  ]), ["/assets/Mobile.js", "/assets/MobileRecovery.js", "/assets/core.js"]);
});

test("a recovery facade the entry imports statically still fails the build", () => {
  assertThrows(() => checkedBootAssets([
    facade("main-1", "/index.html", ["MobileRecovery"]),
    facade("MobileRecovery", "/src/mobile/MobileApp.tsx?bundle-recovery"),
  ]), Error, "Eager recovery facade");
});
