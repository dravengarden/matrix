import { postCreateSession } from "../sessions/createSessionSubmit";
import { test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { assert, assertEquals, assertStringIncludes } from "../../../tools/test-assert";
import { agentRuntime } from "../useProjectPlacement";
import { AgentFields, AgentPicker, RunsOn } from "./AgentPicker";
import { AutomationStage } from "./AutomationStage";
import { AgentsView, ReplacementPlan } from "./AgentsPage";
import { agentOptions, agentsApi, type Agent } from "../api/agents";
import { managementEntryFixture } from "../providerManagement.fixture";
import { equivalentVariant, agentPreselection, agentProvider, initialAgentId } from "./useAgents";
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
    invalidVariant: false,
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
    "Replace Agent",
    "Preview slug",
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
          agentOverrides: { model: "b", effort: "high" },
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
    for (const { body } of requests.slice(1))
      assertEquals(body.overrides, { model: "b", effort: "high" });
    for (const { body } of requests) {
      assertEquals(body.agent_id, agent.id);
      assert(!("provider" in body || "provider_account_id" in body || "preset" in body));
    }
  } finally {
    Object.assign(globalThis, { fetch: original });
  }
});

test("preselection honors folder, binding and live Provider/account/preset before a usable fallback", () => {
  const disabled = { ...agent, usable: false, id: "disabled" };
  const other = { ...agent, id: "other", account_id: "other" };
  const exact = { ...agent, id: "match", effort: "high", preset: "codex-deepseek/high" };
  const agents = [disabled, other, agent, exact];
  const session = { provider: "codex-deepseek", provider_account_id: "team" };
  const options = ["model", "reasoning_effort"].map((id) => ({
    id,
    name: id,
    currentValue: id === "model" ? "model-a" : "high",
    options: [],
  }));
  assertEquals(initialAgentId(agents, undefined, undefined, session, options), exact.id);
  const variant = { ...agent, id: "historical", variant_of: agent.id, account_id: "retired" };
  const rows = [...agents, variant];
  const selected = initialAgentId(rows, undefined, variant.id, session, options);
  assertEquals(selected, variant.id);
  const pair = agentPreselection(rows, selected);
  assertEquals(equivalentVariant(pair.agent!, pair.reference!, true), false);
  assertEquals(initialAgentId(agents, undefined, exact.id, session), exact.id);
  assertEquals(initialAgentId(agents, agent.id), agent.id);
  assertEquals(
    initialAgentId(agents, undefined, undefined, undefined, undefined, exact.preset),
    exact.id,
  );
  assertEquals(initialAgentId(agents, disabled.id), disabled.id);
  assertEquals(initialAgentId(agents, "gone", undefined, { provider: "grok" }), "gone");
  assertEquals(initialAgentId(agents, disabled.id, other.id, session), disabled.id);
  assertEquals(initialAgentId(agents, undefined, "retired", session), "retired");
});

test("a new session starts on Claude Opus Default unless its directory chose otherwise", () => {
  const agy = { ...agent, id: "agy", name: "antigravity", preset: "antigravity/gemini-neon-high" };
  const opus = { ...agent, id: "opus", name: "claude-code", preset: "claude-code/opus-default" };
  const initial = (rows: Agent[], preferred?: string, preset?: string) =>
    initialAgentId(rows, preferred, undefined, undefined, undefined, preset);
  assertEquals(initial([agy, opus]), opus.id);
  assertEquals(initial([agy, opus], undefined, "claude-code/no-such-agent"), opus.id);
  assertEquals(initial([agy, opus], agy.id), agy.id);
  assertEquals(initial([agy, opus], undefined, agy.preset), agy.id);
  assertEquals(initial([agy, { ...opus, usable: false }]), agy.id);
});

test("selected Agent uses Provider preset text and resolved Machine, including the Anthropic pin", () => {
  for (const pinned of [false, true]) {
    const provider = pinned ? "claude-code" : "antigravity";
    const entry = managementEntryFixture(provider);
    entry.manifest.display.name = pinned ? "Claude Code" : "Antigravity";
    const name = pinned ? "Opus · Max" : "Gemini 4 Neon · High";
    entry.manifest.configuration.presets = [
      {
        id: "choice",
        name,
        detail: name,
        is_default: true,
        values: { model: "raw-model", effort: "max" },
      },
    ];
    const item = {
      ...agent,
      name: pinned ? "Engineering" : provider,
      runtime: provider,
      backend: pinned ? "claude-code.anthropic" : "antigravity.google",
      model: pinned ? "raw-model" : null,
      effort: pinned ? "max" : null,
      runtime_machine_pin: pinned ? "ovh" : null,
    };
    const html = renderToStaticMarkup(
      <AgentPicker
        agents={[item]}
        value={item.id}
        onChange={() => {}}
        placement={{
          agentInstallation: (id) =>
            id === provider ? { entry, machine: { display_name: "Hawk" } } : undefined,
          machineName: (id) => id.toUpperCase(),
        }}
      />,
    );
    assertStringIncludes(
      html,
      pinned ? "Claude Code · Opus · Max · Team · OVH only" : "Gemini 4 Neon · High · Team · Hawk",
    );
    assertStringIncludes(html, 'aria-label="icon"');
    assert(!html.includes("raw-model") && !html.includes("Antigravity ·"));
  }
});

test("Hawk project resolves native first and limits Runs on to allowed installations", () => {
  const installations = [
    { provider: "antigravity", runtime_machine_id: "ovh", value: "remote" },
    { provider: "antigravity", runtime_machine_id: "hawk", value: "local" },
    { provider: "claude-code", runtime_machine_id: "ovh", value: "pinned" },
  ];
  const machineName = (id: string) => (id === "hawk" ? "Hawk" : "OVH");
  const agents = ["antigravity", "claude-code"].map((runtime) => ({
    ...agent,
    id: runtime,
    name: runtime,
    runtime,
    backend: runtime + ".backend",
    runtime_machine_pin: runtime === "claude-code" ? "ovh" : null,
  }));
  const variants = agents.map((a) => ({
    ...a,
    id: a.id + "-variant",
    name: a.name + "-variant",
    variant_of: a.id,
    model: "b",
    effort: "high",
  }));
  const rows = [...variants, ...agents];
  const page = renderToStaticMarkup(
    <AgentsView agents={rows} canConfigure onTask={() => {}} unresolved={0} />,
  );
  assertStringIncludes(page, "Show variants");
  assert(!page.includes("claude-code-variant") && !page.includes("antigravity-variant"));
  assertEquals(initialAgentId(rows, undefined), "antigravity");
  for (const variant of variants) {
    const { agent: primary, id, reference } = agentPreselection(rows, variant.id);
    assert(primary);
    assertEquals(id, variant.variant_of);
    assert(!equivalentVariant(primary, variant, false));
    assert(!equivalentVariant(primary, variant, true, [{ model: "b", efforts: ["low"] }]));
    assert(equivalentVariant(primary, variant, true, [{ model: "b", efforts: ["high"] }]));
    assertEquals([reference?.model, reference?.effort], ["b", "high"]);
    const installation = agentRuntime(installations, id, "hawk", "", "ovh");
    const placement = {
      installations,
      installation,
      machineName,
      agentInstallation: (provider: string) => ({
        entry: managementEntryFixture(provider),
        machine: { display_name: machineName(installation!.runtime_machine_id) },
      }),
    };
    const picker = renderToStaticMarkup(
      <AgentPicker placement={placement} agents={rows} value={variant.id} onChange={() => {}} />,
    );
    assert(!picker.includes("-variant"));
    assertStringIncludes(picker, id);
    const html = renderToStaticMarkup(<RunsOn agent={primary} placement={placement} />);
    assertStringIncludes(html, "Runs on");
    if (id === "antigravity") {
      assertStringIncludes(picker, "Hawk");
      assertEquals(installation?.value, "local");
      assertEquals(agentRuntime(installations, id, "hawk", "remote")?.value, "remote");
      assertStringIncludes(html, ">Hawk</div>");
      const remote = renderToStaticMarkup(
        <RunsOn agent={primary} placement={{ ...placement, installation: installations[0] }} />,
      );
      assertStringIncludes(remote, ">OVH</div>");
      assert(!html.includes('aria-disabled="true"'));
    } else {
      assertStringIncludes(picker, "OVH only");
      assertStringIncludes(html, ">OVH only</div>");
      assert(!html.includes("Hawk"));
      assertStringIncludes(html, 'aria-disabled="true"');
    }
  }
});

test("agents on owner-started-only accounts say so; allowed and unreported ones do not", () => {
  const page = (agent_initiated: boolean | undefined) =>
    renderToStaticMarkup(
      <AgentsView
        agents={[{ ...agent, ...(agent_initiated === undefined ? {} : { agent_initiated }) }]}
        canConfigure
        onTask={() => {}}
        unresolved={0}
      />,
    );
  assertStringIncludes(page(false), "Owner-started only");
  assert(!page(true).includes("Owner-started only"));
  assert(!page(undefined).includes("Owner-started only"));
});

test("replacement preview keeps aliases and existing sessions and replays only the selected defaults", async () => {
  const plan = {
    preview: "digest",
    compatible: true,
    slug: "codex-pika",
    inputs: {
      aliases: { old: 1 },
      folders: { inbox: 4 },
      routes: { coder: 3 },
      automations: { report: "rev" },
    },
  };
  const selection = { folders: ["inbox"], routes: [], automations: [] };
  const markup = renderToStaticMarkup(
    <ReplacementPlan
      runtime="codex"
      account="Personal"
      plan={plan}
      selection={selection}
      setSelection={() => {}}
      busy={false}
      back={() => {}}
    />,
  );
  for (const value of [
    "codex-pika",
    "Personal",
    "old",
    "inbox",
    "coder",
    "report",
    "fresh approval",
    "Existing sessions",
  ])
    assertStringIncludes(markup, value);
  assertEquals(markup.match(/checked=""/g)?.length, 1);
  const draft = {
    name: "New",
    runtime: "codex",
    backend: "codex.openai",
    account_id: "personal",
    model: null,
    effort: null,
    allow_session_override: false,
  };
  const original = globalThis.fetch;
  const requests: unknown[] = [];
  try {
    Object.assign(globalThis, {
      fetch: async (url: string, init: RequestInit) => {
        assertEquals(url, "/api/agents/agt_123/replace");
        const body = JSON.parse(String(init.body));
        requests.push(body);
        return Response.json(body.preview ? { staged_automation_revisions: [] } : plan);
      },
    });
    const result = await agentsApi.previewReplacement(agent, draft, "op");
    for (let i = 0; i < 2; i++)
      await agentsApi.replace(agent, draft, "op", result.preview, selection);
    const shared = { draft, expected_revision: 3, operation_id: "op" };
    assertEquals(requests[0], shared);
    assertEquals(requests[1], {
      ...shared,
      preview: "digest",
      selected: selection,
      step_up: { action: "begin" },
    });
    assertEquals(requests[1], requests[2]);
  } finally {
    Object.assign(globalThis, { fetch: original });
  }
});
