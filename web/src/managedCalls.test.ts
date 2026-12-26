import { test } from "bun:test";
import { strict as assert } from "node:assert";
import {
  callAgeLabel,
  callExecutionParameters,
  callsOverview,
  callStateLabel,
  callWaitText,
  callTitle,
  callModelLabel,
  callUsageRows,
  callTimesTitle,
  callPreviewTitles,
  isManagedChild,
  type ManagedCallSummary,
  managedChildParent,
  reviewFindings,
  startedLabel,
} from "./managedCalls";
import type { SessionMeta } from "./protocol";

test("call usage distinguishes missing evidence, cache reads, reasoning and reused results", () => {
  assert.match(callUsageRows(null)[0]!.value, /Not reported/);
  const rows = callUsageRows({
    total_tokens: 1110,
    input_tokens: 1000,
    output_tokens: 110,
    cached_input_tokens: 900,
    uncached_input_tokens: 100,
    cache_write_tokens: 20,
    reasoning_tokens: 50,
  });
  assert.equal(
    rows.find((row) => row.label === "New input tokens")!.value,
    "100",
  );
  assert.equal(
    rows.find((row) => row.label === "Cached input tokens")!.value,
    "900",
  );
  assert.equal(rows.find((row) => row.label === "Output tokens")!.value, "110");
  assert.equal(
    rows.find((row) => row.label === "Total tokens")!.value,
    (1110).toLocaleString(),
  );
  assert.match(rows[4]!.label, /included in output/);
  assert.match(
    callUsageRows(null, "call-original")[0]!.value,
    /no new model request/,
  );
});

test("execution parameters preserve recorded observations and mark missing history", () => {
  assert.deepEqual(callExecutionParameters({ configuration: null, preset: "historic-preset" }), [
    { label: "Model", value: "Not recorded" },
    { label: "Reasoning", value: "Not recorded" },
    { label: "Permission", value: "Not recorded" },
    { label: "Preset", value: "historic-preset" },
  ]);
  const parameters = callExecutionParameters({ configuration: { model: "recorded-model", effort: "high", permission_mode: "bypassPermissions" } });
  assert.equal(parameters.find((row) => row.label === "Model")?.value, "recorded-model");
  assert.equal(parameters.find((row) => row.label === "Reasoning")?.value, "high");
  assert.equal(parameters.find((row) => row.label === "Permission")?.value, "permission_mode: bypassPermissions");
});

test("preview age uses days and hours or hours and minutes without zero units", () => {
  const at = 1_000_000;
  for (const [minutes, expected] of [
    [0, "now"],
    [5, "5m ago"],
    [60, "1h ago"],
    [125, "2h 5m ago"],
    [1440, "1d ago"],
    [1560, "1d 2h ago"],
    [1575, "1d 2h ago"],
    [2885, "2d ago"],
  ] as const) {
    assert.equal(callAgeLabel(at, at + minutes * 60_000), expected);
  }
});

test("preview names distinguish repeated calls without changing when status or poll order changes", () => {
  const first = call("running", { call_id: "first", labels: {}, created_at_ms: 10 });
  const second = call("failed", { call_id: "second", labels: {}, created_at_ms: 20 });
  const unique = call("completed", { call_id: "unique", labels: { aspect: "security" } });
  const titles = callPreviewTitles([second, unique, first]);
  assert.equal(titles.get("first"), "review · 1");
  assert.equal(titles.get("second"), "review · 2");
  assert.equal(titles.get("unique"), "security");
  const refreshed = callPreviewTitles([{ ...first, state: "completed" }, second, unique]);
  for (const [id, title] of titles) assert.equal(refreshed.get(id), title);
});

function call(
  state: ManagedCallSummary["state"],
  extra: Partial<ManagedCallSummary> = {},
): ManagedCallSummary {
  return {
    call_id: `call-${state}`,
    request_id: "review-r1",
    provider: "codex",
    purpose: "review",
    labels: { round: "2", aspect: "security", group: "review-1" },
    placement: {
      parent_session_id: "parent",
      machine_id: "hawk",
      workspace_id: "w",
    },
    child_session_id: "child",
    state,
    created_at_ms: 0,
    updated_at_ms: 1,
    input_revision: null,
    has_result: false,
    runtime_machine_id: "ovh",
    provider_version: "3.4.0",
    cancel_requested: false,
    error: null,
    ...extra,
  };
}

test("managed children are recognised only from their exact binding", () => {
  const child = {
    id: "child",
    execution_binding: {
      schema: 1,
      phase: "managed_child",
      parent_session_id: "parent",
    },
  } as unknown as SessionMeta;
  assert.equal(managedChildParent(child), "parent");
  assert.ok(isManagedChild(child));
  const remote = {
    id: "remote",
    execution_binding: { schema: 1, runtime: {}, environment: {} },
  } as unknown as SessionMeta;
  assert.equal(managedChildParent(remote), null);
  assert.equal(managedChildParent(undefined), null);
  // A child whose Agent runtime is on another Machine is still a child.
  const split = {
    id: "split",
    execution_binding: {
      schema: 1,
      runtime: {},
      environment: {},
      managed: { parent_session_id: "parent", profile: "read_only_v1" },
    },
  } as unknown as SessionMeta;
  assert.equal(managedChildParent(split), "parent");
  assert.ok(isManagedChild(split));
});

test("review metadata distinguishes observed configuration, selected preset and missing history", () => {
  assert.equal(callModelLabel(call("completed")), "Model not recorded");
  assert.equal(callModelLabel(call("completed", { preset: "fable-max" })), "Selected: fable-max");
  assert.equal(callModelLabel(call("completed", { configuration: { model: "claude-fable-5-1", effort: "max" } })), "Fable 5.1 · max");
  assert.match(callTimesTitle(call("failed")), /Start not recorded.*Finish not recorded/);
  const timed = callTimesTitle(call("completed", { started_at_ms: 1000, finished_at_ms: 2000 }));
  assert.match(timed, /Created .*Started .*Finished /);
  assert.equal(callTitle(call("completed", { labels: {} })), "review");
});

test("execution status, verdicts and findings stay separate facts", () => {
  const completed = call("completed", {
    verdict: "needs-attention",
    finding_count: 2,
  });
  const overview = callsOverview([call("running"), completed, call("failed")]);
  assert.deepEqual(
    {
      total: overview.total,
      active: overview.active,
      failed: overview.failed,
      findings: overview.findings,
    },
    { total: 3, active: 1, failed: 1, findings: 2 },
  );
  assert.equal(callStateLabel(completed), "Done");
  assert.equal(
    callStateLabel(call("running", { cancel_requested: true })),
    "Stopping",
  );
  assert.equal(callTitle(completed), "security · round 2");
});

test("review findings use the common structured shape only", () => {
  const findings = reviewFindings({
    verdict: "needs-attention",
    findings: [{
      severity: "high",
      title: "Unchecked input",
      body: "b",
      file: "src/a.rs",
      line_start: 7,
    }],
  });
  assert.deepEqual(findings, [{
    title: "Unchecked input",
    body: "b",
    severity: "high",
    location: "src/a.rs:7",
  }]);
  assert.equal(reviewFindings({ answer: 42 }), null);
  assert.equal(reviewFindings("plain text"), null);
});

test("a call's start is as short as it stays unambiguous", () => {
  const now = new Date(2026, 9, 12, 21, 56).getTime();
  assert.equal(startedLabel(new Date(2026, 9, 12, 9, 5).getTime(), now), "09:05");
  assert.equal(
    startedLabel(new Date(2026, 9, 11, 22, 32).getTime(), now),
    "Yesterday 22:32",
  );
  assert.equal(
    startedLabel(new Date(2026, 9, 9, 22, 32).getTime(), now),
    "Oct 9 22:32",
  );
  assert.equal(
    startedLabel(new Date(2025, 11, 30, 8, 0).getTime(), now),
    "Dec 30, 2025 08:00",
  );
});

test("a call that waits says for what, and is not shown as running", () => {
  const now = new Date(2026, 11, 26, 12, 0).getTime();
  const until_ms = new Date(2026, 11, 29, 23, 28).getTime();
  const quota = { kind: "quota", quota_group: "gemini", until_ms } as const;
  assert.equal(callStateLabel({ state: "running", cancel_requested: false, waiting_for: quota }), "Waiting");
  assert.equal(callStateLabel({ state: "stopping", cancel_requested: true, waiting_for: quota }), "Stopping");
  assert.equal(callWaitText({ waiting_for: quota }, now), "Waiting for the gemini quota until Dec 29 23:28");
  assert.equal(
    callWaitText({ waiting_for: { ...quota, quota_group: null } }, now),
    "Waiting for the quota until Dec 29 23:28",
  );
  assert.equal(
    callWaitText({ waiting_for: { kind: "call", call_id: "call-1" } }, now),
    "Waiting for the result of call call-1",
  );
  assert.equal(callWaitText({}, now), null);
});
