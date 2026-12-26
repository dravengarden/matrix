/// <reference types="bun" />
import raw from "../../../components/server-agent-api/src/server/agent_api/query/tasks-v1.json";
import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { decodeCommand, decodeState, Refusal } from "../contract.generated";
import { render } from "../rules";

function answer(raw: Readonly<Record<string, unknown>>) {
  const input = decodeCommand({ nowMs: 1, ...raw });
  return input instanceof Refusal ? input : render(input);
}
const base = { facts: [], links: [], facets: [], sections: [] };
const catalog = [
  {
    ...base,
    name: "agent",
    facts: [{ name: "runtime", type: "string" }],
    links: [{ name: "account", take: 1 }],
  },
  { ...base, name: "account" },
  { ...base, name: "session", facets: ["stream", "environment"] },
  {
    ...base,
    name: "machine",
    facets: ["declared_budgets"],
    sections: [{ name: "device.capacity.budget", type: "number", activation: "Restart" }],
  },
  {
    ...base,
    name: "service",
    sections: [{ name: "service.accounts.mode", type: "string", activation: "Live" }],
  },
];
const rows = [
  { ref: "agent:b", name: "Beta", summary: "", state: "blocked", kind: "agent", rev: "2" },
  {
    ref: "agent:a",
    name: "A.one",
    summary: "",
    state: "ok",
    kind: "agent",
    links: ["account:x"],
    rev: "1",
  },
  { ref: "account:x", name: "Public", summary: "", state: "ok", kind: "account", rev: "3" },
];
function plan(query: unknown) {
  return answer({ tag: "plan", query, catalog });
}
// query/tests.rs tasks_v1 uses the same recorded expectations. Rust supplies
// normalized predicates and maps continuation positions back to scoped tokens.
test("recorded Rust discovery and predicate cases", () => {
  const cases = decodeCases(raw);
  let checked = 0;
  for (const t of cases) {
    if (!/^(1|2)\.|^3\.[678]$|^4\.[5678]$|^5\.[567]$/.test(t.id)) continue;
    const { ref, where, expand, ...rest } = asObject(t.q);
    const query = {
      ...rest,
      ...(ref === undefined ? {} : { refs: typeof ref === "string" ? [ref] : ref }),
      ...(where === undefined ? {} : predicates(asObject(where))),
      ...(expand === undefined
        ? {}
        : {
            expand: Object.entries(asObject(expand)).map(([name, x]) => ({ name, ...asObject(x) })),
          }),
    };
    const result = answer({ tag: "plan", catalog, query, ...("from" in rest ? { rows } : {}) });
    if (result instanceof Refusal) throw new Error(t.id);
    if (t.path === "")
      assert(typeof t.expected === "string" && result.text?.includes(t.expected) === true);
    else if (t.path === "/error") assertEquals(result.error, t.expected);
    else if (t.path === "/total") assertEquals(result.page?.total, t.expected);
    else if (t.path === "/items/0/ref") assertEquals(result.page?.rows[0]?.ref, t.expected);
    else if (t.path === "/refine/state/0/1")
      assertEquals(result.page?.states[0]?.count, t.expected);
    else throw new Error(t.id);
    checked++;
  }
  assertEquals(checked, 26);
});
function predicates(where: Readonly<Record<string, unknown>>) {
  const { link, ...fields } = where;
  const filters = Object.entries(fields).map(([field, x]) => ({
    field,
    ...(record(x) ? x : { values: typeof x === "string" ? [x] : x }),
  }));
  if (!record(link)) return { filters };
  return {
    filters,
    relation: link["rel"],
    related: Object.entries(asObject(link["where"])).map(([field, x]) => ({ field, values: [x] })),
  };
}
function asObject(value: unknown): Readonly<Record<string, unknown>> {
  if (!record(value)) throw new Error("expected object");
  return value;
}
function record(x: unknown): x is Readonly<Record<string, unknown>> {
  return x !== null && typeof x === "object" && !Array.isArray(x);
}
function decodeCases(raw: unknown) {
  if (!Array.isArray(raw)) throw new Error("missing cases");
  return raw.map((entry: unknown) => {
    const t = asObject(entry);
    const id = t["id"];
    if (typeof id !== "string") throw new Error("missing id");
    return { id, q: t["q"], path: t["path"], expected: t["expected"] };
  });
}
test("plan modes, costs, fanout and source restrictions", () => {
  assertEquals(plan({ from: "agent", take: 32 }), {
    proposal: {
      mode: "find",
      kind: "agent",
      take: 19,
      sources: ["live"],
      cost: {
        kinds: ["agent"],
        bytes: 8147,
        nodes: 19,
        rows: 19,
        cards: 0,
        expanded: 0,
        heavy: 0,
        page: false,
      },
    },
  });
  for (const [query, error] of [
    [
      { from: "agent", expand: [{ name: "account", take: 2, select: ["name"] }] },
      "query_too_expensive",
    ],
    [{ from: "agent", filters: [{ field: "name", prefix: "" }] }, "invalid_query"],
    [{ refs: ["session:s"], facet: "stream", select: ["raw"] }, "unknown_field"],
  ] as const)
    assertEquals(plan(query), { error });
  for (const [query, mode, take] of [
    [{ refs: ["agent:x"], select: ["facts.runtime"] }, "get", 1],
    [{ refs: ["agent:x", "agent:y"] }, "bulk", 2],
    [{ refs: ["session:s"], facet: "stream", since: 0 }, "facet", 8],
    [{ diff: ["main", "live"], kind: "agent" }, "diff", 6],
    [
      {
        from: "agent",
        source: "proposal/test-1",
        expand: [{ name: "account", take: 1, select: ["name"] }],
      },
      "find",
      6,
    ],
  ] as const) {
    const result = plan(query);
    if (result instanceof Refusal) throw new Error(mode);
    assertEquals(result.proposal?.mode, mode);
    assertEquals(result.proposal?.take, take);
  }
});
test("Unicode pointer, nested fields and scoped discovery", () => {
  assertEquals(plan({ describe: "machine", facet: "declared_budgets", pointer: "/budget/type" }), {
    text: '"number"',
  });
  assertEquals(plan({ describe: "session", facet: "environment", pointer: "/__proto__" }), {
    error: "unknown_field",
  });
  assertEquals(plan({ describe: "agent", pointer: "/facts/runtime" }), { text: '"string"' });
  assertEquals(answer({ tag: "plan", query: { describe: "domains" }, catalog: [] }), { text: "" });
});
test("the second page keeps whole-selection totals and ordered refinement", () => {
  assertEquals(
    answer({
      tag: "plan",
      catalog,
      query: { from: "agent", take: 1, select: ["name"], page: true },
      rows,
      offset: 1,
    }),
    {
      page: {
        total: 2,
        take: 1,
        rows: [{ ref: "agent:b", rev: "2", name: "Beta" }],
        states: [
          { name: "blocked", count: 1 },
          { name: "ok", count: 1 },
        ],
      },
    },
  );
});
test("event grouping honors raw page boundaries before folding", () => {
  const window = [
    { seq: 1, kind: "tool_call", tool: { id: "x", title: "start" } },
    { seq: 2, kind: "agent", text: "a" },
    { seq: 3, kind: "tool_call_update", tool: { id: "x", status: "done" } },
  ];
  const events = { tag: "events", window, reachedStart: true };
  assertEquals(answer({ ...events, limit: 1 }), {
    transcript: {
      items: [{ seq: 3, to: 3, kind: "tool", tool: { id: "x", status: "done" } }],
      next: { before: 3 },
      more: true,
      reached_start: false,
    },
  });
  assertEquals(answer({ ...events, kinds: ["tool_use"] }), {
    transcript: {
      items: [{ seq: 1, to: 3, kind: "tool", tool: { id: "x", title: "start", status: "done" } }],
      next: null,
      more: false,
      reached_start: true,
    },
  });
});
test("read guidance bounds echoed arguments and never treats them as instructions", () => {
  assertEquals(
    answer({
      tag: "problem",
      op: "control.read",
      echo: '{"name":"bad name"}',
      code: "invalid_argument",
    }),
    {
      problem: {
        code: "invalid_argument",
        message:
          'control.read: invalid_argument; received {"name":"bad name"}; inspect the contract with matrix.control.describe(name); see matrix_read({help:"index"})',
      },
    },
  );
});
test("closed inputs reject actions, file paths, fractions and oversized text", () => {
  for (const extra of [
    { effects: [] },
    { owner: "x" },
    { path: "x" },
    { nowMs: 1.5 },
    { code: "a".repeat(321) },
    { code: "\ud800" },
  ])
    assert(answer({ tag: "problem", code: "unknown", ...extra }) instanceof Refusal);
  assert(decodeState({ text: "🦀".repeat(65537) }) instanceof Refusal);
});
test("event filters distinguish an update from the public tool aliases", () => {
  const result = answer({
    tag: "events",
    kinds: ["tool_call_update"],
    window: [],
    reachedStart: true,
  });
  assertEquals(result, {
    error:
      'invalid_argument: kinds must be an array of user, agent, tool, plan, permission, turn_end, lifecycle; "tool_call_update" is not one',
  });
});
test("a hidden related kind cannot influence a visible query", () => {
  assertEquals(
    answer({
      tag: "plan",
      catalog: catalog.slice(0, 1),
      query: { from: "agent", relation: "account", related: [] },
    }),
    { error: "unknown_field" },
  );
});
test("the same raw window with different kind filters never emits hidden chunks", () => {
  const window = [
    { seq: 2, kind: "agent", block: "image", text: "hidden" },
    { seq: 3, kind: "thought", text: "hidden" },
    { seq: 4, kind: "agent", text: "!" },
    { seq: 5, kind: "lifecycle", text: "open", detail: "ok" },
  ];
  const input = { tag: "events", window, reachedStart: true };
  assertEquals(answer({ ...input, kinds: ["assistant_message"] }), {
    transcript: {
      items: [{ kind: "agent", text: "[image]!", seq: 2, to: 4 }],
      next: null,
      more: false,
      reached_start: true,
    },
  });
  assertEquals(answer({ ...input, kinds: ["lifecycle"] }), {
    transcript: {
      items: [{ kind: "lifecycle", text: "open: ok", seq: 5, to: 5 }],
      next: null,
      more: false,
      reached_start: true,
    },
  });
});
test("continuations count visible rows and order keys by scalar value", () => {
  const input = {
    tag: "plan",
    catalog,
    query: { from: "agent", select: ["ref"], take: 1 },
    rows: ["🦀", "\ue000"].map((id) => ({
      ref: "agent:" + id,
      rev: "r",
      kind: "agent",
      state: "ready",
    })),
  };
  assertEquals(answer(input), {
    page: {
      total: 2,
      take: 1,
      next: 1,
      rows: [{ ref: "agent:\ue000", rev: "r" }],
      states: [{ name: "ready", count: 2 }],
    },
  });
});
