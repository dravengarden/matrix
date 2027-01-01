import type { Page } from "@playwright/test";
import type { NewServiceBoot, NewServiceControls } from "./app/contract.ts";
import { expect } from "./harness.ts";

/** `just visual-test` builds these two beside the application. */
const FAKE = "/new-service.js";
const ADAPTER = "/adapter.js";

type ServiceWindow = Window & {
  matrixNewServiceBoot?: NewServiceBoot;
  readonly matrixNewService: NewServiceControls;
};

/** Open the page as the new service delivers it: the client adapter first, which
 * then starts the unchanged bundle (`next/gui/old-off.md`). */
export async function openNewService(
  page: Page,
  boot: NewServiceBoot = {},
  path = "/?session=n-first",
): Promise<void> {
  await page.route(
    (url) => url.pathname === "/" && !url.search.includes("-bundle-probe="),
    async (route) => {
      const response = await route.fetch();
      const html = await response.text();
      const module = /<script type="module"[^>]*src="([^"]+)"[^>]*><\/script>/.exec(html);
      expect(module, "the shell names its bundle").not.toBeNull();
      await route.fulfill({
        response,
        body: html
          .replace(module?.[0] ?? "", "")
          .replace(
            /<head>/,
            `<head><script src="${FAKE}"></script><script src="${ADAPTER}" data-old="off" data-main="${module?.[1]}"></script>`,
          ),
      });
    },
  );
  await page.addInitScript((value) => {
    (window as unknown as ServiceWindow).matrixNewServiceBoot = value;
  }, boot);
  await page.goto(path);
}

/** Everything that left the page so far. */
export const requests = (page: Page): Promise<readonly string[]> =>
  page.evaluate(() => (window as unknown as ServiceWindow).matrixNewService.requests());
export const commands = (page: Page): Promise<readonly Record<string, unknown>[]> =>
  page.evaluate(() => (window as unknown as ServiceWindow).matrixNewService.commands());
export const loseNext = (page: Page, tag: string): Promise<void> =>
  page.evaluate(
    (value) => (window as unknown as ServiceWindow).matrixNewService.loseNext(value),
    tag,
  );
export const dispatch = (page: Page, prompt: string): Promise<void> =>
  page.evaluate(
    (value) => (window as unknown as ServiceWindow).matrixNewService.dispatch(value),
    prompt,
  );
