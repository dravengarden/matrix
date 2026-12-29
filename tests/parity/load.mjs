// bun tests/parity/load.mjs ASSEMBLED_BUNDLE
// Reproduce an already installed worker bypassed for this navigation. No
// controllerchange follows registration in this state. Keep all assets local.
if (globalThis.Bun) {
  const { serve } = await import("./replay.mjs");
  const server = serve(process.argv[2], true, false, 160);
  const child = Bun.spawn(["node", import.meta.filename, String(server.url)], {
    stdout: "inherit", stderr: "inherit",
  });
  process.exit(await child.exited);
}
const { createRequire } = await import("node:module");
const { chromium, webkit } = createRequire(import.meta.url)(process.env.MATRIX_VISUAL_PLAYWRIGHT + "/playwright");
const origin = process.argv[2];
for (const [engine, phone] of [[chromium, false], [webkit, true]]) {
  const browser = await engine.launch();
  try {
    for (const colorScheme of ["light", "dark"]) {
      const context = await browser.newContext({
        serviceWorkers: "block", colorScheme, isMobile: phone, hasTouch: phone,
        viewport: phone ? { width: 402, height: 874 } : { width: 1440, height: 900 },
      });
      await context.addInitScript(() => {
        performance.setResourceTimingBufferSize(3000);
        const active = Object.assign(new EventTarget(), { state: "activated" });
        const workers = Object.assign(new EventTarget(), {
          controller: location.search.includes("hard") ? null : active,
          register: async () => ({ active }),
        });
        Object.defineProperty(navigator, "serviceWorker", { value: workers });
      });
      const page = await context.newPage();
      const unwanted = [];
      page.on("request", r => {
        if (["/v1/activity", "/v1/trash"].includes(new URL(r.url()).pathname)) unwanted.push(r.url());
      });
      for (const mode of ["hard", "warm"]) {
        await page.goto(origin + "?session=n-recorded&" + mode, { waitUntil: "commit" });
        await page.getByText("I read the file first.").first().waitFor();
        const times = await page.evaluate(() => {
          const entries = performance.getEntriesByType("resource");
          const adapter = entries.find(r => r.name.includes("/assets/adapter-"));
          const list = entries.find(r => r.name.endsWith("/v1/commands"));
          return [adapter?.startTime, list?.responseEnd, performance.now()].map(Math.round);
        });
        console.log(engine.name(), colorScheme, mode, "adapter/list/conversation ms", ...times);
        if (!times.every(Number.isFinite) || times[0] > 3500 || unwanted.length) process.exitCode = 1;
      }
      await context.close();
    }
  } finally {
    await browser.close();
  }
}
