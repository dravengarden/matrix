import { test, expect } from "bun:test";
import { agents, placement, options } from "./placements.ts";
import { selectProfile } from "./profiles.ts";
const agent = {
  id: "agt_0123456789",
  revision: 3,
  name: "Editor",
  account_id: "a",
  runtime: "codex",
  backend: "codex",
  model: "chosen",
  effort: "medium",
  allow_session_override: false,
  archived: false,
};
const raw = {
  agent_profiles: [agent],
  settings_agents: true,
  accounts: [{ scope: "a", provider: "codex", machine: "m" }],
  projects: [{ name: "p", machine: "m" }],
};
test("the picker binds an exact revision to the advertised account and options", () => {
  const rows = agents(raw);
  const q = { agent_id: agent.id, agent_revision: 3, cwd: "p", machine_id: "m" };
  expect(rows[0]?.["name"]).toBe("Editor");
  expect(placement(raw, JSON.stringify(q))["ready"]).toBe(true);
  expect(selectProfile(rows, q)?.["overrides"]).toEqual({ model: "chosen", effort: "medium" });
  expect(selectProfile(rows, { ...q, overrides: { model: "other" } })).toBeUndefined();
  expect(selectProfile(rows, { ...q, agent_revision: 2 })).toBeUndefined();
  expect(selectProfile(agents({ ...raw, accounts: [] }), q)).toBeUndefined();
  expect(
    selectProfile(agents({ ...raw, agent_profiles: [{ ...agent, archived: true }] }), q),
  ).toBeUndefined();
  expect(JSON.stringify(options(raw, []))).toContain('"accounts":[{"id":"a"');
});
