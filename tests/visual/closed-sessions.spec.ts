import type { Page } from "@playwright/test";
import { act, desktop, open, ready } from "./app.ts";
import { expect, test } from "./harness.ts";

// The closed Sessions list stays mounted behind the page. On iOS, WebKit
// rebuilds the touch region of a whole layer whenever something in it repaints,
// and every element with its own `touch-action` makes that dearer. One running
// ring in a long closed list held up every frame of the page in front of it.
// WebKit for Linux has no such step, so this counts the causes, not the time.

const EXTRA = 40;

/** What the Sessions list costs: rings that repaint, rows with a touch region. */
const cost = (page: Page): Promise<{ closed: boolean; rings: number; rows: number; regions: number }> =>
  page.evaluate(() => {
    const rail = document.querySelector('[role="navigation"][aria-label="Sessions"]')?.parentElement;
    if (!rail) throw new Error("no Sessions list");
    const own = [...rail.querySelectorAll("*")].filter(
      (element) => getComputedStyle(element).touchAction !== "auto",
    );
    return {
      closed: rail.getAttribute("aria-hidden") === "true",
      rings: document
        .getAnimations()
        .filter(({ effect, playState }) => {
          const target = effect instanceof KeyframeEffect ? effect.target : null;
          return playState === "running" && target !== null && rail.contains(target);
        }).length,
      rows: rail.querySelectorAll("[data-session-id], .MuiListItemButton-root").length,
      // A grip needs its own region: without it iOS scrolls away a drag.
      regions: own.filter((element) => !element.matches(".matrix-session-grip")).length,
    };
  });

test("a closed Sessions list costs the page nothing", async ({ page }) => {
  test.skip(desktop(), "Desktop shows the list beside the page");
  await open(page);
  await ready(page);
  for (let index = 0; index < EXTRA; index += 1)
    await act(page, "addSession", `sess-visual-extra-${index}`, `Extra task ${index}`);
  for (const id of ["sess-live-review", "sess-visual-extra-1", "sess-visual-extra-2"])
    await act(page, "session", id, { status: "busy" });

  await expect.poll(async () => (await cost(page)).rows).toBeGreaterThanOrEqual(EXTRA);
  await expect.poll(() => cost(page)).toMatchObject({ closed: true, rings: 0, regions: 0 });

  await page.getByRole("button", { name: "Open sessions" }).first().click();
  await expect.poll(async () => (await cost(page)).rings).toBeGreaterThan(0);
  expect(await cost(page)).toMatchObject({ closed: false, regions: 0 });

  await page.getByRole("button", { name: "Close sessions" }).first().click();
  await expect.poll(() => cost(page)).toMatchObject({ closed: true, rings: 0 });
});
