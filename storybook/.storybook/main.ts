import { existsSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { defineMain } from "@storybook/react-vite/node";
import { COWBOY_REVIEW_OPTIONS } from "./reviewOptions";

const storybookDir = path.dirname(fileURLToPath(import.meta.url));
const storybookRoot = path.resolve(storybookDir, "..");
const repoRoot = path.resolve(storybookRoot, "..");
const webNodeModules = path.resolve(repoRoot, "web/node_modules");

function resolveAppleDeviceAddon(): { root: string; preset: string } {
  const candidates = [
    process.env.APPLE_DEVICE_ADDON_PATH,
    path.resolve(repoRoot, "../storybook-addon-apple-device"),
    path.resolve(
      process.env.COLUMBUS_ROOT ?? path.join(os.homedir(), "columbus"),
      "projects/storybook-addon-apple-device",
    ),
  ].filter((value): value is string => Boolean(value));

  for (const candidate of candidates) {
    const preset = path.join(candidate, "dist/preset.js");
    if (existsSync(preset)) {
      return { root: candidate, preset };
    }
  }

  throw new Error(
    [
      "Could not locate built @columbus/storybook-addon-apple-device (dist/preset.js).",
      `Checked: ${candidates.join(", ")}`,
      "Build it first (`cd $COLUMBUS_ROOT/projects/storybook-addon-apple-device && npm ci && npm run build`) or set APPLE_DEVICE_ADDON_PATH.",
    ].join("\n"),
  );
}

const appleDeviceAddon = resolveAppleDeviceAddon();

/**
 * `STORYBOOK_HAWK_ROUTE=1`: this dev server is served through `hawk route`
 * (Stormbird-overlay HTTPS only) and reviewed in Storybook Canvas, which embeds
 * its preview from another origin. Storybook's dev server otherwise only allows
 * localhost to frame it and talk to it.
 */
const HAWK_ROUTE = process.env.STORYBOOK_HAWK_ROUTE === "1";

export default defineMain({
  core: {
    allowedHosts: [".columbus.stormbird.xyz"],
  },
  ...(HAWK_ROUTE ? { security: { insecureRemoteIframeEmbed: true, insecureIframeMessaging: true } } : {}),
  framework: {
    name: "@storybook/react-vite",
    options: {},
  },
  stories: ["../src/stories/**/*.stories.@(ts|tsx)"],
  staticDirs: [{ from: path.resolve(repoRoot, "web/public"), to: "/" }],
  addons: [
    "@storybook/addon-docs",
    "@storybook/addon-a11y",
    "@storybook/addon-mcp",
    { name: appleDeviceAddon.preset, options: { review: COWBOY_REVIEW_OPTIONS } },
  ],
  viteFinal: async (config) => {
    const existingAlias = config.resolve?.alias;
    const normalizedAlias = Array.isArray(existingAlias)
      ? existingAlias
      : Object.entries(existingAlias ?? {}).map(([find, replacement]) => ({
          find,
          replacement,
        }));

    return {
      ...config,
      plugins: config.plugins ?? [],
      resolve: {
        ...config.resolve,
        dedupe: [
          "react",
          "react-dom",
          "react/jsx-runtime",
          "@emotion/react",
          "@emotion/styled",
          "@mui/material",
          "@mui/icons-material",
        ],
        alias: [
          ...normalizedAlias,
          // Keep the standalone tile's remote display and its input local to Storybook.
          { find: /^\.\.\/machineBrowser\/MachineBrowserViewer$/, replacement: path.join(storybookRoot, "src/runtime/LocalBrowserDisplay.tsx") },
          { find: "@cowboy/app-shell", replacement: path.resolve(repoRoot, "components/app-shell/index.ts") },
          { find: "@cowboy/provider-authoring", replacement: path.resolve(repoRoot, "components/provider-authoring/index.ts") },
          { find: "@cowboy/provider-ui", replacement: path.resolve(repoRoot, "components/provider-ui/src/index.ts") },
          { find: "@cowboy/state-store/scope", replacement: path.resolve(repoRoot, "components/state-store/owned-scope.ts") },
          { find: "@cowboy/state-store", replacement: path.resolve(repoRoot, "components/state-store/index.ts") },
          { find: "@cowboy/state-sync", replacement: path.resolve(repoRoot, "components/state-sync/index.ts") },
          { find: "@cowboy/state-sync-idb", replacement: path.resolve(repoRoot, "components/state-sync-idb/index.ts") },
          { find: "@cowboy/web", replacement: path.resolve(repoRoot, "web/src") },
          { find: /^@columbus\/storybook-addon-apple-device$/, replacement: path.join(appleDeviceAddon.root, "dist/index.js") },
          { find: /^@columbus\/storybook-addon-apple-device\/(.+)$/, replacement: `${path.join(appleDeviceAddon.root, "dist")}/$1.js` },
          // Pin React/MUI/Emotion to Matrix's single web/node_modules tree to avoid duplicate hooks/context.
          { find: /^react$/, replacement: path.join(webNodeModules, "react") },
          { find: /^react\/(.+)$/, replacement: `${path.join(webNodeModules, "react")}/$1` },
          { find: /^react-dom$/, replacement: path.join(webNodeModules, "react-dom") },
          { find: /^react-dom\/(.+)$/, replacement: `${path.join(webNodeModules, "react-dom")}/$1` },
          { find: /^@emotion\/react$/, replacement: path.join(webNodeModules, "@emotion/react") },
          { find: /^@emotion\/styled$/, replacement: path.join(webNodeModules, "@emotion/styled") },
          { find: /^@mui\/material$/, replacement: path.join(webNodeModules, "@mui/material/esm/index.js") },
          { find: /^@mui\/material\/(.+)$/, replacement: `${path.join(webNodeModules, "@mui/material/esm")}/$1` },
          { find: /^@mui\/icons-material$/, replacement: path.join(webNodeModules, "@mui/icons-material/esm/index.js") },
          { find: /^@mui\/icons-material\/(.+)$/, replacement: `${path.join(webNodeModules, "@mui/icons-material/esm")}/$1` },
          { find: /^@fontsource\/(.+)$/, replacement: `${path.join(webNodeModules, "@fontsource")}/$1` },
          { find: /^@fontsource-variable\/(.+)$/, replacement: `${path.join(webNodeModules, "@fontsource-variable")}/$1` },
        ],
      },
      server: {
        ...config.server,
        allowedHosts: [".columbus.stormbird.xyz"],
        // Behind `hawk route` the browser reaches the dev server on HTTPS 443,
        // but Storybook pins the HMR socket to the local port.
        ...(HAWK_ROUTE
          ? {
              hmr: {
                ...(typeof config.server?.hmr === "object" ? config.server.hmr : {}),
                clientPort: 443,
              },
            }
          : {}),
        fs: {
          ...config.server?.fs,
          allow: [
            ...(config.server?.fs?.allow ?? []),
            repoRoot,
            appleDeviceAddon.root,
          ],
        },
      },
    };
  },
});
