// Notices of other sessions and calls in the real service: transcript and search,
// in Chromium and WebKit, on a desktop and a phone. rows.py owes them, the service sends them.
import { createRequire } from "node:module";
import assert from "node:assert/strict";
const pw = createRequire(process.env.MATRIX_VISUAL_PLAYWRIGHT + "/")("playwright");
const out = process.env.OUT!;
const origin = "https://service.invalid";
const session = (n: number) => `n-t${String(n).padStart(7, "0")}`;
let failed = 0, stopped = false;
for (const engine of (process.env.ENGINES ?? "chromium webkit").split(" "))
  for (const device of ["desktop", "phone"]) {
    const name = `${engine}-${device}`;
    const browser = await pw[engine].launch(engine === "chromium" ? { args: ["--no-sandbox"] } : {});
    const context = await browser.newContext({ ignoreHTTPSErrors: true, serviceWorkers: "block", colorScheme: "dark",
      ...(device === "phone" ? { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true } : { viewport: { width: 1440, height: 900 } }) });
    await context.addCookies([{ name: "__Host-session", value: "synthetic", url: origin, secure: true, httpOnly: true }]);
    const page = await context.newPage();
    try {
      await page.goto(`${origin}/?session=${session(0)}`, { waitUntil: "domcontentloaded" });
      const other = page.locator("[data-prompt-origin-source=session_notice]").first();
      await other.waitFor({ timeout: 45_000 });
      assert.match(await other.innerText(), /^Another session finished your message\n/);
      const call = page.locator("[data-call-notice]").first();
      await call.waitFor({ timeout: 10_000 });
      assert.match(await call.innerText(), /^Look at the module\n\s*Call · Done$/);
      assert.ok((await call.boundingBox()).height < 72, "one line");
      assert.equal(await page.locator("[data-user-bubble]", { hasText: /Matrix\]|Call c-/ }).count(), 0);
      assert.equal(await page.getByText("Call notice").count(), 0);
      await page.screenshot({ path: `${out}/${name}-transcript.png` });
      if (device === "desktop") {
        const found = await page.evaluate(async (id: string) => (await (await fetch("/v1/transcript/search", { method: "POST",
          headers: { "content-type": "application/json", "matrix-reads": "found_by" }, body: JSON.stringify({ session: id, text: "Look at the module" }) })).json()).found, session(0));
        assert.deepEqual(found.map((hit: any) => [hit.person, hit.by]), [[false, "notice"]]);
        await page.locator("button", { hasText: /\/\d+\s*M?$/ }).first().click({ timeout: 5_000 });
        await page.locator("[data-message-jump-popover] input").first().fill("Look at the module");
        const row = page.locator("[data-found-message]").first();
        await row.waitFor({ timeout: 10_000 });
        assert.match(await row.innerText(), /^Matrix: /);
        await page.screenshot({ path: `${out}/${name}-search.png` });
      }
      await page.goto(`${origin}/?session=${session(3)}`, { waitUntil: "domcontentloaded" });
      const working = page.locator("[data-call-notice]", { hasText: "keep working" }).first();
      await working.waitFor({ timeout: 45_000 });
      // The service owes a notice until the turn ends. The first browser ends it, as a person does.
      if (!stopped) {
        await page.getByRole("button", { name: /^(stop|interrupt)/i }).first().click({ timeout: 10_000 });
        await page.getByRole("dialog").getByRole("button", { name: /^stop/i }).last().click({ timeout: 5_000 });
        stopped = true;
      }
      const missed = page.locator("[data-call-notice]", { hasText: "Look at the tests" }).first();
      await missed.waitFor({ timeout: 30_000 });
      assert.match(await missed.innerText(), /^Look at the tests\n\s*Call · Failed$/);
      const later = page.locator("[data-prompt-origin-source=session_notice]").first();
      await later.waitFor({ timeout: 30_000 });
      assert.match(await later.innerText(), /^Another session finished your message\n/);
      assert.equal(await page.locator("[data-user-bubble]", { hasText: /Matrix\]|Call c-/ }).count(), 0);
      await page.screenshot({ path: `${out}/${name}-after-stop.png` });
      console.log("ok", name);
    } catch (error) {
      failed++;
      await page.screenshot({ path: `${out}/${name}-failed.png` }).catch(() => {});
      console.log("FAIL", name, String(error).slice(0, 900));
    }
    await browser.close();
  }
process.exit(failed === 0 ? 0 : 1);
