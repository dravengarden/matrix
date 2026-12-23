import type { Locator, Page } from "@playwright/test";
import { act, desktop, open, settle } from "./app.ts";
import { expect, test } from "./harness.ts";

// The start page of a session nobody has written to yet. What a person
// focused or opened there stays theirs until they act: saves, reconnects and
// session updates arrive in the meantime.

const SESSION = "sess-live-ui";
/** Longer than a save's shortest lock and every menu transition. */
const LATER_MS = 900;

const panel = (page: Page): Locator => page.locator("[data-session-start-settings]");
const field = (page: Page, name: string): Locator =>
  desktop()
    ? panel(page).getByRole("combobox", { name })
    : panel(page).locator(`select[aria-label="${name}"]`);
const pane = (page: Page): Locator =>
  page.locator('[data-desktop-region="conversation.transcript"][data-desktop-focused="true"]');
const rings = (page: Page): Locator => panel(page).locator(".Mui-focused:has(> [role=combobox])");

async function start(page: Page): Promise<void> {
  await open(page, { unstarted: true });
  await expect(field(page, "Preset")).toBeVisible();
  await expect(panel(page).getByRole("button", { name: "Replace or fork" })).toBeEnabled();
  await settle(page);
}

/** The session changes a live page receives while a person looks at it. */
async function sessionUpdates(page: Page): Promise<void> {
  for (let round = 0; round < 3; round += 1) {
    await act(page, "session", SESSION, { context_used: 100 + round });
    await act(page, "session", "sess-visual-1", { status: round % 2 === 0 ? "busy" : "running" });
    await page.waitForTimeout(150);
  }
}

/** The same, and the socket drops once. Each drop in a row waits longer to
 * reconnect, so a test uses this sparingly. */
async function updates(page: Page): Promise<void> {
  await sessionUpdates(page);
  await act(page, "disconnect");
  await expect(panel(page).getByText("Reconnect to change settings.")).toBeVisible();
  await act(page, "connect");
  await expect(panel(page).getByText("Reconnect to change settings.")).toBeHidden();
  await page.waitForTimeout(LATER_MS);
}

for (const colorScheme of ["light", "dark"] as const) {
  test.describe(`start page, ${colorScheme}`, () => {
    test.use({ colorScheme });

    test("a press on empty space lights the pane and leaves it lit", async ({ page }) => {
      test.skip(!desktop(), "touch has no pane highlight; a tap opens the composer");
      await start(page);
      const title = page.getByText("Start a conversation");
      for (const spot of [title, panel(page).getByText("Preset", { exact: true })]) {
        await page
          .locator("[data-desktop-region='prompt.composer'] [contenteditable='true']")
          .focus();
        await expect(pane(page)).toHaveCount(0);
        await spot.hover();
        await page.mouse.down();
        await expect(pane(page)).toHaveCount(1);
        await page.mouse.up();
        await page.waitForTimeout(LATER_MS);
        await expect(pane(page)).toHaveCount(1);
      }
    });

    for (const name of ["Preset", "Model", "Effort"]) {
      test(`${name}: focus stays through updates and a choice`, async ({ page }) => {
        await start(page);
        const control = field(page, name);
        await control.focus();
        await updates(page);
        await expect(control).toBeFocused();

        if (!desktop()) {
          const values = await control
            .locator("option:not(:disabled)")
            .evaluateAll((all) => all.map((node) => (node as HTMLOptionElement).value));
          const next = values.find((value) => value !== "") ?? "";
          const now = await control.inputValue();
          await control.selectOption(values.find((value) => value !== now) ?? next);
          await page.waitForTimeout(LATER_MS);
          await expect(control).toBeFocused();
          return;
        }

        const before = await control.boundingBox();
        for (const pick of ["mouse", "keyboard"] as const) {
          const shown = (await control.textContent()) ?? "";
          if (pick === "mouse") await control.click();
          else await page.keyboard.press("Enter");
          await expect(page.getByRole("listbox")).toBeVisible();
          await updates(page);
          await expect(page.getByRole("option", { selected: true })).toBeFocused();
          await expect(rings(page)).toHaveCount(1);

          const other = page.locator(
            "[role=option]:not([aria-disabled=true]):not([aria-selected=true])",
          );
          if (pick === "mouse") await other.first().click();
          else {
            await other.first().focus();
            await page.keyboard.press("Enter");
          }
          await expect(page.getByRole("listbox")).toHaveCount(0);
          await page.waitForTimeout(LATER_MS);
          await expect(control).not.toHaveText(shown);
          await expect(control).toBeFocused();
          await expect(rings(page)).toHaveCount(1);
          expect(await control.boundingBox(), "a save moves nothing").toEqual(before);
        }

        await page.keyboard.press("Tab");
        await expect(rings(page).filter({ has: control })).toHaveCount(0);
      });
    }

    test("buttons and switches keep focus through updates and a save", async ({ page }) => {
      await start(page);
      for (const name of ["More options", "Tools & memory", "Select sessions", "Replace or fork"]) {
        const button = panel(page).getByRole("button", { name });
        await button.focus();
        await sessionUpdates(page);
        await expect(button).toBeFocused();
      }
      await panel(page).getByRole("button", { name: "Tools & memory" }).press("Enter");
      const memory = panel(page).getByLabel("Memory tools");
      await memory.focus();
      await updates(page);
      await expect(memory).toBeFocused();
      await page.keyboard.press("Space");
      await page.waitForTimeout(LATER_MS);
      await expect(memory).toBeFocused();
    });
  });
}
