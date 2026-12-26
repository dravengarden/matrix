/**
 * Pure exhaustive switching-strategy policy for `session-supervisor`.
 *
 * Pure ES module (no host/Node/Bun globals) so it runs identically inside
 * `workerd` Pack actors and offline R0 replay. Every threshold without direct
 * measurement is parameterized in `StrategyThresholds` and tagged as an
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
  /** [ASSUMPTION] Claude 5h & 7d remaining headroom floors (25% / 20%). */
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
  readonly requestedDifficulty?: DifficultyLevel | undefined;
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
