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
      const section = async (phone: string, desktop: string, card: string) => {
        await page.getByText(device === "phone" ? phone : desktop, { exact: true }).first().click({ timeout: 10_000 });
        if (device === "phone") return;
        // Some cards are open from the start; a click would close them.
        const toggle = page.locator(`[data-settings-card='${card}'] [data-settings-card-toggle]`).first();
        await toggle.waitFor({ timeout: 10_000 });
        if (await toggle.getAttribute("aria-expanded") !== "true") await toggle.click();
      };
      await section("Machines & Placement", "Machines & Placement", "Machine inventory and projects");
      const again = page.getByRole("button", { name: /^Refresh .* inventory$/ }).first();
      await again.waitFor({ timeout: 10_000 });
      const [reply] = await Promise.all([
        page.waitForResponse((r: any) => r.url().endsWith("/v1/settings/machines"), { timeout: 10_000 }), again.click()]);
      assert.equal(reply.status(), 200);
      await page.waitForTimeout(500);
      await page.screenshot({ path: `${out}/${name}-machines.png` });
      // One of the three switches of this Machine: it is stored, and the others stay.
      const policy = async () => (await get("/api/session-maintenance")).body[0].policy;
      const before = await policy();
      assert.equal(before.reclaim_on_capacity, undefined);
      const open = async () => {
        await page.goto(`${origin}/?session=n-t0000000`, { waitUntil: "domcontentloaded" });
        await page.getByText("ANSWER-1 begins").first().waitFor({ timeout: 45_000 });
        if (device === "phone") await page.getByRole("button", { name: "Open sessions" }).first().click();
        await page.getByRole("button", { name: /^settings/i }).first().click({ timeout: 10_000 });
        await section("About", "Account, Security & Diagnostics", "Session maintenance");
        const row = page.getByRole("switch", { name: "Sleep idle sessions at low memory" }).or(page.getByLabel("Sleep idle sessions at low memory")).first();
        await row.waitFor({ timeout: 15_000 });
        return row;
      };
      const choice = await open();
      assert.equal(await choice.isChecked(), before.memory_reclaim);
      const [saved] = await Promise.all([
        page.waitForResponse((r: any) => r.url().endsWith("/v1/maintenance") && r.request().postData() !== "{}", { timeout: 10_000 }), choice.click()]);
      assert.equal(saved.status(), 200);
      assert.deepEqual(await policy(), { ...before, memory_reclaim: !before.memory_reclaim });
      const kept = await open();
      assert.equal(await kept.isChecked(), !before.memory_reclaim);
      await kept.scrollIntoViewIfNeeded();
      await kept.evaluate((node: any) => node.scrollIntoView({ block: "center" }));
      await page.waitForTimeout(300);
      await page.screenshot({ path: `${out}/${name}-maintenance.png` });
      // Places: nobody chose, on, off, and back again.
      const places = page.getByLabel("Free idle workers for queued messages", { exact: true }).first();
      const rule = (text: string) => page.locator("[data-place-rule]").getByText(text, { exact: true }).waitFor({ timeout: 10_000 });
      await rule("Not set: idle sessions give their place at once.");
      await places.click();
      await rule("Idle sessions give their place after 1 hour of rest.");
      await page.waitForTimeout(300);
      await page.screenshot({ path: `${out}/${name}-places.png` });
      await places.click();
      await rule("Idle sessions keep their place. Messages wait.");
      assert.equal((await policy()).reclaim_on_capacity, false);
      await page.getByRole("button", { name: "Reset: Free idle workers for queued messages" }).click();
      await rule("Not set: idle sessions give their place at once.");
      assert.equal((await policy()).reclaim_on_capacity, undefined);
      console.log("ok", name);
    } catch (error) {
      failed++;
      await page.screenshot({ path: `${out}/${name}-failed.png` }).catch(() => {});
      console.log("FAIL", name, String(error).slice(0, 900));
    }
    await browser.close();
  }
process.exit(failed === 0 ? 0 : 1);
