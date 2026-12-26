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

export const MIN = 60_000;
export const HOUR: number = 60 * MIN;
export const DAY: number = 24 * HOUR;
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

export function win(
  id: string,
  windowMinutes: number,
  remainingPct: number | null,
  resetInMs: number | null,
  ageMs: number = 2 * MIN,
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

export function cand(overrides: Partial<CandidateInput> & { agentId: string }): CandidateInput {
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

export const CODEX_T2_ON_PACE: CandidateInput = cand({ agentId: "codex-t2", tier: "T2" });
export const CODEX_T1_ON_PACE: CandidateInput = cand({ agentId: "codex-t1", tier: "T1" });
export const CODEX_T2_SCARCE: CandidateInput = cand({
  agentId: "codex-t2-scarce",
  tier: "T2",
  windows: [win("5h", 300, 65, 3 * HOUR), win("7d", 10_080, 32, 5 * DAY)],
});
export const CODEX_T3_SCARCE: CandidateInput = cand({
  agentId: "codex-t3-scarce",
  tier: "T3",
  windows: [win("5h", 300, 65, 3 * HOUR), win("7d", 10_080, 34, 5 * DAY)],
});
export const CODEX_T3_SURPLUS: CandidateInput = cand({
  agentId: "codex-t3-surplus",
  tier: "T3",
  windows: [win("5h", 300, 55, 60 * MIN), win("7d", 10_080, 48, 8 * HOUR)],
});
export const AG_T2_ON_PACE: CandidateInput = cand({
  agentId: "ag-t2",
  providerId: "antigravity",
  custodyFamily: "antigravity",
  accountId: "acct-ag-admitted",
  tier: "T2",
  antigravityAdmittedNamedOnly: true,
});
export const DEEPSEEK_API_T1: CandidateInput = cand({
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
export const OPENAI_API_T2: CandidateInput = cand({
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

export function makeInput(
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
