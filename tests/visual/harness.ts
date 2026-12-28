import { type Page, test as base, expect } from "@playwright/test";
import type { Controls } from "./app/contract.ts";

/** Shortly after the mock server's own clock (`DEMO_NOW`). */
export const NOW = Date.UTC(2026, 11, 3, 8, 0, 0);

export type VisualWindow = Window & { readonly matrixVisual: Controls };

/** Switches a spec flips while the page runs. */
export interface Backend {
  /** Serve an index document that names a newer bundle. */
  newBuild: boolean;
}

export const test = base.extend<{ backend: Backend }>({
  backend: [
    async ({ baseURL, context, page }, use) => {
      const backend: Backend = { newBuild: false };
      const blocked: string[] = [];
      const origin = baseURL ?? "";
      await context.route("**/*", async (route) => {
        const url = new URL(route.request().url());
        if (url.protocol === "data:" || url.protocol === "blob:") return route.continue();
        if (url.origin !== origin) {
          blocked.push(url.href);
          return route.abort();
        }
        if (url.search.includes("-bundle-probe=")) {
          const response = await route.fetch();
          const html = await response.text();
          return route.fulfill({
            response,
            body: backend.newBuild
              ? html.replace(/\/assets\/main-[^"]+\.js/, "/assets/main-next.js")
              : html,
          });
        }
        if (url.pathname === "/version") return route.fulfill({ json: { version: "visual" } });
        if (url.pathname === "/healthz") return route.fulfill({ body: "ok" });
        return route.continue();
      });
      // Playwright blocks registration in this suite. Expose the browser's
      // unsupported case so the app cannot wait for a controller that will
      // never arrive. The production replay exercises real service workers.
      await context.addInitScript(() => {
        Reflect.deleteProperty(Navigator.prototype, "serviceWorker");
      });
      await page.clock.setFixedTime(NOW);
      await use(backend);
      expect(blocked, "no request may leave the mock").toEqual([]);
    },
    { auto: true },
  ],
});

export { expect };
