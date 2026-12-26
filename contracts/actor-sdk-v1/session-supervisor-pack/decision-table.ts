import {
  type DifficultyLevel,
  type WaitZone,
  type CandidatePoolClass,
  type TieState,
  type StrategyThresholds,
  type RankedCandidate,
  type StrategyOutcome,
} from "./strategy-facts.ts";
export interface TableDecisionParams {
  readonly waitZone: WaitZone;
  readonly poolClass: CandidatePoolClass;
  readonly tieState: TieState;
  readonly difficulty: DifficultyLevel;
  readonly topCandidate: RankedCandidate | null;
  readonly admissibleCandidateIds: readonly string[];
  readonly weakerCandidateIds: readonly string[];
  /** Scarce T3 candidates excluded from automatic easy switching (for suggest/wait only). */
  readonly scarceStrongForEasyIds?: readonly string[];
  readonly resetAtMs: number | null;
  readonly resetInMs: number | null;
  readonly thresholds: StrategyThresholds;
}

/**
 * Finding #7: Exhaustive pure decision table.
 * Every `(WaitZone, CandidatePoolClass, TieState, DifficultyLevel)` cell maps
 * to exactly ONE deterministic outcome with zero fall-throughs or gaps.
 */
export function decideFromTable(params: TableDecisionParams): StrategyOutcome {
  const {
    waitZone,
    poolClass,
    tieState,
    topCandidate,
    admissibleCandidateIds,
    scarceStrongForEasyIds = [],
    resetAtMs,
  } = params;
  switch (waitZone) {
    case "wait_short":
      return {
        action: "wait",
        reasonCode: "wait_short_reset",
        wakeAtMs: resetAtMs,
        admissibleCandidateIds,
      };

    case "grey_warm":
      switch (poolClass) {
        case "cheap_exact_or_surplus":
          if (topCandidate !== null) {
            return {
              action: "escalate_l3",
              reasonCode: "grey_warm_cheap_tradeoff",
              admissibleCandidateIds,
              topCandidateId: topCandidate.agentId,
            };
          }
          return {
            action: "wait",
            reasonCode: "grey_warm_preserve_cache",
            wakeAtMs: resetAtMs,
            admissibleCandidateIds,
          };
        case "none_admissible":
        case "scarce_exact":
        case "scarce_overprovisioned":
          return {
            action: "wait",
            reasonCode: "grey_warm_preserve_cache",
            wakeAtMs: resetAtMs,
            admissibleCandidateIds,
          };
      }

    case "grey_cold":
      switch (poolClass) {
        case "none_admissible":
          return {
            action: "wait",
            reasonCode:
              scarceStrongForEasyIds.length > 0
                ? "grey_cold_avoid_overprovision"
                : "grey_cold_no_target",
            wakeAtMs: resetAtMs,
            admissibleCandidateIds,
          };
        case "cheap_exact_or_surplus":
          if (topCandidate === null) {
            return {
              action: "wait",
              reasonCode: "grey_cold_no_target",
              wakeAtMs: resetAtMs,
              admissibleCandidateIds,
            };
          }
          if (tieState === "close_tie") {
            return {
              action: "escalate_l3",
              reasonCode: "grey_cold_close_tie",
              admissibleCandidateIds,
              topCandidateId: topCandidate.agentId,
            };
          }
          return {
            action: "switch",
            reasonCode: "cheap_exact_or_surplus",
            candidateId: topCandidate.agentId,
            candidateRevision: topCandidate.agentRevision,
            admissibleCandidateIds,
          };
        case "scarce_exact":
          if (topCandidate !== null) {
            return {
              action: "escalate_l3",
              reasonCode: "grey_cold_scarce_exact",
              admissibleCandidateIds,
              topCandidateId: topCandidate.agentId,
            };
          }
          return {
            action: "wait",
            reasonCode: "grey_cold_no_target",
            wakeAtMs: resetAtMs,
            admissibleCandidateIds,
          };
        case "scarce_overprovisioned":
          return {
            action: "wait",
            reasonCode: "grey_cold_avoid_overprovision",
            wakeAtMs: resetAtMs,
            admissibleCandidateIds,
          };
      }

    case "switch_long":
      return longWait(params);
  }
}

function longWait(params: TableDecisionParams): StrategyOutcome {
  const {
    poolClass,
    tieState,
    difficulty,
    topCandidate,
    admissibleCandidateIds,
    weakerCandidateIds,
    scarceStrongForEasyIds = [],
    resetAtMs,
    resetInMs,
    thresholds,
  } = params;
  switch (poolClass) {
    case "none_admissible":
      if (scarceStrongForEasyIds.length > 0) {
        const waitUnderCutoff =
          resetInMs !== null && resetInMs <= thresholds.overprovisionedWaitCutoffMs;
        if (waitUnderCutoff) {
          return {
            action: "wait",
            reasonCode: "overprovisioned_wait_under_cutoff",
            wakeAtMs: resetAtMs,
            admissibleCandidateIds,
          };
        }
        return {
          action: "pause_ask",
          reasonCode: "scarce_strong_blocked",
          wakeAtMs: resetAtMs,
          suggestCandidateIds: scarceStrongForEasyIds,
        };
      }
      return {
        action: "pause_ask",
        reasonCode: weakerCandidateIds.length > 0 ? "downgrade_blocked" : "all_exhausted",
        wakeAtMs: resetAtMs,
        suggestCandidateIds: weakerCandidateIds,
      };
    case "cheap_exact_or_surplus":
      if (topCandidate === null) {
        return {
          action: "pause_ask",
          reasonCode: "all_exhausted",
          wakeAtMs: resetAtMs,
          suggestCandidateIds: weakerCandidateIds,
        };
      }
      return {
        action: "switch",
        reasonCode: "cheap_exact_or_surplus",
        candidateId: topCandidate.agentId,
        candidateRevision: topCandidate.agentRevision,
        admissibleCandidateIds,
      };
    case "scarce_exact":
      if (topCandidate === null) {
        return {
          action: "pause_ask",
          reasonCode: "all_exhausted",
          wakeAtMs: resetAtMs,
          suggestCandidateIds: weakerCandidateIds,
        };
      }
      if (tieState === "close_tie") {
        return {
          action: "escalate_l3",
          reasonCode: "switch_long_scarce_tie",
          admissibleCandidateIds,
          topCandidateId: topCandidate.agentId,
        };
      }
      return {
        action: "switch",
        reasonCode: "scarce_exact_clear_winner",
        candidateId: topCandidate.agentId,
        candidateRevision: topCandidate.agentRevision,
        admissibleCandidateIds,
      };
    case "scarce_overprovisioned": {
      const waitUnderCutoff =
        resetInMs !== null && resetInMs <= thresholds.overprovisionedWaitCutoffMs;
      if (waitUnderCutoff) {
        return {
          action: "wait",
          reasonCode: "overprovisioned_wait_under_cutoff",
          wakeAtMs: resetAtMs,
          admissibleCandidateIds,
        };
      }
      // Easy + scarce T3 NEVER consumes strong scarce model automatically.
      if (difficulty === "easy" && topCandidate?.tier === "T3") {
        return {
          action: "pause_ask",
          reasonCode: "scarce_strong_blocked",
          wakeAtMs: resetAtMs,
          suggestCandidateIds: admissibleCandidateIds,
        };
      }
      if (topCandidate !== null) {
        return {
          action: "escalate_l3",
          reasonCode: "switch_long_overprovisioned_tradeoff",
          admissibleCandidateIds,
          topCandidateId: topCandidate.agentId,
        };
      }
      return {
        action: "pause_ask",
        reasonCode: "all_exhausted",
        wakeAtMs: resetAtMs,
        suggestCandidateIds: weakerCandidateIds,
      };
    }
  }
}
