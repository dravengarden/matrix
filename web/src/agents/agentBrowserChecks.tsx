import { managementEntryFixture } from "../providerManagement.fixture";
import { resetProviderCatalog } from "../providerCatalogRegistry";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { BrowserProductTheme } from "../browserProductTheme";
import { AgentFields } from "./AgentPicker";
import { AgentChangeNotice, AgentsNavigation } from "./AgentsNavigation";
import { useAgentChoice, refreshAgents } from "./useAgents";
import type { Agent } from "../api/agents";

const base: Agent = {
  id: "first",
  name: "General",
  runtime: "codex",
  backend: "codex.openai",
  account_id: "account",
  account_label: "Work",
  revision: 1,
  model: "alpha",
  effort: "medium",
  allow_session_override: false,
  usable: true,
  archived: false,
};
const preferred = { ...base, id: "second", name: "Engineering", allow_session_override: true };
function Form({ admit }: { admit: boolean }) {
  const choice = useAgentChoice(true, preferred.id, "folder", true);
  return (
    <BrowserProductTheme>
      <AgentsNavigation />
      <AgentFields choice={choice}>
        <span>Legacy subscription</span>
      </AgentFields>
      <output>{JSON.stringify(choice.selection)}</output>
      <AgentChangeNotice
        session={{
          id: "s",
          agent_id: base.id,
          agent_changed: true,
          agent_switch_admissible: admit,
          title: "Example",
          provider: "codex",
          cwd: "project",
          status: "running",
        }}
      />
    </BrowserProductTheme>
  );
}
export async function runAgentBrowserChecks() {
  resetProviderCatalog();
  const entry = managementEntryFixture("codex");
  entry.publisher = entry.manifest.publisher;
  entry.manifest.display.name = "Codex";
  entry.manifest.configuration.presets = [
    {
      id: "alpha",
      name: "Alpha · Medium",
      detail: "Fixture",
      is_default: true,
      values: { model: "alpha", reasoning_effort: "medium" },
    },
  ];
  const original = globalThis.fetch;
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  let legacy = false;
  globalThis.fetch = ((input: RequestInfo | URL) => {
    if (String(input) === "/api/plugins")
      return Promise.resolve(
        Response.json({ providers: [entry], authentications: [], authentication_executors: [] }),
      );
    if (legacy) return Promise.resolve(new Response(null, { status: 404 }));
    if (String(input) === "/api/agents/options")
      return Promise.resolve(
        Response.json({
          runtimes: [
            {
              id: "codex",
              backends: [
                {
                  id: "codex.openai",
                  accounts: [{ id: "account", label: "Work" }],
                  choices: [
                    { model: "alpha", effort: "medium" },
                    { model: "alpha", effort: "low" },
                  ],
                },
              ],
            },
          ],
        }),
      );
    if (String(input) === "/api/agents/migration-report")
      return Promise.resolve(Response.json({ unresolved: [{}] }));
    return Promise.resolve(
      Response.json({
        agents: [
          base,
          preferred,
          {
            ...base,
            id: "disabled",
            name: "Offline",
            usable: false,
            unusable_reason: "account_unavailable",
          },
        ],
      }),
    );
  }) as typeof fetch;
  async function until(check: () => boolean, message: string) {
    for (let i = 0; i < 100; i++) {
      if (check()) return;
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    throw new Error(message);
  }
  const has = (label: string) => Boolean(container.textContent?.includes(label));
  async function pick(index: number, label: string) {
    const field = container.querySelectorAll<HTMLElement>('[role="combobox"]')[index]!;
    flushSync(() => field.dispatchEvent(new MouseEvent("mousedown", { button: 0, bubbles: true })));
    const find = () =>
      [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((el) =>
        el.textContent?.includes(label),
      );
    await until(() => Boolean(find()), "Missing choice " + label);
    if (index === 0) {
      const items = [...document.querySelectorAll<HTMLElement>('[role="option"]')];
      if (
        items.length !== 3 ||
        !items.every(
          (item) =>
            item.querySelector('svg[role="img"]') &&
            item.textContent?.includes("Codex · Alpha · Medium · Work"),
        )
      )
        throw new Error("Agent option logo or label missing");
      if (
        !items[2]?.matches('[aria-disabled="true"]') ||
        !items[2].textContent?.includes("account unavailable")
      )
        throw new Error("Missing disabled Agent or reason");
    }
    flushSync(() => find()!.click());
    await until(() => !find(), "Menu did not close");
  }
  try {
    flushSync(() => root.render(<Form admit={false} />));
    await until(
      () => has("Engineering") && has("Effort") && has("Continue in a new session"),
      "Agent default and notice",
    );
    if (has("Switch at next turn") || has("Legacy subscription"))
      throw new Error("Unexpected Agent action");
    await until(
      () =>
        Boolean(container.querySelector('[role="combobox"] svg[role="img"]')) &&
        has("Codex · Alpha · Medium · Work"),
      "Selected Agent logo and preset",
    );
    await pick(2, "low");
    await until(() => has('"effort":"low"'), "Effort override");
    await pick(0, "General");
    await until(() => has('"agent_id":"first"') && !has("Effort") && !has("low"), "Policy reset");
    flushSync(() => root.render(<Form admit />));
    await until(() => has("Switch at next turn"), "Admitted next turn");
    flushSync(() => container.querySelector("button")!.click());
    await until(
      () =>
        Boolean(
          document
            .querySelector('[role="dialog"]')
            ?.textContent?.includes("1 unresolved reference"),
        ),
      "Agent management and migration notice",
    );
    legacy = true;
    refreshAgents();
    await until(
      () => has("Legacy subscription") && !has("Agent changed") && !has("Agents"),
      "Legacy Controller fallback",
    );
  } finally {
    flushSync(() => root.unmount());
    container.remove();
    resetProviderCatalog();
    globalThis.fetch = original;
  }
}
