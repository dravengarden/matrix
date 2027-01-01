import { readObject } from "./fixture/inspect.ts";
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
        const body = readObject(init.body);
        expect(body["revision"]).toBe(2);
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

test("memory from the service configuration is no choice of the person", async () => {
  const path = "/api/agent-tools/codex";
  const on = { provider: "codex", revision: 0, memory_tools: true, memory_recall: true };
  const list = (policy: object, origin?: object) => ({
    settings_agents: true,
    session_memory: true,
    agent_catalog: { enabled: true, open: 2, policies: [policy] },
    ...(origin !== undefined ? { memory_configured: { codex: origin } } : {}),
  });
  const first = (raw: unknown) => readObject(JSON.stringify(agentTools(raw)))["agents"];
  const both = { tools: true, recall: true };
  expect(first(list(on, both))).toMatchObject([
    { customized: false, memory_configured: both, settings: { memory: both } },
  ]);
  expect(first(list(on))).toMatchObject([{ customized: true }]);
  let state: unknown = list(on, both);
  const reply = await agentRequest(
    new Request("https://example.test" + path, {
      method: "PUT",
      body: JSON.stringify({ settings: { ...settings, memory: { tools: false, recall: true } } }),
    }),
    path,
    state,
    async (url, init) =>
      url === "/v1/projects"
        ? Response.json(list(on, { tools: false, recall: true }))
        : Response.json({ ...readObject(init.body), revision: 1 }),
    (next) => {
      state = next;
    },
  );
  const now = {
    customized: true,
    memory_configured: { tools: false, recall: true },
    settings: { memory: { tools: false, recall: true } },
  };
  expect(await reply?.json()).toMatchObject(now);
  expect(first(state)).toMatchObject([now]);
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
      () => { throw Error("unexpected update"); },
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

test("refused defaults name their reason and lead to the fresh sign-in only when that is missing", async () => {
  const path = "/api/agent-tools/codex";
  const asked: Array<{ title: string }> = [];
  const went: string[] = [];
  let press = false;
  let sent = 0;
  const before = { ask: globalThis.matrixAsk, window: globalThis.window };
  globalThis.matrixAsk = async (question) => { asked.push(question); return press; };
  Object.defineProperty(globalThis, "window", { configurable: true, value: { location: { assign: (to: string) => went.push(to) } } });
  // The page shows the text of a request that threw, and only the status of one that answered.
  const save = (reply: Response) => agentRequest(
    new Request("https://example.test" + path, { method: "PUT", body: JSON.stringify({ settings }) }),
    path, sample, async () => { sent++; return reply; },
    () => { throw new Error("nothing was saved"); },
  ).then((answer) => answer?.status, (e: Error) => e.message);
  try {
    const fresh = "Defaults were not saved. This choice needs a sign-in from the last five minutes. Sign in again, then choose it again.";
    expect(await save(new Response("recent sign-in required", { status: 428 }))).toBe(fresh);
    expect(asked.map((q) => q.title)).toEqual(["Verify with Cardea"]);
    expect(went).toEqual([]);
    press = true;
    await save(new Response("recent sign-in required", { status: 428 }));
    await Promise.resolve();
    expect(went).toEqual(["/auth/sign-in"]);
    for (const [word, text] of [
      ["stale settings", "They were changed elsewhere. Open these settings again."],
      ["invalid settings", "The service does not accept these values. Open these settings again."],
      ["<private>", "Open these settings again and check them."],
    ] as const) expect(await save(new Response(word, { status: 409 }))).toBe("Defaults were not saved. " + text);
    expect(await save(new Response(null, { status: 503 }))).toBe(503);
    expect(asked).toHaveLength(2);
    // Each was one request, and nothing was sent again after the sign-in.
    expect(sent).toBe(6);
  } finally {
    globalThis.matrixAsk = before.ask;
    Object.defineProperty(globalThis, "window", { configurable: true, value: before.window });
  }
});
