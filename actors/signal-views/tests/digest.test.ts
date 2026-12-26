import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { run } from "./sample";

const http = "network.http_failed",
  unknown = "signals.unknown_code",
  drop = "signals.client_dropped";
const submitted = "future.registered.code";
const policies = [
  { code: http, assigned_to: "http", disposition: "budget", budget: 2 },
  { code: unknown, assigned_to: "registry", disposition: "fix", budget: null },
  { code: drop, assigned_to: "ui", disposition: "fix", budget: null },
  { code: "network.ws.lifecycle", assigned_to: "unassigned", disposition: "other", budget: null },
];
function row(code: string, count: number, failures: number) {
  return {
    code,
    key: "scope/" + code + "/" + (code === unknown ? submitted : ""),
    submitted_code: code === unknown ? submitted : null,
    source: "ui",
    path: "session",
    count,
    failures,
    lost: 0,
  };
}
function day(n: number, rows: readonly ReturnType<typeof row>[]) {
  return {
    day: n,
    rows,
    notice: "unread",
    settled_at_ms: (n + 1) * 86400000 + 300000,
    expected_sources: ["ui"],
    coverage: [{ source: "ui", traffic: 99, complete: true, issues: [] }],
  };
}
const previous = Array.from({ length: 7 }, (_, i) =>
  day(i + 1, [row("network.http_completed", 10, 0)]),
);
const today = day(8, [row(unknown, 2, 2), row(http, 5, 5), row("network.ws.lifecycle", 3, 0)]);
const input = {
  tag: "digest",
  policies,
  builds: { controller: null, web: null },
  scoped: true,
  triage: [],
  days: [...previous, today],
};
function read(value: unknown) {
  const answer = run(value);
  assert(answer.tag === "digest");
  return answer.value;
}

test("signal_digest_reports_new_unknown_over_budget_and_unassigned_codes", () => {
  const result = read(input);
  assertEquals(
    result.findings.map((f) => [f.code, f.flags, f.previous_7d]),
    [
      [http, ["new_code", "over_budget"], 0],
      [unknown, ["unknown_code", "new_code", "open_fix"], 0],
      ["network.ws.lifecycle", ["new_code", "unassigned"], 0],
    ],
  );
  assertEquals(result.coverage, [{ source: "ui", complete: true, traffic: 10, issues: [] }]);
  assertEquals(
    [result.unknown_code, result.client_dropped_records, result.finding_count, result.next_offset],
    [2, 0, 3, null],
  );
  assertEquals(read({ ...input, day: 15 }), {
    schema: "matrix.signal-digest/v1",
    status: "no_digest",
    coverage_complete: false,
    findings: [],
  });
});

test("incomplete_source_inventory_cannot_prove_a_full_seven_day_baseline", () => {
  for (const first of [
    { ...day(1, []), expected_sources: ["ui", "controller"] },
    { ...day(1, []), coverage: [...today.coverage, ...today.coverage] },
    { ...day(1, []), settled_at_ms: null },
    day(2, []),
  ]) {
    const report = read({ ...input, days: [first, ...previous.slice(1), today] });
    assert(
      report.findings.every(
        (f) => f.previous_7d === null && f.flags.some((s) => s === "new_in_retained_evidence"),
      ),
    );
  }
  const legacy = read({ ...input, days: [{ ...today, settled_at_ms: null }] });
  assertEquals(legacy.status, "incomplete_evidence");
  assertEquals(legacy.coverage?.at(-1)?.issues, ["settled_inventory_unproven"]);
  assertEquals(read({ ...input, days: [day(8, [])] }).coverage_complete, false);
});

test("loss, triage, pagination and pending fixes with no rows", () => {
  const triage = [
    {
      key: row(http, 0, 0).key,
      code: http,
      submitted_code: null,
      reopened: false,
      status: { state: "acknowledged", count: 5 },
    },
    {
      key: "pending",
      code: unknown,
      submitted_code: null,
      reopened: false,
      status: {
        state: "fixed_pending_confirm",
        fixed_at_build: "b",
        deployed_at: 3,
        locked_by: ["case"],
      },
    },
    {
      key: row(drop, 0, 0).key,
      code: drop,
      submitted_code: null,
      reopened: true,
      status: { state: "open" },
    },
  ];
  const facts = {
    ...input,
    triage,
    days: [
      day(8, [row(http, 5, 5), { ...row(drop, 1, 1), lost: 10 }, { ...row(drop, 2, 1), lost: 20 }]),
    ],
  };
  const first = read({ ...facts, limit: 0 });
  assertEquals(
    [first.client_dropped_total, first.client_dropped_records, first.client_drop_causes],
    [30, 3, { session: 30 }],
  );
  assertEquals(first.findings[0]?.flags, ["new_in_retained_evidence", "open_fix", "reopened"]);
  assertEquals([first.finding_count, first.next_offset], [2, 1]);
  const next = read({ ...facts, offset: 1 });
  assertEquals(next.findings[0]?.flags, ["fixed_pending_confirm"]);
  assertEquals(next.findings[0]?.count, 0);
  assertEquals(next.next_offset, null);
});

test("UTF-8 response cap keeps the next offset at the first omitted finding", () => {
  const rows = Array.from({ length: 60 }, (_, i) => ({
    ...row(unknown, 1, 1),
    key: "測".repeat(200) + i,
  }));
  const first = read({ ...input, days: [day(8, rows)], limit: 99 });
  assert(first.findings.length > 0 && first.findings.length < 50);
  assertEquals(first.next_offset, first.findings.length);
  assert(new TextEncoder().encode(JSON.stringify(first)).length <= 12288);
});
