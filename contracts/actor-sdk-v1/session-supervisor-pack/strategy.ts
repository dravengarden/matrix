import {
  type CapabilityTier,
  type DifficultyLevel,
  type CustodyFamily,
  isAllowedCustodyFamily,
  type CandidatePoolClass,
  type TieState,
  type StrategyThresholds,
  DEFAULT_THRESHOLDS,
  type CandidateInput,
  type SourceBlockInput,
  type HysteresisInput,
  type StrategyInput,
  type RankedCandidate,
  type StrategyOutcome,
  type StrategyDecision,
  type CandidateScarcity,
  tierForDifficulty,
  enforceDifficultyFloor,
  canonicalOutageId,
  aggregateCandidateScarcity,
  classifyWaitZone,
} from "./strategy-facts.ts";
import { decideFromTable } from "./decision-table.ts";
export * from "./strategy-facts.ts";
export * from "./decision-table.ts";

const TIER_ORDER: Readonly<Record<CapabilityTier, number>> = {
  T1: 1,
  T2: 2,
  T3: 3,
};

const SCARCITY_ORDER: Readonly<Record<CandidateScarcity, number>> = {
  expiring_surplus: 0,
  on_pace: 1,
  scarce_weekly: 2,
  paid_api: 3,
};

function l0RejectReason(
  candidate: CandidateInput,
  source: SourceBlockInput,
  hysteresis: HysteresisInput,
  nowMs: number,
  thresholds: StrategyThresholds,
): string | null {
  if (!candidate.ownerListed) return "not_owner_listed";
  if (!candidate.switchAgentsGranted) return "missing_switch_agents_grant";
  if (!candidate.agentInitiatedAllowed) return "agent_initiated_use_denied";
  if (candidate.accountState !== "ok") return `account_state_${candidate.accountState}`;
  if (candidate.targetGroupHeld) return "target_quota_group_held";
  if (candidate.weakAutoPaused) return "weak_signal_auto_paused";
  if (!candidate.sameMachinePlacement) return "cross_machine_placement_unsupported";
  if (!candidate.toolsAndModalityFit) return "tools_or_modality_mismatch";
  if (!candidate.contextWindowFits) return "context_window_insufficient";
  if (candidate.riskAvoidBlocked) return "risk_profile_avoid";

  // Finding 10: All optional safety flags for Claude and Antigravity fail closed unless === true.
  if (candidate.custodyFamily === "anthropic") {
    if (candidate.claudeSwitchFlagEnabled !== true) return "claude_migration_gate_off";
    if (candidate.claudeOvhReady !== true) return "claude_ovh_required";
    if (candidate.claudeObservationSlotAvailable !== true) return "claude_one_per_observation_cap";
  }
  if (candidate.maxAssignmentsPerTick !== undefined && candidate.maxAssignmentsPerTick <= 0) {
    return "account_shared_limit_exceeded";
  }
  if (
    candidate.custodyFamily === "antigravity" &&
    candidate.antigravityAdmittedNamedOnly !== true
  ) {
    return "antigravity_not_admitted_named_only";
  }

  // Finding 11: Reject any observation timestamp from the future.
  if (
    candidate.postResetObservedAtMs !== null &&
    candidate.postResetObservedAtMs !== undefined &&
    (!Number.isFinite(candidate.postResetObservedAtMs) || candidate.postResetObservedAtMs > nowMs)
  ) {
    return "future_observation_rejected";
  }

  // Global direct & multi-hop same-custody-family anti-rotation (Finding #5 / C6 / req-zvd62w).
  const visitedForFamily = new Set(
    hysteresis.visitedAccountsByCustodyFamily[candidate.custodyFamily] ?? [],
  );
  if (source.custodyFamily === candidate.custodyFamily) {
    visitedForFamily.add(source.accountId);
  }
  if (visitedForFamily.size > 0 && !visitedForFamily.has(candidate.accountId)) {
    return "vendor_account_rotation_forbidden";
  }

  // Pair cooldown and Account A post-reset verification when returning to the previously left agent.
  if (hysteresis.lastSwitchFromAgentId === candidate.agentId) {
    if (
      hysteresis.lastSwitchAtMs === null ||
      !Number.isFinite(hysteresis.lastSwitchAtMs) ||
      nowMs - hysteresis.lastSwitchAtMs < thresholds.pairCooldownMs
    ) {
      return "pair_cooldown_active";
    }
    if (
      candidate.lastKnownResetAtMs === null ||
      candidate.lastKnownResetAtMs === undefined ||
      !Number.isFinite(candidate.lastKnownResetAtMs) ||
      candidate.lastKnownResetAtMs <= 0
    ) {
      return "missing_prior_reset_timestamp";
    }
    if (
      candidate.postResetObservedAtMs === null ||
      candidate.postResetObservedAtMs === undefined ||
      candidate.postResetObservedAtMs <= candidate.lastKnownResetAtMs
    ) {
      return "missing_fresh_post_reset_observation";
    }
  }

  return null;
}

function isCheapExactOrSurplus(candidate: RankedCandidate, difficulty: DifficultyLevel): boolean {
  if (candidate.scarcity === "scarce_weekly" || candidate.scarcity === "paid_api") return false;
  if (difficulty === "hard") return candidate.tier === "T3";
  if (difficulty === "routine") {
    return (
      candidate.tier === "T2" ||
      (candidate.tier === "T3" && candidate.scarcity === "expiring_surplus")
    );
  }
  // easy (T1): T1/T2 on_pace/surplus, or T3 ONLY when expiring_surplus (after weekly veto!).
  return (
    candidate.tier === "T1" ||
    candidate.tier === "T2" ||
    (candidate.tier === "T3" && candidate.scarcity === "expiring_surplus")
  );
}

function rankCandidates(
  candidates: readonly RankedCandidate[],
  requiredTier: CapabilityTier,
): RankedCandidate[] {
  const req = TIER_ORDER[requiredTier];
  return [...candidates].sort((a, b) => {
    const sDiff = SCARCITY_ORDER[a.scarcity] - SCARCITY_ORDER[b.scarcity];
    if (sDiff !== 0) return sDiff;
    const oDiff = TIER_ORDER[a.tier] - req - (TIER_ORDER[b.tier] - req);
    if (oDiff !== 0) return oDiff;
    const rDiff = b.minRemainingPct - a.minRemainingPct;
    if (rDiff !== 0) return rDiff;
    const tDiff = a.earliestResetInMs - b.earliestResetInMs;
    if (tDiff !== 0) return tDiff;
    return a.agentId.localeCompare(b.agentId);
  });
}

function classifyPoolAndTie(
  admissible: readonly RankedCandidate[],
  difficulty: DifficultyLevel,
  thresholds: StrategyThresholds,
): {
  readonly poolClass: CandidatePoolClass;
  readonly winningPool: readonly RankedCandidate[];
  readonly tieState: TieState;
} {
  if (admissible.length === 0) {
    return { poolClass: "none_admissible", winningPool: [], tieState: "clear_winner" };
  }
  const requiredTier = tierForDifficulty(difficulty);
  const cheap = admissible.filter((c) => isCheapExactOrSurplus(c, difficulty));
  let poolClass: CandidatePoolClass;
  let bucket: RankedCandidate[];

  if (cheap.length > 0) {
    poolClass = "cheap_exact_or_surplus";
    bucket = rankCandidates(cheap, requiredTier);
  } else {
    const scarceExact = admissible.filter((c) => c.tier === requiredTier);
    if (scarceExact.length > 0) {
      poolClass = "scarce_exact";
      bucket = rankCandidates(scarceExact, requiredTier);
    } else {
      poolClass = "scarce_overprovisioned";
      bucket = rankCandidates(admissible, requiredTier);
    }
  }

  let tieState: TieState = "clear_winner";
  const [c1, c2] = bucket;
  if (c1 !== undefined && c2 !== undefined) {
    const distinctFamily = c1.custodyFamily !== c2.custodyFamily;
    const sameScarcityAndTier = c1.scarcity === c2.scarcity && c1.tier === c2.tier;
    const closeRemaining =
      Math.abs(c1.minRemainingPct - c2.minRemainingPct) <= thresholds.closeTieRemainingGapPct;
    const weeklyVsPaidCompete =
      poolClass !== "cheap_exact_or_surplus" &&
      bucket.some((c) => c.scarcity === "scarce_weekly") &&
      bucket.some((c) => c.scarcity === "paid_api");
    if ((distinctFamily && sameScarcityAndTier && closeRemaining) || weeklyVsPaidCompete) {
      tieState = "close_tie";
    }
  }
  return { poolClass, winningPool: bucket, tieState };
}

function filterCandidates(
  input: StrategyInput,
  effectiveDifficulty: DifficultyLevel,
  thresholds: StrategyThresholds,
) {
  const { source, hysteresis, nowMs, candidates } = input;
  // Filter every candidate through L0 + window scarcity aggregation + rust_floor.
  const requiredTier = tierForDifficulty(effectiveDifficulty);
  const reqOrder = TIER_ORDER[requiredTier];
  const rejectedReasons: Record<string, string> = {};
  const admissible: RankedCandidate[] = [];
  const weakerCandidateIds: string[] = [];
  const scarceStrongForEasyIds: string[] = [];

  for (const candidate of candidates) {
    const tier = candidate.tier;
    if (!isAllowedCustodyFamily(candidate.custodyFamily)) {
      rejectedReasons[candidate.agentId] = "unknown_custody_family";
      continue;
    }
    if (tier === "T4" || tier === "unmapped") {
      rejectedReasons[candidate.agentId] =
        tier === "T4" ? "gated_tier_never_grantable" : "unmapped_model_tier";
      continue;
    }
    const reject = l0RejectReason(candidate, source, hysteresis, nowMs, thresholds);
    if (reject !== null) {
      rejectedReasons[candidate.agentId] = reject;
      continue;
    }
    const agg = aggregateCandidateScarcity(candidate, nowMs, effectiveDifficulty, thresholds);
    if (agg.scarcity === "blocked") {
      rejectedReasons[candidate.agentId] = "headroom_or_freshness_blocked";
      continue;
    }
    if (TIER_ORDER[tier] < reqOrder) {
      rejectedReasons[candidate.agentId] = "below_difficulty_floor";
      weakerCandidateIds.push(candidate.agentId);
      continue;
    }
    // Finding 9: Easy work must never automatically reach a scarce/paid T3 model
    // (including via L3 arbitration), so exclude it from `admissible` completely.
    if (
      effectiveDifficulty === "easy" &&
      tier === "T3" &&
      (agg.scarcity === "scarce_weekly" || agg.scarcity === "paid_api")
    ) {
      rejectedReasons[candidate.agentId] = "scarce_strong_blocked_for_easy";
      scarceStrongForEasyIds.push(candidate.agentId);
      continue;
    }
    const firstObserved = candidate.windows.find(
      (w) => w.notApplicable !== true && w.observedAtMs !== null,
    )?.observedAtMs;
    const observationKey =
      candidate.claudeObservationKey ??
      (firstObserved !== null && firstObserved !== undefined ? String(firstObserved) : null);
    const maxConcurrentAssignments =
      candidate.custodyFamily === "anthropic"
        ? 1
        : (candidate.maxAssignmentsPerTick ?? Number.MAX_SAFE_INTEGER);
    admissible.push({
      agentId: candidate.agentId,
      agentRevision: candidate.agentRevision,
      providerId: candidate.providerId,
      custodyFamily: candidate.custodyFamily,
      accountId: candidate.accountId,
      tier,
      scarcity: agg.scarcity,
      minRemainingPct: agg.minRemainingPct,
      earliestResetInMs: agg.earliestResetInMs,
      observationKey,
      maxConcurrentAssignments,
    });
  }

  return { admissible, rejectedReasons, weakerCandidateIds, scarceStrongForEasyIds };
}

/**
 * End-to-end pure switching policy evaluation for one session slot.
 */
export function evaluateSwitchStrategy(
  input: StrategyInput,
  thresholds: StrategyThresholds = DEFAULT_THRESHOLDS,
): StrategyDecision {
  const { nowMs, ownerId, rustDifficultyFloor, requestedDifficulty, source, hysteresis } = input;
  const effectiveDifficulty = enforceDifficultyFloor(rustDifficultyFloor, requestedDifficulty);
  const outageId = canonicalOutageId(
    ownerId,
    source.custodyFamily,
    source.accountId,
    source.quotaGroup,
    source.resetAtMs,
  );
  const waitZone = classifyWaitZone(source, nowMs, thresholds);
  const resetInMs =
    source.resetAtMs !== null && source.resetAtMs > nowMs ? source.resetAtMs - nowMs : null;

  const base = (
    outcome: StrategyOutcome,
    poolClass: CandidatePoolClass = "none_admissible",
    tieState: TieState = "clear_winner",
    rankedAdmissible: readonly RankedCandidate[] = [],
    rejectedReasons: Readonly<Record<string, string>> = {},
  ): StrategyDecision => ({
    outageId,
    effectiveDifficulty,
    rustFloorEnforced: rustDifficultyFloor,
    waitZone,
    poolClass,
    tieState,
    rankedAdmissible,
    rejectedReasons,
    outcome,
  });

  // Finding 12: Source custody_family must come from the closed allowlist.
  if (!isAllowedCustodyFamily(source.custodyFamily)) {
    return base({
      action: "pause_ask",
      reasonCode: "unknown_custody_family",
      wakeAtMs: null,
      suggestCandidateIds: [],
    });
  }

  // Finding #3: Source hold liveness & P0 guards.
  if (source.pinnedOrOff) return base({ action: "noop", reasonCode: "pinned_or_off" });
  if (!source.holdActive || (source.resetAtMs !== null && source.resetAtMs <= nowMs)) {
    return base({ action: "noop", reasonCode: "source_hold_cleared" });
  }
  if (source.hasUncertainEffect) {
    return base({
      action: "pause_ask",
      reasonCode: "uncertain_effect_hard_stop",
      wakeAtMs: null,
      suggestCandidateIds: [],
    });
  }
  if (source.hasRefusedWorkOnRoot) {
    return base({
      action: "pause_ask",
      reasonCode: "safety_refusal_hard_stop",
      wakeAtMs: null,
      suggestCandidateIds: [],
    });
  }
  if (!source.dormant) return base({ action: "noop", reasonCode: "not_dormant" });
  if (!source.boundOwnerPromptVerified) {
    return base({
      action: "pause_ask",
      reasonCode: "unbound_prompt_hard_stop",
      wakeAtMs: source.resetAtMs,
      suggestCandidateIds: [],
    });
  }

  // Optional switches obey min_stay before considering any move.
  if (
    source.triggerKind !== "hard_quota_hold" &&
    hysteresis.stayMs < thresholds.minStayMs &&
    hysteresis.stayTurns < thresholds.minStayTurns
  ) {
    return base({ action: "noop", reasonCode: "min_stay_active" });
  }

  const { admissible, rejectedReasons, weakerCandidateIds, scarceStrongForEasyIds } =
    filterCandidates(input, effectiveDifficulty, thresholds);
  const { poolClass, winningPool, tieState } = classifyPoolAndTie(
    admissible,
    effectiveDifficulty,
    thresholds,
  );
  const admissibleCandidateIds = winningPool.map((c) => c.agentId);
  const topCandidate = winningPool[0] ?? null;

  // Hard anti-flap caps block switching (never bypassing wait/pause).
  const flapCapped =
    hysteresis.switchesLast30m >= thresholds.sessionCap30m ||
    hysteresis.switchesLast2h >= thresholds.sessionCap2h ||
    hysteresis.rootWorkSwitchesLast10m >= thresholds.rootWorkCap10m ||
    hysteresis.rootWorkSwitchesCumulative >= thresholds.rootWorkCapCumulative;

  const rawOutcome = decideFromTable({
    waitZone,
    poolClass,
    tieState,
    difficulty: effectiveDifficulty,
    topCandidate,
    admissibleCandidateIds,
    weakerCandidateIds,
    scarceStrongForEasyIds,
    resetAtMs: source.resetAtMs,
    resetInMs,
    thresholds,
  });

  if (flapCapped && (rawOutcome.action === "switch" || rawOutcome.action === "escalate_l3")) {
    return base(
      {
        action: "pause_ask",
        reasonCode: "flap_cap_reached",
        wakeAtMs: source.resetAtMs,
        suggestCandidateIds: admissibleCandidateIds,
      },
      poolClass,
      tieState,
      winningPool,
      rejectedReasons,
    );
  }

  return base(rawOutcome, poolClass, tieState, winningPool, rejectedReasons);
}

/**
 * One switch assignment already accepted in the current tick (either by L1
 * deterministic evaluation or an earlier L3 Top Supervisor batch reply).
 * Passed into subsequent batch validations so shared Claude observation slots
 * and per-account headroom caps hold across the entire tick.
 */
export interface AcceptedTickAssignment {
  readonly sessionId: string;
  readonly agentId: string;
  readonly agentRevision: number;
  readonly accountId: string;
  readonly custodyFamily: CustodyFamily;
  readonly observationKey: string | null;
  readonly source: "l1" | "l3";
}

function candidateObservationKey(candidate: CandidateInput): string | null {
  if (candidate.claudeObservationKey != null && candidate.claudeObservationKey !== "")
    return candidate.claudeObservationKey;
  const firstObserved = candidate.windows.find(
    (w) => w.notApplicable !== true && w.observedAtMs !== null,
  )?.observedAtMs;
  return firstObserved !== null && firstObserved !== undefined ? String(firstObserved) : null;
}

/**
 * Extract all accepted L1 switches from one `evaluateSwitchStrategyBatch` run
 * so the caller can seed `validateTopArbiterResponse`'s `priorAcceptedAssignments`
 * for any L3 replies in the same tick.
 */
export function extractAcceptedL1Assignments(
  inputs: readonly StrategyInput[],
  decisions: readonly StrategyDecision[],
): readonly AcceptedTickAssignment[] {
  const out: AcceptedTickAssignment[] = [];
  for (const [i, decision] of decisions.entries()) {
    const input = inputs[i];
    if (input === undefined || decision.outcome.action !== "switch") continue;
    const chosenId = decision.outcome.candidateId;
    const ranked = decision.rankedAdmissible.find((c) => c.agentId === chosenId);
    if (ranked === undefined) continue;
    out.push({
      sessionId: input.source.sessionId,
      agentId: ranked.agentId,
      agentRevision: ranked.agentRevision,
      accountId: ranked.accountId,
      custodyFamily: ranked.custodyFamily,
      observationKey: ranked.observationKey ?? null,
      source: "l1",
    });
  }
  return out;
}

/**
 * Fix 2a (L1 multi-slot path): evaluate several sessions decided in the same
 * tick sequentially while tracking shared per-account reservations so two
 * sessions never claim the same Claude observation (C5) or exceed a tight
 * account's per-tick headroom capacity.
 */
export function evaluateSwitchStrategyBatch(
  inputs: readonly StrategyInput[],
  thresholds: StrategyThresholds = DEFAULT_THRESHOLDS,
  priorAccepted: readonly AcceptedTickAssignment[] = [],
): readonly StrategyDecision[] {
  const usedClaudeObs = new Set<string>();
  const usedPerAccount = new Map<string, number>();
  for (const prior of priorAccepted) {
    const acctKey = `${prior.custodyFamily}:${prior.accountId}`;
    usedPerAccount.set(acctKey, (usedPerAccount.get(acctKey) ?? 0) + 1);
    if (prior.custodyFamily === "anthropic") {
      usedClaudeObs.add(`${prior.accountId}:${prior.observationKey ?? "current"}`);
    }
  }
  const results: StrategyDecision[] = [];

  for (const input of inputs) {
    const adjustedCandidates = input.candidates.map((candidate) => {
      const acctKey = `${candidate.custodyFamily}:${candidate.accountId}`;
      const usedCount = usedPerAccount.get(acctKey) ?? 0;
      const claudeObsKey = `${candidate.accountId}:${candidateObservationKey(candidate) ?? "current"}`;
      const claudeExhausted =
        candidate.custodyFamily === "anthropic" && usedClaudeObs.has(claudeObsKey);
      // Keep `maxAssignmentsPerTick` as the total tick cap whenever capacity
      // remains so `RankedCandidate.maxConcurrentAssignments` is never
      // pre-decremented and double-counted by `validateTopArbiterResponse`.
      const limitExhausted =
        candidate.maxAssignmentsPerTick !== undefined &&
        usedCount >= candidate.maxAssignmentsPerTick;
      if (!claudeExhausted && !limitExhausted) {
        return candidate;
      }
      return {
        ...candidate,
        ...(claudeExhausted ? { claudeObservationSlotAvailable: false } : {}),
        ...(limitExhausted ? { maxAssignmentsPerTick: 0 } : {}),
      };
    });

    const decision = evaluateSwitchStrategy(
      { ...input, candidates: adjustedCandidates },
      thresholds,
    );
    results.push(decision);

    if (decision.outcome.action === "switch") {
      const chosenId = decision.outcome.candidateId;
      const chosen = adjustedCandidates.find((c) => c.agentId === chosenId);
      if (chosen != null) {
        const acctKey = `${chosen.custodyFamily}:${chosen.accountId}`;
        usedPerAccount.set(acctKey, (usedPerAccount.get(acctKey) ?? 0) + 1);
        if (chosen.custodyFamily === "anthropic") {
          usedClaudeObs.add(`${chosen.accountId}:${candidateObservationKey(chosen) ?? "current"}`);
        }
      }
    }
  }
  return results;
}
