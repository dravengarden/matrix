import type { Page } from "@playwright/test";
import type { Boot, Controls } from "./app/contract.ts";
import { expect, test, type VisualWindow } from "./harness.ts";
import { installTracker } from "./tracker.ts";

// What every spec does to the application under test.

const LAST_REPLY = "Step 8 is done";

export const desktop = (): boolean => test.info().project.name === "desktop";

export async function open(page: Page, boot: Boot = {}, settings: Record<string, string> = {}) {
  await page.addInitScript(installTracker);
  await page.addInitScript(
    ([value, stored]) => {
      // Playwright blocks installation. Model a browser without workers so the
      // reading assets never wait for a controller that cannot arrive.
      Reflect.deleteProperty(Navigator.prototype, "serviceWorker");
      Object.assign(window, { matrixVisualBoot: value });
      for (const [key, item] of Object.entries(stored)) localStorage.setItem(key, item);
    },
    [boot, settings] as const,
  );
  await page.goto("/");
}

/** Where everything is, and how many files have arrived. */
export const layout = (page: Page): Promise<string> =>
  page.evaluate(() => {
    const places = [...document.body.querySelectorAll("*")].map((node) => {
      const { height, left, top, width } = node.getBoundingClientRect();
      return `${left},${top},${width},${height}`;
    });
    return `${performance.getEntriesByType("resource").length}|${places.join("|")}`;
  });

/** The session is on screen and its late parts (code chunks, drafts, usage,
 * fonts) are in. A busy host loads them late, so wait for rest, not for a time. */
export async function ready(page: Page): Promise<void> {
  await expect(page.getByText(LAST_REPLY).first()).toBeVisible();
  await expect(page.locator("[data-markdown-fallback]")).toHaveCount(0);
  await page.evaluate(() => document.fonts.ready);
  let before = await layout(page);
  for (let calm = 0, tries = 0; calm < 4 && tries < 60; tries += 1) {
    await page.waitForTimeout(350);
    const now = await layout(page);
    calm = now === before ? calm + 1 : 0;
    before = now;
  }
}

export function act<Name extends keyof Controls>(
  page: Page,
  name: Name,
  ...args: Parameters<Controls[Name]>
): Promise<void> {
  return page.evaluate(
    ([control, values]) => {
      const controls = (window as unknown as VisualWindow).matrixVisual;
      (controls[control] as (...all: unknown[]) => void)(...values);
    },
    [name, args as unknown[]] as const,
  );
}

export const settle = (page: Page, ms = 1_800): Promise<void> => page.waitForTimeout(ms);
