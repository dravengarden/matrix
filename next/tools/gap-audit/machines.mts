// Settings, Machines: the page reads a Machine again. The old list and the old
// question where an agent can run name the same Machine.
import { createRequire } from "node:module";
import assert from "node:assert/strict";
const pw = createRequire(process.env.MATRIX_VISUAL_PLAYWRIGHT + "/")("playwright");
const out = process.env.OUT!;
const origin = "https://service.invalid";
let failed = 0;
for (const engine of (process.env.ENGINES ?? "chromium webkit").split(" "))
  for (const device of ["desktop", "phone"]) {
    const name = `${engine}-${device}`;
    const browser = await pw[engine].launch(engine === "chromium" ? { args: ["--no-sandbox"] } : {});
    const context = await browser.newContext({ ignoreHTTPSErrors: true, serviceWorkers: "block", colorScheme: "dark",
      ...(device === "phone" ? { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true } : { viewport: { width: 1440, height: 900 } }) });
    await context.addCookies([{ name: "__Host-session", value: "synthetic", url: origin, secure: true, httpOnly: true }]);
    const page = await context.newPage();
    try {
      await page.goto(`${origin}/?session=n-t0000000`, { waitUntil: "domcontentloaded" });
      await page.getByText("ANSWER-1 begins").first().waitFor({ timeout: 45_000 });
      const get = (path: string, method = "GET") => page.evaluate(async ([to, how]: string[]) => {
        const reply = await fetch(to!, { method: how! });
        const text = await reply.text();
        return { status: reply.status, body: text.startsWith("{") || text.startsWith("[") ? JSON.parse(text) : text };
      }, [path, method]);
      const list = (await get("/api/machines")).body;
      assert.deepEqual(list.map((m: any) => [m.id, m.connected]), [["fixture", true]]);
      const placed = (await get("/api/project-placements?machine_id=fixture")).body;
      assert.deepEqual(placed.placements, [{ runtime_machine_id: "fixture", provider: "codex", mode: "local" }]);
      assert.deepEqual(await get("/api/project-placements?machine_id=none"), { status: 404, body: "Unknown project Machine" });
      assert.deepEqual(await get("/api/machines/none/refresh", "POST"), { status: 409, body: "Machine is not connected" });
      if (device === "phone") await page.getByRole("button", { name: "Open sessions" }).first().click();
      await page.getByRole("button", { name: /^settings/i }).first().click({ timeout: 10_000 });
      await page.getByText("Machines", { exact: true }).first().click({ timeout: 10_000 });
      const again = page.getByRole("button", { name: /^Refresh .* inventory$/ }).first();
      await again.waitFor({ timeout: 10_000 });
      const [reply] = await Promise.all([
        page.waitForResponse((r: any) => r.url().endsWith("/v1/settings/machines"), { timeout: 10_000 }), again.click()]);
      assert.equal(reply.status(), 200);
      await page.waitForTimeout(500);
      await page.screenshot({ path: `${out}/${name}-machines.png` });
      console.log("ok", name);
    } catch (error) {
      failed++;
      await page.screenshot({ path: `${out}/${name}-failed.png` }).catch(() => {});
      console.log("FAIL", name, String(error).slice(0, 900));
    }
    await browser.close();
  }
process.exit(failed === 0 ? 0 : 1);
