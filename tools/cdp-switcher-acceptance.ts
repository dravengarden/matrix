/** Shift Shift's Switch dialog in a running Chrome: state glyphs, the fact
 * column, row geometry and trusted keys, with light and dark screenshots.
 *
 * Usage: bun tools/cdp-switcher-acceptance.ts http://127.0.0.1:9222 <out-dir>
 */
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { type FixturePage, openFixturePage } from "./cdp-fixture.ts";

const endpoint = process.argv[2] ?? "http://127.0.0.1:9222";
const out = process.argv[3];
if (!out?.startsWith("/")) throw new Error("expected an absolute output directory");

interface Row {
  key: string;
  height: number;
  selected: boolean;
  text: string;
  glyph: string | null;
  factsLeft: number | null;
  overflow: boolean;
}

const READ = `[...document.querySelectorAll("[data-desktop-recent-index]")].map((row) => {
  const facts = row.querySelector("[data-desktop-recent-facts]");
  const glyph = row.querySelector("[data-desktop-recent-state] [aria-label], [data-desktop-recent-state] [data-session-activity]");
  return {
    key: row.dataset.desktopRecentKey,
    height: row.getBoundingClientRect().height,
    selected: row.getAttribute("aria-selected") === "true",
    text: row.innerText,
    glyph: glyph && (glyph.getAttribute("aria-label") ?? "Running…"),
    factsLeft: facts && Math.round(facts.getBoundingClientRect().left),
    overflow: row.scrollWidth > row.clientWidth,
  };
})`;

function check(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}

async function until(page: FixturePage, expression: string, message: string) {
  for (let attempt = 0; attempt < 150; attempt++) {
    if (await page.evaluate<boolean>(`Boolean(${expression})`)) return;
    await Bun.sleep(100);
  }
  throw new Error(message);
}

async function press(page: FixturePage, key: string, code: string, keyCode: number) {
  const base = { key, code, windowsVirtualKeyCode: keyCode, nativeVirtualKeyCode: keyCode };
  const text = key.length === 1 ? { type: "keyDown", text: key } : { type: "rawKeyDown" };
  await page.send("Input.dispatchKeyEvent", { ...text, ...base });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", ...base });
  await Bun.sleep(80);
}

async function shot(page: FixturePage, name: string) {
  const { data } = await page.send("Page.captureScreenshot", { format: "png" });
  await writeFile(join(out!, `${name}.png`), Buffer.from(data, "base64"));
}

const rows = (page: FixturePage) => page.evaluate<Row[]>(READ);
const row = (list: Row[], key: string) => list.find((entry) => entry.key === key);

async function acceptance(page: FixturePage, theme: string) {
  await until(page, "globalThis.paletteFixture ?? globalThis.paletteError", "fixture did not mount");
  const error = await page.evaluate<string | null>("globalThis.paletteError ?? null");
  check(!error, String(error));
  await page.evaluate("paletteFixture.openSwitcher()");
  await until(page, 'document.activeElement?.matches("[data-desktop-recent]")', "Switch has no focus");
  await Bun.sleep(600);
  await shot(page, `switcher-${theme}`);

  let list = await rows(page);
  check(list.length === 9, `expected nine rows, got ${list.length}`);
  check(list.every((entry) => !entry.overflow), "a row overflows");
  check(list.every((entry) => entry.height === list[0]!.height), "rows differ in height");
  check(list[0]!.height <= 40, `a row is ${list[0]!.height}px tall`);
  const sessions = list.filter((entry) => !entry.key.startsWith("draft:"));
  const silent = sessions.filter((entry) => !entry.glyph).map((entry) => entry.key);
  check(silent.length === 0, `no state glyph: ${silent.join()}`);
  check(new Set(sessions.map((entry) => entry.factsLeft)).size === 1, "facts are not one column");
  check(row(list, "palette-0")?.glyph === "Running…", "a busy session does not show as running");
  check(row(list, "palette-3")?.text.includes("Approval"), "a waiting row lost its reason");
  check(list.every((entry) => !/\bnow\b/.test(entry.text)), "a row spends ink on “now”");
  check(row(list, "palette-0")?.selected, "Enter is not the previous item");

  const order = list.map((entry) => entry.key).join();
  await page.evaluate('paletteFixture.setStatus("palette-1", "busy")');
  await Bun.sleep(150);
  list = await rows(page);
  check(row(list, "palette-1")?.glyph === "Running…", "state is not live while Switch is open");
  check(list.map((entry) => entry.key).join() === order, "rows moved while Switch was open");

  await press(page, "j", "KeyJ", 74);
  check(row(await rows(page), "palette-1")?.selected, "J did not move");
  await press(page, "Enter", "Enter", 13);
  await until(page, '!document.querySelector("[data-desktop-recent]")', "Enter did not close Switch");
  const opened = await page.evaluate<string[]>("paletteFixture.opened");
  check(opened.join() === "palette-1", `Enter opened ${opened.join()}`);
}

await mkdir(out, { recursive: true });
for (const theme of ["light", "dark"]) {
  const page = await openFixturePage(
    endpoint,
    "desktop-palette",
    () => `<!doctype html><script>
localStorage.setItem("matrix:theme-system-default-v1", "1");
localStorage.setItem("matrix-theme-mode", "${theme}");
globalThis.MatrixDeviceProof = { proof: async () => "fixture", resetChallenge() {}, install() {} };
</script><script type="module">
import { mountDesktopPaletteFixture } from "/fixture.js";
try { globalThis.paletteFixture = await mountDesktopPaletteFixture(); } catch (error) { globalThis.paletteError = String(error); }
</script>`,
  );
  try {
    await page.send("Emulation.setDeviceMetricsOverride", {
      width: 1200,
      height: 800,
      deviceScaleFactor: 2,
      mobile: false,
    });
    await acceptance(page, theme);
    console.log(JSON.stringify({ ok: true, theme, browser: page.browser }));
  } catch (error) {
    await shot(page, `failed-${theme}`).catch(() => {});
    throw error;
  } finally {
    await page.close();
  }
}
