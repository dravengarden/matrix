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
      // The service passes by these two states within a moment. So only here its own
      // answer is changed: its notices wait in the queue, then a person took them out.
      for (const state of ["queued", "removed"]) {
        await page.route("**/v1/commands", async (route: any) => {
          const reply = await route.fetch();
          const text = await reply.text();
          const body = text.startsWith("{") ? JSON.parse(text) : undefined;
          if (body?.tag !== "record" || body.summary.session !== session(0)) return route.fulfill({ response: reply, body: text });
          const notices = body.items.filter((item: any) => item.prompt.startsWith("notice:"));
          for (const item of notices) item.state = state === "queued" ? { tag: "waiting", reason: { tag: "queued" } }
            : { tag: "kept", reason: "Removed from the queue by a person." };
          if (state === "queued") { body.summary.queued = notices.length; body.queue = { prompts: notices.map((item: any) => item.prompt) }; }
          const headers = { ...reply.headers() };
          delete headers["content-length"]; delete headers["content-encoding"];
          return route.fulfill({ status: reply.status(), headers, body: JSON.stringify(body) });
        });
        await page.reload({ waitUntil: "domcontentloaded" });
        await page.getByText("ANSWER-1 begins").first().waitFor({ timeout: 45_000 });
        await page.waitForTimeout(2_000);
        if (state === "queued") {
          const head = page.getByText(/Queued Message/i).first();
          if (device === "phone") await head.click({ timeout: 10_000 });
          else await page.keyboard.press("Escape").then(() => page.locator("button", { hasText: /^\s*2\s*•?Q$/ }).first().click({ timeout: 10_000 }));
          await page.waitForTimeout(600);
        }
        await page.screenshot({ path: `${out}/${name}-${state}.png` });
        const shown = await page.locator("body").innerText();
        if (state === "queued") assert.match(shown, /Look at the module/);
        assert.doesNotMatch(shown, /notice retained|Removed from the queue/);
        await page.unroute("**/v1/commands");
      }
      await page.reload({ waitUntil: "domcontentloaded" });
      await other.waitFor({ timeout: 45_000 });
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
