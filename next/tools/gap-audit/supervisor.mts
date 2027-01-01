// A session that is watched for a used-up limit, in the real service: its
// switch, its notice above the composer, and both after a reload. ROWS=limit.py
import { createRequire } from "node:module";
import assert from "node:assert/strict";
const pw = createRequire(process.env.MATRIX_VISUAL_PLAYWRIGHT + "/")("playwright");
const out = process.env.OUT!;
const origin = "https://service.invalid";
const session = "n-t0000000";
let failed = 0, asked = false;
for (const engine of (process.env.ENGINES ?? "chromium webkit").split(" "))
  for (const device of ["desktop", "phone"]) {
    const name = `${engine}-${device}`;
    const browser = await pw[engine].launch(engine === "chromium" ? { args: ["--no-sandbox"] } : {});
    const context = await browser.newContext({ ignoreHTTPSErrors: true, serviceWorkers: "block", colorScheme: "dark",
      ...(device === "phone" ? { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true } : { viewport: { width: 1440, height: 900 } }) });
    await context.addCookies([{ name: "__Host-session", value: "synthetic", url: origin, secure: true, httpOnly: true }]);
    const page = await context.newPage();
    try {
      const open = async () => {
        await page.goto(`${origin}/?session=${session}`, { waitUntil: "domcontentloaded" });
        await page.getByText("ANSWER-1 begins").first().waitFor({ timeout: 45_000 });
      };
      const settings = async () => {
        if (device === "desktop") await page.getByText("Run configuration", { exact: true }).first().click({ timeout: 10_000 });
        else await page.getByRole("button", { name: /^options/i }).first().click({ timeout: 10_000 });
        const part = page.locator("[data-session-supervisor-settings]").first();
        await part.waitFor({ timeout: 10_000 });
        await part.scrollIntoViewIfNeeded();
        return part;
      };
      await open();
      if (!asked) {
        asked = true;
        for (const [id, text] of [["work", "keep working"], ["next", "and then this"]]) {
          const status = await page.evaluate(async (sent: string) => (await fetch("/v1/commands", { method: "POST", body: sent,
            headers: { "content-type": "application/json" } })).status, JSON.stringify({ tag: "prompt", session, operation: id, text }));
          assert.equal(status, 200);
        }
        await page.waitForTimeout(3_000);
      }
      const notice = page.locator("[data-session-supervisor-notice]");
      const at = `/api/sessions/${session}/supervisor`;
      assert.equal(await page.evaluate(async (path: string) => (await fetch(path, { method: "PUT", body: "{\"enabled\":false}" })).status, at), 200);
      await open();
      let part = await settings();
      assert.equal(await part.getAttribute("data-supervisor-status"), "off");
      await part.getByRole("switch").or(part.getByRole("checkbox")).first().click();
      await page.locator("[data-supervisor-status=blocked]").first().waitFor({ timeout: 10_000 });
      await page.waitForTimeout(400);
      await page.screenshot({ path: `${out}/${name}-switch.png` });
      // The choice and the notice are the service's, not this page's.
      await open();
      await notice.first().waitFor({ timeout: 15_000 });
      const said = await notice.first().innerText();
      assert.match(said, /^Supervisor · \S.* weekly limit reached · Resets /);
      assert.match(said, /No other usable agents/);
      assert.equal(await notice.first().getAttribute("data-session-supervisor-notice"), "session_quota_hold");
      await page.screenshot({ path: `${out}/${name}-notice.png` });
      console.log("ok", name, said.replaceAll("\n", " "));
    } catch (error) {
      failed++;
      await page.screenshot({ path: `${out}/${name}-failed.png` }).catch(() => {});
      console.log("FAIL", name, String(error).slice(0, 900));
    }
    await browser.close();
  }
process.exit(failed === 0 ? 0 : 1);
