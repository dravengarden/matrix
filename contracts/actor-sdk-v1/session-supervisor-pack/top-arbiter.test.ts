import { present } from "../fixtures.ts";
import { test } from "bun:test";
import { assert, assertEquals, assertThrows } from "../../../tools/test-assert.ts";
import { R0_LABELLED_SCENARIOS } from "./replay-scenarios.ts";
import {
  evaluateSwitchStrategyBatch,
  extractAcceptedL1Assignments,
  type RankedCandidate,
} from "./strategy.ts";
import {
  buildTopArbiterRequest,
  buildTopArbiterRequests,
  MAX_ARBITER_REQUEST_BYTES,
  MAX_SLOTS_PER_ARBITER_REQUEST,
  validateTopArbiterResponse,
  type ArbiterSlotInput,
} from "./top-arbiter.ts";

const NOW = 1_798_000_000_000;
const MIN = 60_000;
const HOUR = 60 * MIN;
const NEXT_DAY = NOW + 8 * HOUR;

const CAND_CODEX_T2: RankedCandidate = {
  agentId: "agent-secret-codex-prod",
  agentRevision: 4,
  providerId: "codex",
  custodyFamily: "openai",
  accountId: "acct-real-openai-email@example.com",
  tier: "T2",
  scarcity: "scarce_weekly",
  minRemainingPct: 35,
  earliestResetInMs: 4 * 24 * HOUR,
};

const CAND_CLAUDE_T3: RankedCandidate = {
  agentId: "agent-secret-claude-ovh",
  agentRevision: 7,
  providerId: "claude-code",
  custodyFamily: "anthropic",
  accountId: "acct-real-claude-ovh-99",
  tier: "T3",
  scarcity: "on_pace",
  minRemainingPct: 68,
  earliestResetInMs: 3 * HOUR,
};

function twoSlotInputs(): ArbiterSlotInput[] {
  return [
    {
      sessionId: "sess-real-alpha-123",
      outageId: "outage:owner:antigravity:acct-ag-1:gemini:r1",
      sourceCauseEpoch: "until:1798100000000",
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      rustDifficultyFloor: "routine",
      effectiveDifficulty: "routine",
      urgency: "interactive",
      waitZone: "grey_cold",
      contextBucket: "small",
      switchesSoFar: 0,
      admissibleCandidates: [CAND_CODEX_T2],
    },
    {
      sessionId: "sess-real-beta-456",
      outageId: "outage:owner:antigravity:acct-ag-1:gemini:r1",
      sourceCauseEpoch: "until:1798100000000",
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      rustDifficultyFloor: "hard",
      effectiveDifficulty: "hard",
      urgency: "interactive",
      waitZone: "switch_long",
      contextBucket: "large_cold",
      switchesSoFar: 1,
      admissibleCandidates: [CAND_CLAUDE_T3],
    },
  ];
}

function wrapOpenAi(content: string): string {
  return JSON.stringify({
    choices: [{ finish_reason: "stop", message: { role: "assistant", content } }],
  });
}

test("facts-only arbiter request strips real session/account/agent IDs and enforces per-slot allowed sets", () => {
  const built = buildTopArbiterRequest(twoSlotInputs(), NOW);
  const wire = JSON.stringify(built.chatRequest);

  // Zero real identifiers leak onto the wire.
  assert(!wire.includes("sess-real-alpha-123"));
  assert(!wire.includes("sess-real-beta-456"));
  assert(!wire.includes("agent-secret-codex-prod"));
  assert(!wire.includes("agent-secret-claude-ovh"));
  assert(!wire.includes("acct-real-openai-email"));
  assert(!wire.includes("acct-real-claude-ovh-99"));

  assertEquals(built.chatRequest.model, "deepseek-flash");
  assertEquals(built.chatRequest.thinking.type, "disabled");
  assertEquals(built.chatRequest.response_format.type, "json_object");
  assertEquals(built.payload.slots.length, 2);
  assertEquals(present(built.payload.slots[0]).allowed_candidate_tokens, ["cand_01"]);
  assertEquals(present(built.payload.slots[1]).allowed_candidate_tokens, ["cand_02"]);
  assert(built.maxEstimatedCostUsd < 0.002);
});

test("strict response validation rejects wrong slot, duplicate slot, unknown candidate, bad JSON and failure responses", () => {
  const built = buildTopArbiterRequest(twoSlotInputs(), NOW);
  const ctx = {
    nowMs: NOW,
    sourceResetAtMs: NOW + 3 * 24 * HOUR,
    nextUtcBudgetDayMs: NEXT_DAY,
    priorAcceptedAssignments: [],
    recheckSlotPolicy: () => ({ ok: true }),
  };

  // 1. Valid response with omitted second slot -> slot_01 switches, omitted slot_02 waits.
  const validWithOmitted = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [
            {
              slot_token: "slot_01",
              action: "switch",
              candidate_token: "cand_01",
              reason_code: "long_outage_switch",
            },
          ],
          reason_code: "partial_plan",
          confidence: 0.88,
          short_rationale: "Switch routine slot, wait on hard slot.",
        }),
      ),
    },
    built.tokenMap,
    ctx,
  );
  assertEquals(validWithOmitted.ok, true);
  if (validWithOmitted.ok) {
    assertEquals(validWithOmitted.assignments.length, 2);
    assertEquals(present(validWithOmitted.assignments[0]).sessionId, "sess-real-alpha-123");
    assertEquals(present(validWithOmitted.assignments[0]).action, "switch");
    assertEquals(present(validWithOmitted.assignments[0]).agentId, "agent-secret-codex-prod");
    assertEquals(present(validWithOmitted.assignments[0]).agentRevision, 4);
    assertEquals(present(validWithOmitted.assignments[1]).sessionId, "sess-real-beta-456");
    assertEquals(present(validWithOmitted.assignments[1]).action, "wait");
    assertEquals(present(validWithOmitted.assignments[1]).reasonCode, "omitted_slot_wait");
  }

  // 2. Wrong slot token rejected.
  const wrongSlot = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [{ slot_token: "slot_99", action: "wait", candidate_token: null }],
          reason_code: "bad",
          confidence: 0.9,
        }),
      ),
    },
    built.tokenMap,
    ctx,
  );
  assertEquals(wrongSlot.ok, false);
  if (!wrongSlot.ok) assertEquals(wrongSlot.failureCode, "unknown_slot_token");

  // 3. Duplicate slot token rejected.
  const duplicateSlot = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [
            { slot_token: "slot_01", action: "switch", candidate_token: "cand_01" },
            { slot_token: "slot_01", action: "wait", candidate_token: null },
          ],
          reason_code: "dup",
          confidence: 0.8,
        }),
      ),
    },
    built.tokenMap,
    ctx,
  );
  assertEquals(duplicateSlot.ok, false);
  if (!duplicateSlot.ok) assertEquals(duplicateSlot.failureCode, "duplicate_slot_token");

  // 4. Unknown candidate token rejected.
  const unknownCand = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [{ slot_token: "slot_01", action: "switch", candidate_token: "cand_99" }],
          reason_code: "hallucinated",
          confidence: 0.8,
        }),
      ),
    },
    built.tokenMap,
    ctx,
  );
  assertEquals(unknownCand.ok, false);
  if (!unknownCand.ok) assertEquals(unknownCand.failureCode, "candidate_not_allowed_for_slot");

  // 5. Cross-slot candidate leak rejected (cand_01 is valid for slot_01, NOT for hard slot_02!).
  const crossSlot = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [{ slot_token: "slot_02", action: "switch", candidate_token: "cand_01" }],
          reason_code: "cross_slot_leak",
          confidence: 0.9,
        }),
      ),
    },
    built.tokenMap,
    ctx,
  );
  assertEquals(crossSlot.ok, false);
  if (!crossSlot.ok) assertEquals(crossSlot.failureCode, "candidate_not_allowed_for_slot");

  // 6. Empty / whitespace JSON (DeepSeek json_object documented failure mode) & malformed JSON rejected.
  for (const [body, expectedCode] of [
    [wrapOpenAi("   \n\t  "), "empty_message_content"],
    [wrapOpenAi("{not-json"), "malformed_decision_json"],
    ["", "empty_response_body"],
    ["{bad-outer", "malformed_outer_json"],
  ] as const) {
    const res = validateTopArbiterResponse(
      { kind: "http_ok", status: 200, rawBody: body },
      built.tokenMap,
      ctx,
    );
    assertEquals(res.ok, false);
    if (!res.ok) {
      assertEquals(res.failureCode, expectedCode);
      assertEquals(res.fallbackAction, "pause_wait_notify");
      assertEquals(res.boundedWakeAtMs, NOW + 60 * MIN);
      assertEquals(res.manualResumeAllowed, true);
    }
  }

  // 7. Transport faults: timeout, HTTP 402 (no prepaid balance), 401, 429, 503, budget exhausted.
  for (const [transport, expectedCode] of [
    [{ kind: "timeout" } as const, "arbiter_timeout"],
    [{ kind: "http_error", status: 402 } as const, "arbiter_insufficient_balance"],
    [{ kind: "http_error", status: 401 } as const, "arbiter_auth_rejected"],
    [{ kind: "http_error", status: 429 } as const, "arbiter_rate_limited"],
    [{ kind: "http_error", status: 503 } as const, "arbiter_http_503"],
    [{ kind: "budget_exhausted" } as const, "arbiter_budget_exhausted"],
  ] as const) {
    const res = validateTopArbiterResponse(transport, built.tokenMap, ctx);
    assertEquals(res.ok, false);
    if (!res.ok) {
      assertEquals(res.failureCode, expectedCode);
      assertEquals(res.fallbackAction, "pause_wait_notify");
      assertEquals(res.boundedWakeAtMs, NOW + 60 * MIN);
      assertEquals(res.manualResumeAllowed, true);
    }
  }

  // 8. Policy recheck catches source-hold recovery during L3 round-trip (Finding #3 & #4).
  const sourceRecovered = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [{ slot_token: "slot_01", action: "switch", candidate_token: "cand_01" }],
          reason_code: "switch",
          confidence: 0.9,
        }),
      ),
    },
    built.tokenMap,
    {
      ...ctx,
      recheckSlotPolicy: () => ({ ok: false, rejectCode: "source_hold_cleared" }),
    },
  );
  assertEquals(sourceRecovered.ok, false);
  if (!sourceRecovered.ok) assertEquals(sourceRecovered.failureCode, "source_hold_cleared");
});

test("Fix 2a: validator rejects assigning two slots to the same Claude observation or 1-slot account and passes acceptedSoFar to recheck", () => {
  const claudeShared: RankedCandidate = {
    ...CAND_CLAUDE_T3,
    agentId: "agent-claude-shared",
    accountId: "acct-claude-shared",
  };
  const codexTight: RankedCandidate = {
    ...CAND_CODEX_T2,
    agentId: "agent-codex-tight",
    accountId: "acct-codex-tight",
    tier: "T3",
    maxConcurrentAssignments: 1,
  };
  const slots: ArbiterSlotInput[] = [
    {
      ...present(twoSlotInputs()[0]),
      sessionId: "sess-a",
      rustDifficultyFloor: "hard",
      effectiveDifficulty: "hard",
      admissibleCandidates: [claudeShared, codexTight],
    },
    {
      ...present(twoSlotInputs()[1]),
      sessionId: "sess-b",
      rustDifficultyFloor: "hard",
      effectiveDifficulty: "hard",
      admissibleCandidates: [claudeShared, codexTight],
    },
  ];
  const built = buildTopArbiterRequest(slots, NOW);
  const seenAcceptedCounts: number[] = [];

  // Two slots assigned to the same Claude account/observation -> MUST fail.
  const doubleClaude = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [
            { slot_token: "slot_01", action: "switch", candidate_token: "cand_01" },
            { slot_token: "slot_02", action: "switch", candidate_token: "cand_01" },
          ],
          reason_code: "double_claude",
          confidence: 0.9,
        }),
      ),
    },
    built.tokenMap,
    {
      nowMs: NOW,
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      nextUtcBudgetDayMs: NEXT_DAY,
      priorAcceptedAssignments: [],
      recheckSlotPolicy: (check) => {
        seenAcceptedCounts.push(check.acceptedSoFar.length);
        return { ok: true };
      },
    },
  );
  assertEquals(doubleClaude.ok, false);
  if (!doubleClaude.ok) {
    assertEquals(doubleClaude.failureCode, "claude_observation_limit_exceeded");
  }

  // Two slots assigned to a non-Claude account whose headroom fits only 1 session -> MUST fail.
  const doubleTight = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [
            { slot_token: "slot_01", action: "switch", candidate_token: "cand_02" },
            { slot_token: "slot_02", action: "switch", candidate_token: "cand_02" },
          ],
          reason_code: "double_tight",
          confidence: 0.9,
        }),
      ),
    },
    built.tokenMap,
    {
      nowMs: NOW,
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      nextUtcBudgetDayMs: NEXT_DAY,
      priorAcceptedAssignments: [],
      recheckSlotPolicy: () => ({ ok: true }),
    },
  );
  assertEquals(doubleTight.ok, false);
  if (!doubleTight.ok) {
    assertEquals(doubleTight.failureCode, "account_shared_limit_exceeded");
  }

  // Distinct accounts succeed and recheck receives acceptedSoFar incrementally (0, then 1).
  seenAcceptedCounts.length = 0;
  const distinctOk = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [
            { slot_token: "slot_01", action: "switch", candidate_token: "cand_01" },
            { slot_token: "slot_02", action: "switch", candidate_token: "cand_02" },
          ],
          reason_code: "spread_accounts",
          confidence: 0.9,
        }),
      ),
    },
    built.tokenMap,
    {
      nowMs: NOW,
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      nextUtcBudgetDayMs: NEXT_DAY,
      priorAcceptedAssignments: [],
      recheckSlotPolicy: (check) => {
        seenAcceptedCounts.push(check.acceptedSoFar.length);
        return { ok: true };
      },
    },
  );
  assertEquals(distinctOk.ok, true);
  assertEquals(seenAcceptedCounts, [0, 1]);
});

test("Fix 2b: omitting recheckSlotPolicy fails closed at runtime as well as compile time", () => {
  const built = buildTopArbiterRequest(twoSlotInputs(), NOW);
  const policy: Parameters<typeof validateTopArbiterResponse>[2] = {
    nowMs: NOW,
    sourceResetAtMs: NOW + 3 * 24 * HOUR,
    nextUtcBudgetDayMs: NEXT_DAY,
    priorAcceptedAssignments: [],
    recheckSlotPolicy: () => ({ok:true}),
  };
  // Simulate an older JavaScript caller missing a mandatory option.
  Reflect.deleteProperty(policy, "recheckSlotPolicy");
  const res = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [{ slot_token: "slot_01", action: "switch", candidate_token: "cand_01" }],
          reason_code: "ok_switch",
          confidence: 0.9,
        }),
      ),
    },
    built.tokenMap,
    policy,
  );
  assertEquals(res.ok, false);
  if (!res.ok) assertEquals(res.failureCode, "missing_policy_recheck");
});

test("Fix 2c & 2d: max_tokens scales with slot count and >6 slots or >4 KiB payloads split without dropping slots", () => {
  // 12 slots -> split into 2 requests of <= 6 slots, scaled max_tokens > 256, zero dropped slots.
  const twelveSlots: ArbiterSlotInput[] = Array.from({ length: 12 }, (_, i) => ({
    ...present(twoSlotInputs()[0]),
    sessionId: `sess-batch-${i + 1}`,
    admissibleCandidates: [CAND_CODEX_T2, CAND_CLAUDE_T3],
  }));
  const batches = buildTopArbiterRequests(twelveSlots, NOW);
  assertEquals(batches.length, 2);
  assertEquals(present(batches[0]).payload.slots.length, MAX_SLOTS_PER_ARBITER_REQUEST);
  assertEquals(present(batches[1]).payload.slots.length, MAX_SLOTS_PER_ARBITER_REQUEST);
  assert(
    present(batches[0]).chatRequest.max_tokens >= 350,
    `6-slot max_tokens must scale above 256, got ${present(batches[0]).chatRequest.max_tokens}`,
  );
  const coveredSessions = batches.flatMap((b) =>
    b.tokenMap.orderedSlotTokens.map((t) => present(b.tokenMap.slotsByToken.get(t)).sessionId),
  );
  assertEquals(
    coveredSessions,
    twelveSlots.map((s) => s.sessionId),
  );

  // Heavy candidate lists exceeding 4 KiB across 6 slots -> splits strictly under 4096 bytes per chunk.
  const validFamilies = [
    "openai",
    "anthropic",
    "antigravity",
    "deepseek",
    "openai-api",
    "google-api",
    "xai",
  ] as const;
  const manyCands: RankedCandidate[] = Array.from({ length: 18 }, (_, i) => ({
    ...CAND_CODEX_T2,
    agentId: `agent-cand-${i + 1}`,
    accountId: `acct-cand-${i + 1}`,
    custodyFamily: present(validFamilies[i % validFamilies.length]),
  }));
  const wideSlots: ArbiterSlotInput[] = Array.from({ length: 6 }, (_, i) => ({
    ...present(twoSlotInputs()[0]),
    sessionId: `sess-wide-${i + 1}`,
    admissibleCandidates: manyCands,
  }));
  const splitBySize = buildTopArbiterRequests(wideSlots, NOW);
  assert(splitBySize.length >= 2, "wide >4 KiB batch must split across multiple requests");
  for (const chunk of splitBySize) {
    assert(chunk.payloadBytes <= MAX_ARBITER_REQUEST_BYTES);
    assert(chunk.payload.slots.length <= MAX_SLOTS_PER_ARBITER_REQUEST);
  }
  const wideCovered = splitBySize.flatMap((b) =>
    b.tokenMap.orderedSlotTokens.map((t) => present(b.tokenMap.slotsByToken.get(t)).sessionId),
  );
  assertEquals(
    wideCovered,
    wideSlots.map((s) => s.sessionId),
  );
});

test("Fix 2e: reason_code is bounded in length and restricted to [a-z0-9_]", () => {
  const built = buildTopArbiterRequest(twoSlotInputs(), NOW);
  const badCodes = [
    "UPPER_CASE",
    "has spaces",
    "has-hyphen",
    "semi;colon",
    "line\nbreak",
    "<b>xss</b>",
    "a".repeat(65),
  ];
  for (const bad of badCodes) {
    const topBad = validateTopArbiterResponse(
      {
        kind: "http_ok",
        status: 200,
        rawBody: wrapOpenAi(
          JSON.stringify({
            assignments: [{ slot_token: "slot_01", action: "wait", candidate_token: null }],
            reason_code: bad,
            confidence: 0.9,
          }),
        ),
      },
      built.tokenMap,
      {
        nowMs: NOW,
        sourceResetAtMs: NOW + 3 * 24 * HOUR,
        nextUtcBudgetDayMs: NEXT_DAY,
        priorAcceptedAssignments: [],
        recheckSlotPolicy: () => ({ ok: true }),
      },
    );
    assertEquals(topBad.ok, false, `top reason_code "${bad}" must be rejected`);
    if (!topBad.ok) assertEquals(topBad.failureCode, "invalid_reason_code");

    const itemBad = validateTopArbiterResponse(
      {
        kind: "http_ok",
        status: 200,
        rawBody: wrapOpenAi(
          JSON.stringify({
            assignments: [
              {
                slot_token: "slot_01",
                action: "wait",
                candidate_token: null,
                reason_code: bad,
              },
            ],
            reason_code: "valid_top_code",
            confidence: 0.9,
          }),
        ),
      },
      built.tokenMap,
      {
        nowMs: NOW,
        sourceResetAtMs: NOW + 3 * 24 * HOUR,
        nextUtcBudgetDayMs: NEXT_DAY,
        priorAcceptedAssignments: [],
        recheckSlotPolicy: () => ({ ok: true }),
      },
    );
    assertEquals(itemBad.ok, false, `assignment reason_code "${bad}" must be rejected`);
    if (!itemBad.ok) assertEquals(itemBad.failureCode, "invalid_assignment_reason_code");
  }
});

test("Finding 9: builder strips scarce T3 from easy slot allowed set and validator rejects easy -> scarce T3 or below-floor picks", () => {
  const scarceT3: RankedCandidate = {
    ...CAND_CLAUDE_T3,
    agentId: "agent-claude-t3-scarce",
    scarcity: "scarce_weekly",
  };
  const paidT3: RankedCandidate = {
    ...CAND_CLAUDE_T3,
    agentId: "agent-openai-api-t3",
    providerId: "matrix-pi-openai",
    custodyFamily: "openai-api",
    accountId: "acct-oai-api-1",
    scarcity: "paid_api",
  };
  const easySlot: ArbiterSlotInput = {
    ...present(twoSlotInputs()[0]),
    sessionId: "sess-easy-f9",
    rustDifficultyFloor: "easy",
    effectiveDifficulty: "easy",
    admissibleCandidates: [CAND_CODEX_T2, scarceT3, paidT3],
  };

  // Builder must strip scarce/paid T3 from allowed_candidate_tokens for easy work.
  const built = buildTopArbiterRequest([easySlot], NOW);
  assertEquals(present(built.payload.slots[0]).allowed_candidate_tokens, ["cand_01"]);
  assertEquals(built.payload.candidates.length, 1);

  // Validator defense-in-depth: even with a crafted tokenMap admitting scarce T3 on an easy slot,
  // validateTopArbiterResponse MUST refuse it!
  const craftedMap = {
    orderedSlotTokens: ["slot_01"],
    slotsByToken: new Map([
      [
        "slot_01",
        {
          slotToken: "slot_01",
          sessionId: "sess-easy-f9",
          outageId: easySlot.outageId,
          sourceCauseEpoch: easySlot.sourceCauseEpoch,
          sourceResetAtMs: easySlot.sourceResetAtMs,
          rustDifficultyFloor: "easy" as const,
          effectiveDifficulty: "easy" as const,
          allowedCandidateTokens: new Set(["cand_t3_scarce"]),
        },
      ],
    ]),
    candidatesByToken: new Map([
      [
        "cand_t3_scarce",
        {
          candidateToken: "cand_t3_scarce",
          agentId: scarceT3.agentId,
          agentRevision: scarceT3.agentRevision,
          custodyFamily: scarceT3.custodyFamily,
          accountId: scarceT3.accountId,
          observationKey: null,
          maxAssignmentsInReply: 1,
          tier: "T3" as const,
          scarcity: "scarce_weekly" as const,
        },
      ],
    ]),
  };
  const refusedEasyT3 = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [
            { slot_token: "slot_01", action: "switch", candidate_token: "cand_t3_scarce" },
          ],
          reason_code: "try_scarce_t3",
          confidence: 0.9,
        }),
      ),
    },
    craftedMap,
    {
      nowMs: NOW,
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      nextUtcBudgetDayMs: NEXT_DAY,
      priorAcceptedAssignments: [],
      recheckSlotPolicy: () => ({ ok: true }),
    },
  );
  assertEquals(refusedEasyT3.ok, false);
  if (!refusedEasyT3.ok) assertEquals(refusedEasyT3.failureCode, "scarce_strong_blocked_for_easy");

  // Also verify validator refuses below-floor candidate (T2 for hard slot) on a crafted tokenMap.
  const craftedHardMap = {
    orderedSlotTokens: ["slot_01"],
    slotsByToken: new Map([
      [
        "slot_01",
        {
          slotToken: "slot_01",
          sessionId: "sess-hard-f9",
          outageId: easySlot.outageId,
          sourceCauseEpoch: easySlot.sourceCauseEpoch,
          sourceResetAtMs: easySlot.sourceResetAtMs,
          rustDifficultyFloor: "hard" as const,
          effectiveDifficulty: "hard" as const,
          allowedCandidateTokens: new Set(["cand_t2"]),
        },
      ],
    ]),
    candidatesByToken: new Map([
      [
        "cand_t2",
        {
          candidateToken: "cand_t2",
          agentId: CAND_CODEX_T2.agentId,
          agentRevision: CAND_CODEX_T2.agentRevision,
          custodyFamily: CAND_CODEX_T2.custodyFamily,
          accountId: CAND_CODEX_T2.accountId,
          observationKey: null,
          maxAssignmentsInReply: 1,
          tier: "T2" as const,
          scarcity: "on_pace" as const,
        },
      ],
    ]),
  };
  const refusedBelowFloor = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [{ slot_token: "slot_01", action: "switch", candidate_token: "cand_t2" }],
          reason_code: "try_below_floor",
          confidence: 0.9,
        }),
      ),
    },
    craftedHardMap,
    {
      nowMs: NOW,
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      nextUtcBudgetDayMs: NEXT_DAY,
      priorAcceptedAssignments: [],
      recheckSlotPolicy: () => ({ ok: true }),
    },
  );
  assertEquals(refusedBelowFloor.ok, false);
  if (!refusedBelowFloor.ok) assertEquals(refusedBelowFloor.failureCode, "below_difficulty_floor");
});

test("Finding 12: buildTopArbiterRequest refuses non-allowlisted custody_family before serializing", () => {
  for (const badFamily of ["free_text_vendor", "anthropic_custom", "secret-acct@foo", ""]) {
    const candidate = { ...CAND_CODEX_T2 };
    Object.defineProperty(candidate, "custodyFamily", {value: badFamily});
    const badSlot: ArbiterSlotInput = {
      ...present(twoSlotInputs()[0]),
      admissibleCandidates: [candidate],
    };
    assertThrows(() => buildTopArbiterRequest([badSlot], NOW));
  }
});

test("Cross-batch & L1+L3 gap: missing priorAcceptedAssignments fails closed", () => {
  const built = buildTopArbiterRequest(twoSlotInputs(), NOW);
  const policy: Parameters<typeof validateTopArbiterResponse>[2] = {
    nowMs: NOW,
    sourceResetAtMs: NOW + 3 * 24 * HOUR,
    nextUtcBudgetDayMs: NEXT_DAY,
    priorAcceptedAssignments: [],
    recheckSlotPolicy: () => ({ok:true}),
  };
  // Simulate an older JavaScript caller missing a mandatory option.
  Reflect.deleteProperty(policy, "priorAcceptedAssignments");
  const res = validateTopArbiterResponse(
    {
      kind: "http_ok",
      status: 200,
      rawBody: wrapOpenAi(
        JSON.stringify({
          assignments: [{ slot_token: "slot_01", action: "switch", candidate_token: "cand_01" }],
          reason_code: "ok_switch",
          confidence: 0.9,
        }),
      ),
    },
    built.tokenMap,
    policy,
  );
  assertEquals(res.ok, false);
  if (!res.ok) assertEquals(res.failureCode, "missing_prior_accepted_assignments");
});

test("Cross-batch gap: 8 slots split over 2 requests refuse second reply picking same Claude observation or tight 1-slot non-Claude account", () => {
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
  const claudeL1Scenario = present(R0_LABELLED_SCENARIOS.find(
    (s) => s.id === "hb-08-claude-25pct-5h-admitted",
  ));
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
    agentId: "claude-ovh-t3",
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
  const clearScenario = present(R0_LABELLED_SCENARIOS.find((s) => s.id === "hb-02-routine-20pct-admitted"));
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
  const l3Scenario = present(R0_LABELLED_SCENARIOS.find(
    (s) => s.id === "wb-08-warm-50m-cheap-grey-warm-l3",
  ));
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
