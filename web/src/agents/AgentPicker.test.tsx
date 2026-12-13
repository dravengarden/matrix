import { postCreateSession } from "../sessions/createSessionSubmit";
import { test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { assert, assertEquals, assertStringIncludes } from "../../../tools/test-assert";
import { AgentFields, AgentPicker } from "./AgentPicker";
import { AutomationStage } from "./AutomationStage";
import { AgentsView } from "./AgentsPage";
import { agentOptions, agentsApi, type Agent } from "../api/agents";
import { agentProvider } from "./useAgents";
import { contextEditPayload } from "../sessionContext";
import { buildSettingsForkAttempt, submitSettingsFork } from "../ForkPointPicker";
import { resolveFolderDefaults } from "../folderDefaults";

const agent: Agent = {
  id: "agt_123",
  name: "Engineering",
  revision: 3,
  runtime: "codex",
  backend: "codex.deepseek",
  account_id: "team",
  account_label: "Team",
  model: "model-a",
  effort: "medium",
  allow_session_override: true,
  archived: false,
  usable: true,
};
function fields(legacy: boolean, overrides: boolean) {
  const choice = {
    agents: legacy ? null : [agent],
    agent,
    id: agent.id,
    legacy,
    error: "",
    select: () => {},
    changed: false,
    reset: () => {},
    model: overrides ? { model: "model-a", efforts: ["medium"] } : undefined,
    effort: undefined,
    models: overrides ? [{ model: "model-a", efforts: ["medium"] }] : undefined,
    selection: { agent_id: agent.id },
  };
  return renderToStaticMarkup(
    <AgentFields choice={choice}>
      <span>Installation</span>
      <span>Subscription</span>
    </AgentFields>,
  );
}
test("new_session_and_replace_pick_agents_without_account_picker", () => {
  for (const overrides of [true, false]) {
    const html = fields(false, overrides);
    assertStringIncludes(html, "Engineering");
    assert(!html.includes("Subscription") && !html.includes("Installation"));
    assertEquals(html.includes("Effort"), overrides);
  }
  assertStringIncludes(fields(true, false), "Subscription");
});
test("Agent cards show migration issues and archive state, missing defaults require another choice", () => {
  const html = renderToStaticMarkup(
    <AgentsView
      agents={[agent, { ...agent, id: "old", archived: true }]}
      unresolved={2}
      canConfigure
      onTask={() => {}}
    />,
  );
  for (const label of [
    "2 unresolved references",
    "Ready",
    "Archived",
    "Edit",
    "Duplicate",
    "Archive",
    "Create Agent",
  ])
    assertStringIncludes(html, label);
  assertStringIncludes(
    renderToStaticMarkup(<AgentPicker agents={[agent]} value="deleted" onChange={() => {}} />),
    "Choose another Agent",
  );
});
test("automation picker explains runtime defaults and limits selection to R2 backends", () => {
  const html = renderToStaticMarkup(<AutomationStage agents={[agent]} />);
  assertStringIncludes(html, "Automations use the runtime default model");
  assertStringIncludes(html, "enrolled project workspace");
});
test("backend compatibility and model effort pairs remain scoped", () => {
  const result = agentOptions({
    runtimes: [
      {
        id: "codex",
        backends: [
          {
            id: agent.backend,
            accounts: [{ id: "team", label: "Team" }],
            choices: [
              { model: "a", effort: "low" },
              { model: "b", effort: "high" },
            ],
          },
        ],
      },
    ],
  });
  assertEquals(result.backends[0]?.models.find((m) => m.model === "a")?.efforts, ["low"]);
  assertEquals(agentProvider(agent), "codex-deepseek");
});
test("inherited Agent default survives Replace and both fork modes", () => {
  const tree = {
    version: 1 as const,
    folders: [
      {
        id: "root",
        name: "root",
        project: null,
        parent: null,
        position: 0,
        defaults: { default_agent_id: agent.id },
      },
      { id: "child", name: "child", parent: "root", project: null, position: 0 },
    ],
    placement: {},
  };
  assertEquals(resolveFolderDefaults(tree, "child").values.default_agent_id, agent.id);
  const target = {
    agent_id: agent.id,
    provider: "legacy",
    provider_account_id: "other",
    machine_id: "m",
    runtime_machine_id: null,
    cwd: "p",
    preset: "old",
    inherit_settings: false,
  };
  const edit = contextEditPayload({ revision: 1, sources: [], next_agent: target });
  assertEquals(edit.next_agent, {
    agent_id: agent.id,
    machine_id: "m",
    runtime_machine_id: null,
    cwd: "p",
    inherit_settings: false,
  });
  const preserved = contextEditPayload({
    revision: 2,
    sources: ["source"],
    next_agent: { ...target, agent_revision: 3, overrides: { effort: "low" } },
  });
  assertEquals(preserved.next_agent, {
    ...edit.next_agent,
    agent_revision: 3,
    overrides: { effort: "low" },
  });
  for (const forkMode of ["fork", "linked"] as const) {
    const attempt = buildSettingsForkAttempt({
      forkMode,
      agentId: agent.id,
      provider: "p",
      account: "a",
      preset: undefined,
      inheritSettings: true,
      overrides: {},
      effectiveIncludeUncommitted: undefined,
    });
    assertEquals(attempt.mode === "fork" ? attempt.agent_id : attempt.body.agent_id, agent.id);
  }
});
test("Agent client handles old Controllers and guards revision writes", async () => {
  const original = globalThis.fetch;
  const calls: { url: string; method: string; body: unknown }[] = [];
  try {
    Object.assign(globalThis, {
      fetch: async (url: string, init: RequestInit) => {
        if (url === "/api/agents" && !init.method) return new Response(null, { status: 404 });
        calls.push({
          url,
          method: init.method ?? "GET",
          body: JSON.parse(String(init.body ?? "null")),
        });
        return Response.json(agent);
      },
    });
    assertEquals(await agentsApi.list(), null);
    await agentsApi.archive(agent);
    await agentsApi.duplicate(agent.id, "Clone");
    await agentsApi.stage("job", {
      agent_id: agent.id,
      operation_id: "op",
      files: { "automation.jsonc": "{}" },
    });
    assertEquals(calls[0], {
      url: "/api/agents/agt_123/archive",
      method: "POST",
      body: { expected_revision: 3 },
    });
    assertEquals(calls[1]?.body, { name: "Clone" });
    assertEquals(calls[2]?.body, {
      agent_id: agent.id,
      operation_id: "op",
      files: { "automation.jsonc": "{}" },
    });
  } finally {
    Object.assign(globalThis, { fetch: original });
  }
});

test("Agent creation and native and linked copies send only the chosen identity", async () => {
  const original = globalThis.fetch;
  const requests: { url: string; body: Record<string, unknown> }[] = [];
  try {
    Object.assign(globalThis, {
      fetch: async (url: string, init: RequestInit) => {
        requests.push({ url, body: JSON.parse(String(init.body)) });
        return Response.json({ session_id: "new" });
      },
    });
    await postCreateSession({
      separate: true,
      idempotencyKey: "key",
      payload: {
        agent_id: agent.id,
        overrides: { effort: "low" },
        context_sources: [],
        machine_id: "machine",
        runtime_machine_id: "remote",
        cwd: "project",
        folder_id: "folder",
        initial_prompt: undefined,
      },
    });
    for (const forkMode of ["fork", "linked"] as const) {
      await submitSettingsFork(
        "source",
        buildSettingsForkAttempt({
          forkMode,
          agentId: agent.id,
          provider: "legacy",
          account: "legacy",
          preset: undefined,
          inheritSettings: true,
          overrides: {},
          effectiveIncludeUncommitted: undefined,
        }),
      );
    }
    assertEquals(
      requests.map((r) => r.url),
      ["/api/sessions", "/api/sessions/source/fork", "/api/sessions/source/duplicate"],
    );
    assertEquals(requests[0]?.body.overrides, { effort: "low" });
    for (const { body } of requests) {
      assertEquals(body.agent_id, agent.id);
      assert(!("provider" in body || "provider_account_id" in body || "preset" in body));
    }
  } finally {
    Object.assign(globalThis, { fetch: original });
  }
});
