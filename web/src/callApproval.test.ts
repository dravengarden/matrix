import { spyOn } from "bun:test";
import { sleep, test } from "../../next/gui/fixture/time.ts";
import { assertEquals } from "../../tools/test-assert.ts";
import {
  type CallApproval,
  callApprovalDecisions,
  callApprovalPresetLabel,
  callApprovalRevisions,
  resetCallApprovals,
  callApprovalReason,
  callApprovalTitle,
  currentCallApproval,
  receiveCallApproval,
  sessionHasPendingCallApproval,
} from "./callApproval";

function approval(overrides: Partial<CallApproval> = {}): CallApproval {
  return {
    schema: 1,
    caller: "claude-code",
    reason: "calls_disabled",
    requests: 1,
    agents: ["codex"],
    items: [{ agent: "codex", purpose: "review", summary: "aspect=security" }],
    ttl_ms: 15_000,
    ...overrides,
  };
}

test("a pushed approval lives until its ttl or its removal", () => {
  receiveCallApproval("s", approval(), 1_000);
  assertEquals(currentCallApproval("s", 15_999)?.requests, 1);
  assertEquals(currentCallApproval("s", 16_000), null);
  // Each resubmission refreshes it.
  receiveCallApproval("s", approval({ requests: 2 }), 10_000);
  assertEquals(currentCallApproval("s", 20_000)?.requests, 2);
  receiveCallApproval("s", null);
  assertEquals(currentCallApproval("s", 20_000), null);
  assertEquals(currentCallApproval("other", 20_000), null);
});

test("the prompt names the caller, the targets and why", () => {
  assertEquals(callApprovalTitle(approval()), "Claude wants to call Codex");
  assertEquals(
    callApprovalTitle(approval({ requests: 3, agents: ["claude-code", "codex"] })),
    "Claude wants to start 3 calls (Claude, Codex)",
  );
  assertEquals(callApprovalReason(approval()), "Agent calls are off for this session.");
  assertEquals(
    callApprovalReason(approval({ reason: "policy_denied" })),
    "Codex is not an allowed call target for this session.",
  );
  const presetApproval = approval({
    reason: "preset_approval_required",
    items: [
      {
        agent: "codex",
        purpose: "review",
        summary: "critical migration",
        preset: "astra-max",
      },
    ],
  });
  assertEquals(callApprovalTitle(presetApproval), "Claude wants to call Codex (Astra Max)");
  assertEquals(
    callApprovalReason(presetApproval),
    "Astra Max requires your approval before running (Astra 6.3 Medium is the default).",
  );
  assertEquals(callApprovalDecisions(approval()), ["once", "session", "decline"]);
  assertEquals(callApprovalDecisions(presetApproval), ["once", "decline"]);
  assertEquals(callApprovalPresetLabel("astra-6-3-ultra"), "Astra 6.3 Ultra");
  assertEquals(callApprovalPresetLabel("astra-6-3-medium"), "astra-6-3-medium");
});

test("an approved call that waits for its session can only be cancelled", () => {
  const waiting = approval({ reason: "launch_waiting" });
  assertEquals(callApprovalDecisions(waiting), ["decline"]);
  assertEquals(callApprovalTitle(waiting), "1 approved call of Claude waiting to start");
  assertEquals(
    callApprovalReason(waiting),
    "The session is busy or on its way. The call starts by itself once it can.",
  );
});

test("one shared expiry timer is replaced as prompts change; unrelated session selections stay stable", async () => {
  const schedule = spyOn(globalThis, "setTimeout");
  const cancel = spyOn(globalThis, "clearTimeout");
  try {
    receiveCallApproval("timer-a", approval({ ttl_ms: 20 }));
    const first = schedule.mock.results.at(-1)?.value;
    const selected = sessionHasPendingCallApproval("timer-a");
    receiveCallApproval("timer-b", approval({ ttl_ms: 1000 }));
    assertEquals(schedule.mock.calls.length, 2);
    assertEquals(
      cancel.mock.calls.some(([id]) => id === first),
      true,
    );
    assertEquals(sessionHasPendingCallApproval("timer-a"), selected);
    await sleep(50);
    assertEquals(sessionHasPendingCallApproval("timer-a"), false);
    assertEquals(sessionHasPendingCallApproval("timer-b"), true);
  } finally {
    receiveCallApproval("timer-a", null);
    receiveCallApproval("timer-b", null);
    schedule.mockRestore();
    cancel.mockRestore();
  }
});

test("same-session batch replacement changes revisions and disconnect reset removes prompts", () => {
  receiveCallApproval("batch", approval({ request_ids: ["first"], prompt_revision: 1 }));
  const before = callApprovalRevisions();
  receiveCallApproval("batch", approval({ request_ids: ["second"], prompt_revision: 2 }));
  assertEquals(sessionHasPendingCallApproval("batch"), true);
  assertEquals(before === callApprovalRevisions(), false);
  resetCallApprovals();
  assertEquals(callApprovalRevisions(), "[]");
  assertEquals(currentCallApproval("batch"), null);
});
