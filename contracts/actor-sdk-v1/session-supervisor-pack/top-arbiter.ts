/**
 * Pure facts-only request builder and strict response validator for the
 * configurable Top Supervisor (`supervisor.strategy_eval`, default DeepSeek API).
 *
 * Pure ES module (zero network I/O, zero credential reads, zero Node/Bun APIs).
 * Enforces:
 * - cross-slot shared limits (<= 1 Claude switch per account+observation;
 *   per-account headroom caps) and incremental `acceptedSoFar` rechecks
 * - mandatory live `recheckSlotPolicy` (compile-time and runtime)
 * - max 6 slots per request & <= 4 KiB payload splitting (never dropping slots)
 * - slot-scaled `max_tokens` included in cost estimates
 * - strict `reason_code` validation (`^[a-z0-9_]{1,64}$`)
 */

import {
  computeBoundedL3RetryWakeMs,
  isAllowedCustodyFamily,
  tierForDifficulty,
  type AcceptedTickAssignment,
  type CandidateScarcity,
  type CapabilityTier,
  type CustodyFamily,
  type DifficultyLevel,
  type RankedCandidate,
  type UrgencyLevel,
  type WaitZone,
} from "./strategy.ts";

export type { AcceptedTickAssignment };

const TIER_RANK: Readonly<Record<CapabilityTier, number>> = { T1: 1, T2: 2, T3: 3 };

class ArbiterPayloadTooLargeError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "ArbiterPayloadTooLargeError";
  }
}

function isCandidateForbiddenForSlot(
  candidate: { readonly tier: CapabilityTier; readonly scarcity: CandidateScarcity },
  rustFloor: DifficultyLevel,
  effectiveDifficulty: DifficultyLevel,
): string | null {
  if (TIER_RANK[candidate.tier] < TIER_RANK[tierForDifficulty(rustFloor)]) {
    return "below_difficulty_floor";
  }
  if (
    effectiveDifficulty === "easy" &&
    candidate.tier === "T3" &&
    (candidate.scarcity === "scarce_weekly" || candidate.scarcity === "paid_api")
  ) {
    return "scarce_strong_blocked_for_easy";
  }
  return null;
}

/** Max serialized anonymized request payload size (4 KiB). */
export const MAX_ARBITER_REQUEST_BYTES = 4_096;
/** Max slots packed into a single Top Supervisor request; larger outages split. */
export const MAX_SLOTS_PER_ARBITER_REQUEST = 6;
/** Output token scaling: base envelope + per-slot JSON allowance, capped at 512. */
export const ARBITER_BASE_OUTPUT_TOKENS = 96;
export const ARBITER_PER_SLOT_OUTPUT_TOKENS = 48;
export const MAX_ARBITER_OUTPUT_TOKENS = 512;
/** Strict identifier grammar for `reason_code` stored in receipts & notices. */
export const ARBITER_REASON_CODE_PATTERN: RegExp = /^[a-z0-9_]{1,64}$/;

/** DeepSeek V4.1 Flash peak pricing from models/prices.toml ($/1M tokens). */
export const DEEPSEEK_FLASH_PEAK_INPUT_USD_PER_MTOK = 0.3;
export const DEEPSEEK_FLASH_PEAK_OUTPUT_USD_PER_MTOK = 1.2;

export function computeArbiterMaxTokens(slotCount: number): number {
  const clamped = Math.max(1, Math.floor(slotCount));
  return Math.min(
    MAX_ARBITER_OUTPUT_TOKENS,
    ARBITER_BASE_OUTPUT_TOKENS + clamped * ARBITER_PER_SLOT_OUTPUT_TOKENS,
  );
}

export interface ArbiterSlotInput {
  readonly sessionId: string;
  readonly outageId: string;
  readonly sourceCauseEpoch: string;
  readonly sourceResetAtMs: number | null;
  readonly rustDifficultyFloor: DifficultyLevel;
  readonly effectiveDifficulty: DifficultyLevel;
  readonly urgency: UrgencyLevel;
  readonly waitZone: WaitZone;
  readonly contextBucket: "small" | "large_warm" | "large_cold";
  readonly switchesSoFar: number;
  readonly admissibleCandidates: readonly RankedCandidate[];
}

export interface AnonymizedCandidateFact {
  readonly candidate_token: string;
  readonly custody_family: CustodyFamily;
  readonly tier: CapabilityTier;
  readonly scarcity: CandidateScarcity;
  readonly min_remaining_pct: number;
  readonly earliest_reset_min: number | null;
  readonly max_slots_in_batch: number | null;
}

export interface AnonymizedSlotFact {
  readonly slot_token: string;
  readonly difficulty: DifficultyLevel;
  readonly rust_floor: DifficultyLevel;
  readonly urgency: UrgencyLevel;
  readonly wait_zone: WaitZone;
  readonly context_bucket: "small" | "large_warm" | "large_cold";
  readonly source_reset_min: number | null;
  readonly switches_so_far: number;
  readonly allowed_candidate_tokens: readonly string[];
}

export interface AnonymizedArbiterPayload {
  readonly schema: "supervisor.strategy_eval.v1";
  readonly slots: readonly AnonymizedSlotFact[];
  readonly candidates: readonly AnonymizedCandidateFact[];
}

export interface ArbiterChatRequest {
  readonly model: string;
  readonly temperature: 0;
  readonly max_tokens: number;
  readonly thinking: { readonly type: "disabled" };
  readonly response_format: { readonly type: "json_object" };
  readonly messages: readonly [
    { readonly role: "system"; readonly content: string },
    { readonly role: "user"; readonly content: string },
  ];
}

export interface SlotTokenBinding {
  readonly slotToken: string;
  readonly sessionId: string;
  readonly outageId: string;
  readonly sourceCauseEpoch: string;
  readonly sourceResetAtMs: number | null;
  readonly rustDifficultyFloor: DifficultyLevel;
  readonly effectiveDifficulty: DifficultyLevel;
  readonly allowedCandidateTokens: ReadonlySet<string>;
}

export interface CandidateTokenBinding {
  readonly candidateToken: string;
  readonly agentId: string;
  readonly agentRevision: number;
  readonly custodyFamily: CustodyFamily;
  readonly accountId: string;
  readonly observationKey: string | null;
  readonly maxAssignmentsInReply: number;
  readonly tier: CapabilityTier;
  readonly scarcity: CandidateScarcity;
}

export interface ArbiterTokenMap {
  readonly slotsByToken: ReadonlyMap<string, SlotTokenBinding>;
  readonly candidatesByToken: ReadonlyMap<string, CandidateTokenBinding>;
  readonly orderedSlotTokens: readonly string[];
}

export interface BuiltArbiterRequest {
  readonly payload: AnonymizedArbiterPayload;
  readonly chatRequest: ArbiterChatRequest;
  readonly tokenMap: ArbiterTokenMap;
  readonly payloadBytes: number;
  readonly estimatedInputTokens: number;
  readonly maxEstimatedCostUsd: number;
}

export type TopArbiterTransportOutcome =
  | { readonly kind: "http_ok"; readonly status: 200; readonly rawBody: string }
  | { readonly kind: "http_error"; readonly status: number; readonly code?: string }
  | { readonly kind: "timeout" }
  | { readonly kind: "network_error"; readonly detail: string }
  | { readonly kind: "budget_exhausted" };

export interface ValidatedSlotAssignment {
  readonly sessionId: string;
  readonly slotToken: string;
  readonly action: "switch" | "wait" | "ask_owner";
  readonly agentId: string | null;
  readonly agentRevision: number | null;
  readonly accountId: string | null;
  readonly custodyFamily: CustodyFamily | null;
  readonly observationKey: string | null;
  readonly reasonCode: string;
}

export type ValidatedArbiterResult =
  | {
      readonly ok: true;
      readonly assignments: readonly ValidatedSlotAssignment[];
      /** Cumulative accepted switches in this tick (prior L1/L3 + this reply), ready to pass to the next split batch. */
      readonly acceptedAssignments: readonly AcceptedTickAssignment[];
      readonly reasonCode: string;
      readonly confidence: number;
      readonly shortRationale: string;
    }
  | {
      readonly ok: false;
      readonly fallbackAction: "pause_wait_notify";
      readonly failureCode: string;
      readonly boundedWakeAtMs: number;
      readonly manualResumeAllowed: true;
    };

export interface PolicyRecheckInput {
  readonly binding: SlotTokenBinding;
  readonly chosenCandidate: CandidateTokenBinding | null;
  readonly action: "switch" | "wait" | "ask_owner";
  /** Switches already accepted in this tick (L1 decisions, earlier split replies, and earlier items in this reply). */
  readonly acceptedSoFar: readonly AcceptedTickAssignment[];
}

export type PolicyRecheckFn = (check: PolicyRecheckInput) => {
  readonly ok: boolean;
  readonly rejectCode?: string;
};

const SYSTEM_PROMPT = [
  "You are the Matrix Top Supervisor switching arbiter.",
  "Input contains anonymized slot_tokens and candidate_tokens only.",
  "For each slot_token choose action in {switch, wait, ask_owner}.",
  "If action is switch, candidate_token MUST come from that slot's allowed_candidate_tokens.",
  "Respect max_slots_in_batch (at most 1 anthropic switch per account observation).",
  "Never invent IDs, never assign a slot twice, never suggest tiers below rust_floor.",
  "Use lowercase [a-z0-9_] reason_code (1..64 chars).",
  'Respond with strict JSON only: {"assignments":[{"slot_token":"slot_01","action":"switch|wait|ask_owner","candidate_token":"cand_01"|null,"reason_code":"..."}],"reason_code":"...","confidence":0.0,"short_rationale":"..."}',
].join(" ");

function tokenIndex(prefix: string, index: number): string {
  return `${prefix}_${String(index + 1).padStart(2, "0")}`;
}

function estimateTokensFromBytes(bytes: number): number {
  return Math.max(1, Math.ceil(bytes / 3.5));
}

export function estimateArbiterCallMaxCostUsd(
  estimatedInputTokens: number,
  maxOutputTokens: number,
): number {
  const inputUsd = (estimatedInputTokens / 1_000_000) * DEEPSEEK_FLASH_PEAK_INPUT_USD_PER_MTOK;
  const outputUsd = (maxOutputTokens / 1_000_000) * DEEPSEEK_FLASH_PEAK_OUTPUT_USD_PER_MTOK;
  return inputUsd + outputUsd;
}

/**
 * Build one strictly anonymized facts-only request for `supervisor.strategy_eval`
 * (`<= MAX_SLOTS_PER_ARBITER_REQUEST` slots and `<= MAX_ARBITER_REQUEST_BYTES`).
 * For larger outages call `buildTopArbiterRequests` to split without dropping slots.
 */
export function buildTopArbiterRequest(
  slots: readonly ArbiterSlotInput[],
  nowMs: number,
  model = "deepseek-flash",
): BuiltArbiterRequest {
  if (slots.length === 0) {
    throw new Error("buildTopArbiterRequest requires at least one slot");
  }
  if (slots.length > MAX_SLOTS_PER_ARBITER_REQUEST) {
    throw new Error(
      `slot count (${slots.length}) exceeds MAX_SLOTS_PER_ARBITER_REQUEST (${MAX_SLOTS_PER_ARBITER_REQUEST}); use buildTopArbiterRequests to split`,
    );
  }

  const candKeyToToken = new Map<string, string>();
  const candidatesByToken = new Map<string, CandidateTokenBinding>();
  const anonymizedCandidates: AnonymizedCandidateFact[] = [];

  const registerCandidate = (candidate: RankedCandidate): string => {
    // Finding 12: Refuse any custody_family outside the closed allowlist before serializing.
    if (!isAllowedCustodyFamily(candidate.custodyFamily)) {
      throw new Error(
        `custody_family outside closed allowlist: ${String(candidate.custodyFamily)}`,
      );
    }
    const key = `${candidate.agentId}@${candidate.agentRevision}`;
    const existing = candKeyToToken.get(key);
    if (existing !== undefined) return existing;
    const token = tokenIndex("cand", anonymizedCandidates.length);
    candKeyToToken.set(key, token);
    const maxAssignmentsInReply =
      candidate.custodyFamily === "anthropic"
        ? 1
        : (candidate.maxConcurrentAssignments ?? Number.MAX_SAFE_INTEGER);
    candidatesByToken.set(token, {
      candidateToken: token,
      agentId: candidate.agentId,
      agentRevision: candidate.agentRevision,
      custodyFamily: candidate.custodyFamily,
      accountId: candidate.accountId,
      observationKey: candidate.observationKey ?? null,
      maxAssignmentsInReply,
      tier: candidate.tier,
      scarcity: candidate.scarcity,
    });
    anonymizedCandidates.push({
      candidate_token: token,
      custody_family: candidate.custodyFamily,
      tier: candidate.tier,
      scarcity: candidate.scarcity,
      min_remaining_pct: Math.round(candidate.minRemainingPct),
      earliest_reset_min:
        candidate.earliestResetInMs < Number.MAX_SAFE_INTEGER
          ? Math.max(0, Math.round(candidate.earliestResetInMs / 60_000))
          : null,
      max_slots_in_batch:
        maxAssignmentsInReply < Number.MAX_SAFE_INTEGER ? maxAssignmentsInReply : null,
    });
    return token;
  };

  const slotsByToken = new Map<string, SlotTokenBinding>();
  const orderedSlotTokens: string[] = [];
  const anonymizedSlots: AnonymizedSlotFact[] = [];

  for (const [i, slot] of slots.entries()) {
    const slotToken = tokenIndex("slot", i);
    const allowedTokens: string[] = [];
    for (const candidate of slot.admissibleCandidates) {
      // Finding 12: Validate closed custody_family even for candidates that get filtered.
      if (!isAllowedCustodyFamily(candidate.custodyFamily)) {
        throw new Error(
          `custody_family outside closed allowlist: ${String(candidate.custodyFamily)}`,
        );
      }
      // Finding 9: Strip forbidden candidates (below rust_floor or easy + scarce/paid T3).
      if (
        isCandidateForbiddenForSlot(
          candidate,
          slot.rustDifficultyFloor,
          slot.effectiveDifficulty,
        ) !== null
      ) {
        continue;
      }
      allowedTokens.push(registerCandidate(candidate));
    }
    orderedSlotTokens.push(slotToken);
    slotsByToken.set(slotToken, {
      slotToken,
      sessionId: slot.sessionId,
      outageId: slot.outageId,
      sourceCauseEpoch: slot.sourceCauseEpoch,
      sourceResetAtMs: slot.sourceResetAtMs,
      rustDifficultyFloor: slot.rustDifficultyFloor,
      effectiveDifficulty: slot.effectiveDifficulty,
      allowedCandidateTokens: new Set(allowedTokens),
    });
    anonymizedSlots.push({
      slot_token: slotToken,
      difficulty: slot.effectiveDifficulty,
      rust_floor: slot.rustDifficultyFloor,
      urgency: slot.urgency,
      wait_zone: slot.waitZone,
      context_bucket: slot.contextBucket,
      source_reset_min:
        slot.sourceResetAtMs !== null && slot.sourceResetAtMs > nowMs
          ? Math.round((slot.sourceResetAtMs - nowMs) / 60_000)
          : null,
      switches_so_far: slot.switchesSoFar,
      allowed_candidate_tokens: allowedTokens,
    });
  }

  const payload: AnonymizedArbiterPayload = {
    schema: "supervisor.strategy_eval.v1",
    slots: anonymizedSlots,
    candidates: anonymizedCandidates,
  };
  const serializedPayload = JSON.stringify(payload);
  const payloadBytes = new TextEncoder().encode(serializedPayload).byteLength;
  if (payloadBytes > MAX_ARBITER_REQUEST_BYTES) {
    throw new ArbiterPayloadTooLargeError(
      `anonymized arbiter payload (${payloadBytes} bytes) exceeds ${MAX_ARBITER_REQUEST_BYTES} byte limit`,
    );
  }

  const maxTokens = computeArbiterMaxTokens(slots.length);
  const chatRequest: ArbiterChatRequest = {
    model,
    temperature: 0,
    max_tokens: maxTokens,
    thinking: { type: "disabled" },
    response_format: { type: "json_object" },
    messages: [
      { role: "system", content: SYSTEM_PROMPT },
      { role: "user", content: serializedPayload },
    ],
  };

  const totalInputBytes = new TextEncoder().encode(SYSTEM_PROMPT).byteLength + payloadBytes + 64;
  const estimatedInputTokens = estimateTokensFromBytes(totalInputBytes);

  return {
    payload,
    chatRequest,
    tokenMap: { slotsByToken, candidatesByToken, orderedSlotTokens },
    payloadBytes,
    estimatedInputTokens,
    maxEstimatedCostUsd: estimateArbiterCallMaxCostUsd(estimatedInputTokens, maxTokens),
  };
}

/**
 * Fix 2c & 2d: Split arbitrary slot lists into ordered Top Supervisor requests,
 * each obeying `<= MAX_SLOTS_PER_ARBITER_REQUEST` (6) and
 * `<= MAX_ARBITER_REQUEST_BYTES` (4 KiB). Never silently drops any slot.
 */
export function buildTopArbiterRequests(
  slots: readonly ArbiterSlotInput[],
  nowMs: number,
  model = "deepseek-flash",
): readonly BuiltArbiterRequest[] {
  if (slots.length === 0) {
    throw new Error("buildTopArbiterRequests requires at least one slot");
  }
  const built: BuiltArbiterRequest[] = [];
  let current: ArbiterSlotInput[] = [];
  let currentBuilt: BuiltArbiterRequest | null = null;

  for (const slot of slots) {
    const candidateBatch = [...current, slot];
    if (candidateBatch.length <= MAX_SLOTS_PER_ARBITER_REQUEST) {
      try {
        currentBuilt = buildTopArbiterRequest(candidateBatch, nowMs, model);
        current = candidateBatch;
        continue;
      } catch (error) {
        if (!(error instanceof ArbiterPayloadTooLargeError)) {
          throw error;
        }
        // Exceeded 4 KiB payload limit with this slot; flush current batch and start a new one.
      }
    }
    if (currentBuilt !== null) {
      built.push(currentBuilt);
    }
    // Single slot must fit on its own; never silently drop it.
    current = [slot];
    currentBuilt = buildTopArbiterRequest(current, nowMs, model);
  }
  if (currentBuilt !== null) {
    built.push(currentBuilt);
  }
  return built;
}

function failClosed(
  failureCode: string,
  nowMs: number,
  sourceResetAtMs: number | null,
  nextUtcBudgetDayMs: number,
): ValidatedArbiterResult {
  return {
    ok: false,
    fallbackAction: "pause_wait_notify",
    failureCode,
    boundedWakeAtMs: computeBoundedL3RetryWakeMs(nowMs, sourceResetAtMs, nextUtcBudgetDayMs),
    manualResumeAllowed: true,
  };
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function nonEmptyString(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0;
}

export function isValidReasonCode(value: unknown): value is string {
  return typeof value === "string" && ARBITER_REASON_CODE_PATTERN.test(value);
}

function extractMessageContent(
  rawBody: string,
): { readonly ok: true; readonly content: string } | { readonly ok: false; readonly code: string } {
  if (rawBody.trim().length === 0) return { ok: false, code: "empty_response_body" };
  let parsed: unknown;
  try {
    parsed = JSON.parse(rawBody);
  } catch {
    return { ok: false, code: "malformed_outer_json" };
  }
  if (!isPlainObject(parsed)) return { ok: false, code: "invalid_outer_shape" };
  if (Array.isArray(parsed["choices"])) {
    const first: unknown = parsed["choices"][0];
    if (!isPlainObject(first) || !isPlainObject(first["message"])) {
      return { ok: false, code: "missing_choice_message" };
    }
    const content = first["message"]["content"];
    if (typeof content !== "string" || content.trim().length === 0) {
      return { ok: false, code: "empty_message_content" };
    }
    return { ok: true, content };
  }
  return { ok: true, content: rawBody };
}

interface SeededTickState {
  readonly claudeObsCounts: Map<string, number>;
  readonly accountSlotCounts: Map<string, number>;
  readonly seenSwitchedSessions: Set<string>;
  readonly acceptedSoFar: AcceptedTickAssignment[];
}

function seedTickState(
  priorAcceptedAssignments: unknown,
):
  | { readonly ok: true; readonly state: SeededTickState }
  | { readonly ok: false; readonly code: string } {
  if (!Array.isArray(priorAcceptedAssignments)) {
    return { ok: false, code: "missing_prior_accepted_assignments" };
  }
  const claudeObsCounts = new Map<string, number>();
  const accountSlotCounts = new Map<string, number>();
  const seenSwitchedSessions = new Set<string>();
  const acceptedSoFar: AcceptedTickAssignment[] = [];

  for (const raw of priorAcceptedAssignments) {
    if (!isPlainObject(raw)) return { ok: false, code: "invalid_prior_accepted_assignment" };
    if (
      !nonEmptyString(raw["sessionId"]) ||
      !nonEmptyString(raw["agentId"]) ||
      !nonEmptyString(raw["accountId"]) ||
      typeof raw["agentRevision"] !== "number" ||
      !Number.isSafeInteger(raw["agentRevision"]) ||
      raw["agentRevision"] < 0 ||
      !isAllowedCustodyFamily(raw["custodyFamily"]) ||
      (raw["observationKey"] !== null && typeof raw["observationKey"] !== "string") ||
      (raw["source"] !== "l1" && raw["source"] !== "l3")
    ) {
      return { ok: false, code: "invalid_prior_accepted_assignment" };
    }
    const entry: AcceptedTickAssignment = {
      sessionId: raw["sessionId"],
      agentId: raw["agentId"],
      agentRevision: raw["agentRevision"],
      accountId: raw["accountId"],
      custodyFamily: raw["custodyFamily"],
      observationKey: raw["observationKey"],
      source: raw["source"],
    };
    seenSwitchedSessions.add(entry.sessionId);
    const acctKey = `${entry.custodyFamily}:${entry.accountId}`;
    accountSlotCounts.set(acctKey, (accountSlotCounts.get(acctKey) ?? 0) + 1);
    if (entry.custodyFamily === "anthropic") {
      const obsKey = `${entry.accountId}:${entry.observationKey ?? "current"}`;
      claudeObsCounts.set(obsKey, (claudeObsCounts.get(obsKey) ?? 0) + 1);
    }
    acceptedSoFar.push(entry);
  }
  return {
    ok: true,
    state: { claudeObsCounts, accountSlotCounts, seenSwitchedSessions, acceptedSoFar },
  };
}

/**
 * Strictly validate a Top Supervisor response against `tokenMap`.
 *
 * Enforces:
 * - required `recheckSlotPolicy` and `priorAcceptedAssignments` (compile-time & runtime)
 * - transport/HTTP/budget failure -> deterministic bounded-wake fallback
 * - strict JSON with `[a-z0-9_]{1,64}` reason_code & confidence in [0, 1]
 * - unknown/duplicate slot_token rejected; unknown/cross-slot candidate rejected
 * - tick-wide shared limits seeded from L1 & earlier split replies:
 *   <= 1 Claude assignment per account+observation and <= `maxAssignmentsInReply`
 *   per account; passes cumulative `acceptedSoFar` to recheck and returns
 *   updated `acceptedAssignments` for the next split reply
 * - omitted slot deterministically resolves to `wait`
 */
export function validateTopArbiterResponse(
  outcome: TopArbiterTransportOutcome,
  tokenMap: ArbiterTokenMap,
  context: {
    readonly nowMs: number;
    readonly sourceResetAtMs: number | null;
    readonly nextUtcBudgetDayMs: number;
    /** Required tick-wide accepted switches so far (L1 + earlier split replies). */
    readonly priorAcceptedAssignments: readonly AcceptedTickAssignment[];
    readonly recheckSlotPolicy: PolicyRecheckFn;
  },
): ValidatedArbiterResult {
  const {
    nowMs,
    sourceResetAtMs,
    nextUtcBudgetDayMs,
    priorAcceptedAssignments,
    recheckSlotPolicy,
  } = context;
  const reject = (code: string) => failClosed(code, nowMs, sourceResetAtMs, nextUtcBudgetDayMs);

  // Fix 2b: Mandatory live policy recheck even for untyped callers.
  if (typeof recheckSlotPolicy !== "function") {
    return reject("missing_policy_recheck");
  }
  // Cross-batch & L1+L3 gap: Mandatory prior tick accepted assignments.
  const seeded = seedTickState(priorAcceptedAssignments);
  if (!seeded.ok) {
    return reject(seeded.code);
  }
  const { claudeObsCounts, accountSlotCounts, seenSwitchedSessions, acceptedSoFar } = seeded.state;

  switch (outcome.kind) {
    case "timeout":
      return reject("arbiter_timeout");
    case "budget_exhausted":
      return reject("arbiter_budget_exhausted");
    case "network_error":
      return reject("arbiter_network_error");
    case "http_error":
      if (outcome.status === 402) return reject("arbiter_insufficient_balance");
      if (outcome.status === 401 || outcome.status === 403) return reject("arbiter_auth_rejected");
      if (outcome.status === 429) return reject("arbiter_rate_limited");
      return reject(`arbiter_http_${outcome.status}`);
    case "http_ok":
      break;
  }

  const extracted = extractMessageContent(outcome.rawBody);
  if (!extracted.ok) return reject(extracted.code);

  let body: unknown;
  try {
    body = JSON.parse(extracted.content);
  } catch {
    return reject("malformed_decision_json");
  }
  if (!isPlainObject(body)) return reject("invalid_decision_root");
  if (!nonEmptyString(body["reason_code"])) return reject("missing_reason_code");
  if (!isValidReasonCode(body["reason_code"])) return reject("invalid_reason_code");
  if (
    typeof body["confidence"] !== "number" ||
    !Number.isFinite(body["confidence"]) ||
    body["confidence"] < 0 ||
    body["confidence"] > 1
  ) {
    return reject("invalid_confidence");
  }
  if (!Array.isArray(body["assignments"])) return reject("missing_assignments_array");

  const shortRationale =
    typeof body["short_rationale"] === "string" ? body["short_rationale"].trim().slice(0, 240) : "";

  const seenSlots = new Set<string>();
  const resolvedBySlot = new Map<string, ValidatedSlotAssignment>();

  for (const item of body["assignments"]) {
    if (!isPlainObject(item)) return reject("invalid_assignment_item");
    if (!nonEmptyString(item["slot_token"])) return reject("missing_slot_token");
    const slotBinding = tokenMap.slotsByToken.get(item["slot_token"]);
    if (slotBinding === undefined) return reject("unknown_slot_token");
    if (seenSlots.has(item["slot_token"])) return reject("duplicate_slot_token");
    seenSlots.add(item["slot_token"]);

    const action = item["action"];
    if (action !== "switch" && action !== "wait" && action !== "ask_owner") {
      return reject("invalid_assignment_action");
    }
    if (item["reason_code"] !== undefined && item["reason_code"] !== null) {
      if (!isValidReasonCode(item["reason_code"])) return reject("invalid_assignment_reason_code");
    }
    const itemReason = isValidReasonCode(item["reason_code"]) ? item["reason_code"] : body["reason_code"];

    let chosenCandidate: CandidateTokenBinding | null = null;
    if (action === "switch") {
      if (seenSwitchedSessions.has(slotBinding.sessionId)) {
        return reject("duplicate_session_switch_in_tick");
      }
      if (!nonEmptyString(item["candidate_token"])) return reject("switch_missing_candidate_token");
      if (!slotBinding.allowedCandidateTokens.has(item["candidate_token"])) {
        return reject("candidate_not_allowed_for_slot");
      }
      const boundCandidate = tokenMap.candidatesByToken.get(item["candidate_token"]);
      if (boundCandidate === undefined) return reject("unknown_candidate_token");
      // Finding 12 & Finding 9 defense-in-depth recheck inside validator.
      if (!isAllowedCustodyFamily(boundCandidate.custodyFamily)) {
        return reject("unknown_custody_family");
      }
      const forbiddenCode = isCandidateForbiddenForSlot(
        boundCandidate,
        slotBinding.rustDifficultyFloor,
        slotBinding.effectiveDifficulty,
      );
      if (forbiddenCode !== null) {
        return reject(forbiddenCode);
      }
      chosenCandidate = boundCandidate;

      // Cross-slot, cross-batch & L1+L3 shared limits enforced directly inside the validator.
      if (chosenCandidate.custodyFamily === "anthropic") {
        const obsKey = `${chosenCandidate.accountId}:${chosenCandidate.observationKey ?? "current"}`;
        if ((claudeObsCounts.get(obsKey) ?? 0) >= 1) {
          return reject("claude_observation_limit_exceeded");
        }
      }
      const acctKey = `${chosenCandidate.custodyFamily}:${chosenCandidate.accountId}`;
      if ((accountSlotCounts.get(acctKey) ?? 0) >= chosenCandidate.maxAssignmentsInReply) {
        return reject("account_shared_limit_exceeded");
      }
    } else if (item["candidate_token"] !== null && item["candidate_token"] !== undefined) {
      return reject("non_switch_unexpected_candidate_token");
    }

    const check = recheckSlotPolicy({
      binding: slotBinding,
      chosenCandidate,
      action,
      acceptedSoFar: [...acceptedSoFar],
    });
    if (!check.ok) return reject(check.rejectCode ?? "policy_recheck_failed");

    const assignment: ValidatedSlotAssignment = {
      sessionId: slotBinding.sessionId,
      slotToken: item["slot_token"],
      action,
      agentId: chosenCandidate?.agentId ?? null,
      agentRevision: chosenCandidate?.agentRevision ?? null,
      accountId: chosenCandidate?.accountId ?? null,
      custodyFamily: chosenCandidate?.custodyFamily ?? null,
      observationKey: chosenCandidate?.observationKey ?? null,
      reasonCode: itemReason,
    };
    if (chosenCandidate !== null) {
      seenSwitchedSessions.add(slotBinding.sessionId);
      if (chosenCandidate.custodyFamily === "anthropic") {
        const obsKey = `${chosenCandidate.accountId}:${chosenCandidate.observationKey ?? "current"}`;
        claudeObsCounts.set(obsKey, (claudeObsCounts.get(obsKey) ?? 0) + 1);
      }
      const acctKey = `${chosenCandidate.custodyFamily}:${chosenCandidate.accountId}`;
      accountSlotCounts.set(acctKey, (accountSlotCounts.get(acctKey) ?? 0) + 1);
      acceptedSoFar.push({
        sessionId: slotBinding.sessionId,
        agentId: chosenCandidate.agentId,
        agentRevision: chosenCandidate.agentRevision,
        accountId: chosenCandidate.accountId,
        custodyFamily: chosenCandidate.custodyFamily,
        observationKey: chosenCandidate.observationKey,
        source: "l3",
      });
    }
    resolvedBySlot.set(item["slot_token"], assignment);
  }

  const assignments: ValidatedSlotAssignment[] = [];
  for (const slotToken of tokenMap.orderedSlotTokens) {
    const existing = resolvedBySlot.get(slotToken);
    if (existing !== undefined) {
      assignments.push(existing);
    } else {
      const slotBinding = tokenMap.slotsByToken.get(slotToken);
      if (slotBinding === undefined) return reject("unknown_slot_token");
      assignments.push({
        sessionId: slotBinding.sessionId,
        slotToken,
        action: "wait",
        agentId: null,
        agentRevision: null,
        accountId: null,
        custodyFamily: null,
        observationKey: null,
        reasonCode: "omitted_slot_wait",
      });
    }
  }

  return {
    ok: true,
    assignments,
    acceptedAssignments: [...acceptedSoFar],
    reasonCode: body["reason_code"],
    confidence: body["confidence"],
    shortRationale,
  };
}
