// The states of delegated children in the sidebar, in the real service.
// SLOW_FAMILY=1 SLOW_NEVER=5 SLOW_RESUME="1 2 3" ROWS=children.py
import { createRequire } from "node:module";
import assert from "node:assert/strict";
const pw = createRequire(process.env.MATRIX_VISUAL_PLAYWRIGHT + "/")("playwright");
const out = process.env.OUT!;
const origin = "https://service.invalid";
const session = (n: number) => `n-t${String(n).padStart(7, "0")}`;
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
      await page.goto(`${origin}/?session=${session(0)}`, { waitUntil: "domcontentloaded" });
      await page.locator("[data-session-row], [data-desktop-item], [data-user-bubble]").first().waitFor({ timeout: 45_000 });
      const command = (body: object) => page.evaluate(async (sent: string) => {
        const answer = await fetch("/v1/commands", { method: "POST", body: sent,
          headers: { "content-type": "application/json", "matrix-reads": "planner,sidebar,child_states" } });
        return { status: answer.status, body: await answer.json() };
      }, JSON.stringify(body));
      if (!asked) {
        asked = true;
        for (const [n, text] of [[1, "die at work"], [2, "serve a page"], [3, "serve a page and wait"]] as const) {
          const sent = await command({ tag: "prompt", session: session(n), operation: `ask-${n}`, text });
          assert.equal(sent.status, 200, JSON.stringify(sent.body));
        }
        await page.waitForTimeout(8_000);
      }
      const rows = (await command({ tag: "list" })).body.sessions;
      const row = (n: number) => rows.find((it: any) => it.session === session(n));
      for (const n of [1, 2, 3, 4, 5]) assert.equal(row(n).task, `t${n}-demo`);
      assert.deepEqual([1, 2, 3, 4, 5].map((n) => row(n).broken), ["interrupted", undefined, undefined, undefined, "failed_start"]);
      assert.deepEqual([2, 3].map((n) => [row(n).background, row(n).passive]), [[1, 1], [2, 1]]);
      if (device === "phone") await page.getByRole("button", { name: "Open sessions" }).first().click();
      await page.getByRole("button", { name: /^Expand 5 linked sessions/ }).first().click({ timeout: 15_000 });
      await page.getByText("t5-demo", { exact: true }).waitFor({ timeout: 10_000 });
      await page.waitForTimeout(800);
      await page.screenshot({ path: `${out}/${name}-children.png` });
      const seen: Record<string, string> = await page.evaluate(() => Object.fromEntries([1, 2, 3, 4, 5].map((n) => {
        const task = [...document.querySelectorAll("span,div,p")].find((it) => it.children.length === 0 && it.textContent === `t${n}-demo`);
        let row = task?.parentElement;
        while (row && !row.querySelector("svg,[role=progressbar]")) row = row.parentElement;
        while (row && !row.matches("[role=button],button,[data-desktop-item]")) row = row.parentElement;
        const mark = [...row?.querySelectorAll("[data-session-child-glyph],[role=progressbar],[aria-label]") ?? []][0] as HTMLElement | undefined;
        const busy = row?.querySelector("[role=progressbar],[aria-label='Running worker'],[data-session-activity=true]") != null;
        return [n, busy ? "busy" : row?.querySelector("[data-session-startup-failed]") ? "failed start" : mark?.dataset["sessionChildGlyph"] ?? mark?.getAttribute("aria-label") ?? "none"];
      })));
      console.log(name, JSON.stringify(seen));
      assert.deepEqual(seen, { 1: "attention", 2: "task", 3: "busy", 4: "task", 5: "failed start" });
      console.log("ok", name);
    } catch (error) {
      failed++;
      await page.screenshot({ path: `${out}/${name}-failed.png` }).catch(() => {});
      console.log("FAIL", name, String(error).slice(0, 900));
    }
    await browser.close();
  }
process.exit(failed === 0 ? 0 : 1);
