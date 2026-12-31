import { createRequire } from "node:module";
import { copyFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { frames, selected, settings, scenarios } from "./targets.mjs";
import { INTERNAL, MARKED } from "./replay.mjs";
const { chromium, webkit } = createRequire(import.meta.url)(
  process.env.MATRIX_VISUAL_PLAYWRIGHT + "/playwright",
);
const [out, ...urls] = process.argv.slice(2);
const baseline = urls.at(-1) === "--accepted-reference";
const filter = new RegExp(process.env.FILTER || ".");
mkdirSync(out, { recursive: true });
let failed = false;
const ids = new Set(["markdown", "approval", "question", "long", "running", "error", "notices"]);
// A gap in both pages is no pixel. Name it instead: each row in view has the
// mark of its provider, and no picture tells an ID of the service.
async function complete(page) {
  const faults = await page.evaluate(({ internal, marked }) => {
    const seen = (el) => el.getClientRects().length > 0;
    // A phone draws a child without a mark, also in the original.
    const rows = [
      ...document.querySelectorAll('[data-desktop-session-row="true"],[data-desktop-item^="n-"]:not([data-session-child-row])'),
      ...[...document.querySelectorAll('[aria-label^="row actions n-"]')].map((el) => {
        let row = el.parentElement;
        while (row?.parentElement && !row.querySelector("p")) row = row.parentElement;
        return row?.closest("[data-session-child-row]") ? null : row;
      }),
    ].filter((el) => el && seen(el));
    const id = (row) => row.dataset.desktopItem ??
      row.querySelector('[aria-label^="row actions n-"]')?.getAttribute("aria-label").slice(12);
    const bare = rows
      .filter((row) => ![...row.querySelectorAll("svg[role=img][aria-label]")].some((svg) =>
        svg.getAttribute("aria-label") === marked[id(row)] && [...svg.querySelectorAll("path")].some(seen)))
      .map((row) => `No ${marked[id(row)]} mark: ` + row.textContent.slice(0, 40));
    const words = [document.body.innerText];
    for (const el of document.querySelectorAll("[aria-label],[aria-description],[title]"))
      for (const name of ["aria-label", "aria-description", "title"])
        words.push(el.getAttribute(name) ?? "");
    const raw = internal
      .flatMap((id) => words.filter((text) => text.includes(id)).map((text) => {
        const at = text.indexOf(id);
        return "Internal name: " + text.slice(Math.max(0, at - 30), at + id.length + 10).replaceAll("\n", " ");
      }));
    return { count: rows.length, faults: [...new Set([...bare, ...raw])] };
  }, { internal: INTERNAL, marked: MARKED });
  if (faults.faults.length) throw Error(faults.faults.join(", "));
  return faults.count;
}
async function capture(browser, phone, theme, i, screen) {
  const prefix = [phone ? "phone" : "desktop", theme, screen].join("-");
  const base = join(out, prefix + (i ? "-new" : "-old"));
  const viewport = phone ? { width: 402, height: 874 } : { width: 1440, height: 900 };
  const context = await browser.newContext({
    serviceWorkers: "allow",
    viewport,
    isMobile: phone,
    hasTouch: phone,
    colorScheme: theme,
    reducedMotion: "reduce",
    timezoneId: "UTC",
    locale: "en-US",
  });
  let page = await context.newPage();
  page.setDefaultTimeout(30000);
  const btn = (name) => page.getByRole("button", { name }).filter({ visible: true }).first();
  const visible = (text) => page.getByText(text, { exact: true }).filter({ visible: true }).first();
  const wait = (ms) => page.waitForTimeout(ms);
  const shot = async (name = screen) => {
    if (baseline && !selected(filter, phone, theme, name)) return;
    // A row under the pointer shows its actions, but not at the same moment.
    if (!phone && ["sessions", "children"].includes(name)) await page.mouse.move(1439, 899);
    await wait(450);
    if (name !== "update-arrival")
      await page.locator("[data-transcript-viewport-restore]").waitFor({ state: "hidden" });
    // The reading font is chosen in a late part of the page. Until then the
    // messages stand in another font with other line heights.
    await page.waitForFunction(() =>
      document.documentElement.style.getPropertyValue("--cowboy-reading-font") !== "");
    await page.evaluate(() => document.fonts.ready);
    if (name.startsWith("composer-")) {
      // A scrollable transcript casts a shadow on the phone composer. Record
      // its geometry so a shadow change can be traced to the scroll range.
      const scroller = page.locator('[data-transcript-session="n-recorded"]:visible').first();
      console.log(name, prefix, i, await scroller.evaluate((el) => ({
        height: el.clientHeight, content: el.scrollHeight, scroll: el.scrollTop,
      })));
    }
    if (await visible("Something went wrong").isVisible()) throw Error("Application error");
    if (phone && name === "create") {
      const left = await page.locator("[data-mobile-product]").evaluate((el) => el.scrollLeft);
      if (left !== 0) throw Error("Create shifted by " + left + "px");
    }
    if (phone && name === "settings-account") {
      // Both recordings have zero CLI clients. Only the new browser grant
      // panel precedes the original Sign out card.
      const cards = page.locator("[data-mobile-account-sections]:visible > *");
      await cards.getByText("Sign out", { exact: true }).waitFor();
      if (i) {
        await cards.first().getByText("Signed-in browsers", { exact: true }).waitFor();
        await cards.first().getByText("Continue to Cardea", { exact: true }).waitFor();
      }
      if ((await cards.count()) !== (i ? 2 : 1)) throw Error("Unexpected Account section");
      await cards.last().getByText("Sign out", { exact: true }).waitFor();
    }
    if (screen === "update") {
      // Keep the immediate picture even when the two builds are at different
      // stages. Record what was ready without waiting for a later frame.
      console.log(name, prefix, i, await page.evaluate(() => ({
        elapsedMs: Math.round(performance.now()),
        restoring: Boolean(document.querySelector("[data-transcript-viewport-restore]")),
        transcript: document.body.innerText.includes("I read the file first."),
        table: Boolean(document.querySelector("table")?.getClientRects().length),
      })));
    }
    const rows = await complete(page);
    if (rows === 0 && ["sessions", "children"].includes(name)) throw Error("No session row");
    const path = base.replace("-" + screen + "-", "-" + name + "-");
    const options = {
      animations: "disabled",
      caret: "hide",
      style: "*{cursor:none!important}",
    };
    await page.screenshot({ ...options, path: path + ".png" });
    if (!i) return;
    // Undo only ServiceHint's opacity filter, never hide or crop controls.
    const selector = [
      "[data-service-later]:not([data-service-region])",
      "[data-service-region][data-service-later] :is(button,a,input,select,textarea,[role=button],[role=tab])",
    ].join(",");
    const count = await page.locator(selector).evaluateAll((nodes) => {
      const held = nodes.filter((node) => /^opacity\(0?\.\d+\)$/.test(getComputedStyle(node).filter));
      for (const node of held) node.setAttribute("data-parity-opacity", "");
      return held.length;
    });
    if (!count) return copyFileSync(path + ".png", path + "-undimmed.png");
    try {
      await page.screenshot({
        ...options,
        path: path + "-undimmed.png",
        style: options.style + "[data-parity-opacity]{filter:none!important}",
      });
    } finally {
      await page.locator("[data-parity-opacity]").evaluateAll((nodes) => {
        for (const node of nodes) node.removeAttribute("data-parity-opacity");
      });
    }
  };
  try {
    page.on("pageerror", (e) => console.warn(prefix, i, e.message.slice(0, 130)));
    if (screen === "slow")
      await page.route("**/*", async (r) => {
        await wait(150);
        await r.continue();
      });
    if (!i)
      await context.addInitScript(() => {
        globalThis.CowboyDeviceProof = {
          install() {},
          resetChallenge() {},
          proof: async () => "fixture",
        };
      });
    await page.clock.setFixedTime(new Date("2026-12-03T06:03:00Z"));
    const origin =
      urls[screen === "update" ? 2 + Number(phone) * 4 + Number(theme === "dark") * 2 + i : i];
    await page.goto(origin + "?session=n-" + (ids.has(screen) ? screen : "recorded"));
    const ready = async () => {
      await page
        .locator(phone ? "textarea:visible" : ".cm-content:visible")
        .first()
        .waitFor();
      await wait(450);
    };
    await ready();
    // The attention strip reads the waiting conversations by itself. In both
    // pages a second read can cancel the first and leave the strip unfilled.
    for (let n = 0; !phone && screen !== "update" && n < 5; n++) {
      const strip = page.getByText("Waiting for the session's request details").first();
      const filled = await strip.waitFor({ state: "hidden", timeout: 4000 }).then(() => true, () => false);
      if (filled) break;
      console.log(prefix, i, "strip unfilled, read again");
      await page.reload();
      await ready();
    }
    if (["markdown", "conversation", "composer", "offline", "slow"].includes(screen))
      await page.locator("table:visible").first().waitFor({ timeout: 30000 });
    if (screen === "approval" || screen === "question") {
      await page.getByText("Ask me", { exact: true }).first().waitFor();
      await page.locator("[data-approval-target]:visible").first().waitFor();
    }
    if (screen === "question") await page.getByText("SQLite", { exact: true }).first().waitFor();
    if (screen === "error") await page.getByText("Build failed").first().waitFor();
    if (screen === "notices") await page.getByText("Workspace changed").first().waitFor();
    if (screen === "running") await page.getByText("Running the checks").first().waitFor();
    if (!ids.has(screen)) await page.getByText("I read the file first.").first().waitFor();
    if (screen === "long") {
      await page.getByText("Finished step 119").first().waitFor();
      if (!phone) {
        // This recording has four envelopes and two messages per turn.
        // The following reader releases all but 120 envelopes on its idle timer.
        const jump = page.locator("[data-message-jump-trigger]:visible");
        console.log(prefix, i, "before release", await jump.getAttribute("aria-description"));
        await page.locator('[data-message-jump-trigger][aria-description$=" of 60 loaded messages"]:visible').waitFor();
      }
    }
    if (screen === "running" && !phone) {
      await shot("queue-closed");
      if (baseline && !selected(filter, phone, theme, "running")) return;
      await btn(/^Queue · messages waiting/).click();
      await page.getByText("Check the report", { exact: true }).filter({visible: true}).first().waitFor();
    }
    if (screen === "offline") {
      await context.setOffline(true);
      await page.evaluate(() => dispatchEvent(new Event("offline")));
      await wait(700);
    }
    if (screen === "update") {
      const before = await page.locator('meta[name="cowboy-web-build"]').getAttribute("content");
      await page.waitForFunction(() => navigator.serviceWorker.controller !== null, null, {
        timeout: 30000,
      });
      await context.request.post(origin + "advance");
      await page.evaluate(() =>
        navigator.serviceWorker.ready.then((r) => r.update()).then(() => true),
      );
      for (let n = 0; n < 3; n++) {
        // Activation can itself navigate the current document. Reopen from
        // the same profile so the test cannot race that navigation.
        await page.close();
        page = await context.newPage();
        page.setDefaultTimeout(30000);
        page.setDefaultNavigationTimeout(45000);
        await page.clock.setFixedTime(new Date("2026-12-03T06:03:00Z"));
        await page.goto(origin + "?session=n-recorded", { waitUntil: "domcontentloaded" });
        await ready();
        if (
          (await page.locator('meta[name="cowboy-web-build"]').getAttribute("content")) !== before
        )
          break;
        if (n === 2) throw Error("previous shell after update");
      }
      // Compare a restored conversation on both sides. Keep a separate
      // immediate image so a loading regression remains inspectable.
      await shot("update-arrival");
      await page.getByText("I read the file first.").first().waitFor();
    }
    if (
      ["sessions", "children", "session-menu", "create", "settings"].includes(screen) ||
      screen.startsWith("settings-")
    ) {
      if (phone) {
        await btn("Open sessions").tap();
        await wait(900); // The drawer moves over the conversation.
      }
      if (screen === "children") {
        const fold = page.locator('[data-session-child-fold="n-recorded"]:visible').first();
        if (phone) {
          // As for Create below: a locator tap can scroll the shell sideways.
          await fold.waitFor();
          const { x, y, width, height } = await fold.boundingBox();
          await page.touchscreen.tap(x + width / 2, y + height / 2);
        } else await fold.click();
        const last = page.locator('[data-session-child-row="n-child"]:visible').first();
        await last.waitFor();
        await wait(450);
        await last.evaluate((row) => row.scrollIntoView({ block: "center" }));
      }
      if (screen === "session-menu") {
        if (phone) {
          // Match the phone drawer timing used by the visual suite.
          await wait(900);
          await page.locator('[aria-label="row actions n-markdown"]').tap();
          await wait(900);
        } else {
          await page.locator('[data-desktop-item="n-markdown"]:visible').first().focus();
          await page.keyboard.press("s");
        }
        await page.getByRole("menu").first().waitFor();
      }
      if (screen === "create") {
        if (phone) {
          // WebKit can scroll the shell horizontally before a locator click
          // sends pointerdown. Touch the visible drawer button where it is.
          await page.locator("[data-mobile-drawer-open]:not([data-mobile-drawer-moving])").first().waitFor();
          await wait(900); // Same drawer-open interval as the session menu.
          const create = await btn("Create").elementHandle();
          const point = await page.waitForFunction((el) => {
            const box = el.getBoundingClientRect();
            const x = box.left + box.width / 2;
            const y = box.top + box.height / 2;
            return el.contains(document.elementFromPoint(x, y)) ? { x, y } : false;
          }, create);
          const { x, y } = await point.jsonValue();
          await page.touchscreen.tap(x, y);
        } else await btn(/^New session/i).click();
        await btn(/^Start/).waitFor();
        // The phone sheet slides in after the drawer has closed.
        if (phone) await wait(900);
      }
      if (screen.startsWith("settings")) {
        await (phone
          ? page.getByRole("button", { name: "Settings", exact: true }).last()
          : page.locator("[data-desktop-global-action=settings]")
        ).click();
        const attr = phone ? "data-mobile-settings-route" : "data-settings-section";
        await page
          .locator("[" + attr + "]")
          .first()
          .waitFor();
        // The initial settings list is replaced after domain discovery.
        await page.locator(phone ? "[data-mobile-settings-route=usage]" : '[data-settings-section="12"]').waitFor({state:"attached"});
        if (screen === "settings")
          console.log(
            prefix,
            i,
            await page
              .locator("[" + attr + "]")
              .evaluateAll((els, a) => els.map((e) => e.getAttribute(a)), attr),
          );
        else {
          const key = screen.slice(9);
          const target = page.locator(
            "[" +
              attr +
              '="' +
              (phone ? (key === "editor" ? "code" : key) : settings.indexOf(key) + 1) +
              '"]',
          );
          await target.waitFor({ state: "attached" });
          if (
            await target.evaluate(
              (e) => e.closest("[data-service-later],[disabled],[aria-disabled=true]") !== null,
            )
          )
            console.log(prefix, i, "held");
          else await target.click();
        }
      }
    }
    if (screen === "composer") {
      await page.getByText("Check tests", { exact: true }).filter({visible: true}).first().waitFor();
      await shot("composer-closed");
      if (baseline && !selected(filter, phone, theme, "composer-open") &&
          !selected(filter, phone, theme, "composer-keyboard")) return;
      await page
        .locator(phone ? "textarea:visible" : ".cm-content:visible")
        .first()
        .click();
      if (!phone) await page.keyboard.press("i");
      await page.keyboard.type("Check the next change");
      await shot("composer-open");
      if (baseline && !selected(filter, phone, theme, "composer-keyboard")) return;
      await page.setViewportSize({ ...viewport, height: viewport.height - 310 });
      await shot("composer-keyboard");
      return;
    }
    if (screen === "file" || screen === "review") {
      await btn(phone ? "Open code" : /^New work tab/).click();
      if (phone) await btn(screen === "file" ? "Worktree files" : "Git changes").click();
      else {
        await page
          .locator("[role=option],[role^=menuitem]")
          .filter({ hasText: "Code", visible: true })
          .first()
          .click();
        await btn("Show the Navigator").click();
      }
      if (screen === "file") {
        if (!phone) await page.locator("[data-review-navigator-tab=files]").click();
        else {
          await wait(450);
          if (await btn("Open file tree sidebar").isVisible())
            await btn("Open file tree sidebar").click();
        }
      }
      const entry = visible("README.md");
      await entry.waitFor();
      if (screen === "file") {
        await entry.click();
        await page
          .getByText(/Read this/)
          .first()
          .waitFor();
      }
    }
    await page.mouse.move(0, 0);
    await shot();
    if (screen === "running" && phone && (!baseline || selected(filter, phone, theme, "queue-open"))) {
      await btn(/^Expand queued messages$/i).tap();
      await btn(/^Collapse queued messages$/i).waitFor();
      await page.getByText("Check the report", { exact: true }).filter({visible: true}).first().waitFor();
      await shot("queue-open");
    }
    console.log(
      prefix,
      i,
      (await page.locator("body").innerText()).replaceAll("\n", " ").slice(-135),
    );
  } catch (e) {
    failed = true;
    console.error(
      "FAIL",
      prefix,
      i,
      e.message.slice(0, 280),
      (await page.locator("body").innerText({timeout:500}).catch(() => "")).slice(-350),
    );
    await page.screenshot({ path: base + "-failed.png" }).catch(() => {});
  } finally {
    if (screen === "slow") await page.unrouteAll({ behavior: "wait" });
    await context.close();
  }
}
for (const [engine, phone] of [
  [chromium, false],
  [webkit, true],
]) {
  const cases = scenarios(phone);
  const wanted = (screen, theme) =>
    (baseline ? frames(screen, phone) : [screen]).some((name) => selected(filter, phone, theme, name));
  if (!cases.some((screen) => wanted(screen, "light") || wanted(screen, "dark"))) continue;
  const browser = await engine.launch();
  try {
    for (const screen of cases) {
      const jobs = [];
      for (const theme of ["light", "dark"])
        for (const i of baseline ? [1] : [0, 1])
          if (wanted(screen, theme))
            if (screen === "update") {
              // A second simultaneous worker update competes for the same
              // browser process during the first paint.
              await capture(browser, phone, theme, i, screen);
            } else {
              jobs.push(capture(browser, phone, theme, i, screen));
            }
      await Promise.all(jobs);
    }
  } finally {
    await browser.close();
  }
}
if (failed) process.exitCode = 1;
