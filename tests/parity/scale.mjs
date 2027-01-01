// Does everything a person sees follow the global interface scale?
//   nix develop -c bash tests/parity/scale.sh OUTPUT_DIRECTORY [ASSEMBLED_PAGE]
// Opens the main views of the assembled page with the recorded data of
// replay.mjs, on a desktop in Chromium and WebKit and on a phone in WebKit. In
// each view it switches the real setting between 70, 100 and 125 % and measures
// each visible icon, mark, control and text again. It fails for each that keeps
// its size and is not in EXCEPTIONS. Pictures: PICTURES=1.
import { createRequire } from "node:module";
import { mkdirSync, writeFileSync } from "node:fs";

// A fixed size needs a reason here. `where` is a selector that the element or
// a parent matches.
export const EXCEPTIONS = [
  { where: ".MuiCheckbox-root, .MuiRadio-root", kind: "mark", phone: true, why: "the box of a finger target, its icon follows" },
  { where: ".MuiSwitch-switchBase", kind: "control", why: "measured as a mark" },
  { where: "[data-desktop-review-editor], [data-mobile-code-layer]", kind: "text", why: "code has its own size in the settings" },
  { where: "[data-sheet-grabber-pill]", kind: "mark", why: "the handle of a sheet, drawn like the one of iOS" },
];
const SCALES = [0.7, 1, 1.25];

/** In the page: every visible thing with its untransformed size. */
function sizes({ exceptions, phone }) {
  const ids = (globalThis.__scaleIds ??= new WeakMap());
  let next = (globalThis.__scaleNext ??= 0);
  const found = [];
  const px = (v) => Number.parseFloat(v) || 0;
  const painted = (s) =>
    (s.backgroundColor !== "rgba(0, 0, 0, 0)" && s.backgroundColor !== "transparent") ||
    s.backgroundImage !== "none" || px(s.borderTopWidth) > 0 || s.boxShadow !== "none";
  const label = (el) => {
    const own = el.closest("[aria-label],[title]");
    const data = [];
    for (let at = el, n = 0; at && n < 6 && data.length < 2; at = at.parentElement, n++)
      for (const a of at.attributes)
        if (/^data-(?!testid|index|mobile-css|parity)/.test(a.name) && data.length < 2) data.push(a.name.slice(5) + (a.value && a.value.length < 24 ? "=" + a.value : ""));
    const mui = [...el.classList].find((c) => /^Mui\w+-\w+$/.test(c)) ?? "";
    const text = (el.closest("button,[role=button],label,li,[role=option]") ?? el).textContent.trim().replace(/\s+/g, " ").slice(0, 28);
    return `${el.tagName.toLowerCase()}${mui ? "." + mui : ""} "${own?.getAttribute("aria-label")?.slice(0, 36) ?? text}" [${data.join(" ")}]${el.dataset?.testid ? " " + el.dataset.testid : ""}`;
  };
  const visible = (el) => {
    if (!el.checkVisibility({ opacityProperty: !el.matches(".MuiSwitch-input"), visibilityProperty: true })) return false;
    const b = el.getBoundingClientRect();
    // Also what a pane must scroll to, for a switch can leave the window when the text grows.
    return b.width > 0 && b.height > 0;
  };
  for (const el of document.querySelectorAll("body *")) {
    const tag = el.tagName.toLowerCase();
    if (el.parentElement?.closest("svg") || ["script", "style", "option"].includes(tag)) continue;
    if (!visible(el)) continue;
    const why = (kind) => exceptions.findIndex((e) => (!e.kind || e.kind === kind) && el.closest(e.where));
    const s = getComputedStyle(el);
    const w = px(s.width), h = px(s.height);
    // The offset of an element is a whole number. Take the exact size if it is one.
    const exact = s.boxSizing === "border-box" && w > 0;
    const bw = exact ? w : el.offsetWidth, bh = exact ? h : el.offsetHeight;
    const add = (kind, width, height, sub = "") => {
      if (!ids.has(el)) ids.set(el, String(next++));
      found.push({ id: ids.get(el) + kind + sub, kind, width, height, name: label(el) + sub, why: why(kind) });
    };
    if (phone && el.matches(".MuiSwitch-input")) { add("finger", w, h); continue; }
    if (tag === "svg" || (tag === "img" && Math.max(w, h) <= 64)) { add("icon", w, h); continue; }
    if (el.matches(".MuiSwitch-root,.MuiSwitch-track,.MuiSwitch-thumb,.MuiSwitch-switchBase,.MuiCheckbox-root,.MuiRadio-root,.MuiSlider-thumb,.MuiSlider-rail,.MuiBadge-badge,.MuiAvatar-root,.MuiChip-root:not([role=button]),input[type=checkbox],input[type=radio]")
      && !el.matches(".MuiSwitch-input,.PrivateSwitchBase-input")) { add("mark", el.matches(".MuiChip-root,.MuiBadge-badge,.MuiSlider-rail") ? 0 : bw, bh); }
    else if (el.matches("[role=progressbar],.MuiLinearProgress-root") && bh <= 14) add("mark", 0, bh);
    else if (el.matches("button,[role=button],[role=tab],[role=combobox],[role=option],[role^=menuitem],input,textarea,select,a[href]") && s.display !== "inline") add("control", bw, bh);
    else if (!el.childElementCount && !el.textContent && s.display !== "inline" && bw <= 48 && bh <= 24 && bw >= 3 && bh >= 3 && painted(s)) add("mark", bw > 24 ? 0 : bw, bh);
    for (const sub of ["::before", "::after"]) {
      const p = getComputedStyle(el, sub);
      if (p.content === "none" || p.content === "normal" || p.display === "none" || p.display === "inline") continue;
      const pw = px(p.width), ph = px(p.height);
      if (pw >= 3 && ph >= 3 && pw <= 40 && ph <= 40 && painted(p) && Number(p.opacity) > 0) add("mark", pw, ph, sub);
    }
    if ([...el.childNodes].some((n) => n.nodeType === 3 && n.data.trim())) add("text", 0, px(s.fontSize));
  }
  globalThis.__scaleNext = next;
  return found;
}

/** Why this thing does not follow the scale, or nothing. */
export function fault(kind, at, phone) {
  // A switch is rounded to whole pixels, its track twice.
  const slack = at[0].name.includes("MuiSwitch-") ? 1.6 : 0.8;
  const [small, normal, large] = at;
  const off = (side) => {
    const base = normal[side];
    if (!base) return false;
    return [[small, 0.7], [large, 1.25]].some(([now, by]) => Math.abs(now[side] - base * by) > Math.max(slack, base * 0.05));
  };
  if (kind === "finger") return at.some((x) => Math.min(x.width, x.height) < 43.9);
  if (kind !== "control") return off("width") || off("height");
  // On a phone a control is a target for a finger and keeps its size. What it
  // shows is measured by itself. On a desktop it grows with its text and
  // padding and must follow at least half of the way.
  if (phone) return false;
  return large.height / small.height < 1 + (1.25 / 0.7 - 1) / 2;
}

async function main(out, url, filter) {
  const { chromium, webkit } = createRequire(import.meta.url)(process.env.MATRIX_VISUAL_PLAYWRIGHT + "/playwright");
  mkdirSync(out, { recursive: true });
  const pictures = process.env.PICTURES === "1";
  const report = [];
  for (const [engine, name, phone] of [[chromium, "chromium", false], [webkit, "webkit", false], [webkit, "webkit", true]]) {
    const browser = await engine.launch();
    const rules = EXCEPTIONS.filter((e) => e.phone === undefined || e.phone === phone);
    for (const theme of pictures ? ["light", "dark"] : ["light"]) {
      const layout = `${phone ? "phone" : "desktop"}-${name}-${theme}`;
      await Promise.all(views(phone).map(async ([view, session, steps]) => {
        const label = `${layout}-${view}`;
        if (!new RegExp(filter).test(label)) return;
        const viewport = phone ? { width: 402, height: 874 } : { width: 1440, height: 900 };
        const context = await browser.newContext({ viewport, isMobile: phone, hasTouch: phone, colorScheme: theme,
          reducedMotion: "reduce", deviceScaleFactor: pictures ? 2 : 1, timezoneId: "UTC", locale: "en-US" });
        const page = await context.newPage();
        page.setDefaultTimeout(20000);
        try {
          await page.clock.setFixedTime(new Date("2026-12-03T06:03:00Z"));
          await page.goto(`${url}?session=n-${session}`);
          await page.locator(phone ? "textarea:visible" : ".cm-content:visible").first().waitFor();
          await page.waitForTimeout(900);
          const shoot = async (part) => {
            const runs = [];
            for (const scale of SCALES) {
              await page.evaluate((value) => {
                localStorage.setItem("matrix:font-scale-display-v1", value);
                dispatchEvent(new StorageEvent("storage", { key: "matrix:font-scale-display-v1", newValue: value, storageArea: localStorage }));
              }, String(scale));
              await page.waitForFunction((value) => document.documentElement.style.getPropertyValue("--matrix-font-scale") === String(Number((value * 0.65).toFixed(4))), scale);
              await page.waitForTimeout(350);
              runs.push(new Map((await page.evaluate(sizes, { exceptions: rules, phone })).map((x) => [x.id, x])));
              if (pictures) await page.screenshot({ path: `${out}/${label}${part ? "-" + part : ""}-${Math.round(scale * 100)}.png` });
            }
            let measured = 0;
            for (const [id, item] of runs[1]) {
              const at = runs.map((r) => r.get(id));
              if (at.some((x) => !x)) continue;
              measured++;
              if (fault(item.kind, at, phone))
                report.push({ view: label + (part ? "-" + part : ""), kind: item.kind, name: item.name, why: rules[item.why]?.why,
                  at: at.map((x) => `${+x.width.toFixed(1)}x${+x.height.toFixed(1)}`).join(" ") });
            }
            if (measured < 20) throw Error(`only ${measured} things measured in ${part || view}`);
            console.log(label, part, measured, "measured");
          };
          await steps({ page, phone, shoot });
        } catch (error) {
          report.push({ view: label, kind: "failed", name: String(error.message).slice(0, 400), at: "" });
          await page.screenshot({ path: `${out}/${label}-failed.png` }).catch(() => {});
        } finally {
          await context.close();
        }
      }));
    }
    await browser.close();
  }
  const faults = report.filter((x) => !x.why);
  const grouped = new Map();
  for (const x of faults) {
    const key = `${x.view.startsWith("phone") ? "phone" : "desktop"} ${x.kind} ${x.name} ${x.at}`;
    grouped.set(key, (grouped.get(key) ?? new Set()).add(x.view.replace(/^\w+-\w+-\w+-/, "")));
  }
  const lines = [...grouped].map(([key, where]) => `${key}   in ${[...where].slice(0, 4).join(", ")}`).sort();
  writeFileSync(`${out}/fixed-sizes.txt`, lines.join("\n") + "\n");
  console.log(`${lines.length} fixed sizes, ${report.length - faults.length} by exception. ${out}/fixed-sizes.txt`);
  if (lines.length) {
    console.log(lines.slice(0, 40).join("\n"));
    process.exitCode = 1;
  }
}

function views(phone) {
  const settle = (page, ms = 500) => page.waitForTimeout(ms);
  // Opens something and measures it: a pattern for each layout, or none.
  const open = (view, desktop, finger, inDrawer = false) => {
    const name = phone ? finger : desktop;
    return name && [view, "recorded", async ({ page, shoot }) => {
      if (inDrawer) await drawer(page);
      const button = btn(page, name);
      await button.waitFor();
      await button.evaluate((el) => el.click());
      await settle(page, 1200);
      await shoot("");
    }];
  };
  const btn = (page, name) => page.getByRole("button", { name }).filter({ visible: true }).first();
  const still = async ({ shoot }) => shoot("");
  const drawer = async (page) => {
    if (!phone) return;
    await btn(page, "Open sessions").tap();
    await settle(page, 900);
  };
  return [
    ["conversation", "recorded", still],
    ["markdown", "markdown", still],
    ["approval", "approval", still],
    ["question", "question", still],
    ["running", "running", async ({ page, shoot }) => {
      await shoot("");
      if (phone) await btn(page, /^Expand queued messages$/i).tap();
      else await btn(page, /^Queue · messages waiting/).click();
      await settle(page);
      await shoot("queue");
    }],
    ["error", "error", still],
    ["notices", "notices", still],
    ["sessions", "recorded", async ({ page, shoot }) => {
      await drawer(page);
      await shoot("");
      const fold = page.locator('[data-session-child-fold="n-recorded"]:visible').first();
      const box = await fold.boundingBox();
      await (phone ? page.touchscreen.tap(box.x + box.width / 2, box.y + box.height / 2) : fold.click());
      await settle(page);
      await shoot("children");
    }],
    ["session-menu", "recorded", async ({ page, shoot }) => {
      await drawer(page);
      if (phone) await page.locator('[aria-label="row actions n-markdown"]').tap();
      else {
        await page.locator('[data-desktop-item="n-markdown"]:visible').first().focus();
        await page.keyboard.press("s");
      }
      await page.getByRole("menu").first().waitFor();
      await settle(page, 700);
      await shoot("");
    }],
    ["create", "recorded", async ({ page, shoot }) => {
      await drawer(page);
      const create = btn(page, phone ? "Create" : /^New session/i);
      const box = await create.boundingBox();
      await (phone ? page.touchscreen.tap(box.x + box.width / 2, box.y + box.height / 2) : create.click());
      await btn(page, /^Start/).waitFor();
      await settle(page, 900);
      await shoot("");
    }],
    ["composer", "recorded", async ({ page, shoot }) => {
      await page.locator(phone ? "textarea:visible" : ".cm-content:visible").first().click();
      if (!phone) await page.keyboard.press("i");
      await page.keyboard.type("Check the next change");
      await settle(page);
      await shoot("");
    }],
    open("run-settings", /^Open session run configuration/, /^options$/),
    open("usage", /^Open usage limits/, null),
    open("commands", /^Open the Desktop leader/, null),
    open("layout-menu", /^Layout: /, null),
    open("tab-menu", /^Tab actions/, null),
    open("format-menu", /^Editor mode and formatting/, null),
    open("tasks", /^Background tasks/, /^Background tasks/),
    open("jump", /^Jump to message/, null),
    open("branches", /^Branches & lineage/, null),
    open("explore", /^Switch to Explore view/, null),
    open("answer", /^Peek: answer here/, null),
    open("search", /^Search workspace/, null),
    open("agents", /^Agents/, /^Agents/, true),
    open("tool", /^Shell · Done/, /^Shell · Done/),
    open("fullscreen-composer", null, /^fullscreen editor/),
    open("trash", null, /^Trash/, true),
    open("trash-menu", null, /^Trash actions$/, true),
    open("about", null, /^About$/, true),
    open("attention", /sessions need action/, /sessions need action/, true),
    ...["file", "review"].map((kind) => [kind, "recorded", async ({ page, shoot }) => {
      await btn(page, phone ? "Open code" : /^New work tab/).click();
      if (phone) await btn(page, kind === "file" ? "Worktree files" : "Git changes").click();
      else {
        await page.locator("[role=option],[role^=menuitem]").filter({ hasText: "Code", visible: true }).first().click();
        await btn(page, "Show the Navigator").click();
      }
      await settle(page);
      if (kind === "file") {
        if (!phone) await page.locator("[data-review-navigator-tab=files]").click();
        else if (await btn(page, "Open file tree sidebar").isVisible()) await btn(page, "Open file tree sidebar").click();
      }
      const entry = page.getByText("README.md", { exact: true }).filter({ visible: true }).first();
      await entry.waitFor();
      await shoot("");
      await entry.click();
      await settle(page, 1200);
      await shoot("open");
    }]),
    ["settings", "recorded", async ({ page, shoot }) => {
      await drawer(page);
      await (phone ? page.getByRole("button", { name: "Settings", exact: true }).last() : page.locator("[data-desktop-global-action=settings]")).click();
      const attr = phone ? "data-mobile-settings-route" : "data-settings-section";
      await page.locator(phone ? "[data-mobile-settings-route=usage]" : '[data-settings-section="12"]').waitFor({ state: "attached" });
      await settle(page, 900);
      await shoot("");
      const keys = await page.locator(`[${attr}]`).evaluateAll((els, a) => [...new Set(els.map((e) => e.getAttribute(a)))], attr);
      for (const key of keys) {
        const target = page.locator(`[${attr}="${key}"]`).first();
        if (await target.evaluate((e) => e.closest("[data-service-later],[disabled],[aria-disabled=true]") !== null)) continue;
        await target.scrollIntoViewIfNeeded();
        await target.click();
        await settle(page, 900);
        await shoot(key);
        if (phone) {
          await btn(page, /^Back to Settings/).tap();
          await settle(page, 700);
        }
      }
      if (phone) return;
      // The list of a select, with the scale in it.
      await page.locator('[data-settings-section="2"]').first().click();
      await settle(page, 1200);
      await page.locator("[role=combobox].MuiSelect-select:visible").first().click();
      await settle(page);
      await shoot("select");
    }],
  ].filter(Boolean);
}

if (process.versions.bun) {
  const { serve } = await import("./replay.mjs");
  const [page, out, filter = "."] = process.argv.slice(2);
  const server = serve(page, true);
  const child = Bun.spawn(["node", import.meta.filename, out, String(server.url), filter], { stdout: "inherit", stderr: "inherit", env: { ...process.env, FONTCONFIG_FILE: process.env.MATRIX_VISUAL_FONTS } });
  process.exit(await child.exited);
} else if (process.argv[1] === import.meta.filename) await main(...process.argv.slice(2));
