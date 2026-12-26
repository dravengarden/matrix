/**
 * Pure exhaustive switching-strategy policy for `session-supervisor`.
 *
 * Pure ES module (no host/Node/Bun globals) so it runs identically inside
 * `workerd` Pack actors and offline R0 replay. Every threshold without direct
 * Hawk measurement is parameterized in `StrategyThresholds` and tagged as an
 * assumption for offline sensitivity comparison.
 */

export type CapabilityTier = "T1" | "T2" | "T3";
export type AnyModelTier = CapabilityTier | "T4" | "unmapped";
export type DifficultyLevel = "easy" | "routine" | "hard";
export type UrgencyLevel = "interactive" | "background";
export const ALLOWED_CUSTODY_FAMILIES = [
  "anthropic",
  "antigravity",
  "openai",
  "openai-api",
  "deepseek",
  "google-api",
  "xai",
] as const;
export type CustodyFamily = (typeof ALLOWED_CUSTODY_FAMILIES)[number];

const ALLOWED_CUSTODY_FAMILY_SET: ReadonlySet<string> = new Set(ALLOWED_CUSTODY_FAMILIES);

export function isAllowedCustodyFamily(value: unknown): value is CustodyFamily {
  return typeof value === "string" && ALLOWED_CUSTODY_FAMILY_SET.has(value);
}

export type WindowScarcity = "blocked" | "scarce_weekly" | "on_pace" | "expiring_surplus";
export type CandidateScarcity = "expiring_surplus" | "on_pace" | "scarce_weekly" | "paid_api";
export type WaitZone = "wait_short" | "grey_warm" | "grey_cold" | "switch_long";
export type CandidatePoolClass =
  | "none_admissible"
  | "cheap_exact_or_surplus"
  | "scarce_exact"
  | "scarce_overprovisioned";
export type TieState = "clear_winner" | "close_tie";
export type SwitchTriggerKind = "hard_quota_hold" | "optional_switch_back" | "optional_headroom";

export interface StrategyThresholds {
  readonly name: string;
  /** [ASSUMPTION] Cold/small interactive wait cutoff (default 15 m). */
  readonly interactiveColdWaitMs: number;
  /** [ASSUMPTION] Warm large-context interactive wait cutoff (default 45 m). */
  readonly interactiveWarmWaitMs: number;
  /** [ASSUMPTION] Background/non-urgent wait cutoff (default 60 m). */
  readonly backgroundWaitMs: number;
  /** Upper bound of cold/default grey zone (60 m, DEFAULT_RATE_LIMIT_MS). */
  readonly greyCeilingMs: number;
  /** [ASSUMPTION] Upper bound of Codex warm grey zone (120 m inside 240 m TTL). */
  readonly codexWarmGreyCeilingMs: number;
  /** Empirical warm context cutoff from docs/context-rollover.md (80k). */
  readonly warmContextMinTokens: number;
  /** [ASSUMPTION] Wait ceiling when only scarce over-provisioned targets remain (4 h). */
  readonly overprovisionedWaitCutoffMs: number;
  /** Non-Claude headroom floor (%): easy/routine 20% (review-routing.md), hard 30% [ASSUMPTION]. */
  readonly nonClaudeHeadroomPct: Readonly<Record<DifficultyLevel, number>>;
  /** [ASSUMPTION] Claude OVH 5h & 7d remaining headroom floors (25% / 20%). */
  readonly claudeHeadroom5hPct: number;
  readonly claudeHeadroom7dPct: number;
  /** Collector freshness limits (Claude 10 m, other 15 m). */
  readonly claudeMaxSnapshotAgeMs: number;
  readonly otherMaxSnapshotAgeMs: number;
  /** [ASSUMPTION] Weekly scarcity thresholds (> 48 h left and behind pace or < 40%). */
  readonly scarceWeeklyMinResetMs: number;
  readonly scarceWeeklyLowRemainingPct: number;
  /** [ASSUMPTION] Expiring surplus margins (+15% ahead of pace within 24 h, or 5h >= 40% <= 2 h). */
  readonly expiringSurplusMarginPct: number;
  readonly expiringSurplusMaxResetMs: number;
  readonly expiringShort5hMinRemainingPct: number;
  readonly expiringShort5hMaxResetMs: number;
  /** [ASSUMPTION] Close-tie remaining-% gap across distinct custody families (10%). */
  readonly closeTieRemainingGapPct: number;
  /** [ASSUMPTION] Hysteresis floors. */
  readonly minStayMs: number;
  readonly minStayTurns: number;
  readonly pairCooldownMs: number;
  /** Hard flap caps. */
  readonly sessionCap30m: number;
  readonly sessionCap2h: number;
  readonly rootWorkCap10m: number;
  readonly rootWorkCapCumulative: number;
}

const MIN = 60_000;
const HOUR = 60 * MIN;

export const DEFAULT_THRESHOLDS: StrategyThresholds = {
  name: "default",
  interactiveColdWaitMs: 15 * MIN,
  interactiveWarmWaitMs: 45 * MIN,
  backgroundWaitMs: 60 * MIN,
  greyCeilingMs: 60 * MIN,
  codexWarmGreyCeilingMs: 120 * MIN,
  warmContextMinTokens: 80_000,
  overprovisionedWaitCutoffMs: 4 * HOUR,
  nonClaudeHeadroomPct: { easy: 20, routine: 20, hard: 30 },
  claudeHeadroom5hPct: 25,
  claudeHeadroom7dPct: 20,
  claudeMaxSnapshotAgeMs: 10 * MIN,
  otherMaxSnapshotAgeMs: 15 * MIN,
  scarceWeeklyMinResetMs: 48 * HOUR,
  scarceWeeklyLowRemainingPct: 40,
  expiringSurplusMarginPct: 15,
  expiringSurplusMaxResetMs: 24 * HOUR,
  expiringShort5hMinRemainingPct: 40,
  expiringShort5hMaxResetMs: 2 * HOUR,
  closeTieRemainingGapPct: 10,
  minStayMs: 15 * MIN,
  minStayTurns: 2,
  pairCooldownMs: 30 * MIN,
  sessionCap30m: 3,
  sessionCap2h: 5,
  rootWorkCap10m: 2,
  rootWorkCapCumulative: 3,
};

export const AGGRESSIVE_THRESHOLDS: StrategyThresholds = {
  ...DEFAULT_THRESHOLDS,
  name: "aggressive",
  interactiveColdWaitMs: 10 * MIN,
  interactiveWarmWaitMs: 30 * MIN,
  nonClaudeHeadroomPct: { easy: 20, routine: 20, hard: 20 },
  overprovisionedWaitCutoffMs: 2 * HOUR,
};

export const CONSERVATIVE_THRESHOLDS: StrategyThresholds = {
  ...DEFAULT_THRESHOLDS,
  name: "conservative",
  interactiveColdWaitMs: 25 * MIN,
  interactiveWarmWaitMs: 55 * MIN,
  nonClaudeHeadroomPct: { easy: 25, routine: 25, hard: 35 },
  overprovisionedWaitCutoffMs: 6 * HOUR,
};

export interface QuotaWindowInput {
  readonly id: string;
  readonly windowMinutes: number;
  /** Remaining percentage [0..100], or null when unknown. */
  readonly remainingPct: number | null;
  readonly resetsAtMs: number | null;
  readonly observedAtMs: number | null;
  readonly stale: boolean;
  /** True only for verified non-applicable windows (e.g. Ultra without 5h). */
  readonly notApplicable?: boolean;
}

export interface CandidateInput {
  readonly agentId: string;
  readonly agentRevision: number;
  readonly providerId: string;
  readonly custodyFamily: CustodyFamily;
  readonly accountId: string;
  readonly tier: AnyModelTier;
  readonly billing: "subscription" | "api";
  /** L0 gates. */
  readonly ownerListed: boolean;
  readonly switchAgentsGranted: boolean;
  readonly agentInitiatedAllowed: boolean;
  readonly accountState: "ok" | "rate_limited" | "blocked" | "suspended" | "needs_attention";
  readonly targetGroupHeld: boolean;
  readonly weakAutoPaused: boolean;
  readonly sameMachinePlacement: boolean;
  readonly toolsAndModalityFit: boolean;
  readonly contextWindowFits: boolean;
  readonly riskAvoidBlocked: boolean;
  /** Claude C1/C3/C5/C10 specific L0 flags (ignored for non-Claude). */
  readonly claudeSwitchFlagEnabled?: boolean | undefined;
  readonly claudeOvhReady?: boolean | undefined;
  readonly claudeObservationSlotAvailable?: boolean | undefined;
  /** Optional explicit observation key for Claude C5 1-per-observation tracking. */
  readonly claudeObservationKey?: string | null;
  /** Optional max concurrent assignments this account's headroom allows in one tick/reply. */
  readonly maxAssignmentsPerTick?: number;
  /** Antigravity req-zvd62w admission flags (ignored for non-Antigravity). */
  readonly antigravityAdmittedNamedOnly?: boolean | undefined;
  /** Paid API USD budget check (ignored for subscriptions). */
  readonly apiBudgetRemainingUsd?: number;
  readonly estimatedSwitchCostUsd?: number;
  /** Subscription quota windows (empty or all unknown fails closed for subscriptions). */
  readonly windows: readonly QuotaWindowInput[];
  /** For Switch Back (`B -> A`): Account A's own prior reset timestamp (`resetA`). */
  readonly lastKnownResetAtMs?: number | null;
  /** For Switch Back (`B -> A`): timestamp of fresh post-reset reading (`resetA < observedAt <= now`). */
  readonly postResetObservedAtMs?: number | null;
}

export interface SourceBlockInput {
  readonly sessionId: string;
  readonly providerId: string;
  readonly custodyFamily: CustodyFamily;
  readonly accountId: string;
  readonly quotaGroup: string | null;
  readonly holdActive: boolean;
  readonly resetAtMs: number | null;
  readonly urgency: UrgencyLevel;
  readonly contextUsedTokens: number;
  readonly idleMs: number;
  readonly providerCacheTtlMs: number;
  readonly triggerKind: SwitchTriggerKind;
  readonly hasRefusedWorkOnRoot: boolean;
  readonly hasUncertainEffect: boolean;
  readonly dormant: boolean;
  readonly boundOwnerPromptVerified: boolean;
  readonly pinnedOrOff: boolean;
  readonly sourceResetBucketMs?: number;
}

export interface HysteresisInput {
  readonly switchesLast30m: number;
  readonly switchesLast2h: number;
  readonly rootWorkSwitchesLast10m: number;
  readonly rootWorkSwitchesCumulative: number;
  readonly stayMs: number;
  readonly stayTurns: number;
  readonly lastSwitchFromAgentId: string | null;
  readonly lastSwitchAtMs: number | null;
  /** Account IDs already visited on this root work per custody family (for anti-rotation). */
  readonly visitedAccountsByCustodyFamily: Readonly<Record<string, readonly string[]>>;
}

export interface StrategyInput {
  readonly nowMs: number;
  readonly ownerId: string;
  /** Immutable Rust-derived minimum difficulty floor (never lowered by any layer). */
  readonly rustDifficultyFloor: DifficultyLevel;
  /** Optional discretionary effective difficulty (clamped upward to >= rustDifficultyFloor). */
  readonly requestedDifficulty?: DifficultyLevel;
  readonly source: SourceBlockInput;
  readonly hysteresis: HysteresisInput;
  readonly candidates: readonly CandidateInput[];
}

export interface RankedCandidate {
  readonly agentId: string;
  readonly agentRevision: number;
  readonly providerId: string;
  readonly custodyFamily: CustodyFamily;
  readonly accountId: string;
  readonly tier: CapabilityTier;
  readonly scarcity: CandidateScarcity;
  readonly minRemainingPct: number;
  readonly earliestResetInMs: number;
  /** Fresh observation identity (Claude C5) used for cross-slot deduplication. */
  readonly observationKey?: string | null;
  /** Max assignments this account can absorb in one tick/reply (Claude is always 1). */
  readonly maxConcurrentAssignments?: number;
}

export type StrategyOutcome =
  | {
      readonly action: "noop";
      readonly reasonCode:
        | "source_hold_cleared"
        | "pinned_or_off"
        | "not_dormant"
        | "min_stay_active"
        | "pair_cooldown_active";
    }
  | {
      readonly action: "wait";
      readonly reasonCode:
        | "wait_short_reset"
        | "grey_warm_preserve_cache"
        | "grey_cold_no_target"
        | "grey_cold_avoid_overprovision"
        | "overprovisioned_wait_under_cutoff";
      readonly wakeAtMs: number | null;
      readonly admissibleCandidateIds: readonly string[];
    }
  | {
      readonly action: "switch";
      readonly reasonCode: "cheap_exact_or_surplus" | "scarce_exact_clear_winner";
      readonly candidateId: string;
      readonly candidateRevision: number;
      readonly admissibleCandidateIds: readonly string[];
    }
  | {
      readonly action: "escalate_l3";
      readonly reasonCode:
        | "grey_warm_cheap_tradeoff"
        | "grey_cold_close_tie"
        | "grey_cold_scarce_exact"
        | "switch_long_scarce_tie"
        | "switch_long_overprovisioned_tradeoff";
      readonly admissibleCandidateIds: readonly string[];
      readonly topCandidateId: string;
    }
  | {
      readonly action: "pause_ask";
      readonly reasonCode:
        | "uncertain_effect_hard_stop"
        | "safety_refusal_hard_stop"
        | "unbound_prompt_hard_stop"
        | "unknown_custody_family"
        | "flap_cap_reached"
        | "downgrade_blocked"
        | "all_exhausted"
        | "scarce_strong_blocked";
      readonly wakeAtMs: number | null;
      readonly suggestCandidateIds: readonly string[];
    };

export interface StrategyDecision {
  readonly outageId: string;
  readonly effectiveDifficulty: DifficultyLevel;
  readonly rustFloorEnforced: DifficultyLevel;
  readonly waitZone: WaitZone;
  readonly poolClass: CandidatePoolClass;
  readonly tieState: TieState;
  readonly rankedAdmissible: readonly RankedCandidate[];
  readonly rejectedReasons: Readonly<Record<string, string>>;
  readonly outcome: StrategyOutcome;
}

const DIFFICULTY_ORDER: Readonly<Record<DifficultyLevel, number>> = {
  easy: 1,
  routine: 2,
  hard: 3,
};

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

const WINDOW_SEVERITY: Readonly<Record<WindowScarcity, number>> = {
  expiring_surplus: 0,
  on_pace: 1,
  scarce_weekly: 2,
  blocked: 3,
};

export function tierForDifficulty(difficulty: DifficultyLevel): CapabilityTier {
  if (difficulty === "easy") return "T1";
  if (difficulty === "routine") return "T2";
  return "T3";
}

/**
 * Finding #1: Rust's difficulty floor is an immutable minimum across every
 * layer (L0/L1/L2/L3). Any discretionary override is clamped upward to it.
 */
export function enforceDifficultyFloor(
  rustFloor: DifficultyLevel,
  requested?: DifficultyLevel,
): DifficultyLevel {
  if (requested === undefined) return rustFloor;
  return DIFFICULTY_ORDER[requested] >= DIFFICULTY_ORDER[rustFloor] ? requested : rustFloor;
}

/**
 * Finding #6: One physical outage = one durable canonical identity, whether
 * cached usage (`usage:...`) or an enforced hold (`acct:...`) arrives first.
 */
export function canonicalOutageId(
  ownerId: string,
  custodyFamily: CustodyFamily,
  accountId: string,
  quotaGroup: string | null,
  resetAtMs: number | null,
): string {
  const normalizedGroup = normalizeQuotaGroup(quotaGroup);
  const bucketMs = 5 * MIN;
  const resetBucket =
    resetAtMs !== null && Number.isFinite(resetAtMs) && resetAtMs > 0
      ? `r${Math.round(resetAtMs / bucketMs) * bucketMs}`
      : "runknown";
  return `outage:${ownerId}:${custodyFamily}:${accountId}:${normalizedGroup}:${resetBucket}`;
}

export interface ActiveOutageRecord {
  readonly outageId: string;
  readonly ownerId: string;
  readonly custodyFamily: CustodyFamily;
  readonly accountId: string;
  readonly normalizedQuotaGroup: string;
  readonly resetAtMs: number | null;
}

/**
 * Finding #6 reconciliation: when a second evidence source (e.g. enforced
 * `acct:...` hold after cached `usage:...` exhaustion) describes the same
 * active physical outage (same owner/family/account/group and resets within
 * +-10 min or unknown on either side), reuse the existing durable `outageId`.
 */
export function reconcileOutageId(
  activeOutages: readonly ActiveOutageRecord[],
  incoming: {
    readonly ownerId: string;
    readonly custodyFamily: CustodyFamily;
    readonly accountId: string;
    readonly quotaGroup: string | null;
    readonly resetAtMs: number | null;
  },
  toleranceMs: number = 10 * MIN,
): string {
  const normalizedGroup = normalizeQuotaGroup(incoming.quotaGroup);
  for (const active of activeOutages) {
    if (
      active.ownerId !== incoming.ownerId ||
      active.custodyFamily !== incoming.custodyFamily ||
      active.accountId !== incoming.accountId ||
      active.normalizedQuotaGroup !== normalizedGroup
    ) {
      continue;
    }
    if (
      active.resetAtMs === null ||
      incoming.resetAtMs === null ||
      Math.abs(active.resetAtMs - incoming.resetAtMs) <= toleranceMs
    ) {
      return active.outageId;
    }
  }
  return canonicalOutageId(
    incoming.ownerId,
    incoming.custodyFamily,
    incoming.accountId,
    incoming.quotaGroup,
    incoming.resetAtMs,
  );
}

export function normalizeQuotaGroup(raw: string | null | undefined): string {
  if (raw == null || raw.trim().length === 0) return "all";
  const lower = raw.trim().toLowerCase();
  if (lower.includes("five_hour") || lower === "5h" || lower === "primary") return "short";
  if (lower.includes("seven_day") || lower.includes("weekly") || lower === "secondary") {
    return "weekly";
  }
  if (lower.startsWith("gemini")) return "gemini";
  if (lower.startsWith("3p")) return "3p";
  return lower;
}

export function classifyWindow(
  window: QuotaWindowInput,
  nowMs: number,
  isClaude: boolean,
  difficulty: DifficultyLevel,
  thresholds: StrategyThresholds = DEFAULT_THRESHOLDS,
): WindowScarcity {
  if (window.notApplicable === true) return "on_pace";
  if (window.stale) return "blocked";
  if (window.remainingPct === null || !Number.isFinite(window.remainingPct)) return "blocked";
  if (window.observedAtMs === null || !Number.isFinite(window.observedAtMs)) return "blocked";
  const ageMs = nowMs - window.observedAtMs;
  const maxAgeMs = isClaude ? thresholds.claudeMaxSnapshotAgeMs : thresholds.otherMaxSnapshotAgeMs;
  if (ageMs < 0 || ageMs > maxAgeMs) return "blocked";
  if (window.resetsAtMs !== null && window.resetsAtMs <= nowMs) return "blocked";
  if (window.resetsAtMs !== null && window.observedAtMs >= window.resetsAtMs) return "blocked";

  const isWeekly = window.windowMinutes >= 7 * 24 * 60;
  const isShort5h = window.windowMinutes > 0 && window.windowMinutes <= 5 * 60;
  const minHeadroom = isClaude
    ? isShort5h
      ? thresholds.claudeHeadroom5hPct
      : thresholds.claudeHeadroom7dPct
    : thresholds.nonClaudeHeadroomPct[difficulty];
  if (window.remainingPct < minHeadroom) return "blocked";

  const resetInMs =
    window.resetsAtMs !== null && window.resetsAtMs > nowMs ? window.resetsAtMs - nowMs : null;
  const windowMs = window.windowMinutes * MIN;
  const timeLeftPct =
    resetInMs !== null && windowMs > 0
      ? Math.min(100, Math.max(0, (resetInMs / windowMs) * 100))
      : null;

  if (
    isWeekly &&
    resetInMs !== null &&
    resetInMs > thresholds.scarceWeeklyMinResetMs &&
    ((timeLeftPct !== null && window.remainingPct < timeLeftPct) ||
      window.remainingPct < thresholds.scarceWeeklyLowRemainingPct)
  ) {
    return "scarce_weekly";
  }

  if (
    resetInMs !== null &&
    ((timeLeftPct !== null &&
      resetInMs <= thresholds.expiringSurplusMaxResetMs &&
      window.remainingPct > timeLeftPct + thresholds.expiringSurplusMarginPct) ||
      (isShort5h &&
        resetInMs <= thresholds.expiringShort5hMaxResetMs &&
        window.remainingPct >= thresholds.expiringShort5hMinRemainingPct))
  ) {
    return "expiring_surplus";
  }

  return "on_pace";
}

/**
 * Finding #2: Aggregate across ALL applicable windows of an account so the
 * scarcest window always decides. Weekly scarcity strictly vetoes any
 * short-window `expiring_surplus`.
 */
export function aggregateCandidateScarcity(
  candidate: CandidateInput,
  nowMs: number,
  difficulty: DifficultyLevel,
  thresholds: StrategyThresholds = DEFAULT_THRESHOLDS,
): {
  readonly scarcity: CandidateScarcity | "blocked";
  readonly minRemainingPct: number;
  readonly earliestResetInMs: number;
} {
  if (candidate.billing === "api") {
    const budget = candidate.apiBudgetRemainingUsd ?? 0;
    const cost = candidate.estimatedSwitchCostUsd ?? 0.01;
    if (!Number.isFinite(budget) || budget < cost) {
      return {
        scarcity: "blocked",
        minRemainingPct: 0,
        earliestResetInMs: Number.MAX_SAFE_INTEGER,
      };
    }
    return {
      scarcity: "paid_api",
      minRemainingPct: 100,
      earliestResetInMs: Number.MAX_SAFE_INTEGER,
    };
  }

  const isClaude = candidate.custodyFamily === "anthropic";
  if (isClaude) {
    // Finding 10: Claude admission requires BOTH short (5h) and weekly (7d)
    // windows to be present (each either fresh & passing headroom or explicitly
    // verified `notApplicable: true`). Missing windows fail closed.
    const hasShort5h = candidate.windows.some(
      (w) => w.windowMinutes > 0 && w.windowMinutes <= 5 * 60,
    );
    const hasWeekly7d = candidate.windows.some((w) => w.windowMinutes >= 7 * 24 * 60);
    if (!hasShort5h || !hasWeekly7d) {
      return {
        scarcity: "blocked",
        minRemainingPct: 0,
        earliestResetInMs: Number.MAX_SAFE_INTEGER,
      };
    }
  }
  const activeWindows = candidate.windows.filter((w) => w.notApplicable !== true);
  if (activeWindows.length === 0) {
    return { scarcity: "blocked", minRemainingPct: 0, earliestResetInMs: Number.MAX_SAFE_INTEGER };
  }
  let worst: WindowScarcity = "expiring_surplus";
  let minRemainingPct = 100;
  let earliestResetInMs = Number.MAX_SAFE_INTEGER;

  for (const w of activeWindows) {
    const cls = classifyWindow(w, nowMs, isClaude, difficulty, thresholds);
    if (WINDOW_SEVERITY[cls] > WINDOW_SEVERITY[worst]) {
      worst = cls;
    }
    if (w.remainingPct !== null && w.remainingPct < minRemainingPct) {
      minRemainingPct = w.remainingPct;
    }
    if (w.resetsAtMs !== null && w.resetsAtMs > nowMs) {
      earliestResetInMs = Math.min(earliestResetInMs, w.resetsAtMs - nowMs);
    }
  }
  return { scarcity: worst, minRemainingPct, earliestResetInMs };
}

export function classifyWaitZone(
  source: SourceBlockInput,
  nowMs: number,
  thresholds: StrategyThresholds = DEFAULT_THRESHOLDS,
): WaitZone {
  const resetInMs =
    source.resetAtMs !== null && source.resetAtMs > nowMs ? source.resetAtMs - nowMs : null;
  if (resetInMs === null) return "switch_long";
  if (source.urgency === "background") {
    return resetInMs <= thresholds.backgroundWaitMs ? "wait_short" : "switch_long";
  }

  const warmAcrossReset =
    source.contextUsedTokens >= thresholds.warmContextMinTokens &&
    source.idleMs >= 0 &&
    source.idleMs + resetInMs <= source.providerCacheTtlMs;

  if (warmAcrossReset) {
    if (resetInMs <= thresholds.interactiveWarmWaitMs) return "wait_short";
    const warmCeiling =
      source.providerId === "codex"
        ? Math.min(thresholds.codexWarmGreyCeilingMs, source.providerCacheTtlMs - source.idleMs)
        : Math.min(thresholds.greyCeilingMs, source.providerCacheTtlMs - source.idleMs);
    return resetInMs <= warmCeiling ? "grey_warm" : "switch_long";
  }

  if (resetInMs <= thresholds.interactiveColdWaitMs) return "wait_short";
  if (resetInMs <= thresholds.greyCeilingMs) return "grey_cold";
  return "switch_long";
}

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
    difficulty,
    topCandidate,
    admissibleCandidateIds,
    weakerCandidateIds,
    scarceStrongForEasyIds = [],
    resetAtMs,
    resetInMs,
    thresholds,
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
}

/**
 * Finding #8: Bounded durable wake when Top Supervisor fails/exhausts budget.
 * Re-evaluates at `min(sourceResetAtMs, nextUtcBudgetDayMs, nowMs + 60 m)`.
 */
export function computeBoundedL3RetryWakeMs(
  nowMs: number,
  sourceResetAtMs: number | null,
  nextUtcBudgetDayMs: number,
): number {
  const sixtyMin = nowMs + 60 * MIN;
  let due = Math.min(sixtyMin, nextUtcBudgetDayMs);
  if (sourceResetAtMs !== null && sourceResetAtMs > nowMs) {
    due = Math.min(due, sourceResetAtMs);
  }
  return Math.max(nowMs + 1_000, due);
}

/**
 * End-to-end pure switching policy evaluation for one session slot.
 */
export function evaluateSwitchStrategy(
  input: StrategyInput,
  thresholds: StrategyThresholds = DEFAULT_THRESHOLDS,
): StrategyDecision {
  const {
    nowMs,
    ownerId,
    rustDifficultyFloor,
    requestedDifficulty,
    source,
    hysteresis,
    candidates,
  } = input;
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
      rejectedReasons[candidate.agentId] = tier === "T4" ? "gated_tier_never_grantable" : "unmapped_model_tier";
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
  if (candidate.claudeObservationKey != null && candidate.claudeObservationKey !== "") return candidate.claudeObservationKey;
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
