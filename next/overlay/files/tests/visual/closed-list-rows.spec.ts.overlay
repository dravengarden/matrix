import type { Page } from "@playwright/test";
import { act, desktop, open, ready } from "./app.ts";
import { expect, test } from "./harness.ts";

// The closed Sessions list stays in the document behind the page. Every row in
// it makes the keyboard slower to open, so it holds only what opening it shows.

const SESSIONS = 300;
const extra = (index: number): string => `sess-visual-extra-${index}`;

interface ListState {
  closed: boolean;
  rows: number;
  /** Pixels of the visible list without a row. */
  hole: number;
  top: number;
  height: number;
}

const list = (page: Page): Promise<ListState> =>
  page.evaluate(() => {
    const element = document.querySelector<HTMLElement>("ul[data-mobile-overflow-layer]");
    const rail = document.querySelector(
      '[role="navigation"][aria-label="Sessions"]',
    )?.parentElement;
    if (!element || !rail) throw new Error("no Sessions list");
    const view = element.getBoundingClientRect();
    const seen = (node: Element): number => {
      const box = node.getBoundingClientRect();
      return Math.max(0, Math.min(box.bottom, view.bottom) - Math.max(box.top, view.top));
    };
    return {
      closed: rail.getAttribute("aria-hidden") === "true",
      rows: element.querySelectorAll("[data-desktop-item]").length,
      hole: [...element.querySelectorAll("[data-rows-gap]")].reduce(
        (sum, gap) => sum + seen(gap),
        0,
      ),
      top: element.scrollTop,
      height: element.scrollHeight,
    };
  });

/** Scrolls and gives the list the frames in which it mounts rows. */
const scrollTo = (page: Page, top: number): Promise<void> =>
  page.evaluate(async (value) => {
    const element = document.querySelector<HTMLElement>("ul[data-mobile-overflow-layer]");
    if (element) element.scrollTop = value;
    for (let frame = 0; frame < 3; frame += 1)
      await new Promise((done) => requestAnimationFrame(done));
  }, top);

async function fill(page: Page): Promise<void> {
  await open(page);
  await ready(page);
  await page.evaluate((count) => {
    const { matrixVisual } = window as unknown as {
      matrixVisual: { addSession: (id: string, title: string) => void };
    };
    for (let index = 0; index < count; index += 1)
      matrixVisual.addSession(`sess-visual-extra-${index}`, `Extra task ${index}`);
  }, SESSIONS);
  await expect.poll(async () => (await list(page)).height).toBeGreaterThan(SESSIONS * 40);
}

const openList = async (page: Page): Promise<void> => {
  await page.getByRole("button", { name: "Open sessions" }).first().click();
  await expect.poll(async () => (await list(page)).closed).toBe(false);
};
const closeList = async (page: Page): Promise<void> => {
  await page.getByRole("button", { name: "Close sessions" }).first().click();
  await expect.poll(async () => (await list(page)).closed).toBe(true);
};

test.beforeEach(() => {
  test.skip(desktop(), "Desktop shows the list beside the page");
});

test("the closed Sessions list mounts only the rows that opening it shows", async ({ page }) => {
  await fill(page);
  await expect.poll(async () => (await list(page)).rows).toBeLessThanOrEqual(60);
  expect((await list(page)).rows).toBeGreaterThan(10);
  expect(await list(page)).toMatchObject({ closed: true, hole: 0 });
  const { height } = await list(page);

  await openList(page);
  await page.waitForTimeout(400);
  expect((await list(page)).hole).toBe(0);

  // Reading down mounts rows ahead and moves nothing that is already there.
  for (let top = 500; top < 6000; top += 500) {
    await scrollTo(page, top);
    expect(await list(page)).toMatchObject({ hole: 0, top });
  }
  await scrollTo(page, height * 0.7);
  const far = await list(page);
  expect(far.hole).toBe(0);
  expect(Math.abs(far.height - height)).toBeLessThanOrEqual(1);

  await closeList(page);
  await expect.poll(async () => (await list(page)).rows).toBeLessThanOrEqual(60);
  expect(await list(page)).toMatchObject({ hole: 0, top: far.top, height: far.height });
});

test("a drag by the grip lands where it is dropped in a partly mounted list", async ({ page }) => {
  await fill(page);
  await openList(page);
  await page.waitForTimeout(400);
  const titles = (): Promise<string[]> =>
    page
      .locator("ul[data-mobile-overflow-layer] [data-desktop-item]")
      .evaluateAll((rows) => rows.map((row) => row.getAttribute("data-desktop-item") ?? ""));
  await page.locator(`[data-desktop-item="${extra(SESSIONS - 1)}"]`).scrollIntoViewIfNeeded();
  await page.waitForTimeout(200);
  const row = (index: number) => page.locator(`[data-desktop-item="${extra(index)}"]`);
  const from = await row(SESSIONS - 1)
    .locator(".matrix-session-grip")
    .boundingBox();
  const to = await row(SESSIONS - 4).boundingBox();
  if (!from || !to) throw new Error("rows are not on screen");
  await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + from.width / 2, to.y + to.height * 0.8, { steps: 6 });
  await page.mouse.up();
  await expect
    .poll(async () => {
      const shown = await titles();
      const at = shown.indexOf(extra(SESSIONS - 1));
      return shown.slice(at - 1, at + 2);
    })
    .toEqual([extra(SESSIONS - 4), extra(SESSIONS - 1), extra(SESSIONS - 5)]);
});

test("a drag that scrolls past the mounted rows drops under the finger", async ({ page }) => {
  await fill(page);
  await openList(page);
  await page.waitForTimeout(400);
  const row = page.locator(`[data-desktop-item="${extra(SESSIONS - 1)}"]`);
  const grip = await row.locator(".matrix-session-grip").boundingBox();
  const view = await page.locator("ul[data-mobile-overflow-layer]").boundingBox();
  if (!grip || !view) throw new Error("rows are not on screen");
  const x = grip.x + grip.width / 2;
  await page.mouse.move(x, grip.y + grip.height / 2);
  await page.mouse.down();
  await page.mouse.move(x, view.y + view.height - 4, { steps: 6 });
  await expect.poll(async () => (await list(page)).top, { timeout: 20_000 }).toBeGreaterThan(4000);
  const drop = view.y + view.height / 2;
  await page.mouse.move(x, drop, { steps: 6 });
  await page.waitForTimeout(300);
  expect((await list(page)).hole).toBe(0);
  await page.mouse.up();
  await page.waitForTimeout(500);
  const landed = await row.boundingBox();
  expect(Math.abs((landed?.y ?? 0) + (landed?.height ?? 0) / 2 - drop)).toBeLessThan(60);
});

test("opening the list far from the current session never shows a gap", async ({ page }) => {
  await fill(page);
  await openList(page);
  // useSessionListCommands positions the current session on the second frame
  // after opening. Let that finish before setting up the distant selection.
  await page.evaluate(async () => {
    for (let frame = 0; frame < 3; frame += 1) await new Promise(requestAnimationFrame);
  });
  await scrollTo(page, 9000);
  expect((await list(page)).top).toBe(9000);
  const deep = page.locator(`[data-desktop-item="${extra(SESSIONS - 170)}"]`);
  await deep.click();
  await expect.poll(async () => (await list(page)).closed).toBe(true);
  await scrollTo(page, 0);
  // The worst hole of all frames, from the press until the list has scrolled.
  const worst = page.evaluate(async () => {
    const element = document.querySelector("ul[data-mobile-overflow-layer]");
    let hole = 0;
    for (const end = performance.now() + 2500; performance.now() < end; ) {
      await new Promise((done) => requestAnimationFrame(done));
      const view = element?.getBoundingClientRect();
      for (const gap of element?.querySelectorAll("[data-rows-gap]") ?? []) {
        const box = gap.getBoundingClientRect();
        if (view)
          hole = Math.max(hole, Math.min(box.bottom, view.bottom) - Math.max(box.top, view.top));
      }
    }
    return hole;
  });
  await openList(page);
  expect(await worst).toBe(0);
  expect((await list(page)).top).toBeGreaterThan(5000);
  await expect(deep).toBeInViewport();
});

test("a session made elsewhere leaves no gap in the open list", async ({ page }) => {
  await fill(page);
  await openList(page);
  await scrollTo(page, 4000);
  await act(page, "addSession", "sess-visual-late", "Made elsewhere");
  await page.waitForTimeout(200);
  expect((await list(page)).hole).toBe(0);
});
