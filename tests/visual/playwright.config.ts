import { defineConfig } from "@playwright/test";

const port = process.env.MATRIX_VISUAL_PORT ?? "4183";
const output = "../../node_modules/.cache/matrix-visual";

// Base tier of the Columbus visual test matrix. iPhone and iPad render in
// WebKit, the engine iOS uses; each spec runs in light and dark.
export default defineConfig({
  testDir: ".",
  outputDir: `${output}/results`,
  snapshotPathTemplate: "{testDir}/baselines/{projectName}/{arg}{ext}",
  fullyParallel: true,
  forbidOnly: true,
  workers: Number(process.env.MATRIX_VISUAL_WORKERS ?? 6),
  timeout: 60_000,
  reporter: [["list"], ["json", { outputFile: `${output}/report.json` }]],
  expect: {
    timeout: 10_000,
    // Rendering is pinned, so even a one-step shade change must show.
    toHaveScreenshot: {
      animations: "disabled",
      caret: "hide",
      maxDiffPixels: 40,
      scale: "css",
      stylePath: "./still.css",
      threshold: 0.01,
    },
  },
  use: {
    baseURL: `http://127.0.0.1:${port}`,
    locale: "en-US",
    serviceWorkers: "block",
    timezoneId: "UTC",
  },
  projects: [
    {
      name: "iphone",
      use: {
        browserName: "webkit",
        hasTouch: true,
        isMobile: true,
        viewport: { width: 402, height: 874 },
      },
    },
    {
      name: "ipad",
      use: {
        browserName: "webkit",
        hasTouch: true,
        isMobile: true,
        viewport: { width: 834, height: 1194 },
      },
    },
    {
      name: "desktop",
      use: { browserName: "chromium", viewport: { width: 1512, height: 982 } },
    },
  ],
  webServer: {
    command: `node_modules/.bin/vite preview --config ../tests/visual/vite.config.ts --host 127.0.0.1 --port ${port} --strictPort`,
    cwd: "../../web",
    url: `http://127.0.0.1:${port}/`,
  },
});
