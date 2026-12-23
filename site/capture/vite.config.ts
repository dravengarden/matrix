import { fileURLToPath } from "node:url";
import base from "../../tests/visual/vite.config.ts";

const repo = fileURLToPath(new URL("../..", import.meta.url));

/** Texts the shared mock server shows that must not reach a public picture. */
const PRIVATE_FIXTURE_TEXT: readonly (readonly [string, string])[] = [
  ['author: "draven"', 'author: "sam"'],
  ['account: "draven"', 'account: "sam"'],
  ["draven@example.test", "sam"],
  ['project: "cowboy"', 'project: "ferry-api"'],
  ["feat/cowboy-ui-refactor-deep", "fix/winter-timetable"],
  ["/srv/storage/fast0/agent/worktrees/cowboy/storybook-11", "/work/ferry-api"],
];

/** The mock sends no fingerprint, so the app would call every diff outdated. */
const DIFF = 'text: file?.diff ?? "",';
const FINGERPRINT = "changeFingerprint: file && `fp-${file.path}-${file.additions}`,";

/** The visual-test build of the real Web app, with the invented project. */
export default {
  ...base,
  cacheDir: `${repo}node_modules/.cache/matrix-capture/vite`,
  build: { ...base.build, outDir: `${repo}node_modules/.cache/matrix-capture/dist` },
  plugins: [
    {
      name: "matrix-capture-world",
      enforce: "pre" as const,
      transform(code: string, id: string) {
        if (id.endsWith("/web/src/main.tsx")) {
          return { code: `import "${repo}site/capture/install.ts";\n${code}`, map: null };
        }
        if (!id.includes("/storybook/src/")) return undefined;
        let next = code.replace(DIFF, `${DIFF} ${FINGERPRINT}`);
        for (const [from, to] of PRIVATE_FIXTURE_TEXT) next = next.replaceAll(from, to);
        return { code: next, map: null };
      },
    },
    ...base.plugins.filter(
      (plugin) => (plugin as { name?: string } | undefined)?.name !== "matrix-visual-mock",
    ),
  ],
};
