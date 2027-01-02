import { expect, test } from "bun:test";
import { fleet, projectPlacements } from "./machines.ts";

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

test("the older routes answer until the switches of a Machine are offered", async () => {
  const ask = async (path: string, method: string, choice: unknown) => {
    let calls = 0;
    const req = new Request(`https://example.test${path}`, { method });
    const app = { choice, ANSWER_MS: 1000, active: undefined, offerRead: () => undefined, call: async () => { calls++; return new Response(null, { status: 503 }); } };
    const answer = await fleet({ req, url: new URL(req.url), app, ready: async () => undefined });
    return [answer?.status, calls];
  };
  for (const [path, method] of [["/api/machines", "GET"], ["/api/machines/m/refresh", "POST"], ["/api/project-placements?machine_id=m", "GET"]] as const) {
    expect(await ask(path, method, {})).toEqual([undefined, 0]);
    expect(await ask(path, method, { maintenance: true })).toEqual([503, 1]);
  }
});
