import { fileURLToPath } from "node:url";
import base from "../../web/vite.config.ts";

const repo = fileURLToPath(new URL("../..", import.meta.url));
const install = `${repo}tests/visual/app/install.ts`;

/**
 * The production Web build with one change: `main.tsx` first installs the
 * Storybook mock server, so every screen is the real application.
 */
export default {
  ...base,
  root: `${repo}web`,
  cacheDir: `${repo}node_modules/.cache/matrix-visual/vite`,
  build: {
    ...base.build,
    outDir: process.env.MATRIX_VISUAL_DIST ?? `${repo}node_modules/.cache/matrix-visual/dist`,
    minify: false,
    reportCompressedSize: false,
  },
  resolve: {
    ...base.resolve,
    alias: [
      { find: /^@cowboy\/web\/(.*)$/, replacement: `${repo}web/src/$1` },
      { find: /^@cowboy\/state-sync$/, replacement: `${repo}components/state-sync/index.ts` },
    ],
  },
  plugins: [
    {
      name: "matrix-visual-mock",
      enforce: "pre" as const,
      transform(code: string, id: string) {
        if (!id.endsWith("/web/src/main.tsx")) return undefined;
        return { code: `import ${JSON.stringify(install)};\n${code}`, map: null };
      },
    },
    ...(base.plugins ?? []),
  ],
};
