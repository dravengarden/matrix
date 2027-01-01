import assert from "node:assert/strict";
import { createRequire } from "node:module";
const { webkit } = createRequire(import.meta.url)(
  process.env.MATRIX_VISUAL_PLAYWRIGHT + "/playwright",
);
const browser = await webkit.launch();
const failures = [];
try {
  for (const colorScheme of ["light", "dark"]) {
    for (const [index, url] of process.argv.slice(2).entries()) {
      const context = await browser.newContext({
        viewport: { width: 402, height: 874 },
        isMobile: true,
        hasTouch: true,
        colorScheme,
        reducedMotion: "reduce",
        timezoneId: "UTC",
        locale: "en-US",
      });
      if (index === 0)
        await context.addInitScript(() => {
          globalThis.CowboyDeviceProof = {
            install() {},
            resetChallenge() {},
            proof: async () => "fixture",
          };
        });
      const page = await context.newPage();
      const logs = [];
      const inspect = (text) => {
        logs.push(text);
        if (/cowboy-bundle-probe.*access control checks/.test(text))
          failures.push([index, colorScheme, text]);
      };
      page.on("pageerror", (e) => inspect(e.message));
      page.on("console", (msg) => {
        if (msg.type() === "error") inspect(msg.text());
      });
      await page.clock.setFixedTime(new Date("2026-12-03T06:03:00Z"));
      await page.goto(url + "?session=n-recorded");
      const edit = page.locator("textarea:visible").first();
      await edit.waitFor();
      await page.waitForTimeout(450);
      await edit.tap();
      await page.waitForTimeout(200);
      await page.reload();
      await edit.waitFor();
      await page.getByText("I read the file first.").first().waitFor();
      await page.waitForTimeout(450);
      console.log(
        index ? "new" : "old",
        colorScheme,
        logs.filter((x) => /interactive-widget|audio device|access control/.test(x)),
      );
      await context.close();
    }
  }
} finally {
  await browser.close();
}
assert.deepEqual(failures, []);
