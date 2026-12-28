import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import { derive } from "./derive";
import { permissionVerdict } from "./permissionVerdict";
import type { Envelope, PermissionOption } from "./protocol";

function check(options: PermissionOption[], choice: string | null, expected: string, question = false) {
  const events: Envelope[] = [
    {
      session_id: "n-example",
      seq: 1,
      kind: "permission_request",
      request_id: "q1",
      tool_call: question
        ? { title: "Choose", rawInput: { question: "Continue?", options: [{ Label: "Continue" }] } }
        : { title: "Read" },
      options,
    },
    { session_id: "n-example", seq: 2, kind: "permission_resolved", request_id: "q1", option_id: choice },
  ];
  derive(events.slice(0, 1));
  for (const timeline of [events, structuredClone(events)]) {
    const item = derive(timeline)[0];
    if (item?.kind !== "permission" || !item.resolved) throw new Error("missing decision");
    assertEquals(permissionVerdict(item, "n-example"), expected);
  }
}

test("permission history matches the stored choice to its offered kind across reload", () => {
  for (const [once, always, deny, never] of [
    ["allow", "always", "deny", "never"],
    ["yes", "yes-always", "no", "no-always"],
    ["allow_once", "allow_always", "reject_once", "reject_always"],
    ["reject", "rejectAll", "allow", "allowAll"],
  ] as const) {
    const options = [
      { optionId: once, kind: "allow_once", name: "Yes" },
      { optionId: always, kind: "allow_always", name: "Always" },
      { optionId: deny, kind: "reject_once", name: "No" },
      { optionId: never, kind: "reject_always", name: "Never" },
      { optionId: "custom", kind: "other", name: "Ask later" },
    ];
    check(options, once, "Allowed once");
    check(options, always, "Always allowed");
    check(options, deny, "Rejected once");
    check(options, never, "Always rejected");
    check(options, "custom", "Ask later");
    check(options, deny, "Declined", true);
    check(options, once, "Answered", true);
  }
});

test("missing and ambiguous permission decisions stay neutral", () => {
  const option = { optionId: "yes", kind: "allow_once", name: "Yes" };
  check([option], null, "Decision unavailable");
  check([option], "unknown", "Decision unavailable");
  check([option, { ...option, kind: "reject_once" }], "yes", "Decision unavailable");
});

test("turn and worker endings close unanswered requests across replay", () => {
  const base = { session_id: "n-example", request_id: "q" };
  for (const end of [
    { kind: "turn_end", stop_reason: "cancelled" },
    { kind: "turn_end", stop_reason: "end_turn" },
    { kind: "lifecycle", status: "exited" },
  ] as const) {
    const request = { ...base, seq: 1, kind: "permission_request", tool_call: { title: "Read" }, options: [] } as const;
    const rows = derive([
      { ...request, options: [] },
      { ...base, seq: 2, ...end },
      { ...base, seq: 3, kind: "permission_resolved", option_id: "late" },
      { ...request, seq: 4, options: [] },
    ]).filter((row) => row.kind === "permission");
    if (!rows[0]?.resolved) throw new Error("still waiting");
    assertEquals(permissionVerdict(rows[0], base.session_id), "Ended without an answer");
    assertEquals(rows[1]?.resolved, false);
  }
});

test("Stop may cancel the waiter without a choice before the turn ends", () => {
  const base = { session_id: "n-example", request_id: "q" };
  const rows = derive([
    { ...base, seq: 1, kind: "permission_request", tool_call: { title: "Read" }, options: [] },
    { ...base, seq: 2, kind: "permission_resolved", option_id: null },
    { ...base, seq: 3, kind: "turn_end", stop_reason: "cancelled" },
  ]);
  const item = rows[0];
  if (item?.kind !== "permission" || !item.resolved) throw new Error("still waiting");
  assertEquals(permissionVerdict(item, base.session_id), "Ended without an answer");
});
