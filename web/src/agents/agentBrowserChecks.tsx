import { runResourceChecks } from "./resourceBrowserChecks";
import { managementEntryFixture } from "../providerManagement.fixture";
import { resetProviderCatalog } from "../providerCatalogRegistry";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { BrowserProductTheme } from "../browserProductTheme";
import { useState } from "react";
import { agentRuntime } from "../useProjectPlacement";
import { AgentFields, AgentPicker, RunsOn } from "./AgentPicker";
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
const variant = {
  ...preferred,
  id: "old",
  variant_of: preferred.id,
  name: "Engineering Max",
  model: "beta",
  effort: "max",
};
function Form({ admit }: { admit: boolean }) {
  const choice = useAgentChoice(true, variant.id, "folder", true);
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
async function checkAgentMenus(
  container: HTMLElement,
  root: ReturnType<typeof createRoot>,
  until: (check: () => boolean, message: string) => Promise<void>,
) {
  const agents = ["antigravity", "claude-code"].map((runtime) => ({
    ...base,
    runtime,
    backend: runtime + ".backend",
    id: runtime,
    name: runtime,
    runtime_machine_pin: runtime === "claude-code" ? "ovh" : null,
  }));
  const variants = agents.map((a) => ({
    ...a,
    id: a.id + "-high",
    name: a.name + "-high",
    variant_of: a.id,
  }));
  const installations = [
    { provider: "antigravity", runtime_machine_id: "ovh", value: "remote" },
    { provider: "antigravity", runtime_machine_id: "hawk", value: "local" },
    { provider: "claude-code", runtime_machine_id: "ovh", value: "pinned" },
  ];
  const machineName = (id: string) => (id === "hawk" ? "Hawk" : "OVH");
  function Picker() {
    const [id, select] = useState("antigravity");
    const [chosen, choose] = useState("");
    const placement = {
      installations,
      machineName,
      selectInstallation: choose,
      installation: agentRuntime(installations, id, "hawk", chosen, "ovh"),
      agentInstallation(provider: string) {
        const item = agentRuntime(installations, provider, "hawk", chosen, "ovh");
        return (
          item && {
            entry: managementEntryFixture(provider),
            machine: { display_name: machineName(item.runtime_machine_id) },
          }
        );
      },
    };
    return (
      <BrowserProductTheme>
        <AgentPicker
          placement={placement}
          agents={[...variants, ...agents]}
          value={id}
          onChange={select}
        />
        <RunsOn placement={placement} agent={agents.find((a) => a.id === id)!} />
      </BrowserProductTheme>
    );
  }
  flushSync(() => root.render(<Picker />));
  const field = (index: number) =>
    container.querySelectorAll<HTMLElement>('[role="combobox"]')[index]!;
  const rows = () => [...document.querySelectorAll<HTMLElement>('[role="option"]')];
  async function pick(index: number, labels: string[], selected: string) {
    flushSync(() =>
      field(index).dispatchEvent(new MouseEvent("mousedown", { button: 0, bubbles: true })),
    );
    await until(() => rows().length === labels.length, "Unexpected picker row count");
    if (
      !labels.every((label) => rows().some((row) => row.textContent?.includes(label))) ||
      rows().some((row) => row.textContent?.includes("-high"))
    )
      throw new Error("Unexpected Agent or runtime options");
    flushSync(() =>
      rows()
        .find((row) => row.textContent?.includes(selected))!
        .click(),
    );
    await until(() => !rows().length, "Picker menu stayed open");
  }
  if (!field(0).textContent?.includes("Hawk")) throw new Error("Missing native Machine");
  await pick(1, ["Hawk", "OVH"], "OVH");
  if (!field(0).textContent?.includes("OVH"))
    throw new Error("Agent detail did not follow Runs on");
  await pick(0, ["antigravity", "claude-code"], "claude-code");
  if (
    !field(1).textContent?.includes("OVH only") ||
    field(1).getAttribute("aria-disabled") !== "true"
  )
    throw new Error("Missing Anthropic pin");
}

function codexEntry() {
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
  return entry;
}

export async function runAgentBrowserChecks() {
  await runResourceChecks();
  resetProviderCatalog();
  const entry = codexEntry();
  const original = globalThis.fetch;
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  let legacy = false;
  let transient = false;
  globalThis.fetch = ((input: RequestInfo | URL) => {
    if (String(input) === "/api/plugins")
      return Promise.resolve(
        Response.json({ providers: [entry], authentications: [], authentication_executors: [] }),
      );
    if (transient && String(input) === "/api/agents")
      return Promise.resolve(new Response(null, { status: 503 }));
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
                    { model: "beta", effort: "max" },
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
          variant,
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
    await checkAgentMenus(container, root, until);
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
    await until(
      () => has('"agent_id":"second"') && has('"model":"beta"') && has('"effort":"max"'),
      "Legacy variant preselection",
    );
    await pick(1, "alpha");
    await until(() => !has('"overrides"'), "Default model reset");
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
    const dialog = document.querySelector('[role="dialog"]')!;
    await checkDraft(dialog, until, has, (v) => {
      transient = v;
    });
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

async function checkDraft(
  dialog: Element,
  until: (check: () => boolean, message: string) => Promise<void>,
  has: (label: string) => boolean,
  setTransient: (v: boolean) => void,
) {
  const toggle = [...dialog.querySelectorAll("label")].find((label) =>
    label.textContent?.includes("Show variants"),
  );
  if (!toggle || dialog.textContent?.includes(variant.name))
    throw new Error("Variant visible by default");
  flushSync(() => toggle.click());
  await until(() => Boolean(dialog.textContent?.includes(variant.name)), "Show variants");
  const create = [...dialog.querySelectorAll("button")].find(
    (b) => b.textContent === "Create Agent",
  )!;
  await until(() => !create.disabled, "Editor options");
  flushSync(() => create.click());
  const draft = () =>
    [...document.querySelectorAll<HTMLInputElement>("input")].find(
      (el) => el.labels?.[0]?.textContent === "Name",
    );
  await until(() => Boolean(draft()), "Open Agent draft");
  const field = draft()!;
  flushSync(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(
      field,
      "Keep this draft",
    );
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
  setTransient(true);
  refreshAgents();
  await until(() => has("Could not load Agents"), "Agent refresh did not fail");
  if (draft() !== field || field.value !== "Keep this draft")
    throw new Error("Lost draft during background refresh");
  setTransient(false);
}
