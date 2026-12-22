import { test } from "bun:test";
import { assert, assertEquals, assertRejects } from "../../tools/test-assert.ts";
import {
  agentLabel,
  type AgentTools,
  allowTarget,
  callableTargets,
  choiceFor,
  choiceValues,
  normalizedDefault,
  overridden,
  overrideFor,
  saveSessionTools,
  subscribeSessionTools,
  TURN_LIMIT_CHOICES,
  withTarget,
} from "./agentTools.ts";

const defaults: AgentTools = {
  schema: 1,
  memory: { tools: true, recall: true },
  calls: {
    enabled: false,
    targets: [{ agent: "claude-code" }, { agent: "codex" }],
    default: "auto",
    max_concurrent: 4,
    max_per_turn: 16,
  },
};

test("review preferences inherit defaults and persist only an explicit override", () => {
  const configured = { ...defaults, calls: { ...defaults.calls,
    review: { claude: ["opus", "fable"], gpt: ["astra", "sol"] } } };
  assertEquals(overrideFor(configured, configured), { schema: 1 });
  assertEquals(overrideFor(configured, { ...configured, calls: { ...configured.calls,
    review: { claude: ["opus", "fable"], gpt: ["sol"] },
  } }), { schema: 1, calls: { review: { gpt: ["sol"] } } });
  const changed = { ...configured, calls: { ...configured.calls,
    review: { claude: ["fable"], gpt: ["sol", "astra"] } } };
  assertEquals(overrideFor(configured, changed), { schema: 1, calls: {
    review: { claude: ["fable"], gpt: ["sol", "astra"] },
  } });
  // An older Controller omits the effort keys; that means Max, not a change.
  const effort = { ...configured, calls: { ...configured.calls,
    review: { ...configured.calls.review, gpt_effort: "standard" as const } } };
  assertEquals(overrideFor(configured, effort), { schema: 1, calls: {
    review: { gpt_effort: "standard" },
  } });
  assertEquals(overrideFor(configured, { ...configured, calls: { ...configured.calls,
    review: { ...configured.calls.review, claude_effort: "max" as const } } }), { schema: 1 });
});

test("session tools serialize writes across surfaces and release after failures", async () => {
  const originalFetch = globalThis.fetch;
  let release!: (response: Response) => void;
  let writes = 0;
  let acknowledgements = 0;
  const session = "tools-concurrency-fixture";
  const unsubscribe = subscribeSessionTools(session, () => {
    acknowledgements++;
  });
  const view = {
    session_id: session,
    agent: "codex",
    defaults,
    defaults_customized: false,
    override: { schema: 1 },
    effective: defaults,
    catalog: { call_targets: [] },
  };
  globalThis.fetch = ((_input, init) => {
    if (writes === 0) assertEquals(JSON.parse(String(init?.body)), { schema: 1, memory: { recall: false } });
    writes++;
    return new Promise<Response>((resolve) => {
      release = resolve;
    });
  }) as typeof fetch;
  try {
    const first = saveSessionTools(session, { schema: 1, memory: { recall: false } });
    await assertRejects(
      () => saveSessionTools(session, { schema: 1 }),
      Error,
      "already being saved",
    );
    assertEquals(writes, 1);
    release(Response.json(view));
    await first;
    assertEquals(acknowledgements, 1);
    const failed = saveSessionTools(session, { schema: 1 });
    release(new Response("failed", { status: 503 }));
    await assertRejects(() => failed, Error, "Tools were not saved");
    assertEquals(acknowledgements, 1);
    const retry = saveSessionTools(session, { schema: 1 });
    release(Response.json(view));
    await retry;
    assertEquals(writes, 3);
    assertEquals(acknowledgements, 2);
  } finally {
    unsubscribe();
    globalThis.fetch = originalFetch;
  }
});

test("a session stores only what differs from its agent defaults", () => {
  assert(!overridden(overrideFor(defaults, defaults)));
  const next: AgentTools = {
    ...defaults,
    memory: { tools: true, recall: false },
    calls: {
      ...defaults.calls,
      enabled: true,
      targets: withTarget(defaults.calls.targets, "codex", true, "astra-max"),
    },
  };
  const override = overrideFor(defaults, next);
  assert(overridden(override));
  assert(
    override.memory?.recall === false && override.memory.tools === undefined,
  );
  assert(override.calls?.enabled === true);
  assert(override.calls?.targets?.[1]?.preset === "astra-max");
  assert(override.calls?.default === undefined);
});

test("removing an agent keeps order and drops a default naming it", () => {
  const targets = withTarget(defaults.calls.targets, "claude-code", false);
  assert(targets.length === 1 && targets[0]?.agent === "codex");
  const restored = withTarget(targets, "claude-code", true);
  assert(restored.map((target) => target.agent).join() === "codex,claude-code");
  assert(
    normalizedDefault({
      ...defaults.calls,
      targets,
      default: "claude-code",
    }) === "auto",
  );
  assert(
    normalizedDefault({ ...defaults.calls, default: "codex" }) === "codex",
  );
});

test("agents are named as users know them", () => {
  assert(agentLabel("codex") === "Codex");
  assert(agentLabel("claude-code") === "Claude");
  assert(agentLabel("claude-deepseek") === "Claude Deepseek");
});

test("a custom choice that equals a preset becomes that preset", () => {
  const presets = [{
    id: "astra-max",
    name: "Astra · Max",
    detail: "",
    is_default: false,
    values: { model: "gpt-6-astra", reasoning_effort: "max" },
  }];
  assert(
    JSON.stringify(
      choiceFor({ model: "gpt-6-astra", reasoning_effort: "max" }, presets),
    ) ===
      JSON.stringify({ preset: "astra-max" }),
  );
  assert(
    JSON.stringify(
      choiceFor({ model: "gpt-6-astra", reasoning_effort: "high" }, presets),
    ) ===
      JSON.stringify({
        options: { model: "gpt-6-astra", reasoning_effort: "high" },
      }),
  );
  assert(JSON.stringify(choiceFor({}, presets)) === "{}");
  assert(
    choiceValues({ preset: "astra-max" }, presets).reasoning_effort === "max",
  );
  assert(
    JSON.stringify(
      withTarget([], "codex", true, { options: { model: "m" } }),
    ) ===
      JSON.stringify([{ agent: "codex", options: { model: "m" } }]),
  );
});

test("the call budget is per owner turn, with the new default among its choices", () => {
  assertEquals([...TURN_LIMIT_CHOICES], [4, 8, 16, 32, 64, 128]);
  assert(TURN_LIMIT_CHOICES.includes(defaults.calls.max_per_turn as 16));
  // A session may change the limit; equal to the defaults it is inherited.
  assertEquals(
    overrideFor(defaults, { ...defaults, calls: { ...defaults.calls, max_per_turn: 64 } }),
    { schema: 1, calls: { max_per_turn: 64 } },
  );
  assertEquals(overrideFor(defaults, defaults), { schema: 1 });
});

test("every agent may call its own family, listed last", () => {
  const catalog = {
    call_targets: [
      { agent: "codex", presets: [], options: [] },
      { agent: "claude-code", presets: [], options: [] },
      { agent: "antigravity", presets: [], options: [] },
    ],
  };
  assertEquals(
    callableTargets("antigravity", catalog).map((target) => target.agent),
    ["codex", "claude-code", "antigravity"],
  );
  assertEquals(
    callableTargets("codex", catalog).map((target) => target.agent),
    ["claude-code", "antigravity", "codex"],
  );
  assertEquals(
    callableTargets("claude-deepseek", catalog).map((target) => target.agent),
    ["codex", "antigravity", "claude-code"],
  );
});

test("switching the own family off is recorded apart from the target list", () => {
  const change = (agent: string, allowed: boolean): AgentTools => ({
    ...defaults,
    calls: { ...defaults.calls, ...allowTarget(defaults.calls, "codex", agent, allowed) },
  });
  assertEquals(overrideFor(defaults, change("codex", false)), {
    schema: 1,
    calls: { targets: [{ agent: "claude-code" }], self_calls: false },
  });
  assertEquals(overrideFor(defaults, change("codex", true)), { schema: 1 });
  assertEquals(overrideFor(defaults, change("claude-code", false)), {
    schema: 1,
    calls: { targets: [{ agent: "codex" }] },
  });
  // Only this session allows it again.
  const off = change("codex", false);
  const on = { ...off, calls: { ...off.calls, ...allowTarget(off.calls, "codex", "codex", true) } };
  assertEquals(overrideFor(off, on).calls?.self_calls, true);
});
