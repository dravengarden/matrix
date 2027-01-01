import { readObject } from "./fixture/inspect.ts";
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
  const login = {
    ...raw,
    session_login: true,
    accounts: [...raw.accounts, { scope: "bound-a", provider: "codex", machine: "m" }],
  };
  const seen: unknown[] = [];
  const send = (id: string) =>
    profileRequest(
      new Request("https://example.invalid/api/agents", {
        method: "POST",
        body: JSON.stringify({ runtime: "codex", account_id: id }),
      }),
      "/api/agents",
      login,
      agents(login),
      async (_path, init) => {
        const request: unknown = readObject(init.body);
        seen.push(request);
        return Response.json({ ...agent, account_id: "bound-a" });
      },
      () => {},
    );
  expect((await send("a"))?.status).toBe(409);
  expect(await (await send("bound-bound-a"))?.json()).toMatchObject({
    account_id: "bound-bound-a",
  });
  expect(seen).toMatchObject([{ edit: { draft: { account_id: "bound-a" } } }]);
});

import { handoff } from "./handoff.ts";
test("Replace carries a named profile and its revision through staging and reload", async () => {
  const login = { ...raw, session_login: true };
  const q = { agent_id: agent.id, agent_revision: 3, cwd: "p", machine_id: "m" };
  const writes: unknown[] = [];
  const stage = (target: unknown) =>
    handoff(
      async (_, init) => {
        const edit = readObject(init.body);
        writes.push(edit);
        return Response.json({
          available: [],
          revision: 1,
          applied: 0,
          target: edit["target"],
          machine: edit["machine"],
          sources: edit["sources"],
          resumed: false,
        });
      },
      "n-a",
      "context",
      new Request("https://matrix.test/", {
        method: "PUT",
        body: JSON.stringify({ revision: 0, sources: ["n-a"], next_agent: target }),
      }),
      login,
    );
  expect((await stage({ ...q, agent_revision: 2 })).status).toBe(409);
  expect((await stage({ ...q, overrides: { model: "other" } })).status).toBe(409);
  const reply = await stage(q);
  expect(reply.status).toBe(200);
  expect(await reply.json()).toMatchObject({
    next_agent: { ...q, provider_account_id: "bound-a" },
    staged_agent: { id: agent.id, revision: 3, overrides: {} },
  });
  expect(writes).toMatchObject([
    {
      target: {
        agent: { id: agent.id, revision: 3 },
        account: "a",
        model: "chosen",
        effort: "medium",
      },
    },
  ]);
});

test("editing linked sources keeps the selected model without converting defaults into overrides", async () => {
  const current = { ...raw, agent_profiles: [{ ...agent, allow_session_override: true }] };
  const target = {
    agent: { id: agent.id, revision: 3 },
    account: "a",
    provider: "codex",
    project: "p",
    linked: true,
    model: "custom",
    effort: agent.effort,
  };
  const r = await handoff(
    async () =>
      Response.json({
        available: [],
        revision: 1,
        applied: 0,
        target,
        machine: "m",
        sources: [],
        resumed: false,
      }),
    "n-a",
    "context",
    new Request("https://matrix.test/"),
    current,
  );
  expect(await r.json()).toMatchObject({
    staged_agent: { ...target.agent, overrides: { model: "custom" } },
  });
});
