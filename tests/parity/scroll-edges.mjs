// bun tests/parity/scroll-edges.mjs OLD_DIST ASSEMBLED_PAGE
// The browser here can test native wheel routing, not macOS rubber-band pixels.
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { serve } from "./replay.mjs";

if (process.versions.bun) {
  const pages = [serve(process.argv[2], false), serve(process.argv[3], true)];
  process.exit(await Bun.spawn(["node", process.argv[1], ...pages.map(p => String(p.url))],
    {stdout:"inherit", stderr:"inherit"}).exited);
}
const { chromium, webkit } = createRequire(import.meta.url)(process.env.MATRIX_VISUAL_PLAYWRIGHT + "/playwright");
for (const engine of [chromium, webkit]) {
  const browser = await engine.launch();
  try {
    for (const [i, url] of process.argv.slice(2).entries()) {
      const page = await browser.newPage({viewport: {width:1680, height:900}, serviceWorkers:"block"});
      if (!i) await page.addInitScript(() => {
        globalThis.CowboyDeviceProof = {install(){}, resetChallenge(){}, proof:async () => "fixture"};
      });
      await page.clock.setFixedTime(new Date("2026-12-03T06:03:00Z"));
      await page.goto(url + "?session=n-long");
      const feed = page.locator('[data-transcript-session="n-long"]:visible').first();
      await page.getByText("Finished step 119", {exact:true}).first().waitFor();
      await page.waitForTimeout(800);
      const position = () => feed.evaluate(e => e.scrollTop);
      const inspect = el => {
        const s = getComputedStyle(el);
        return [s.overflow, s.overscrollBehavior, el.scrollHeight > el.clientHeight];
      };
      assert.deepEqual(await feed.evaluate(inspect), ["hidden auto","contain",true]);
      assert.deepEqual(await page.locator("ul[data-desktop-fold-action=locate]").first().evaluate(inspect),
        ["hidden auto","auto",true]);
      // Feed the out-of-range samples WebKit can expose during a rebound.
      // Do not move the real reader or mistake the samples for scroll writes.
      const rebound = async direction => {
        const writes = await feed.evaluate(async (el, sign) => {
          const base = el.scrollTop;
          let top = base;
          const corrections = [];
          Object.defineProperty(el, "scrollTop", {
            configurable: true, get: () => top, set: value => corrections.push(value),
          });
          el.scrollTo = options => corrections.push(options.top);
          try {
            for (const delta of [4, 22, 32, 16, 3, 0]) {
              top = base + sign * delta;
              el.dispatchEvent(new Event("scroll"));
              await new Promise(requestAnimationFrame);
            }
          } finally {
            delete el.scrollTop;
            delete el.scrollTo;
          }
          return corrections;
        }, direction);
        assert.deepEqual(writes, []);
      };
      await feed.hover();
      const wheel = async dy => {
        await page.mouse.wheel(0, dy);
        await page.waitForTimeout(500);
      };
      await wheel(400);
      await rebound(1);
      assert.ok(Math.abs(await position()) <= 1);
      await wheel(-520);
      const reading = await position();
      assert.ok(reading < -100);
      await page.waitForTimeout(600);
      assert.ok(Math.abs(await position() - reading) < 2);
      const atStart = () => feed.evaluate(e => Math.abs(e.scrollHeight - e.clientHeight + e.scrollTop) <= 1);
      const first = page.getByText("Check 0", {exact:true}).first();
      for (let n = 0; n < 14; n++) {
        await wheel(-2400);
        if (await first.isVisible() && await atStart()) break;
      }
      assert.ok(await first.isVisible() && await atStart());
      const oldest = await position();
      await wheel(-320);
      await rebound(-1);
      assert.ok(Math.abs(await position() - oldest) < 2);
      await wheel(30000);
      assert.ok(Math.abs(await position()) <= 1);
      console.log(engine.name(), i ? "new" : "old", "latest, reading, older, latest OK");
      await page.close();
    }
  } finally {
    await browser.close();
  }
}
