import type { Page } from "@playwright/test";
import type { NewServiceBoot } from "./app/contract.ts";
import { desktop, settle } from "./app.ts";
import { expect, test } from "./harness.ts";
import { openNewService } from "./newService.ts";

// The session list paints from this device before the service answers. A row
// is whole in that first paint: Provider mark, model and account label. What
// nobody has said yet is never drawn as a warning.

const NAMES = { personal: "Codex · Pika", research: "Antigravity · Emu" };
const accounts = { names: NAMES };
const LATE = { "/v1/projects": 3_000, "/v1/commands": 3_000 };

interface Row {
  readonly mark: boolean;
  readonly model: string | undefined;
  readonly account: string | undefined;
  readonly warning: boolean;
  readonly top: number;
}
type Frame = Readonly<Record<string, Row>>;

/** Every different state of the list, from its first frame on. */
function watchRows(): void {
  const frames: Record<string, unknown>[] = [];
  Object.assign(window, { rowFrames: frames });
  let last = "";
  const look = (): void => {
    const frame: Record<string, unknown> = {};
    for (const id of ["n-first", "n-second", "n-third"]) {
      let row: HTMLElement | null | undefined = document.querySelector<HTMLElement>(
        `[data-desktop-session-row] [data-item-id="${id}"], [data-desktop-item="${id}"]`,
      );
      if (!row) {
        row = document.querySelector<HTMLElement>(`button[aria-label='row actions ${id}']`);
        while (row && !row.querySelector("[data-account-badge]")) row = row.parentElement;
      }
      if (!row?.offsetHeight) continue;
      const chip = row.querySelector("[data-desktop-session-metadata]");
      const [red = 0, , blue = 0] = (chip ? getComputedStyle(chip).backgroundColor : "")
        .match(/[\d.]+/g)?.map(Number) ?? [];
      frame[id] = {
        mark: row.querySelector("svg[role=img] path") !== null,
        model: row.querySelector("[data-desktop-model-badge]")?.textContent ?? undefined,
        account: row.querySelector("[data-account-badge]")?.textContent ?? undefined,
        warning: red - blue > 30,
        top: Math.round(row.getBoundingClientRect().top),
      };
    }
    const now = JSON.stringify(frame);
    if (now !== last && now !== "{}") frames.push(frame);
    last = now;
    requestAnimationFrame(look);
  };
  requestAnimationFrame(look);
}
const frames = (page: Page): Promise<readonly Frame[]> =>
  page.evaluate(() => Reflect.get(window, "rowFrames") as Frame[]);

async function showList(page: Page): Promise<void> {
  if (!desktop()) await page.getByRole("button", { name: "Open sessions" }).first().tap();
  await settle(page, 900);
}
async function first(page: Page, boot: NewServiceBoot): Promise<void> {
  await page.addInitScript(watchRows);
  await openNewService(page, { quota: true, ...boot });
  await showList(page);
}
async function again(page: Page, boot: NewServiceBoot): Promise<void> {
  // The device copy is written behind the live list.
  await page.waitForTimeout(4_000);
  await page.addInitScript((value) => Object.assign(window, { matrixNewServiceBoot: value }), {
    quota: true,
    ...boot,
  });
  await page.reload();
  await showList(page);
}
/** The confirmed label is in, and everything before it has been seen. */
async function until(page: Page, label: string): Promise<readonly Frame[]> {
  await expect.poll(async () => (await frames(page)).at(-1)?.["n-first"]?.account).toBe(label);
  await settle(page, 4_000);
  return frames(page);
}
const model = (): string | undefined => (desktop() ? "astra" : undefined);

test.beforeEach(() => {
  test.skip(test.info().project.name === "ipad", "the phone shows the same list");
});

test("a later start shows whole rows at once and changes nothing", async ({ page }) => {
  await first(page, { accounts });
  await until(page, "Pika");
  await again(page, { accounts, late: LATE });
  const seen = await until(page, "Pika");
  for (const frame of seen) {
    expect(frame["n-first"]).toMatchObject({ mark: true, account: "Pika", warning: false });
    expect(frame["n-third"]).toMatchObject({ mark: true, account: "Emu", warning: false });
    expect(frame["n-second"]?.model?.toLowerCase()).toBe(model());
  }
});

test("the first start ever has no warning and no row moves", async ({ page }) => {
  await first(page, { accounts, late: { "/v1/projects": 1_500, "/v1/settings/providers": 2_000 } });
  const seen = await until(page, "Pika");
  expect(seen.flatMap((frame) => Object.values(frame)).filter((row) => row.warning)).toEqual([]);
  const settled = seen.filter((frame) => Object.keys(frame).length === 3);
  if (desktop()) expect(new Set(settled.map((frame) => frame["n-third"]?.top)).size).toBe(1);
  expect(seen.at(-1)?.["n-first"]).toMatchObject({ mark: true, account: "Pika" });
});

test("a renamed account changes its label only", async ({ page }) => {
  await first(page, { accounts });
  await until(page, "Pika");
  await again(page, { accounts: { names: { ...NAMES, personal: "Codex · Mew" } }, late: LATE });
  const seen = await until(page, "Mew");
  expect(seen[0]?.["n-first"]).toMatchObject({ mark: true, account: "Pika", warning: false });
  expect([...new Set(seen.map((frame) => frame["n-first"]?.account))]).toEqual(["Pika", "Mew"]);
  expect(seen.some((frame) => frame["n-first"]?.warning)).toBe(false);
});

test("an account that is gone stays a warning", async ({ page }) => {
  test.skip(!desktop(), "only the desktop row has a warning tone");
  await first(page, { accounts });
  await until(page, "Pika");
  await again(page, { accounts: { names: NAMES, gone: ["research"] }, late: LATE });
  await expect
    .poll(async () => (await frames(page)).at(-1)?.["n-third"])
    .toMatchObject({ account: "Account unavailable", warning: true });
  const seen = await until(page, "Pika");
  expect(seen[0]?.["n-third"]).toMatchObject({ account: "Emu", warning: false });
  expect(seen.at(-1)?.["n-third"]).toMatchObject({ warning: true });
  expect(seen.at(-1)?.["n-first"]).toMatchObject({ account: "Pika", warning: false });
});

/** Everything this device holds, as text. */
const stored = (page: Page): Promise<string> =>
  page.evaluate(async () => {
    const all: unknown[] = [{ ...localStorage }, { ...sessionStorage }];
    for (const { name = "" } of await indexedDB.databases()) {
      const database = await new Promise<IDBDatabase>((resolve, reject) => {
        const open = indexedDB.open(name);
        open.onsuccess = () => resolve(open.result);
        open.onerror = () => reject(open.error);
      });
      for (const store of database.objectStoreNames)
        all.push(
          await new Promise((resolve, reject) => {
            const read = database.transaction(store).objectStore(store).getAll();
            read.onsuccess = () => resolve(read.result);
            read.onerror = () => reject(read.error);
          }),
        );
      database.close();
    }
    return JSON.stringify(all);
  });

test("sign-out takes the labels off the device", async ({ page }) => {
  await first(page, { accounts });
  await until(page, "Pika");
  await expect.poll(() => stored(page)).toContain("Pika");
  await page.addInitScript(() => Object.assign(window, { matrixNewServiceBoot: { signedOut: true } }));
  const settings = page.getByRole("button", { name: "Settings", exact: true });
  await (desktop() ? page.locator("[data-desktop-global-action=settings]") : settings.last()).click();
  await page
    .locator(desktop() ? "[data-settings-section='10']" : "[data-mobile-settings-route=account]")
    .click();
  if (desktop()) await page.getByRole("button", { name: /^Sign out/ }).click();
  await page.getByRole("button", { name: /^Sign out on this device/ }).click();
  if (desktop()) await page.getByRole("button", { name: "Sign out this device" }).click();
  await expect(page.locator("[data-account-badge]")).toHaveCount(0);
  await settle(page, 2_000);
  expect(await stored(page)).not.toContain("Pika");
});
