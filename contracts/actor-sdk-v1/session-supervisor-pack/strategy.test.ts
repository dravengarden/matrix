import { present } from "../fixtures.ts";
import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { R0_LABELLED_SCENARIOS, SCENARIO_NOW } from "./replay-scenarios.ts";
import {
  aggregateCandidateScarcity,
  canonicalOutageId,
  computeBoundedL3RetryWakeMs,
  DEFAULT_THRESHOLDS,
  decideFromTable,
  enforceDifficultyFloor,
  evaluateSwitchStrategy,
  evaluateSwitchStrategyBatch,
  normalizeQuotaGroup,
  reconcileOutageId,
  type CandidateInput,
  type CandidatePoolClass,
  type DifficultyLevel,
  type RankedCandidate,
  type TieState,
  type WaitZone,
} from "./strategy.ts";

const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;

test("exhaustive decision table returns exactly one valid outcome for every input combination", () => {
  const waitZones: readonly WaitZone[] = ["wait_short", "grey_warm", "grey_cold", "switch_long"];
  const poolClasses: readonly CandidatePoolClass[] = [
    "none_admissible",
    "cheap_exact_or_surplus",
    "scarce_exact",
    "scarce_overprovisioned",
  ];
  const tieStates: readonly TieState[] = ["clear_winner", "close_tie"];
  const difficulties: readonly DifficultyLevel[] = ["easy", "routine", "hard"];
  const resetChoices: readonly (number | null)[] = [2 * HOUR, 3 * DAY, null];
  const weakerChoices: readonly (readonly string[])[] = [[], ["weak-t1"]];

  let tested = 0;
  for (const waitZone of waitZones) {
    for (const poolClass of poolClasses) {
      for (const tieState of tieStates) {
        for (const difficulty of difficulties) {
          for (const resetInMs of resetChoices) {
            for (const weakerCandidateIds of weakerChoices) {
              const tiers: readonly ("T1" | "T2" | "T3")[] =
                poolClass === "none_admissible"
                  ? ["T1"]
                  : poolClass === "scarce_overprovisioned" && difficulty === "easy"
                    ? ["T2", "T3"]
                    : poolClass === "scarce_overprovisioned"
                      ? ["T3"]
                      : difficulty === "easy"
                        ? ["T1"]
                        : difficulty === "routine"
                          ? ["T2"]
                          : ["T3"];
              for (const topTier of tiers) {
                const topCandidate: RankedCandidate | null =
                  poolClass === "none_admissible"
                    ? null
                    : {
                        agentId: `agent-${topTier.toLowerCase()}`,
                        agentRevision: 1,
                        providerId: "codex",
                        custodyFamily: "openai",
                        accountId: "acct-1",
                        tier: topTier,
                        scarcity:
                          poolClass === "cheap_exact_or_surplus" ? "on_pace" : "scarce_weekly",
                        minRemainingPct: 50,
                        earliestResetInMs: 4 * DAY,
                      };
                const outcome = decideFromTable({
                  waitZone,
                  poolClass,
                  tieState,
                  difficulty,
                  topCandidate,
                  admissibleCandidateIds: topCandidate !== null ? [topCandidate.agentId] : [],
                  weakerCandidateIds,
                  resetAtMs: resetInMs === null ? null : SCENARIO_NOW + resetInMs,
                  resetInMs,
                  thresholds: DEFAULT_THRESHOLDS,
                });
                tested += 1;

                // Every cell produces a valid closed action with non-empty reasonCode.
                assert(
                  outcome.action === "wait" ||
                    outcome.action === "switch" ||
                    outcome.action === "escalate_l3" ||
                    outcome.action === "pause_ask",
                );
                assert(outcome.reasonCode.length > 0);

                // Invariant: wait_short ALWAYS waits.
                if (waitZone === "wait_short") {
                  assertEquals(outcome.action, "wait");
                }
                // Invariant: grey_warm NEVER switches without L3, and waits on scarce pools.
                if (waitZone === "grey_warm") {
                  assert(outcome.action === "wait" || outcome.action === "escalate_l3");
                  if (poolClass !== "cheap_exact_or_surplus") {
                    assertEquals(outcome.action, "wait");
                  }
                }
                // Invariant: hard + none_admissible NEVER switches or escalates below floor.
                if (poolClass === "none_admissible") {
                  assert(outcome.action === "wait" || outcome.action === "pause_ask");
                  if (waitZone === "switch_long" && weakerCandidateIds.length > 0) {
                    assertEquals(outcome.reasonCode, "downgrade_blocked");
                  }
                }
                // Invariant: easy + scarce_overprovisioned T3 NEVER auto-switches or escalates.
                if (
                  difficulty === "easy" &&
                  poolClass === "scarce_overprovisioned" &&
                  topTier === "T3"
                ) {
                  assert(outcome.action === "wait" || outcome.action === "pause_ask");
                }
              }
            }
          }
        }
      }
    }
  }
  assert(tested >= 576, `expected exhaustive matrix >= 576 cells, ran ${tested}`);
});

test("Finding #2 property: weekly scarcity always vetoes short-window expiring_surplus", () => {
  const shortRemValues = [40, 50, 75, 95];
  const shortResetMins = [15, 60, 110];
  const weeklyRemValues = [20, 25, 35, 39];
  const weeklyResetDays = [3, 5, 6];

  for (const sRem of shortRemValues) {
    for (const sMin of shortResetMins) {
      for (const wRem of weeklyRemValues) {
        for (const wDay of weeklyResetDays) {
          const candidate: CandidateInput = {
            agentId: "t3-cand",
            agentRevision: 1,
            providerId: "codex",
            custodyFamily: "openai",
            accountId: "acct-1",
            tier: "T3",
            billing: "subscription",
            ownerListed: true,
            switchAgentsGranted: true,
            agentInitiatedAllowed: true,
            accountState: "ok",
            targetGroupHeld: false,
            weakAutoPaused: false,
            sameMachinePlacement: true,
            toolsAndModalityFit: true,
            contextWindowFits: true,
            riskAvoidBlocked: false,
            windows: [
              {
                id: "5h",
                windowMinutes: 300,
                remainingPct: sRem,
                resetsAtMs: SCENARIO_NOW + sMin * MIN,
                observedAtMs: SCENARIO_NOW - MIN,
                stale: false,
              },
              {
                id: "7d",
                windowMinutes: 10_080,
                remainingPct: wRem,
                resetsAtMs: SCENARIO_NOW + wDay * DAY,
                observedAtMs: SCENARIO_NOW - MIN,
                stale: false,
              },
            ],
          };
          const agg = aggregateCandidateScarcity(candidate, SCENARIO_NOW, "easy");
          assertEquals(agg.scarcity, "scarce_weekly");
        }
      }
    }
  }
});

test("Finding #1 & #6 & #8: rust floor is immutable, outageId collapses usage/acct evidence, and L3 wake is bounded", () => {
  // Finding #1: immutable minimum across all layers.
  assertEquals(enforceDifficultyFloor("hard", "easy"), "hard");
  assertEquals(enforceDifficultyFloor("hard", "routine"), "hard");
  assertEquals(enforceDifficultyFloor("routine", "easy"), "routine");
  assertEquals(enforceDifficultyFloor("easy", "hard"), "hard");
  assertEquals(enforceDifficultyFloor("routine", undefined), "routine");

  // Finding #6: usage five_hour vs acct primary (even straddling a 5m bucket
  // boundary or missing reset on one side) collapse to ONE durable outageId.
  const firstReset = SCENARIO_NOW + 60 * MIN;
  const fromUsage = canonicalOutageId("owner-1", "anthropic", "acct-c1", "five_hour", firstReset);
  const reconciledFromControl = reconcileOutageId(
    [
      {
        outageId: fromUsage,
        ownerId: "owner-1",
        custodyFamily: "anthropic",
        accountId: "acct-c1",
        normalizedQuotaGroup: normalizeQuotaGroup("five_hour"),
        resetAtMs: firstReset,
      },
    ],
    {
      ownerId: "owner-1",
      custodyFamily: "anthropic",
      accountId: "acct-c1",
      quotaGroup: "primary",
      resetAtMs: SCENARIO_NOW + 61 * MIN,
    },
  );
  assertEquals(reconciledFromControl, fromUsage);
  const reconciledUnknownReset = reconcileOutageId(
    [
      {
        outageId: fromUsage,
        ownerId: "owner-1",
        custodyFamily: "anthropic",
        accountId: "acct-c1",
        normalizedQuotaGroup: normalizeQuotaGroup("five_hour"),
        resetAtMs: firstReset,
      },
    ],
    {
      ownerId: "owner-1",
      custodyFamily: "anthropic",
      accountId: "acct-c1",
      quotaGroup: "5h",
      resetAtMs: null,
    },
  );
  assertEquals(reconciledUnknownReset, fromUsage);

  // Finding #8: bounded L3 retry wake = min(sourceReset, nextBudgetDay, now + 60m).
  const nextDay = SCENARIO_NOW + 8 * HOUR;
  assertEquals(computeBoundedL3RetryWakeMs(SCENARIO_NOW, null, nextDay), SCENARIO_NOW + 60 * MIN);
  assertEquals(
    computeBoundedL3RetryWakeMs(SCENARIO_NOW, SCENARIO_NOW + 20 * MIN, nextDay),
    SCENARIO_NOW + 20 * MIN,
  );
  assertEquals(
    computeBoundedL3RetryWakeMs(SCENARIO_NOW, SCENARIO_NOW + 3 * DAY, SCENARIO_NOW + 12 * MIN),
    SCENARIO_NOW + 12 * MIN,
  );
});

test("all pre-labelled R0 scenarios match their spec-derived expected outcomes", () => {
  assert(
    R0_LABELLED_SCENARIOS.length >= 50,
    `need >= 50 labelled scenarios, found ${R0_LABELLED_SCENARIOS.length}`,
  );
  for (const scenario of R0_LABELLED_SCENARIOS) {
    const decision = evaluateSwitchStrategy(scenario.input, DEFAULT_THRESHOLDS);
    assertEquals(
      decision.outcome.action,
      scenario.expectedAction,
      `scenario ${scenario.id} (${scenario.description}) expected ${scenario.expectedAction}, got ${decision.outcome.action} (${decision.outcome.reasonCode})`,
    );
    if (scenario.expectedReasonCode !== undefined) {
      assertEquals(
        decision.outcome.reasonCode,
        scenario.expectedReasonCode,
        `scenario ${scenario.id} expected reason ${scenario.expectedReasonCode}, got ${decision.outcome.reasonCode}`,
      );
    }
    if (scenario.expectedCandidateId !== undefined && decision.outcome.action === "switch") {
      assertEquals(
        decision.outcome.candidateId,
        scenario.expectedCandidateId,
        `scenario ${scenario.id} expected candidate ${scenario.expectedCandidateId}`,
      );
    }
    if (scenario.expectedAdmissibleIds !== undefined) {
      const actualIds =
        decision.outcome.action === "escalate_l3" ||
        decision.outcome.action === "switch" ||
        decision.outcome.action === "wait"
          ? [...decision.outcome.admissibleCandidateIds]
          : [];
      assertEquals(
        actualIds,
        [...scenario.expectedAdmissibleIds],
        `scenario ${scenario.id} expected admissibleCandidateIds ${scenario.expectedAdmissibleIds.join(",")}`,
      );
    }
    if (scenario.forbiddenAdmissibleIds !== undefined) {
      const actualIds = new Set(decision.rankedAdmissible.map((c) => c.agentId));
      for (const forbidden of scenario.forbiddenAdmissibleIds) {
        assert(
          !actualIds.has(forbidden),
          `scenario ${scenario.id} must not admit forbidden candidate ${forbidden}`,
        );
      }
    }
  }
});

test("Fix 2a L1: multi-slot same-tick deterministic evaluation admits at most 1 Claude switch per observation and respects 1-slot headroom", () => {
  const claudeScenario = present(
    R0_LABELLED_SCENARIOS.find((s) => s.id === "hb-08-claude-25pct-5h-admitted"),
  );
  const slot1 = {
    ...claudeScenario.input,
    source: { ...claudeScenario.input.source, sessionId: "sess-tick-1" },
  };
  const slot2 = {
    ...claudeScenario.input,
    source: { ...claudeScenario.input.source, sessionId: "sess-tick-2" },
  };
  const decisions = evaluateSwitchStrategyBatch([slot1, slot2]);
  assertEquals(decisions.length, 2);
  assertEquals(present(decisions[0]).outcome.action, "switch");
  assertEquals(present(decisions[1]).outcome.action, "pause_ask");
  assertEquals(
    present(decisions[1]).rejectedReasons["claude-ovh-t2"],
    "claude_one_per_observation_cap",
  );

  // Also verify non-Claude 1-slot headroom cap across 2 sessions in the same tick.
  const codexScenario = present(
    R0_LABELLED_SCENARIOS.find((s) => s.id === "hb-02-routine-20pct-admitted"),
  );
  const tightCand = { ...present(codexScenario.input.candidates[0]), maxAssignmentsPerTick: 1 };
  const c1 = {
    ...codexScenario.input,
    source: { ...codexScenario.input.source, sessionId: "sess-tight-1" },
    candidates: [tightCand],
  };
  const c2 = {
    ...codexScenario.input,
    source: { ...codexScenario.input.source, sessionId: "sess-tight-2" },
    candidates: [tightCand],
  };
  const tightDecisions = evaluateSwitchStrategyBatch([c1, c2]);
  assertEquals(present(tightDecisions[0]).outcome.action, "switch");
  assertEquals(present(tightDecisions[1]).outcome.action, "pause_ask");
  assertEquals(present(tightDecisions[1]).rejectedReasons["c-20"], "account_shared_limit_exceeded");

  // With limit 2, 1st & 2nd L1 switches succeed and 3rd is rejected; after 1 L1 switch,
  // an L3 escalation still carries the unreduced total tick cap (2), not a pre-decremented 1.
  const cap2Cand = { ...present(codexScenario.input.candidates[0]), maxAssignmentsPerTick: 2 };
  const cap2Slots = [1, 2, 3].map((i) => ({
    ...codexScenario.input,
    source: { ...codexScenario.input.source, sessionId: `sess-cap2-${i}` },
    candidates: [cap2Cand],
  }));
  const cap2Decisions = evaluateSwitchStrategyBatch(cap2Slots);
  assertEquals(present(cap2Decisions[0]).outcome.action, "switch");
  assertEquals(present(cap2Decisions[1]).outcome.action, "switch");
  assertEquals(present(cap2Decisions[2]).outcome.action, "pause_ask");
  assertEquals(present(cap2Decisions[2]).rejectedReasons["c-20"], "account_shared_limit_exceeded");
});

test("Finding 9: easy work excludes scarce T3 from admissibleCandidateIds even when scarce T2 escalates to L3", () => {
  const baseEasy = present(
    R0_LABELLED_SCENARIOS.find((s) => s.id === "sv-05-easy-scarce-t2-3d-l3"),
  ).input;
  const scarceT2 = present(baseEasy.candidates[0]);
  const scarceT3: CandidateInput = {
    ...scarceT2,
    agentId: "codex-t3-scarce",
    tier: "T3",
  };
  const paidApiT3: CandidateInput = {
    ...scarceT2,
    agentId: "openai-api-t3",
    custodyFamily: "openai-api",
    accountId: "acct-oai-api",
    tier: "T3",
    billing: "api",
    apiBudgetRemainingUsd: 5.0,
    estimatedSwitchCostUsd: 0.25,
    windows: [],
  };

  const decision = evaluateSwitchStrategy({
    ...baseEasy,
    candidates: [scarceT2, scarceT3, paidApiT3],
  });
  assertEquals(decision.outcome.action, "escalate_l3");
  if (decision.outcome.action === "escalate_l3") {
    assertEquals(decision.outcome.admissibleCandidateIds, ["codex-t2-scarce"]);
  }
  assertEquals(
    decision.rankedAdmissible.map((c) => c.agentId),
    ["codex-t2-scarce"],
  );
  assertEquals(decision.rejectedReasons["codex-t3-scarce"], "scarce_strong_blocked_for_easy");
  assertEquals(decision.rejectedReasons["openai-api-t3"], "scarce_strong_blocked_for_easy");
});

test("Finding 10: Claude refuses missing 7d/5h windows and undefined optional safety flags fail closed", () => {
  const claudeBase = present(
    R0_LABELLED_SCENARIOS.find((s) => s.id === "hb-08-claude-25pct-5h-admitted"),
  ).input;
  const fullClaude = present(claudeBase.candidates[0]);
  const only5h = {
    ...fullClaude,
    agentId: "claude-no-7d",
    windows: [present(fullClaude.windows[0])],
  };
  const only7d = {
    ...fullClaude,
    agentId: "claude-no-5h",
    windows: [present(fullClaude.windows[1])],
  };
  const bothNa = {
    ...fullClaude,
    agentId: "claude-both-na",
    windows: fullClaude.windows.map((w) => ({ ...w, notApplicable: true })),
  };
  const undefObs = {
    ...fullClaude,
    agentId: "claude-undef-obs",
    claudeObservationSlotAvailable: undefined,
  };
  const undefFlag = {
    ...fullClaude,
    agentId: "claude-undef-flag",
    claudeSwitchFlagEnabled: undefined,
  };
  const undefOvh = {
    ...fullClaude,
    agentId: "claude-undef-ovh",
    claudeOvhReady: undefined,
  };

  for (const bad of [only5h, only7d, bothNa, undefObs, undefFlag, undefOvh]) {
    const decision = evaluateSwitchStrategy({ ...claudeBase, candidates: [bad] });
    assertEquals(
      decision.outcome.action,
      "pause_ask",
      `expected ${bad.agentId} to fail closed, got ${decision.outcome.action}`,
    );
    assertEquals(decision.rankedAdmissible.length, 0);
  }

  const agBase = present(
    R0_LABELLED_SCENARIOS.find((s) => s.id === "cl-07-claude-dormant-outbound-to-admitted-ag"),
  ).input;
  const undefAg = {
    ...present(agBase.candidates[0]),
    agentId: "ag-undef-admitted",
    antigravityAdmittedNamedOnly: undefined,
  };
  const agDecision = evaluateSwitchStrategy({ ...agBase, candidates: [undefAg] });
  assertEquals(agDecision.outcome.action, "pause_ask");
  assertEquals(
    agDecision.rejectedReasons["ag-undef-admitted"],
    "antigravity_not_admitted_named_only",
  );
});

test("Finding 11: switch-back compares A's own resetA < observedAt <= now and rejects unknown resetA or future timestamps", () => {
  const returnBase = present(
    R0_LABELLED_SCENARIOS.find(
      (s) => s.id === "lh-08-return-to-same-account-after-cooldown-allowed",
    ),
  ).input;
  const agReturn = present(returnBase.candidates[0]);

  // 1. Valid switch-back: Account A's reset was 10m ago, fresh observation 2m ago (<= now),
  // while current Account B resets in 3 days.
  const valid = evaluateSwitchStrategy({
    ...returnBase,
    candidates: [
      {
        ...agReturn,
        lastKnownResetAtMs: SCENARIO_NOW - 10 * MIN,
        postResetObservedAtMs: SCENARIO_NOW - 2 * MIN,
      },
    ],
  });
  assertEquals(valid.outcome.action, "switch");

  // 2. Unknown resetA (null or undefined) -> refused.
  const unknownReset = evaluateSwitchStrategy({
    ...returnBase,
    candidates: [
      {
        ...agReturn,
        lastKnownResetAtMs: null,
        postResetObservedAtMs: SCENARIO_NOW - 2 * MIN,
      },
    ],
  });
  assertEquals(unknownReset.outcome.action, "pause_ask");
  assertEquals(unknownReset.rejectedReasons["ag-t2"], "missing_prior_reset_timestamp");

  // 3. Observation at or before resetA -> refused.
  const stalePreReset = evaluateSwitchStrategy({
    ...returnBase,
    candidates: [
      {
        ...agReturn,
        lastKnownResetAtMs: SCENARIO_NOW - 10 * MIN,
        postResetObservedAtMs: SCENARIO_NOW - 10 * MIN,
      },
    ],
  });
  assertEquals(stalePreReset.outcome.action, "pause_ask");
  assertEquals(stalePreReset.rejectedReasons["ag-t2"], "missing_fresh_post_reset_observation");

  // 4. Future postResetObservedAtMs (> nowMs) -> refused.
  const futurePostReset = evaluateSwitchStrategy({
    ...returnBase,
    candidates: [
      {
        ...agReturn,
        lastKnownResetAtMs: SCENARIO_NOW - 10 * MIN,
        postResetObservedAtMs: SCENARIO_NOW + MIN,
      },
    ],
  });
  assertEquals(futurePostReset.outcome.action, "pause_ask");
  assertEquals(futurePostReset.rejectedReasons["ag-t2"], "future_observation_rejected");

  // 5. Any candidate window observed in the future (> nowMs) -> refused.
  const futureWindow = evaluateSwitchStrategy({
    ...returnBase,
    hysteresis: { ...returnBase.hysteresis, lastSwitchFromAgentId: null, lastSwitchAtMs: null },
    candidates: [
      {
        ...agReturn,
        windows: agReturn.windows.map((w) => ({ ...w, observedAtMs: SCENARIO_NOW + MIN })),
      },
    ],
  });
  assertEquals(futureWindow.outcome.action, "pause_ask");
  assertEquals(futureWindow.rejectedReasons["ag-t2"], "headroom_or_freshness_blocked");
});

test("Finding 12: closed custody_family allowlist rejects unknown vendor families", () => {
  const baseInput = present(R0_LABELLED_SCENARIOS.find((s) => s.id === "wb-11-ag-3d-switch")).input;
  const badCand = {
    ...present(baseInput.candidates[0]),
    agentId: "weird-vendor",
  };
  Object.defineProperty(badCand, "custodyFamily", { value: "unlisted_free_string" });
  const candRes = evaluateSwitchStrategy({ ...baseInput, candidates: [badCand] });
  assertEquals(candRes.outcome.action, "pause_ask");
  assertEquals(candRes.rejectedReasons["weird-vendor"], "unknown_custody_family");

  const source = { ...baseInput.source };
  Object.defineProperty(source, "custodyFamily", { value: "unlisted_source_family" });
  const srcRes = evaluateSwitchStrategy({ ...baseInput, source });
  assertEquals(srcRes.outcome.action, "pause_ask");
  assertEquals(srcRes.outcome.reasonCode, "unknown_custody_family");
});
