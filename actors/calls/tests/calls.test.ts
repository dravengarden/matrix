import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import { Refusal, decodeCommand } from "../contract.generated.ts";
import { view } from "../rules.ts";
import worker from "../worker.ts";

function answer(input: unknown) {
  const command = decodeCommand({ nowMs: 1, facts: [input] });
  return command instanceof Refusal ? command : view(command);
}

const model = {
  family: "alpha",
  provider: "first",
  preset: "one",
  effort: "medium",
  own: true,
  target: 0,
  priority: 0,
};
const other = { ...model, provider: "second", family: "beta", target: 1, own: false, priority: 1 };
const pool = [
  model,
  other,
  { ...other, preset: "three", effort: "max" },
  { ...other, preset: "two", effort: "high" },
  { ...other, target: 3 },
];
test("resolve_with_route sorts other vendors first and keeps the least same-family escalation", () => {
  assertEquals(answer({ tag: "rank", pool, delegation: false }), {
    tag: "rank",
    order: [1, 2, 3, 0],
    binding: 1,
    escalate_to: 3,
  });
});
test("resolve_with_route escalates by strength then other family", () => {
  assertEquals(
    answer({
      tag: "rank",
      pool,
      delegation: false,
      previous: { family: "beta", effort: "default" },
    }),
    { tag: "rank", order: [3, 2, 0], binding: 3, escalate_to: 2 },
  );
});
test("delegation uses target order then preference and removes duplicate bindings", () => {
  assertEquals(
    answer({ tag: "rank", pool: [...pool, { ...other, preference: 0 }], delegation: true }),
    { tag: "rank", order: [0, 5, 2, 3], binding: 0, escalate_to: 5 },
  );
});
test("no stronger candidate has no binding", () => {
  assertEquals(
    answer({
      tag: "rank",
      pool: [model],
      delegation: false,
      previous: { family: "alpha", effort: "high" },
    }),
    { tag: "rank", order: [], binding: null, escalate_to: null },
  );
});
const tier = { pool: [] };
const a = { preset: "a", family: "alpha", effort: "medium" };
const b = { ...a, preset: "b", effort: "max" };
const c = { ...a, preset: "c", effort: "high", cost: '{"median_tokens":60}' };
const routing = {
  tag: "routing",
  families: ["alpha"],
  standard: false,
  conserve: true,
  routine: { pool: [a, b, c], choice: "c", priority: 0 },
  high: tier,
  design: tier,
  design_high: tier,
  analysis: { pool: [a], choice: "a" },
  context_ask: tier,
};
test("skill route keeps explicit alternatives and displays fallback priority after configured rows", () => {
  assertEquals(answer(routing), {
    tag: "routing",
    routine: { preset: "c", cost: c.cost, priority: 0 },
    high: null,
    design: null,
    design_high: null,
    automatic: { preset: "a", cost: "unknown", priority: 6 },
    context_ask: null,
    cheaper: [
      { preset: "b", cost: "unknown" },
      { preset: "a", cost: "unknown" },
    ],
    quota_mode: "conserve",
  });
});
test("a choice cannot refer outside its scoped pool", () => {
  assertEquals(answer({ ...routing, high: { ...tier, choice: "c" } }) instanceof Refusal, true);
});
test("review line retains unknown admission precedence and validates the request ID", () => {
  const input = { tag: "review_line", unknown: true, code: "same_agent" };
  assertEquals(answer({ ...input, request_id: "op-1" }), {
    tag: input.tag,
    text: "review outcome unknown; inspect with: matrix call observe op-1",
  });
  assertEquals(answer({ ...input, request_id: "bad/path" }), {
    tag: input.tag,
    text: "skipped: reviews are off for this session (same_agent)",
  });
});
test("incomplete reviews display retained findings", () => {
  const input = {
    tag: "display",
    call_id: "call-1",
    state: "failed",
    review: true,
    findings: 2,
    error: { code: "review_incomplete" },
  };
  assertEquals(answer(input), {
    tag: "display",
    next: "result",
    hint: null,
    notice:
      '[Matrix] Managed call call-1 finished: failed, error review_incomplete. Read it with matrix_read: matrix.calls.result("call-1",{offset:0,chars:12000}). A running, failed or partial review is never evidence of a clean review. Its result still holds 2 findings: read them with calls.result before deciding whether to continue that child or start a fresh review.',
  });
});
test("a running call has no completion text", () => {
  assertEquals(
    answer({ tag: "display", call_id: "q", state: "waiting_input", review: false, findings: 0 }),
    { tag: "display", next: "wait", hint: null, notice: null },
  );
});
test("empty, mixed and unknown messages refuse without partial answers", async () => {
  for (const facts of [[], [routing, routing], [{ ...routing, permit: true }]]) {
    const response = await worker.fetch(
      new Request("https://example.invalid/view", {
        method: "POST",
        body: JSON.stringify({ nowMs: 0, facts }),
      }),
    );
    assertEquals(response.status, 422);
    assertEquals(await response.text(), "");
  }
});

const preferences = {
  tag: "preferences",
  purpose: "design_review",
  high: false,
  conserve: true,
  standard: true,
  families: ["alpha"],
  pool: [b, a, c],
};
test("conservation substitutes the routine row for ordinary design work", () => {
  assertEquals(answer(preferences), { tag: "preferences", strategy: "conserve", order: [1, 2, 0] });
  assertEquals(answer({ ...preferences, high: true }), {
    tag: "preferences",
    strategy: "design",
    order: [0, 2, 1],
  });
});
test("review effort order is stable within each family", () => {
  const pool = [a, c, { ...a, family: "other" }, b, { ...a, preset: "same" }];
  assertEquals(
    answer({ ...preferences, pool, families: ["other", "alpha"], purpose: "review", high: true }),
    { tag: "preferences", strategy: "high", order: [2, 3, 1, 0, 4] },
  );
});
test("analysis and delegation preserve the original eligible positions", () => {
  for (const [purpose, strategy] of [
    ["analysis", "analysis"],
    ["delegation", "complex"],
  ]) {
    assertEquals(answer({ ...preferences, purpose, complexity: "complex" }), {
      tag: "preferences",
      strategy,
      order: [0, 1, 2],
    });
  }
});
const item = {
  id: "n",
  source: "native_acp",
  entity: "terminal",
  state: "waiting_input",
  updated: 4,
  title: "task",
  live: false,
  unavailable: false,
  exited: false,
};
const row = {
  id: "n",
  kind: "tool",
  status: "waiting_input",
  title: "task",
  outcome_detail: null,
  reporting_freshness: "stale",
  result_delivery: "delivered",
  needs_user_action: true,
};
test("disconnect leaves native observations stale until an exit is proven", () => {
  assertEquals(answer({ tag: "tasks", items: [item] }), { tag: "tasks", rows: [row] });
  assertEquals(answer({ tag: "tasks", items: [{ ...item, unavailable: true }] }), {
    tag: "tasks",
    rows: [{ ...row, result_delivery: "unknown", needs_user_action: false }],
  });
  assertEquals(answer({ tag: "tasks", items: [{ ...item, exited: true }] }), {
    tag: "tasks",
    rows: [
      { ...row, status: "interrupted", reporting_freshness: "live", needs_user_action: false },
    ],
  });
});
test("direct observations report missing exit detail without inventing an outcome", () => {
  const direct = { ...item, source: "direct_native_observed", state: "done" };
  assertEquals(answer({ tag: "tasks", items: [direct] }), {
    tag: "tasks",
    rows: [
      {
        ...row,
        status: "done",
        needs_user_action: false,
        reporting_freshness: "unreported",
        outcome_detail: "ended (exit status unknown)",
      },
    ],
  });
});
test("subagent cancellation pending and unavailable owner", () => {
  const task = {
    ...item,
    source: "tier_b_durable",
    entity: "subagent",
    state: "running",
    cancel_state: "accepted",
  };
  const shown = {
    ...row,
    kind: "subagent",
    status: "stopping",
    needs_user_action: false,
    reporting_freshness: "live",
  };
  assertEquals(answer({ tag: "tasks", items: [task] }), { tag: "tasks", rows: [shown] });
  assertEquals(answer({ tag: "tasks", items: [{ ...task, unavailable: true }] }), {
    tag: "tasks",
    rows: [
      {
        ...shown,
        status: "interrupted",
        reporting_freshness: "unreported",
        result_delivery: "unknown",
        outcome_detail: "ended (exit status unknown)",
      },
    ],
  });
});
test("only affirmative evidence changes delivery, active tasks sort ahead of newer terminal tasks", () => {
  const call = {
    ...item,
    entity: "call",
    source: "managed_call",
    state: "cancelled",
    delivery: "unknown",
    reason: "parent_unavailable",
  };
  const command = {
    ...item,
    id: "cmd",
    entity: "command",
    source: "target_bg_command",
    state: "running",
    delivery: "enqueued",
    reason: "parent_unavailable",
    updated: 1,
  };
  const stopped = {
    ...row,
    kind: "call",
    status: "stopped",
    reporting_freshness: "live",
    needs_user_action: false,
    result_delivery: "undeliverable",
  };
  assertEquals(
    answer({
      tag: "tasks",
      items: [
        call,
        command,
        { ...call, id: "done", state: "completed", updated: 5, delivery: "consumed" },
      ],
    }),
    {
      tag: "tasks",
      rows: [
        {
          ...row,
          id: "cmd",
          kind: "command",
          status: "running",
          needs_user_action: false,
          result_delivery: "unknown",
        },
        { ...stopped, id: "done", status: "done", result_delivery: "delivered" },
        stopped,
      ],
    },
  );
});
test("one invalid source state refuses the whole projection", () => {
  assertEquals(
    answer({
      tag: "tasks",
      items: [item, { ...item, source: "managed_call", state: "expired" }],
    }) instanceof Refusal,
    true,
  );
});
const review = {
  purpose: "review",
  child: "a",
  task: "t",
  high: true,
  completed: true,
  reused: false,
  complete: true,
  verdict: "approve",
  severities: ["HiGh"],
};
const snapshot = {
  tag: "rounds",
  purpose: "review",
  task: "t",
  high: true,
  child_total: 0,
  high_max: 1,
  reviews: [review],
};
test("blocking severity wins over approve and lower configured round budget is displayed", () => {
  assertEquals(answer(snapshot), {
    tag: "rounds",
    child_total: 0,
    child_in_turn: 0,
    task_in_turn: 1,
    routine_in_turn: 0,
    total_in_turn: 1,
    last_structured_clean: false,
    logged: 1,
    budgets: { routine_per_task: 1, routine_per_turn: 2, high_per_task: 1, total_per_turn: 6 },
    hint: "the configured high-risk review limit is 1 rounds per task/child in this turn; stop and verify or rethink unresolved blocking findings",
  });
});
test("only a completed matching round replaces cleanliness", () => {
  const result = answer({
    ...snapshot,
    reviews: [
      { ...review, severities: [] },
      { ...review, completed: false },
      { ...review, task: "different" },
    ],
  });
  if (result instanceof Refusal || result.tag !== "rounds") return assertEquals(true, false);
  assertEquals(result.last_structured_clean, true);
  assertEquals(result.task_in_turn, 2);
  assertEquals(result.total_in_turn, 3);
});
test("host error details never appear as raw notice text", () => {
  const result = answer({
    tag: "display",
    call_id: "c",
    state: "failed",
    review: false,
    findings: 0,
    error: { code: "invalid", detail: "private path" },
  });
  if (result instanceof Refusal || result.tag !== "display") return assertEquals(true, false);
  assertEquals(result.notice?.includes("private path"), false);
  assertEquals(result.hint, null);
});
test("the HTTP view returns a typed answer without a transition envelope", async () => {
  const response = await worker.fetch(
    new Request("https://example.invalid/view", {
      method: "POST",
      body: JSON.stringify({
        nowMs: 1,
        facts: [{ tag: "review_line", code: "other", unknown: false }],
      }),
    }),
  );
  assertEquals(response.status, 200);
  assertEquals(await response.json(), { tag: "review_line", text: "review unavailable: other" });
});
