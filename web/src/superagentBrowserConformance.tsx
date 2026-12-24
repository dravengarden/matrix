/** Retired settings must stay absent even when a Controller has saved supervision data. */
import type { ReactNode } from "react";
import { PREFERENCES_CHANGED } from "./aboutPreferences";
import { ProductAuthGate } from "./auth/ProductAuthGate";
import { SettingsShell } from "./SettingsShell";
import type { SuperagentConfig } from "./superagentPreferences";
import { classifySurface } from "./surface/profile";
import { SurfaceScope } from "./surface/SurfaceProfile";

async function until<T>(read: () => T | null | undefined | false, label: string): Promise<T> {
  for (let n = 0; n < 100; n++) {
    const value = read();
    if (value) return value;
    await new Promise((resolve) => setTimeout(resolve, 30));
  }
  throw new Error(
    `${label}: ${(document.body.textContent ?? "").slice(0, 2000)}; inputs: ${[...document.querySelectorAll("input")].map((input) => input.getAttribute("aria-label") ?? input.type).join(", ")}`,
  );
}

export function superagentBrowserFixture() {
  // Legacy preferences can still exist on the Service after the UI retirement.
  const config: SuperagentConfig = {
    sources: [],
    projects: {
      cowboy: {
        profile: "project.cowboy",
        coordinator: "coordinator",
        mode: "observe",
        preset: "astra-6-3-medium",
        max_followups: 2,
        learning: false,
      },
    },
    sessions: { parent: { project: "cowboy", mode: "observe", mandate: "" } },
  };
  const requests: string[] = [];
  function assertAbsent(surface: string): void {
    if (/super[- ]?agent/i.test(document.body.textContent ?? "")) {
      throw new Error(`${surface}: retired Superagent controls rendered`);
    }
    if (requests.length) {
      throw new Error(`${surface}: unexpected supervision requests: ${requests.join(", ")}`);
    }
  }

  return {
    fetch(url: string, init?: RequestInit): Promise<Response> | undefined {
      const path = url.split("?")[0];
      if (path === "/api/preferences/superagent") {
        requests.push(url);
        return Promise.resolve(
          Response.json({
            dataset: { dataset_id: "calls-fixture", user_id: "call-account-fixture" },
            preferences: { scope: "superagent", revision: 1, values: { configuration: config } },
          }),
        );
      }
      if (path === "/api/superagent/activity") {
        requests.push(url);
        return Promise.resolve(Response.json({ activity: [], next: null }));
      }
      if (
        path === "/api/preferences" &&
        init?.method === "PUT" &&
        JSON.parse(String(init.body)).scope === "superagent"
      ) {
        requests.push(`PUT ${url}`);
        return Promise.resolve(new Response("unexpected supervision write", { status: 400 }));
      }
      return undefined;
    },
    assertAbsent,
    async verifySettings(
      render: (node: ReactNode) => unknown,
      observe?: (state: string) => Promise<void>,
    ): Promise<void> {
      const profile = (desktop: boolean) =>
        classifySurface({
          finePointer: desktop,
          hover: desktop,
          tabletWidth: desktop,
          touchCapable: !desktop,
          desktopHost: desktop,
        });
      const shell = (desktop: boolean) => (
        <SurfaceScope profile={profile(desktop)}>
          <ProductAuthGate>
            <SettingsShell
              key={desktop ? "desktop" : "mobile"}
              open
              initialTab={desktop ? "integration" : "settings"}
              initialSection="agent"
              themeMode={localStorage.getItem("cowboy-theme-mode") === "dark" ? "dark" : "light"}
              onSetThemeMode={() => {}}
              onClose={() => {}}
            />
          </ProductAuthGate>
        </SurfaceScope>
      );
      render(shell(true));
      const workbench = await until(
        () => document.querySelector<HTMLElement>("[data-desktop-settings-workbench]"),
        "Desktop Settings Center did not mount",
      );
      const search = workbench.querySelector<HTMLInputElement>(
        "input[aria-label='Search settings']",
      )!;
      const setQuery = (value: string): void => {
        search.focus();
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(
          search,
          value,
        );
        search.dispatchEvent(new Event("input", { bubbles: true }));
      };
      const tools = () =>
        workbench.querySelector<HTMLButtonElement>(
          "[data-settings-card-toggle][aria-label='Agent tools and context rollover']",
        );
      await until(tools, "Agent tools and context rollover disclosure is missing");
      assertAbsent("Desktop Settings index");
      for (const query of ["superagent", "Super-agent"]) {
        setQuery(query);
        await until(
          () => workbench.textContent?.includes(`No settings match “${query}”.`),
          "retired Superagent must not appear in settings search",
        );
        if (workbench.querySelector("[data-settings-section], [data-settings-card]")) {
          throw new Error("search returned a destination for retired Superagent controls");
        }
      }
      await observe?.("settings-retired-search");
      setQuery("concurrent calls");
      await until(
        () =>
          tools()?.getAttribute("aria-expanded") === "true" &&
          workbench.querySelector("input[aria-label='Allow agent calls']") &&
          workbench.querySelector("input[aria-label='Memory tools']") &&
          workbench.querySelector("[data-context-rollover-preferences] input[type='checkbox']"),
        "search must still open the live agent tools, memory and context renewal settings",
      );
      assertAbsent("Desktop Settings search result");
      // Clear search, keep the actual section and open it with its T mnemonic.
      search.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
      );
      await until(
        () => !search.value && workbench.querySelector("[data-settings-section='4']"),
        "Escape must clear search",
      );
      workbench
        .querySelector<HTMLButtonElement>(
          "[data-settings-card-toggle][aria-label='Skills directory and configuration'][aria-expanded='true']",
        )
        ?.click();
      const toolsRow = await until(tools, "Agent tools row did not return after clearing search");
      if (toolsRow.getAttribute("aria-expanded") !== "true") {
        // Escape left the cursor on the sections: letters act on the content
        // pane only, so enter it first, as its status line says.
        const press = (key: string): void =>
          void document.activeElement!.dispatchEvent(
            new KeyboardEvent("keydown", {
              key,
              code: `Key${key.toUpperCase()}`,
              bubbles: true,
              cancelable: true,
            }),
          );
        press("t");
        if (tools()?.getAttribute("aria-expanded") === "true") {
          throw new Error("T must not act on a row of the pane that has no focus");
        }
        press("l");
        press("t");
      }
      await until(
        () =>
          tools()?.getAttribute("aria-expanded") === "true" &&
          workbench.querySelector("input[aria-label='Allow agent calls']"),
        "T mnemonic must still open the Agent tools disclosure",
      );
      await until(
        () => workbench.querySelector("[data-context-rollover-preferences] input[type='checkbox']"),
        "context rollover must still load after reopening Agent tools",
      );
      if (!workbench.querySelector("[data-settings-card-toggle][aria-label='Review routing']")) {
        throw new Error("the neighboring Review routing row must remain available");
      }
      window.dispatchEvent(new CustomEvent(PREFERENCES_CHANGED, { detail: { superagent: 2 } }));
      await new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve, 0)));
      assertAbsent("Desktop Settings Agent tools");
      await observe?.("settings-agent-tools");

      render(shell(false));
      const agentRoute = await until(
        () => document.querySelector<HTMLElement>("[data-mobile-settings-route='agent']"),
        "Mobile Settings Agent behavior route is missing",
      );
      agentRoute.click();
      await until(
        () =>
          document.querySelector(
            "[data-agent-tools-settings] input[aria-label='Allow agent calls']",
          ) && document.querySelector("[data-context-rollover-preferences] input[type='checkbox']"),
        "Mobile Agent behavior retains Agent calls and context renewal",
      );
      assertAbsent("Mobile Settings Agent behavior");
      await observe?.("settings-mobile-agent");
    },
  };
}
