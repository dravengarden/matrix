/**
 * Independently pre-labelled R0 switching scenarios (expected outcome written
 * from `spec.md` BEFORE executing the policy) covering every cell of the
 * exhaustive decision table, every `[ASSUMPTION]` boundary, weekly-scarcity
 * veto, Claude C1-C10, Antigravity req-zvd62w, multi-hop rotation, source
 * recovery, switch-back reset verification, fail-closed flags, and hysteresis.
 */

import type {
  CandidateInput,
  DifficultyLevel,
  HysteresisInput,
  QuotaWindowInput,
  SourceBlockInput,
  StrategyInput,
  StrategyOutcome,
} from "./strategy.ts";

const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;
export const SCENARIO_NOW = 1_798_000_000_000;

export interface LabelledScenario {
  readonly id: string;
  readonly category:
    | "wait_boundary"
    | "headroom_boundary"
    | "scarcity_veto"
    | "tier_and_floor"
    | "ties"
    | "claude_safety"
    | "antigravity_and_rotation"
    | "lifecycle_and_hysteresis";
  readonly description: string;
  readonly input: StrategyInput;
  readonly expectedAction: StrategyOutcome["action"];
  readonly expectedReasonCode?: string;
  readonly expectedCandidateId?: string;
  readonly expectedAdmissibleIds?: readonly string[];
  readonly forbiddenAdmissibleIds?: readonly string[];
  /** True when scenario sits on an [ASSUMPTION] threshold boundary. */
  readonly isBoundary?: boolean;
}

function win(
  id: string,
  windowMinutes: number,
  remainingPct: number | null,
  resetInMs: number | null,
  ageMs = 2 * MIN,
  extra: Partial<QuotaWindowInput> = {},
): QuotaWindowInput {
  return {
    id,
    windowMinutes,
    remainingPct,
    resetsAtMs: resetInMs === null ? null : SCENARIO_NOW + resetInMs,
    observedAtMs: ageMs === null ? null : SCENARIO_NOW - ageMs,
    stale: false,
    ...extra,
  };
}

function baseSource(overrides: Partial<SourceBlockInput> = {}): SourceBlockInput {
  return {
    sessionId: "sess-r0",
    providerId: "antigravity",
    custodyFamily: "antigravity",
    accountId: "acct-ag-1",
    quotaGroup: "gemini",
    holdActive: true,
    resetAtMs: SCENARIO_NOW + 3 * DAY,
    urgency: "interactive",
    contextUsedTokens: 25_000,
    idleMs: 2 * MIN,
    providerCacheTtlMs: 60 * MIN,
    triggerKind: "hard_quota_hold",
    hasRefusedWorkOnRoot: false,
    hasUncertainEffect: false,
    dormant: true,
    boundOwnerPromptVerified: true,
    pinnedOrOff: false,
    ...overrides,
  };
}

function baseHysteresis(overrides: Partial<HysteresisInput> = {}): HysteresisInput {
  return {
    switchesLast30m: 0,
    switchesLast2h: 0,
    rootWorkSwitchesLast10m: 0,
    rootWorkSwitchesCumulative: 0,
    stayMs: 30 * MIN,
    stayTurns: 4,
    lastSwitchFromAgentId: null,
    lastSwitchAtMs: null,
    visitedAccountsByCustodyFamily: {},
    ...overrides,
  };
}

function cand(overrides: Partial<CandidateInput> & { agentId: string }): CandidateInput {
  return {
    agentRevision: 1,
    providerId: "codex",
    custodyFamily: "openai",
    accountId: "acct-codex-1",
    tier: "T2",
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
    antigravityAdmittedNamedOnly: true,
    claudeSwitchFlagEnabled: true,
    claudeOvhReady: true,
    claudeObservationSlotAvailable: true,
    windows: [win("5h", 300, 72, 3 * HOUR), win("7d", 10_080, 68, 4 * DAY)],
    ...overrides,
  };
}

const CODEX_T2_ON_PACE = cand({ agentId: "codex-t2", tier: "T2" });
const CODEX_T1_ON_PACE = cand({ agentId: "codex-t1", tier: "T1" });
const CODEX_T3_ON_PACE = cand({ agentId: "codex-t3", tier: "T3" });
const CODEX_T2_SCARCE = cand({
  agentId: "codex-t2-scarce",
  tier: "T2",
  windows: [win("5h", 300, 65, 3 * HOUR), win("7d", 10_080, 32, 5 * DAY)],
});
const CODEX_T3_SCARCE = cand({
  agentId: "codex-t3-scarce",
  tier: "T3",
  windows: [win("5h", 300, 65, 3 * HOUR), win("7d", 10_080, 34, 5 * DAY)],
});
const CODEX_T3_SURPLUS = cand({
  agentId: "codex-t3-surplus",
  tier: "T3",
  windows: [win("5h", 300, 55, 60 * MIN), win("7d", 10_080, 48, 8 * HOUR)],
});
const AG_T2_ON_PACE = cand({
  agentId: "ag-t2",
  providerId: "antigravity",
  custodyFamily: "antigravity",
  accountId: "acct-ag-admitted",
  tier: "T2",
  antigravityAdmittedNamedOnly: true,
});
const CLAUDE_T2_ON_PACE = cand({
  agentId: "claude-ovh-t2",
  providerId: "claude-code",
  custodyFamily: "anthropic",
  accountId: "acct-claude-1",
  tier: "T2",
  windows: [win("5h", 300, 70, 3 * HOUR), win("7d", 10_080, 65, 4 * DAY)],
});
const CLAUDE_T3_ON_PACE = cand({
  agentId: "claude-ovh-t3",
  providerId: "claude-code",
  custodyFamily: "anthropic",
  accountId: "acct-claude-1",
  tier: "T3",
  windows: [win("5h", 300, 65, 3 * HOUR), win("7d", 10_080, 60, 4 * DAY)],
});
const DEEPSEEK_API_T1 = cand({
  agentId: "deepseek-api-t1",
  providerId: "deepseek-harness",
  custodyFamily: "deepseek",
  accountId: "acct-ds-api",
  tier: "T1",
  billing: "api",
  apiBudgetRemainingUsd: 2.0,
  estimatedSwitchCostUsd: 0.05,
  windows: [],
});
const OPENAI_API_T2 = cand({
  agentId: "openai-api-t2",
  providerId: "matrix-pi-openai",
  custodyFamily: "openai-api",
  accountId: "acct-oai-api",
  tier: "T2",
  billing: "api",
  apiBudgetRemainingUsd: 5.0,
  estimatedSwitchCostUsd: 0.2,
  windows: [],
});

function makeInput(
  difficulty: DifficultyLevel,
  sourceOverrides: Partial<SourceBlockInput>,
  candidates: readonly CandidateInput[],
  hysteresisOverrides: Partial<HysteresisInput> = {},
  requestedDifficulty?: DifficultyLevel,
): StrategyInput {
  return {
    nowMs: SCENARIO_NOW,
    ownerId: "owner-r0",
    rustDifficultyFloor: difficulty,
    requestedDifficulty,
    source: baseSource(sourceOverrides),
    hysteresis: baseHysteresis(hysteresisOverrides),
    candidates,
  };
}

function waitBoundaryScenarios(): LabelledScenario[] {
  return [
    {
      id: "wb-01-cold-14m-wait",
      category: "wait_boundary",
      description: "Cold interactive reset in 14m (below 15m cutoff) -> wait",
      input: makeInput("routine", { resetAtMs: SCENARIO_NOW + 14 * MIN }, [CODEX_T2_ON_PACE]),
      expectedAction: "wait",
      expectedReasonCode: "wait_short_reset",
      isBoundary: true,
    },
    {
      id: "wb-02-cold-15m-wait",
      category: "wait_boundary",
      description: "Cold interactive reset at exact 15m cutoff -> wait",
      input: makeInput("routine", { resetAtMs: SCENARIO_NOW + 15 * MIN }, [CODEX_T2_ON_PACE]),
      expectedAction: "wait",
      expectedReasonCode: "wait_short_reset",
      isBoundary: true,
    },
    {
      id: "wb-03-cold-16m-cheap-switch",
      category: "wait_boundary",
      description: "Cold interactive reset in 16m with clear cheap T2 -> switch",
      input: makeInput("routine", { resetAtMs: SCENARIO_NOW + 16 * MIN }, [CODEX_T2_ON_PACE]),
      expectedAction: "switch",
      expectedCandidateId: "codex-t2",
      isBoundary: true,
    },
    {
      id: "wb-04-ag-40m-warm-140k-wait",
      category: "wait_boundary",
      description: "Antigravity reset in 40m with 140k warm context (idle 5m) -> wait",
      input: makeInput(
        "routine",
        { resetAtMs: SCENARIO_NOW + 40 * MIN, contextUsedTokens: 140_000, idleMs: 5 * MIN },
        [CODEX_T2_ON_PACE],
      ),
      expectedAction: "wait",
      expectedReasonCode: "wait_short_reset",
      isBoundary: true,
    },
    {
      id: "wb-05-ag-40m-cold-25k-switch",
      category: "wait_boundary",
      description: "Antigravity reset in 40m with 25k small context & cheap Codex -> switch",
      input: makeInput("routine", { resetAtMs: SCENARIO_NOW + 40 * MIN }, [CODEX_T2_ON_PACE]),
      expectedAction: "switch",
      expectedCandidateId: "codex-t2",
    },
    {
      id: "wb-06-ag-40m-cold-scarce-l3",
      category: "wait_boundary",
      description: "Antigravity reset in 40m cold with only scarce T2 -> escalate L3",
      input: makeInput("routine", { resetAtMs: SCENARIO_NOW + 40 * MIN }, [CODEX_T2_SCARCE]),
      expectedAction: "escalate_l3",
      expectedReasonCode: "grey_cold_scarce_exact",
    },
    {
      id: "wb-07-warm-45m-wait",
      category: "wait_boundary",
      description: "Warm 100k context reset at exact 45m cutoff (idle 5m) -> wait",
      input: makeInput(
        "routine",
        { resetAtMs: SCENARIO_NOW + 45 * MIN, contextUsedTokens: 100_000, idleMs: 5 * MIN },
        [CODEX_T2_ON_PACE],
      ),
      expectedAction: "wait",
      expectedReasonCode: "wait_short_reset",
      isBoundary: true,
    },
    {
      id: "wb-08-warm-50m-cheap-grey-warm-l3",
      category: "wait_boundary",
      description:
        "Warm 100k context reset in 50m (idle 5m, warm grey zone) + cheap T2 -> escalate L3",
      input: makeInput(
        "routine",
        { resetAtMs: SCENARIO_NOW + 50 * MIN, contextUsedTokens: 100_000, idleMs: 5 * MIN },
        [CODEX_T2_ON_PACE],
      ),
      expectedAction: "escalate_l3",
      expectedReasonCode: "grey_warm_cheap_tradeoff",
      isBoundary: true,
    },
    {
      id: "wb-09-warm-50m-scarce-wait",
      category: "wait_boundary",
      description: "Warm 100k context reset in 50m (warm grey zone) + scarce T2 -> wait",
      input: makeInput(
        "routine",
        { resetAtMs: SCENARIO_NOW + 50 * MIN, contextUsedTokens: 100_000, idleMs: 5 * MIN },
        [CODEX_T2_SCARCE],
      ),
      expectedAction: "wait",
      expectedReasonCode: "grey_warm_preserve_cache",
      isBoundary: true,
    },
    {
      id: "wb-10-warm-ttl-exceeded-65m-switch",
      category: "wait_boundary",
      description: "Large 100k context reset in 65m exceeds 60m Antigravity TTL -> switch",
      input: makeInput(
        "routine",
        { resetAtMs: SCENARIO_NOW + 65 * MIN, contextUsedTokens: 100_000, idleMs: 5 * MIN },
        [CODEX_T2_ON_PACE],
      ),
      expectedAction: "switch",
      expectedCandidateId: "codex-t2",
      isBoundary: true,
    },
    {
      id: "wb-11-ag-3d-switch",
      category: "wait_boundary",
      description: "Antigravity exhausted with 3-day reset -> immediate switch off Antigravity",
      input: makeInput("routine", { resetAtMs: SCENARIO_NOW + 3 * DAY }, [CODEX_T2_ON_PACE]),
      expectedAction: "switch",
      expectedCandidateId: "codex-t2",
    },
    {
      id: "wb-12-bg-60m-wait",
      category: "wait_boundary",
      description: "Background task reset at exact 60m cutoff -> wait",
      input: makeInput("routine", { urgency: "background", resetAtMs: SCENARIO_NOW + 60 * MIN }, [
        CODEX_T2_ON_PACE,
      ]),
      expectedAction: "wait",
      expectedReasonCode: "wait_short_reset",
      isBoundary: true,
    },
    {
      id: "wb-13-bg-61m-switch",
      category: "wait_boundary",
      description: "Background task reset in 61m -> switch",
      input: makeInput("routine", { urgency: "background", resetAtMs: SCENARIO_NOW + 61 * MIN }, [
        CODEX_T2_ON_PACE,
      ]),
      expectedAction: "switch",
      expectedCandidateId: "codex-t2",
      isBoundary: true,
    },
    {
      id: "wb-14-codex-warm-90m-l3",
      category: "wait_boundary",
      description:
        "Codex warm 150k context (240m TTL) reset in 90m -> warm grey zone -> escalate L3",
      input: makeInput(
        "routine",
        {
          providerId: "codex",
          custodyFamily: "openai",
          accountId: "acct-codex-src",
          providerCacheTtlMs: 240 * MIN,
          contextUsedTokens: 150_000,
          idleMs: 10 * MIN,
          resetAtMs: SCENARIO_NOW + 90 * MIN,
        },
        [AG_T2_ON_PACE],
      ),
      expectedAction: "escalate_l3",
      expectedReasonCode: "grey_warm_cheap_tradeoff",
      isBoundary: true,
    },
    {
      id: "wb-15-unknown-reset-switch",
      category: "wait_boundary",
      description: "Unknown source reset time -> switch_long -> switch to cheap candidate",
      input: makeInput("routine", { resetAtMs: null }, [CODEX_T2_ON_PACE]),
      expectedAction: "switch",
      expectedCandidateId: "codex-t2",
    },
  ];
}

function headroomAndScarcityScenarios(): LabelledScenario[] {
  return [
    {
      id: "hb-01-routine-19pct-blocked",
      category: "headroom_boundary",
      description: "Routine target at 19% remaining (below 20% floor) -> all_exhausted",
      input: makeInput("routine", {}, [
        cand({ agentId: "c-19", tier: "T2", windows: [win("5h", 300, 19, 3 * HOUR)] }),
      ]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
      isBoundary: true,
    },
    {
      id: "hb-02-routine-20pct-admitted",
      category: "headroom_boundary",
      description: "Routine target at exact 20% remaining -> admitted switch",
      input: makeInput("routine", {}, [
        cand({ agentId: "c-20", tier: "T2", windows: [win("5h", 300, 20, 3 * HOUR)] }),
      ]),
      expectedAction: "switch",
      expectedCandidateId: "c-20",
      isBoundary: true,
    },
    {
      id: "hb-03-hard-29pct-blocked",
      category: "headroom_boundary",
      description: "Hard target at 29% remaining (below 30% assumption floor) -> all_exhausted",
      input: makeInput("hard", {}, [
        cand({ agentId: "c-29", tier: "T3", windows: [win("5h", 300, 29, 3 * HOUR)] }),
      ]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
      isBoundary: true,
    },
    {
      id: "hb-04-hard-30pct-admitted",
      category: "headroom_boundary",
      description: "Hard target at exact 30% remaining -> admitted switch",
      input: makeInput("hard", {}, [
        cand({ agentId: "c-30", tier: "T3", windows: [win("5h", 300, 30, 3 * HOUR)] }),
      ]),
      expectedAction: "switch",
      expectedCandidateId: "c-30",
      isBoundary: true,
    },
    {
      id: "hb-05-non-claude-stale-16m-blocked",
      category: "headroom_boundary",
      description: "Non-Claude snapshot 16m old (> 15m limit) fails closed",
      input: makeInput("routine", {}, [
        cand({ agentId: "c-stale", tier: "T2", windows: [win("5h", 300, 80, 3 * HOUR, 16 * MIN)] }),
      ]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
      isBoundary: true,
    },
    {
      id: "hb-06-claude-stale-11m-blocked",
      category: "headroom_boundary",
      description: "Claude snapshot 11m old (> 10m C5 limit) fails closed",
      input: makeInput("routine", {}, [
        cand({
          ...CLAUDE_T2_ON_PACE,
          windows: [
            win("5h", 300, 80, 3 * HOUR, 11 * MIN),
            win("7d", 10_080, 80, 4 * DAY, 11 * MIN),
          ],
        }),
      ]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
      isBoundary: true,
    },
    {
      id: "hb-07-claude-24pct-5h-blocked",
      category: "headroom_boundary",
      description: "Claude 5h at 24% remaining (76% used > 75% C5 threshold) -> skipped",
      input: makeInput("routine", {}, [
        cand({
          ...CLAUDE_T2_ON_PACE,
          windows: [win("5h", 300, 24, 3 * HOUR), win("7d", 10_080, 60, 4 * DAY)],
        }),
      ]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
      isBoundary: true,
    },
    {
      id: "hb-08-claude-25pct-5h-admitted",
      category: "headroom_boundary",
      description: "Claude 5h at exact 25% remaining (75% used) & 7d 20% -> admitted",
      input: makeInput("routine", {}, [
        cand({
          ...CLAUDE_T2_ON_PACE,
          windows: [win("5h", 300, 25, 3 * HOUR), win("7d", 10_080, 20, 12 * HOUR)],
        }),
      ]),
      expectedAction: "switch",
      expectedCandidateId: "claude-ovh-t2",
      isBoundary: true,
    },
    {
      id: "hb-09-future-window-observation-rejected",
      category: "headroom_boundary",
      description: "Finding 11: window observedAtMs in the future (> now) fails closed",
      input: makeInput("routine", {}, [
        cand({
          agentId: "c-future-win",
          tier: "T2",
          windows: [win("5h", 300, 80, 3 * HOUR, -MIN)],
        }),
      ]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "sv-01-weekly-vetoes-5h-surplus-on-easy",
      category: "scarcity_veto",
      description:
        "Finding #2: T3 with 5h 50% (1h) + 7d 25% (5d) vetoed to scarce_weekly -> blocked for easy",
      input: makeInput("easy", { resetAtMs: SCENARIO_NOW + 3 * DAY }, [
        cand({
          agentId: "t3-mixed",
          tier: "T3",
          windows: [win("5h", 300, 50, 60 * MIN), win("7d", 10_080, 25, 5 * DAY)],
        }),
      ]),
      expectedAction: "pause_ask",
      expectedReasonCode: "scarce_strong_blocked",
    },
    {
      id: "sv-02-true-expiring-surplus-t3-on-easy",
      category: "scarcity_veto",
      description: "T3 where BOTH 5h and 7d are expiring_surplus -> allowed for easy",
      input: makeInput("easy", { resetAtMs: SCENARIO_NOW + 3 * DAY }, [CODEX_T3_SURPLUS]),
      expectedAction: "switch",
      expectedCandidateId: "codex-t3-surplus",
    },
    {
      id: "sv-03-easy-scarce-t3-short-3h-wait",
      category: "scarcity_veto",
      description: "Easy task + only scarce T3 + reset in 3h (<= 4h) -> wait",
      input: makeInput("easy", { resetAtMs: SCENARIO_NOW + 3 * HOUR }, [CODEX_T3_SCARCE]),
      expectedAction: "wait",
      expectedReasonCode: "overprovisioned_wait_under_cutoff",
      isBoundary: true,
    },
    {
      id: "sv-04-easy-scarce-t3-3d-blocked",
      category: "scarcity_veto",
      description: "Easy task + only scarce T3 + 3d reset -> pause_ask(scarce_strong_blocked)",
      input: makeInput("easy", { resetAtMs: SCENARIO_NOW + 3 * DAY }, [CODEX_T3_SCARCE]),
      expectedAction: "pause_ask",
      expectedReasonCode: "scarce_strong_blocked",
    },
    {
      id: "sv-05-easy-scarce-t2-3d-l3",
      category: "scarcity_veto",
      description: "Finding #7: Easy task + 3d reset + only scarce T2 -> escalate_l3",
      input: makeInput("easy", { resetAtMs: SCENARIO_NOW + 3 * DAY }, [CODEX_T2_SCARCE]),
      expectedAction: "escalate_l3",
      expectedReasonCode: "switch_long_overprovisioned_tradeoff",
    },
    {
      id: "sv-06-easy-scarce-t2-3h-wait",
      category: "scarcity_veto",
      description: "Easy task + 3h reset + only scarce T2 -> wait",
      input: makeInput("easy", { resetAtMs: SCENARIO_NOW + 3 * HOUR }, [CODEX_T2_SCARCE]),
      expectedAction: "wait",
      expectedReasonCode: "overprovisioned_wait_under_cutoff",
    },
    {
      id: "sv-07-routine-scarce-t3-3d-l3",
      category: "scarcity_veto",
      description: "Routine task + 3d reset + only scarce T3 -> escalate_l3",
      input: makeInput("routine", { resetAtMs: SCENARIO_NOW + 3 * DAY }, [CODEX_T3_SCARCE]),
      expectedAction: "escalate_l3",
      expectedReasonCode: "switch_long_overprovisioned_tradeoff",
    },
    {
      id: "sv-08-routine-prefers-surplus-over-on-pace",
      category: "scarcity_veto",
      description: "Routine prefers expiring_surplus T2 over on_pace T2",
      input: makeInput("routine", {}, [
        CODEX_T2_ON_PACE,
        cand({
          agentId: "claude-t2-surplus",
          providerId: "claude-code",
          custodyFamily: "anthropic",
          accountId: "acct-claude-1",
          tier: "T2",
          windows: [win("5h", 300, 60, 60 * MIN), win("7d", 10_080, 50, 8 * HOUR)],
        }),
      ]),
      expectedAction: "switch",
      expectedCandidateId: "claude-t2-surplus",
    },
    {
      id: "sv-09-grey-cold-scarce-overprovisioned-wait",
      category: "scarcity_veto",
      description: "Grey cold (40m) with only scarce T3 for routine -> wait (avoid overprovision)",
      input: makeInput("routine", { resetAtMs: SCENARIO_NOW + 40 * MIN }, [CODEX_T3_SCARCE]),
      expectedAction: "wait",
      expectedReasonCode: "grey_cold_avoid_overprovision",
    },
    {
      id: "sv-10-paid-api-exact-tier-used-when-no-sub",
      category: "scarcity_veto",
      description: "Easy task with 3d reset and only owner-listed DeepSeek API T1 -> switch",
      input: makeInput("easy", { resetAtMs: SCENARIO_NOW + 3 * DAY }, [DEEPSEEK_API_T1]),
      expectedAction: "switch",
      expectedCandidateId: "deepseek-api-t1",
    },
    {
      id: "sv-11-easy-scarce-t2-and-t3-excludes-t3-from-l3",
      category: "scarcity_veto",
      description:
        "Finding 9: Easy task + 3d reset with scarce T2 & scarce T3 escalates L3 with ONLY T2 allowed",
      input: makeInput("easy", { resetAtMs: SCENARIO_NOW + 3 * DAY }, [
        CODEX_T2_SCARCE,
        CODEX_T3_SCARCE,
      ]),
      expectedAction: "escalate_l3",
      expectedReasonCode: "switch_long_overprovisioned_tradeoff",
      expectedAdmissibleIds: ["codex-t2-scarce"],
      forbiddenAdmissibleIds: ["codex-t3-scarce"],
    },
  ];
}

function tierTieAndSafetyScenarios(): LabelledScenario[] {
  return [
    {
      id: "tf-01-hard-only-weak-t1-t2-blocked",
      category: "tier_and_floor",
      description:
        "Hard task with only T1 & T2 left -> never degrade -> pause_ask(downgrade_blocked)",
      input: makeInput("hard", {}, [CODEX_T1_ON_PACE, CODEX_T2_ON_PACE]),
      expectedAction: "pause_ask",
      expectedReasonCode: "downgrade_blocked",
    },
    {
      id: "tf-02-l2-lower-below-rust-floor-clamped",
      category: "tier_and_floor",
      description: "Finding #1: requested routine below hard rust_floor stays clamped at hard",
      input: makeInput("hard", {}, [CODEX_T2_ON_PACE], {}, "routine"),
      expectedAction: "pause_ask",
      expectedReasonCode: "downgrade_blocked",
    },
    {
      id: "tf-03-l2-raise-above-rust-floor-honored",
      category: "tier_and_floor",
      description: "Discretionary raise easy -> routine requires T2 and skips T1",
      input: makeInput("easy", {}, [CODEX_T1_ON_PACE, CODEX_T2_ON_PACE], {}, "routine"),
      expectedAction: "switch",
      expectedCandidateId: "codex-t2",
    },
    {
      id: "tf-04-gated-t4-never-selected",
      category: "tier_and_floor",
      description: "Gated T4 (fable-max / astra-xhigh) excluded at L0 -> all_exhausted",
      input: makeInput("hard", {}, [cand({ agentId: "fable-max", tier: "T4" })]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "tf-05-unmapped-tier-fails-closed",
      category: "tier_and_floor",
      description: "Unmapped custom model excluded at L0 -> all_exhausted",
      input: makeInput("routine", {}, [cand({ agentId: "custom-x", tier: "unmapped" })]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "tf-06-missing-image-modality-excluded",
      category: "tier_and_floor",
      description: "Candidate lacking required tools/modality excluded -> all_exhausted",
      input: makeInput("routine", {}, [cand({ agentId: "no-img", toolsAndModalityFit: false })]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "tf-07-risk-avoid-blocks-openai-ui",
      category: "tier_and_floor",
      description: "risk.toml avoid (ui_design avoids openai) excludes Codex and picks Claude",
      input: makeInput("routine", {}, [
        cand({ ...CODEX_T2_ON_PACE, riskAvoidBlocked: true }),
        CLAUDE_T2_ON_PACE,
      ]),
      expectedAction: "switch",
      expectedCandidateId: "claude-ovh-t2",
    },
    {
      id: "tf-08-api-budget-exhausted-excluded",
      category: "tier_and_floor",
      description: "Paid API with remaining budget < switch cost excluded -> all_exhausted",
      input: makeInput("easy", {}, [
        cand({ ...DEEPSEEK_API_T1, apiBudgetRemainingUsd: 0.001, estimatedSwitchCostUsd: 0.05 }),
      ]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "ti-01-grey-cold-close-tie-8pct-l3",
      category: "ties",
      description: "Grey cold (40m) two distinct T2 vendors within 8% remaining -> close_tie -> L3",
      input: makeInput("routine", { resetAtMs: SCENARIO_NOW + 40 * MIN }, [
        CODEX_T2_ON_PACE,
        cand({
          ...CLAUDE_T2_ON_PACE,
          windows: [win("5h", 300, 66, 3 * HOUR), win("7d", 10_080, 64, 4 * DAY)],
        }),
      ]),
      expectedAction: "escalate_l3",
      expectedReasonCode: "grey_cold_close_tie",
      isBoundary: true,
    },
    {
      id: "ti-02-grey-cold-clear-gap-15pct-switch",
      category: "ties",
      description: "Grey cold (40m) two T2 vendors with 15% remaining gap (> 10%) -> clear switch",
      input: makeInput("routine", { resetAtMs: SCENARIO_NOW + 40 * MIN }, [
        cand({
          ...CODEX_T2_ON_PACE,
          windows: [win("5h", 300, 82, 3 * HOUR), win("7d", 10_080, 80, 4 * DAY)],
        }),
        cand({
          ...CLAUDE_T2_ON_PACE,
          windows: [win("5h", 300, 65, 3 * HOUR), win("7d", 10_080, 64, 4 * DAY)],
        }),
      ]),
      expectedAction: "switch",
      expectedCandidateId: "codex-t2",
      isBoundary: true,
    },
    {
      id: "ti-03-switch-long-scarce-weekly-vs-paid-api-l3",
      category: "ties",
      description: "Long outage where scarce_weekly T2 and paid_api T2 compete -> close_tie -> L3",
      input: makeInput("routine", {}, [CODEX_T2_SCARCE, OPENAI_API_T2]),
      expectedAction: "escalate_l3",
      expectedReasonCode: "switch_long_scarce_tie",
    },
    {
      id: "ti-04-switch-long-cheap-tie-deterministic-switch",
      category: "ties",
      description:
        "Long outage with two cheap ample T2 candidates settles deterministically (0 LLM)",
      input: makeInput("routine", {}, [CODEX_T2_ON_PACE, CLAUDE_T2_ON_PACE]),
      expectedAction: "switch",
      expectedCandidateId: "codex-t2",
    },
    {
      id: "cl-01-claude-blocked-hold-excluded",
      category: "claude_safety",
      description: "C4: Claude with clear Blocked hold excluded -> falls back to Codex",
      input: makeInput("routine", {}, [
        cand({ ...CLAUDE_T2_ON_PACE, accountState: "blocked" }),
        CODEX_T2_ON_PACE,
      ]),
      expectedAction: "switch",
      expectedCandidateId: "codex-t2",
    },
    {
      id: "cl-02-claude-weak-auto-pause-excluded",
      category: "claude_safety",
      description: "C4: Claude weak auto-pause (unexplained 429/2 refusals) skips inbound",
      input: makeInput("routine", {}, [cand({ ...CLAUDE_T2_ON_PACE, weakAutoPaused: true })]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "cl-03-claude-ovh-offline-no-fallback",
      category: "claude_safety",
      description: "C1: OVH offline skips Claude with zero alternate route",
      input: makeInput("routine", {}, [cand({ ...CLAUDE_T2_ON_PACE, claudeOvhReady: false })]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "cl-04-claude-flag-off-excluded",
      category: "claude_safety",
      description: "C10: Claude migration flag off blocks automatic Claude inbound",
      input: makeInput("routine", {}, [
        cand({ ...CLAUDE_T2_ON_PACE, claudeSwitchFlagEnabled: false }),
      ]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "cl-05-claude-one-per-observation-used",
      category: "claude_safety",
      description: "C5: Claude observation slot already consumed -> waits for next 5m poll",
      input: makeInput("routine", {}, [
        cand({ ...CLAUDE_T2_ON_PACE, claudeObservationSlotAvailable: false }),
      ]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "cl-06-claude-ultra-not-applicable-5h-admitted",
      category: "claude_safety",
      description: "C5: Verified Ultra account with notApplicable 5h + fresh 7d 75% -> admitted",
      input: makeInput("hard", {}, [
        cand({
          ...CLAUDE_T3_ON_PACE,
          windows: [
            win("5h", 300, null, null, 2 * MIN, { notApplicable: true }),
            win("7d", 10_080, 75, 4 * DAY),
          ],
        }),
      ]),
      expectedAction: "switch",
      expectedCandidateId: "claude-ovh-t3",
    },
    {
      id: "cl-07-claude-dormant-outbound-to-admitted-ag",
      category: "claude_safety",
      description:
        "C7 + req-zvd62w: Dormant exhausted Claude moves outbound to admitted Antigravity",
      input: makeInput(
        "routine",
        {
          providerId: "claude-code",
          custodyFamily: "anthropic",
          accountId: "acct-claude-1",
        },
        [AG_T2_ON_PACE],
      ),
      expectedAction: "switch",
      expectedCandidateId: "ag-t2",
    },
    {
      id: "cl-08-claude-missing-weekly-window-refused",
      category: "claude_safety",
      description: "Finding 10: Claude missing weekly 7d window fails closed",
      input: makeInput("routine", {}, [
        cand({
          ...CLAUDE_T2_ON_PACE,
          windows: [win("5h", 300, 70, 3 * HOUR)],
        }),
      ]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "cl-09-claude-missing-5h-window-refused",
      category: "claude_safety",
      description: "Finding 10: Claude missing 5h window (without notApplicable) fails closed",
      input: makeInput("routine", {}, [
        cand({
          ...CLAUDE_T2_ON_PACE,
          windows: [win("7d", 10_080, 70, 4 * DAY)],
        }),
      ]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "cl-10-claude-undefined-observation-slot-refused",
      category: "claude_safety",
      description: "Finding 10: Claude with undefined claudeObservationSlotAvailable fails closed",
      input: makeInput("routine", {}, [
        cand({
          ...CLAUDE_T2_ON_PACE,
          claudeObservationSlotAvailable: undefined,
        }),
      ]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "ar-01-ag-unadmitted-excluded",
      category: "antigravity_and_rotation",
      description: "req-zvd62w: Unadmitted Antigravity account excluded from inbound",
      input: makeInput(
        "routine",
        { providerId: "codex", custodyFamily: "openai", accountId: "acct-codex-src" },
        [cand({ ...AG_T2_ON_PACE, antigravityAdmittedNamedOnly: false })],
      ),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "ar-02-direct-ag-to-ag-rotation-blocked",
      category: "antigravity_and_rotation",
      description: "req-zvd62w: Direct Antigravity A -> Antigravity B rotation forbidden",
      input: makeInput("routine", {}, [cand({ ...AG_T2_ON_PACE, accountId: "acct-ag-2" })]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "ar-03-multihop-ag-codex-ag-b-blocked",
      category: "antigravity_and_rotation",
      description: "Multi-hop Antigravity A -> Codex -> Antigravity B forbidden by root ledger",
      input: makeInput(
        "routine",
        { providerId: "codex", custodyFamily: "openai", accountId: "acct-codex-1" },
        [cand({ ...AG_T2_ON_PACE, accountId: "acct-ag-2" })],
        { visitedAccountsByCustodyFamily: { antigravity: ["acct-ag-1"] } },
      ),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "ar-04-multihop-claude-codex-claude-b-blocked",
      category: "antigravity_and_rotation",
      description: "C6: Multi-hop Claude A -> Codex -> Claude B forbidden by root ledger",
      input: makeInput(
        "routine",
        { providerId: "codex", custodyFamily: "openai", accountId: "acct-codex-1" },
        [cand({ ...CLAUDE_T2_ON_PACE, accountId: "acct-claude-2" })],
        { visitedAccountsByCustodyFamily: { anthropic: ["acct-claude-1"] } },
      ),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "ar-05-agent-initiated-denied-excluded",
      category: "antigravity_and_rotation",
      description: "Target account with agent_initiated_use=false excluded even on person session",
      input: makeInput("routine", {}, [
        cand({ ...CODEX_T2_ON_PACE, agentInitiatedAllowed: false }),
      ]),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
    {
      id: "ar-06-ag-undefined-admitted-flag-refused",
      category: "antigravity_and_rotation",
      description:
        "Finding 10: Antigravity with undefined antigravityAdmittedNamedOnly fails closed",
      input: makeInput(
        "routine",
        { providerId: "codex", custodyFamily: "openai", accountId: "acct-codex-src" },
        [cand({ ...AG_T2_ON_PACE, antigravityAdmittedNamedOnly: undefined })],
      ),
      expectedAction: "pause_ask",
      expectedReasonCode: "all_exhausted",
    },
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
      description:
        "Finding 11: Return to Account A with future postResetObservedAtMs > now rejected",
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
}

export const R0_LABELLED_SCENARIOS: readonly LabelledScenario[] = [
  ...waitBoundaryScenarios(),
  ...headroomAndScarcityScenarios(),
  ...tierTieAndSafetyScenarios(),
];
