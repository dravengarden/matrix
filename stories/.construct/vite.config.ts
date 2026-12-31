import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

const at = (path: string) => fileURLToPath(new URL(`../../${path}`, import.meta.url));
const web = (path: string) => at(`web/node_modules/${path}`);

export default defineConfig({
  resolve: {
    alias: [
      // Keep the standalone tile's remote display and its input local to the story.
      { find: /^\.\.\/machineBrowser\/MachineBrowserViewer$/, replacement: at("stories/src/runtime/LocalBrowserDisplay.tsx") },
      { find: /^@cowboy\/web\/(.+)$/, replacement: `${at("web/src")}/$1` },
      { find: "@cowboy/app-shell", replacement: at("components/app-shell/index.ts") },
      { find: "@cowboy/provider-authoring", replacement: at("components/provider-authoring/index.ts") },
      { find: "@cowboy/provider-ui", replacement: at("components/provider-ui/src/index.ts") },
      { find: "@cowboy/state-store/scope", replacement: at("components/state-store/owned-scope.ts") },
      { find: "@cowboy/state-store", replacement: at("components/state-store/index.ts") },
      { find: "@cowboy/state-sync-idb", replacement: at("components/state-sync-idb/index.ts") },
      { find: "@cowboy/state-sync", replacement: at("components/state-sync/index.ts") },
      // One copy of React, MUI and Emotion: the application's.
      { find: /^(react|react-dom|@emotion\/react|@emotion\/styled)(\/.+)?$/, replacement: `${web("$1")}$2` },
      { find: /^(@mui\/(?:material|icons-material))$/, replacement: web("$1/esm/index.js") },
      { find: /^(@mui\/(?:material|icons-material))\/(?!esm\/)(.+)$/, replacement: web("$1/esm/$2") },
      { find: /^(@fontsource(?:-variable)?\/.+)$/, replacement: web("$1") },
    ],
  },
  server: { fs: { allow: [at("")] } },
});
