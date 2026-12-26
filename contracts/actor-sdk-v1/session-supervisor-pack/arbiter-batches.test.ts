import { present } from "../fixtures.ts";
import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import { R0_LABELLED_SCENARIOS } from "./replay-scenarios.ts";
import {
  evaluateSwitchStrategyBatch,
  extractAcceptedL1Assignments,
  type RankedCandidate,
} from "./strategy.ts";
import {
  buildTopArbiterRequest,
  buildTopArbiterRequests,
  validateTopArbiterResponse,
  type ArbiterSlotInput,
} from "./top-arbiter.ts";

import {
  NOW,
  HOUR,
  NEXT_DAY,
  CAND_CODEX_T2,
  CAND_CLAUDE_T3,
  twoSlotInputs,
  wrapOpenAi,
} from "./arbiter-fixtures.ts";
function splitBatches() {
  const claudeShared: RankedCandidate = {
    ...CAND_CLAUDE_T3,
    agentId: "agent-claude-split",
    accountId: "acct-claude-split",
    observationKey: "obs-1798000000000",
  };
  const codexTight: RankedCandidate = {
    ...CAND_CODEX_T2,
    agentId: "agent-codex-tight-split",
    accountId: "acct-codex-tight-split",
    tier: "T3",
    maxConcurrentAssignments: 1,
  };
  const codexAmple: RankedCandidate = {
    ...CAND_CODEX_T2,
    agentId: "agent-codex-ample-split",
    accountId: "acct-codex-ample-split",
    tier: "T3",
  };
  const eightSlots: ArbiterSlotInput[] = Array.from({ length: 8 }, (_, i) => ({
    ...present(twoSlotInputs()[1]),
    sessionId: `sess-split-${i + 1}`,
    rustDifficultyFloor: "hard",
    effectiveDifficulty: "hard",
    admissibleCandidates: [claudeShared, codexTight, codexAmple],
  }));
  const batches = buildTopArbiterRequests(eightSlots, NOW);
  assertEquals(batches.length, 2);
  assertEquals(present(batches[0]).payload.slots.length, 6);
  assertEquals(present(batches[1]).payload.slots.length, 2);

  return batches;
}
test("Cross-batch gap: 8 slots split over 2 requests refuse second reply picking same Claude observation or tight 1-slot non-Claude account", () => {
  const batches = splitBatches();
  // 1. Both replies pick the same Claude account + observation -> second reply MUST be refused.
  const firstClaude = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [{ slot_token: "slot_01", action: "switch", candidate_token: "cand_01" }],
          reason_code: "batch1_claude",
          confidence: 0.9,
        }),
      ),
    },
    present(batches[0]).tokenMap,
    {
      nowMs: NOW,
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      nextUtcBudgetDayMs: NEXT_DAY,
      priorAcceptedAssignments: [],
      recheckSlotPolicy: () => ({ ok: true }),
    },
  );
  assertEquals(firstClaude.ok, true);
  if (!firstClaude.ok) return;
  assertEquals(firstClaude.acceptedAssignments.length, 1);
  assertEquals(present(firstClaude.acceptedAssignments[0]).accountId, "acct-claude-split");
  assertEquals(present(firstClaude.acceptedAssignments[0]).observationKey, "obs-1798000000000");

  const secondClaude = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [{ slot_token: "slot_01", action: "switch", candidate_token: "cand_01" }],
          reason_code: "batch2_same_claude",
          confidence: 0.9,
        }),
      ),
    },
    present(batches[1]).tokenMap,
    {
      nowMs: NOW,
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      nextUtcBudgetDayMs: NEXT_DAY,
      priorAcceptedAssignments: firstClaude.acceptedAssignments,
      recheckSlotPolicy: () => ({ ok: true }),
    },
  );
  assertEquals(secondClaude.ok, false);
  if (!secondClaude.ok) {
    assertEquals(secondClaude.failureCode, "claude_observation_limit_exceeded");
  }

  // Picking a different ample account in batch 2 succeeds, passes batch 1 in acceptedSoFar, and accumulates both.
  let batch2RecheckSaw = 0;
  const secondAmpleOk = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [{ slot_token: "slot_01", action: "switch", candidate_token: "cand_03" }],
          reason_code: "batch2_other_account",
          confidence: 0.9,
        }),
      ),
    },
    present(batches[1]).tokenMap,
    {
      nowMs: NOW,
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      nextUtcBudgetDayMs: NEXT_DAY,
      priorAcceptedAssignments: firstClaude.acceptedAssignments,
      recheckSlotPolicy: (check) => {
        batch2RecheckSaw = check.acceptedSoFar.length;
        return { ok: true };
      },
    },
  );
  assertEquals(secondAmpleOk.ok, true);
  assertEquals(batch2RecheckSaw, 1);
  if (secondAmpleOk.ok) {
    assertEquals(secondAmpleOk.acceptedAssignments.length, 2);
  }

  // 2. Same 2-batch split for a non-Claude account with maxAssignmentsPerTick = 1 -> second refused.
  const firstTight = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [{ slot_token: "slot_01", action: "switch", candidate_token: "cand_02" }],
          reason_code: "batch1_tight",
          confidence: 0.9,
        }),
      ),
    },
    present(batches[0]).tokenMap,
    {
      nowMs: NOW,
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      nextUtcBudgetDayMs: NEXT_DAY,
      priorAcceptedAssignments: [],
      recheckSlotPolicy: () => ({ ok: true }),
    },
  );
  assertEquals(firstTight.ok, true);
  if (!firstTight.ok) return;
  assertEquals(firstTight.acceptedAssignments.length, 1);

  const secondTight = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [{ slot_token: "slot_01", action: "switch", candidate_token: "cand_02" }],
          reason_code: "batch2_same_tight",
          confidence: 0.9,
        }),
      ),
    },
    present(batches[1]).tokenMap,
    {
      nowMs: NOW,
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      nextUtcBudgetDayMs: NEXT_DAY,
      priorAcceptedAssignments: firstTight.acceptedAssignments,
      recheckSlotPolicy: () => ({ ok: true }),
    },
  );
  assertEquals(secondTight.ok, false);
  if (!secondTight.ok) {
    assertEquals(secondTight.failureCode, "account_shared_limit_exceeded");
  }
});

test("L1+L3 same-tick gap: L1 Claude switch followed by L3 reply for same observation is refused", () => {
  // End-to-end: run evaluateSwitchStrategyBatch on a real Claude L1 switch, extract
  // accepted L1 assignments, and thread them into validateTopArbiterResponse.
  const claudeL1Scenario = present(
    R0_LABELLED_SCENARIOS.find((s) => s.id === "hb-08-claude-25pct-5h-admitted"),
  );
  const l1Input = {
    ...claudeL1Scenario.input,
    source: { ...claudeL1Scenario.input.source, sessionId: "sess-l1-claude" },
  };
  const l1Decisions = evaluateSwitchStrategyBatch([l1Input]);
  assertEquals(present(l1Decisions[0]).outcome.action, "switch");
  const l1Accepted = extractAcceptedL1Assignments([l1Input], l1Decisions);
  assertEquals(l1Accepted.length, 1);
  assertEquals(present(l1Accepted[0]).custodyFamily, "anthropic");
  assertEquals(present(l1Accepted[0]).accountId, "acct-claude-1");
  assertEquals(present(l1Accepted[0]).source, "l1");

  const l3Claude: RankedCandidate = {
    ...CAND_CLAUDE_T3,
    agentId: "claude-fixture-t3",
    accountId: "acct-claude-1",
    observationKey: present(l1Accepted[0]).observationKey,
  };
  const l3Slot: ArbiterSlotInput = {
    ...present(twoSlotInputs()[1]),
    sessionId: "sess-l3-after-l1",
    rustDifficultyFloor: "hard",
    effectiveDifficulty: "hard",
    admissibleCandidates: [l3Claude],
  };
  const built = buildTopArbiterRequest([l3Slot], NOW);
  const res = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [{ slot_token: "slot_01", action: "switch", candidate_token: "cand_01" }],
          reason_code: "l3_same_claude_as_l1",
          confidence: 0.9,
        }),
      ),
    },
    built.tokenMap,
    {
      nowMs: NOW,
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      nextUtcBudgetDayMs: NEXT_DAY,
      priorAcceptedAssignments: l1Accepted,
      recheckSlotPolicy: () => ({ ok: true }),
    },
  );
  assertEquals(res.ok, false);
  if (!res.ok) assertEquals(res.failureCode, "claude_observation_limit_exceeded");
});

test("Double-counting fix: account with maxAssignmentsPerTick=2 and 1 L1 switch accepts 2nd switch in L3 and refuses 3rd", () => {
  // Slot 1: clear cheap L1 switch on a non-Claude account with total tick limit 2.
  const clearScenario = present(
    R0_LABELLED_SCENARIOS.find((s) => s.id === "hb-02-routine-20pct-admitted"),
  );
  const cappedCand = {
    ...present(clearScenario.input.candidates[0]),
    agentId: "codex-cap-2",
    accountId: "acct-codex-cap-2",
    maxAssignmentsPerTick: 2,
  };
  const l1SlotInput = {
    ...clearScenario.input,
    source: { ...clearScenario.input.source, sessionId: "sess-cap2-l1" },
    candidates: [cappedCand],
  };

  // Slots 2 & 3: warm grey-zone sessions that escalate to L3 with the same capped account.
  const l3Scenario = present(
    R0_LABELLED_SCENARIOS.find((s) => s.id === "wb-08-warm-50m-cheap-grey-warm-l3"),
  );
  const l3SlotInputA = {
    ...l3Scenario.input,
    source: { ...l3Scenario.input.source, sessionId: "sess-cap2-l3-a" },
    candidates: [cappedCand],
  };
  const l3SlotInputB = {
    ...l3Scenario.input,
    source: { ...l3Scenario.input.source, sessionId: "sess-cap2-l3-b" },
    candidates: [cappedCand],
  };

  const decisions = evaluateSwitchStrategyBatch([l1SlotInput, l3SlotInputA, l3SlotInputB]);
  assertEquals(present(decisions[0]).outcome.action, "switch");
  assertEquals(present(decisions[1]).outcome.action, "escalate_l3");
  assertEquals(present(decisions[2]).outcome.action, "escalate_l3");

  const l1Accepted = extractAcceptedL1Assignments(
    [l1SlotInput, l3SlotInputA, l3SlotInputB],
    decisions,
  );
  assertEquals(l1Accepted.length, 1);

  const arbiterSlots: ArbiterSlotInput[] = [
    {
      sessionId: l3SlotInputA.source.sessionId,
      outageId: present(decisions[1]).outageId,
      sourceCauseEpoch: `reset:${l3SlotInputA.source.resetAtMs}`,
      sourceResetAtMs: l3SlotInputA.source.resetAtMs,
      rustDifficultyFloor: l3SlotInputA.rustDifficultyFloor,
      effectiveDifficulty: present(decisions[1]).effectiveDifficulty,
      urgency: l3SlotInputA.source.urgency,
      waitZone: present(decisions[1]).waitZone,
      contextBucket: "large_warm",
      switchesSoFar: 0,
      admissibleCandidates: present(decisions[1]).rankedAdmissible,
    },
    {
      sessionId: l3SlotInputB.source.sessionId,
      outageId: present(decisions[2]).outageId,
      sourceCauseEpoch: `reset:${l3SlotInputB.source.resetAtMs}`,
      sourceResetAtMs: l3SlotInputB.source.resetAtMs,
      rustDifficultyFloor: l3SlotInputB.rustDifficultyFloor,
      effectiveDifficulty: present(decisions[2]).effectiveDifficulty,
      urgency: l3SlotInputB.source.urgency,
      waitZone: present(decisions[2]).waitZone,
      contextBucket: "large_warm",
      switchesSoFar: 0,
      admissibleCandidates: present(decisions[2]).rankedAdmissible,
    },
  ];
  const built = buildTopArbiterRequest(arbiterSlots, NOW);

  // 2nd total switch in the tick (1 L1 + 1 L3 = 2 <= limit 2) MUST be ACCEPTED.
  const secondAccepted = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [
            { slot_token: "slot_01", action: "switch", candidate_token: "cand_01" },
            { slot_token: "slot_02", action: "wait", candidate_token: null },
          ],
          reason_code: "second_within_cap",
          confidence: 0.9,
        }),
      ),
    },
    built.tokenMap,
    {
      nowMs: NOW,
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      nextUtcBudgetDayMs: NEXT_DAY,
      priorAcceptedAssignments: l1Accepted,
      recheckSlotPolicy: () => ({ ok: true }),
    },
  );
  assertEquals(
    secondAccepted.ok,
    true,
    "2nd switch under cap 2 must be accepted, not double-counted",
  );
  if (secondAccepted.ok) {
    assertEquals(secondAccepted.acceptedAssignments.length, 2);
  }

  // 3rd total switch in the tick (1 L1 + 2 L3 = 3 > limit 2) MUST be REFUSED.
  const thirdRefused = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [
            { slot_token: "slot_01", action: "switch", candidate_token: "cand_01" },
            { slot_token: "slot_02", action: "switch", candidate_token: "cand_01" },
          ],
          reason_code: "third_over_cap",
          confidence: 0.9,
        }),
      ),
    },
    built.tokenMap,
    {
      nowMs: NOW,
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      nextUtcBudgetDayMs: NEXT_DAY,
      priorAcceptedAssignments: l1Accepted,
      recheckSlotPolicy: () => ({ ok: true }),
    },
  );
  assertEquals(thirdRefused.ok, false);
  if (!thirdRefused.ok) {
    assertEquals(thirdRefused.failureCode, "account_shared_limit_exceeded");
  }
});
