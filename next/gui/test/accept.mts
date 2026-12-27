import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { setTimeout as pause } from "node:timers/promises";
import { chromium, webkit, type Page } from "playwright";
import { record } from "../../crates/service/contract.generated.ts";
import { withProbe } from "./probe.mts";

const oldTitle = "Session of the old Matrix";
const newTitle = "T1 new first";
const oldId = "sess-old00001";
const newId = "n-recorded";
const out = process.env["RESULTS"];
assert(out !== undefined && out !== "");
await mkdir(out, { recursive: true });

function deliveries(log: string[], text: string, old: boolean): string[] {
  const found: string[] = [];
  for (const line of log) {
    if (!line.startsWith("OLD {") && !line.startsWith("{")) continue;
    const value: unknown = JSON.parse(line.replace(/^OLD /, ""));
    if (!record(value) || value["text"] !== text) continue;
    assert.equal(line.startsWith("OLD "), old, line);
    assert.equal(old ? value["type"] : value["tag"], old ? "submit" : "prompt");
    assert.equal(old ? value["session_id"] : value["session"], old ? oldId : newId);
    const id = old ? value["cmid"] : value["operation"];
    assert(typeof id === "string" && id.length > 0);
    found.push(id);
  }
  return found;
}

async function until(check: () => boolean): Promise<void> {
  const end = Date.now() + 18000;
  while (!check()) {
    assert(Date.now() < end, "expected fixture receipt");
    await pause(100);
  }
}

function verify(name: string, log: string[], receipts: Map<string, boolean>): void {
  assert.equal(receipts.size, 6);
  const operations = new Set<string>();
  for (const [text, old] of receipts) {
    const ids = deliveries(log, text, old);
    for (const id of ids) operations.add(id);
    if (ids.length !== 1) {
      console.error(name, "submit count", text, ids);
      process.exitCode = 1;
    }
  }
  assert.equal(operations.size, 6);
  const approvals = log
    .filter((line) => line.startsWith("{"))
    .map((line): unknown => JSON.parse(line))
    .filter((value) => record(value) && value["tag"] === "approve");
  assert.equal(approvals.length, 3);
  assert.equal(
    new Set(
      approvals.map((value) => {
        assert(
          record(value) && value["session"] === newId && typeof value["operation"] === "string",
        );
        return value["operation"];
      }),
    ).size,
    3,
  );
}

async function unknownRoute(page: Page): Promise<void> {
  const refused = await page.evaluate(
    async () => (await fetch("/api/t1-unknown/n-recorded")).status,
  );
  assert.equal(refused, 409);
}

async function selectSession(page: Page, phone: boolean, title: string): Promise<void> {
  if (phone) await page.getByRole("button", { name: "Open sessions", exact: true }).click();
  const row = page
    .getByRole("button")
    .filter({ has: page.getByText(title, { exact: true }) })
    .first();
  await row.click();
  if (phone) await page.getByRole("heading", { name: title, exact: true }).waitFor();
  else await page.getByRole("region", { name: "Prompt for " + title, exact: true }).waitFor();
}

async function story(
  page: Page,
  url: string,
  phone: boolean,
  log: string[],
  name: string,
): Promise<void> {
  const button = (label: RegExp) => page.getByRole("button", { name: label }).first();
  const editor = phone
    ? page.locator("textarea[data-mobile-native-textarea]")
    : page.locator("[data-desktop-region='prompt.composer'] [contenteditable=true]");
  const screen = async (step: string) =>
    await page.screenshot({ path: out + "/" + name + "-" + step + ".png" });
  const control = async (path: string, data: string) => {
    const ok = await page.evaluate(
      async ([path, data]) => (await fetch("/fixture/" + path, { method: "POST", body: data })).ok,
      [path, data] as const,
    );
    assert(ok);
  };
  const select = (title: string) => selectSession(page, phone, title);
  async function type(text: string): Promise<void> {
    await editor.click();
    if (!phone) await page.keyboard.press("i");
    await page.keyboard.insertText(text);
    assert.equal(
      await editor.evaluate((el) =>
        el instanceof HTMLTextAreaElement ? el.value : el.textContent,
      ),
      text,
    );
  }
  async function submit(text: string, old: boolean): Promise<void> {
    await type(text);
    await button(phone ? /^send$/i : /Choose delivery mode/).click();
    if (!phone) {
      const label =
        old || process.env["ADAPTER"] !== undefined
          ? /^(Send now|Send to resume|Queue next)/
          : /^Send$/;
      await page.getByRole("menuitem", { name: label }).click();
    }
  }
  async function controlled(): Promise<void> {
    await page.waitForFunction(() => navigator.serviceWorker.controller?.state === "activated");
    assert.equal(
      await page.evaluate(() => navigator.serviceWorker.controller?.scriptURL),
      url + "sw.js",
    );
    await editor.waitFor();
  }
  const receipts = new Map<string, boolean>();
  async function received(text: string, old: boolean): Promise<void> {
    await until(() => deliveries(log, text, old).length > 0);
    assert.equal(deliveries(log, text, old).length, 1);
    receipts.set(text, old);
    if (old)
      await page
        .getByText("Old receipt " + text, { exact: true })
        .last()
        .waitFor();
    else {
      await button(/^Allow once/).waitFor();
      await pause(800);
      await button(/^Allow once/).click();
      await page
        .getByText("New receipt " + text, { exact: true })
        .last()
        .waitFor();
    }
  }
  await page.goto(url);
  await controlled();
  await unknownRoute(page);
  await select(oldTitle);
  await submit("T1 old first", true);
  await received("T1 old first", true);
  await select(newId);
  await submit(newTitle, false);
  await received(newTitle, false);
  assert(log.includes("LOST " + deliveries(log, newTitle, false)[0]));
  await screen("both");
  console.log(name, "both sent with worker active");

  for (const old of [true, false]) {
    const side = old ? "old" : "new";
    await select(old ? oldTitle : newTitle);
    await control("away", side);
    await page.reload();
    await controlled();
    await select(old ? oldTitle : newTitle);
    await page
      .getByText(old ? /Which side is this/ : /piece by piece/)
      .first()
      .waitFor();
    if (process.env["ADAPTER"] === undefined) {
      if (phone) await button(/^Open sessions$/).click();
      await page
        .getByText(old ? "The old Matrix cannot be reached" : "The new Matrix cannot be reached", {
          exact: true,
        })
        .first()
        .waitFor();
      await screen(side + "-away");
      if (phone)
        await page
          .getByRole("button")
          .filter({ has: page.getByText(old ? oldTitle : newTitle, { exact: true }) })
          .first()
          .click();
    } else await screen(side + "-away");
    const held = "T1 kept " + side;
    await submit(held, old);
    await select(old ? newTitle : oldTitle);
    const live = "T1 live " + side;
    await submit(live, !old);
    await received(live, !old);
    assert.deepEqual(deliveries(log, held, old), []);
    await control("away", "none");
    await select(old ? oldTitle : newTitle);
    await received(held, old);
    console.log(name, side, "away, reload and return");
  }
  verify(name, log, receipts);
  await select(newTitle);
  await type("T1 kept at sign-out");
  await control("access", "out");
  await page.waitForFunction(() => Reflect.get(window, "matrixNewAccess") === "signed-out");
  await button(/^Sign in to new sessions$/).waitFor();
  await screen("signed-out");
  await button(/^Sign in to new sessions$/).click();
  await page.getByText("fixture sign-in reached").waitFor({ timeout: 15000 });
  assert.equal(log.filter((line) => line === "SIGN-IN").length, 1);
  assert.equal(new URL(page.url()).pathname, "/auth/sign-in");
  await control("access", "in");
  await page.goto(url);
  await controlled();
  await page.waitForFunction(() => Reflect.get(window, "matrixNewAccess") === "ready");
  await select(newTitle);
  assert.equal(
    await editor.evaluate((el) => (el instanceof HTMLTextAreaElement ? el.value : el.textContent)),
    "T1 kept at sign-out",
  );
  assert.deepEqual(deliveries(log, "T1 kept at sign-out", false), []);
  verify(name, log, receipts);
  console.log(name, "draft restored");
}

for (const arg of process.argv.slice(2))
  assert(/^(chromium|webkit)-(phone|desktop)$/.test(arg), arg);
for (const engine of [chromium, webkit])
  for (const phone of [false, true]) {
    const name = engine.name() + "-" + (phone ? "phone" : "desktop");
    if (process.argv.length > 2 && !process.argv.includes(name)) continue;
    await withProbe(async (url, log, pin) => {
      const browser = await engine.launch({
        args: engine === chromium ? ["--ignore-certificate-errors-spki-list=" + pin] : [],
      });
      try {
        const page = await browser.newPage({
          isMobile: phone,
          hasTouch: phone,
          serviceWorkers: "allow",
          ignoreHTTPSErrors: engine === webkit,
          viewport: phone ? { width: 390, height: 844 } : { width: 1400, height: 920 },
        });
        page.setDefaultTimeout(10000);
        try {
          await story(page, url, phone, log, name);
        } catch (error) {
          console.error(name, error);
          process.exitCode = 1;
          await page.screenshot({ path: out + "/" + name + "-failure.png" });
          await writeFile(out + "/" + name + ".aria", await page.locator("body").ariaSnapshot());
        }
        await writeFile(out + "/" + name + ".log", log.join("\n"));
        const leaks = log.filter(
          (line) =>
            line.startsWith('ROUTE ["/api/') &&
            !line.startsWith('ROUTE ["/api/telemetry/') &&
            line.includes(newId),
        );
        if (leaks.length > 0) {
          process.exitCode = 1;
          console.error(name, "wrong side", leaks[0]?.slice(0, 180));
        }
      } finally {
        await browser.close();
      }
    });
  }
