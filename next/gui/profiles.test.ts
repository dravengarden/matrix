import { test, expect } from "bun:test";
import { agents, placement, options } from "./placements.ts";
import { profileRequest, selectProfile } from "./profiles.ts";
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

test("profile placement matches the account scope independently of sign-in aliases", () => {
  const login = { ...raw, session_login: true };
  const q = { agent_id: agent.id, agent_revision: 3, cwd: "p", machine_id: "m" };
  expect(placement(login, JSON.stringify(q))["ready"]).toBe(true);
  expect(agents(login)[0]?.["account_id"]).toBe("bound-a");
  expect(selectProfile(agents(login), q)?.["agent_id"]).toBe("service:codex:a");
  expect(JSON.stringify(options(login, []))).toContain('"accounts":[{"id":"bound-a"');
  const alias = { ...agent, account_id: "bound-a" };
  expect(agents({ ...login, agent_profiles: [alias] })[0]?.["usable"]).toBe(false);
  expect(agents({ ...login, agent_profiles: undefined })[0]?.["account_id"]).toBe("bound-a");
});

test("profile edits resolve the exact placement, including a scope starting with bound-", async () => {
  const login = { ...raw, session_login: true, accounts: [
    ...raw.accounts, { scope: "bound-a", provider: "codex", machine: "m" },
  ] };
  const seen: unknown[] = [];
  const send = (id: string) => profileRequest(new Request("https://example.invalid/api/agents", {
    method: "POST", body: JSON.stringify({runtime:"codex", account_id:id}),
  }), "/api/agents", login, agents(login), async (_path, init) => {
    const request: unknown = JSON.parse(String(init.body));
    seen.push(request);
    return Response.json({...agent,account_id:"bound-a"});
  }, () => {});
  expect((await send("a"))?.status).toBe(409);
  expect(await (await send("bound-bound-a"))?.json()).toMatchObject({account_id:"bound-bound-a"});
  expect(seen).toMatchObject([{edit:{draft:{account_id:"bound-a"}}}]);
});
