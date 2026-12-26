import {
  MIN,
  DAY,
  SCENARIO_NOW,
  type LabelledScenario,
  cand,
  CODEX_T2_ON_PACE,
  AG_T2_ON_PACE,
  makeInput,
} from "./scenario-inputs.ts";
export const lifecycleScenarios: readonly LabelledScenario[] = [
  {
    id: "lh-01-source-hold-expired-cancels",
    category: "lifecycle_and_hysteresis",
    description: "Finding #3: Source hold expired before advance -> noop(source_hold_cleared)",
    input: makeInput("routine", { resetAtMs: SCENARIO_NOW - 1_000 }, [CODEX_T2_ON_PACE]),
    expectedAction: "noop",
    expectedReasonCode: "source_hold_cleared",
  },
  {
    id: "lh-02-running-turn-not-dormant-noop",
    category: "lifecycle_and_hysteresis",
    description: "Active running turn (not dormant) -> noop(not_dormant)",
    input: makeInput("routine", { dormant: false }, [CODEX_T2_ON_PACE]),
    expectedAction: "noop",
    expectedReasonCode: "not_dormant",
  },
  {
    id: "lh-03-uncertain-effect-hard-stop",
    category: "lifecycle_and_hysteresis",
    description: "C2: Uncertain prompt delivery -> pause_ask(uncertain_effect_hard_stop)",
    input: makeInput("routine", { hasUncertainEffect: true }, [CODEX_T2_ON_PACE]),
    expectedAction: "pause_ask",
    expectedReasonCode: "uncertain_effect_hard_stop",
  },
  {
    id: "lh-04-safety-refusal-never-moves",
    category: "lifecycle_and_hysteresis",
    description: "C8: Refused work on root -> pause_ask(safety_refusal_hard_stop)",
    input: makeInput("routine", { hasRefusedWorkOnRoot: true }, [CODEX_T2_ON_PACE]),
    expectedAction: "pause_ask",
    expectedReasonCode: "safety_refusal_hard_stop",
  },
  {
    id: "lh-05-session-flap-cap-blocks-switch",
    category: "lifecycle_and_hysteresis",
    description: "Session 3/30m flap cap reached -> pause_ask(flap_cap_reached)",
    input: makeInput("routine", {}, [CODEX_T2_ON_PACE], { switchesLast30m: 3 }),
    expectedAction: "pause_ask",
    expectedReasonCode: "flap_cap_reached",
  },
  {
    id: "lh-06-optional-switch-back-blocked-by-min-stay",
    category: "lifecycle_and_hysteresis",
    description: "Optional switch-back at 8m / 1 turn blocked by min_stay -> noop",
    input: makeInput("routine", { triggerKind: "optional_switch_back" }, [CODEX_T2_ON_PACE], {
      stayMs: 8 * MIN,
      stayTurns: 1,
    }),
    expectedAction: "noop",
    expectedReasonCode: "min_stay_active",
  },
  {
    id: "lh-07-pair-cooldown-blocks-return-at-20m",
    category: "lifecycle_and_hysteresis",
    description: "Return to same agent at 20m (< 30m pair_cooldown) rejected -> all_exhausted",
    input: makeInput(
      "routine",
      { providerId: "codex", custodyFamily: "openai", accountId: "acct-codex-1" },
      [
        cand({
          ...AG_T2_ON_PACE,
          accountId: "acct-ag-1",
          postResetObservedAtMs: SCENARIO_NOW - MIN,
        }),
      ],
      {
        lastSwitchFromAgentId: "ag-t2",
        lastSwitchAtMs: SCENARIO_NOW - 20 * MIN,
        visitedAccountsByCustodyFamily: { antigravity: ["acct-ag-1"] },
      },
    ),
    expectedAction: "pause_ask",
    expectedReasonCode: "all_exhausted",
  },
  {
    id: "lh-08-return-to-same-account-after-cooldown-allowed",
    category: "lifecycle_and_hysteresis",
    description:
      "Finding 11: Return to exact same Account A after 35m cooldown with resetA < observedAt <= now -> switch",
    input: makeInput(
      "routine",
      {
        providerId: "codex",
        custodyFamily: "openai",
        accountId: "acct-codex-1",
        resetAtMs: SCENARIO_NOW + 3 * DAY,
      },
      [
        cand({
          ...AG_T2_ON_PACE,
          accountId: "acct-ag-1",
          lastKnownResetAtMs: SCENARIO_NOW - 10 * MIN,
          postResetObservedAtMs: SCENARIO_NOW - 2 * MIN,
        }),
      ],
      {
        lastSwitchFromAgentId: "ag-t2",
        lastSwitchAtMs: SCENARIO_NOW - 35 * MIN,
        visitedAccountsByCustodyFamily: { antigravity: ["acct-ag-1"] },
      },
    ),
    expectedAction: "switch",
    expectedCandidateId: "ag-t2",
  },
  {
    id: "lh-09-return-unknown-prior-reset-refused",
    category: "lifecycle_and_hysteresis",
    description: "Finding 11: Return to Account A with unknown resetA fails closed",
    input: makeInput(
      "routine",
      {
        providerId: "codex",
        custodyFamily: "openai",
        accountId: "acct-codex-1",
        resetAtMs: SCENARIO_NOW + 3 * DAY,
      },
      [
        cand({
          ...AG_T2_ON_PACE,
          accountId: "acct-ag-1",
          lastKnownResetAtMs: null,
          postResetObservedAtMs: SCENARIO_NOW - 2 * MIN,
        }),
      ],
      {
        lastSwitchFromAgentId: "ag-t2",
        lastSwitchAtMs: SCENARIO_NOW - 35 * MIN,
        visitedAccountsByCustodyFamily: { antigravity: ["acct-ag-1"] },
      },
    ),
    expectedAction: "pause_ask",
    expectedReasonCode: "all_exhausted",
  },
  {
    id: "lh-10-return-pre-reset-observation-refused",
    category: "lifecycle_and_hysteresis",
    description: "Finding 11: Return to Account A when observedAt <= resetA fails closed",
    input: makeInput(
      "routine",
      {
        providerId: "codex",
        custodyFamily: "openai",
        accountId: "acct-codex-1",
        resetAtMs: SCENARIO_NOW + 3 * DAY,
      },
      [
        cand({
          ...AG_T2_ON_PACE,
          accountId: "acct-ag-1",
          lastKnownResetAtMs: SCENARIO_NOW - 10 * MIN,
          postResetObservedAtMs: SCENARIO_NOW - 15 * MIN,
        }),
      ],
      {
        lastSwitchFromAgentId: "ag-t2",
        lastSwitchAtMs: SCENARIO_NOW - 35 * MIN,
        visitedAccountsByCustodyFamily: { antigravity: ["acct-ag-1"] },
      },
    ),
    expectedAction: "pause_ask",
    expectedReasonCode: "all_exhausted",
  },
  {
    id: "lh-11-return-future-observation-rejected",
    category: "lifecycle_and_hysteresis",
    description: "Finding 11: Return to Account A with future postResetObservedAtMs > now rejected",
    input: makeInput(
      "routine",
      {
        providerId: "codex",
        custodyFamily: "openai",
        accountId: "acct-codex-1",
        resetAtMs: SCENARIO_NOW + 3 * DAY,
      },
      [
        cand({
          ...AG_T2_ON_PACE,
          accountId: "acct-ag-1",
          lastKnownResetAtMs: SCENARIO_NOW - 10 * MIN,
          postResetObservedAtMs: SCENARIO_NOW + MIN,
        }),
      ],
      {
        lastSwitchFromAgentId: "ag-t2",
        lastSwitchAtMs: SCENARIO_NOW - 35 * MIN,
        visitedAccountsByCustodyFamily: { antigravity: ["acct-ag-1"] },
      },
    ),
    expectedAction: "pause_ask",
    expectedReasonCode: "all_exhausted",
  },
];
