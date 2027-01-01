import { expect, test } from "bun:test";
import { projectPlacements } from "./machines.ts";

const account = (scope: string, provider: string, machine: string, more: object = {}) => ({ scope, provider, machine, ready: true, ...more });
const offer = {
  settings_machines: true,
  projects: [{ name: "one", machine: "m" }, { name: "two", machine: "k" }],
  accounts: [account("a", "codex", "m"), account("b", "codex", "m"), account("g", "antigravity", "m"), account("x", "grok", "k"), account("o", "grok", "m", { ready: false })],
  machine_rows: [{ machine: "m", connected: true, since_ms: 1, used: 1, maximum: 4 }, { machine: "k", connected: false, since_ms: 1, used: 0 }],
};

test("an agent runs for a project only on its own Machine", () => {
  expect(projectPlacements(offer, "m")).toEqual({
    machine_id: "m", default_runtime_machine_id: null,
    placements: [
      { runtime_machine_id: "m", provider: "codex", mode: "local" },
      { runtime_machine_id: "m", provider: "antigravity", mode: "local" },
    ],
  });
});

test("a Machine that is away takes nothing and an unknown one is no Machine", () => {
  expect(projectPlacements(offer, "k")).toMatchObject({ placements: [] });
  expect(projectPlacements(offer, "other")).toBeUndefined();
});

test("a Machine without a project yet can already run an agent", () => {
  expect(projectPlacements({ ...offer, projects: [] }, "m")).toMatchObject({ placements: [{ provider: "codex" }, { provider: "antigravity" }] });
});

test("the answer does not wait for a saved agent", () => {
  expect(projectPlacements({ ...offer, settings_agents: true, agent_profiles: [] }, "m")).toMatchObject({
    placements: [{ provider: "codex" }, { provider: "antigravity" }],
  });
});
