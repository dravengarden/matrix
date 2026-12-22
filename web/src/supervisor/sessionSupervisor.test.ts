import { describe, test } from "bun:test";
import assert from "node:assert/strict";
import {
  formatSupervisorReset,
  formatWaitingDuration,
  supervisorNoticeHeadline,
  supervisorToggleCaption,
  type SupervisorNoticeData,
} from "./format";

const NOW = Date.UTC(2026, 11, 22, 12, 0, 0);

const BASE_NOTICE: SupervisorNoticeData = {
  caseKind: "session_quota_hold",
  causeId: "acct:acct-a:gemini",
  causeEpoch: "until:1797944400000",
  accountId: "acct-a",
  providerId: "antigravity",
  quotaGroup: "gemini",
  reason: "Gemini quota hold active",
  resetAtMs: NOW + 3_600_000,
  usableAgents: [
    { agentId: "ag-1", name: "Codex Main", providerId: "codex", accountId: "acct-b" },
  ],
  delegatedChildren: [],
};

describe("session supervisor formatting", () => {
  test("toggle caption reflects off, watching, blocked, globally disabled, and unavailable states", () => {
    assert.ok(
      supervisorToggleCaption({
        globalEnabled: false,
        enabled: false,
        eligible: true,
        status: "disabled_globally",
        packAvailable: true,
      }).includes("Disabled globally"),
    );
    assert.ok(
      supervisorToggleCaption({
        globalEnabled: true,
        enabled: false,
        eligible: true,
        status: "off",
        packAvailable: true,
      }).includes("Off by default"),
    );
    assert.ok(
      supervisorToggleCaption({
        globalEnabled: true,
        enabled: true,
        eligible: true,
        status: "unavailable",
        packAvailable: false,
      }).includes("unavailable"),
    );
    assert.ok(
      supervisorToggleCaption({
        globalEnabled: true,
        enabled: true,
        eligible: true,
        status: "watching",
        packAvailable: true,
      }).includes("Watching"),
    );
  });

  test("reset time formats unknown and valid timestamps clearly", () => {
    assert.equal(formatSupervisorReset(null, NOW), "Reset time unknown");
    assert.equal(formatSupervisorReset(0, NOW), "Reset time unknown");
    assert.ok(formatSupervisorReset(NOW + 3_600_000, NOW).startsWith("Resets "));
  });

  test("notice headline distinguishes Case 1 and Case 2 delegated wait", () => {
    assert.equal(supervisorNoticeHeadline(BASE_NOTICE), "Gemini quota hold active");
    assert.equal(formatWaitingDuration(12 * 60_000), "12m");
    assert.equal(formatWaitingDuration(95 * 60_000), "1h 35m");

    const delegated: SupervisorNoticeData = {
      ...BASE_NOTICE,
      caseKind: "delegated_quota_hold",
      delegatedChildren: [
        {
          childSessionId: "child-1",
          childTitle: "Executor A",
          promptId: "p-1",
          taskId: "t-1",
          startedAtMs: NOW - 15 * 60_000,
          waitingMs: 15 * 60_000,
          causeId: BASE_NOTICE.causeId,
          causeEpoch: BASE_NOTICE.causeEpoch,
          accountId: BASE_NOTICE.accountId,
          providerId: BASE_NOTICE.providerId,
          quotaGroup: BASE_NOTICE.quotaGroup,
          reason: BASE_NOTICE.reason,
          resetAtMs: BASE_NOTICE.resetAtMs,
        },
      ],
    };
    assert.equal(
      supervisorNoticeHeadline(delegated),
      "Executor A waiting 15m · Gemini quota hold active",
    );
  });
});
