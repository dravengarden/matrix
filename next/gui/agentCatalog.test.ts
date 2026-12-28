import { expect, test } from "bun:test";
import { agentTools, agentRequest } from "./agentCatalog.ts";
const sample = {
  settings_agents: true,
  agent_catalog: { enabled: true, open: 2, policies: [{ provider: "codex", revision: 2 }] },
};
const settings = {
  schema: 1,
  memory: { tools: false, recall: false },
  calls: {
    enabled: true,
    targets: [{ agent: "codex" }],
    self_calls: true,
    default: "auto",
    max_concurrent: 2,
    max_per_turn: 8,
  },
};
test("only gateway targets and no invented worker presets or risk tiers", () => {
  expect(agentTools({})).toBeUndefined();
  expect(agentTools({ ...sample, settings_agents: false })).toBeUndefined();
  expect(
    agentTools({
      ...sample,
      agent_catalog: { ...sample.agent_catalog, policies: [{ provider: "claude", revision: 1 }] },
    }),
  ).toBeUndefined();
  expect(agentTools(sample)).toEqual({
    agents: [{ agent: "codex", customized: false, settings }],
    catalog: { call_targets: [{ agent: "codex", presets: [] }] },
  });
});
test("one revision-bound save, no writes for unsupported features", async () => {
  const path = "/api/agent-tools/codex";
  let sent = 0;
  let state: unknown = sample;
  const save = (value: unknown) =>
    agentRequest(
      new Request("https://example.test" + path, {
        method: "PUT",
        body: JSON.stringify({ settings: value }),
      }),
      path,
      state,
      async (url, init) => {
        sent++;
        expect(url).toBe("/v1/settings/agent-defaults");
        const body = JSON.parse(String(init.body));
        expect(body.revision).toBe(2);
        return Response.json({ ...body, revision: 3 });
      },
      (next) => {
        state = next;
      },
    );
  expect((await save({ ...settings, memory: { tools: true, recall: false } }))?.status).toBe(422);
  expect((await save({ ...settings, calls: { ...settings.calls, images: true } }))?.status).toBe(
    422,
  );
  const edited = { ...settings, calls: { ...settings.calls, enabled: false } };
  expect(await (await save(edited))?.json()).toEqual({
    agent: "codex",
    customized: true,
    settings: edited,
  });
  expect(sent).toBe(1);
  expect(agentTools(state)?.["agents"]).toEqual([
    { agent: "codex", customized: true, settings: edited },
  ]);
});

test("a fixed Agent rejects edits locally and leaves placement to the form", async () => {
  const send = async () => {
    throw new Error("unexpected call");
  };
  const ask = (path: string) =>
    agentRequest(
      new Request("https://example.test" + path, { method: "POST" }),
      path,
      sample,
      send,
      send,
    );
  expect((await ask("/api/agents/service%3Acodex%3Aa/archive"))?.status).toBe(409);
  expect(await ask("/api/agents/placement")).toBeUndefined();
});

test("review presets and the tier table are published together", () => {
  const preset = { id: "astra-6-3-medium", is_default: true };
  const table = {
    providers: { codex: { routine: { auto: [{ family: "gpt-6.3-astra" }] } } },
    costs: {},
    evidence: "Matrix Skills",
  };
  const tools = agentTools({
    ...sample,
    automatic_review: { presets: { codex: [preset] }, review_routing: table },
  });
  expect(tools?.["catalog"]).toEqual({
    call_targets: [{ agent: "codex", presets: [preset] }],
    review_routing: table,
  });
});
