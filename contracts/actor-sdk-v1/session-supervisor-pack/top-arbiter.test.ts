import { present } from "../fixtures.ts";
import { test } from "bun:test";
import { assert, assertEquals, assertThrows } from "../../../tools/test-assert.ts";

import { type RankedCandidate } from "./strategy.ts";
import {
  buildTopArbiterRequest,
  buildTopArbiterRequests,
  MAX_ARBITER_REQUEST_BYTES,
  MAX_SLOTS_PER_ARBITER_REQUEST,
  validateTopArbiterResponse,
  type ArbiterSlotInput,
} from "./top-arbiter.ts";

import {
  NOW,
  MIN,
  HOUR,
  NEXT_DAY,
  CAND_CODEX_T2,
  CAND_CLAUDE_T3,
  twoSlotInputs,
  wrapOpenAi,
} from "./arbiter-fixtures.ts";
test("facts-only arbiter request strips real session/account/agent IDs and enforces per-slot allowed sets", () => {
  const built = buildTopArbiterRequest(twoSlotInputs(), NOW);
  const wire = JSON.stringify(built.chatRequest);

  // Zero real identifiers leak onto the wire.
  assert(!wire.includes("sess-real-alpha-123"));
  assert(!wire.includes("sess-real-beta-456"));
  assert(!wire.includes("agent-secret-codex-prod"));
  assert(!wire.includes("agent-secret-claude-fixture"));
  assert(!wire.includes("acct-real-openai-email"));
  assert(!wire.includes("acct-real-claude-fixture-99"));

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
});
test("transport, malformed replies and recovered source holds fail closed", () => {
  const built = buildTopArbiterRequest(twoSlotInputs(), NOW);
  const ctx = {
    nowMs: NOW,
    sourceResetAtMs: NOW + 3 * 24 * HOUR,
    nextUtcBudgetDayMs: NEXT_DAY,
    priorAcceptedAssignments: [],
    recheckSlotPolicy: () => ({ ok: true }),
  };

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
    recheckSlotPolicy: () => ({ ok: true }),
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
    Object.defineProperty(candidate, "custodyFamily", { value: badFamily });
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
    recheckSlotPolicy: () => ({ ok: true }),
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
