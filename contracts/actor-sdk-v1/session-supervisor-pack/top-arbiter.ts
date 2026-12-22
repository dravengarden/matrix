/**
 * Pure facts-only request builder and strict response validator for the
 * configurable Top Supervisor (`supervisor.strategy_eval`, default DeepSeek API).
 *
 * Pure ES module (zero network I/O, zero credential reads, zero Node/Bun APIs).
 * Enforces Finding #3 (source-hold liveness recheck), Finding #4 (per-slot
 * admissible candidate sets, unique slot assignment, omitted slot = wait,
 * full policy recheck), and Finding #8 (bounded durable recovery wake).
 */

import {
  computeBoundedL3RetryWakeMs,
  type CandidateScarcity,
  type CapabilityTier,
  type DifficultyLevel,
  type RankedCandidate,
  type UrgencyLevel,
  type WaitZone,
} from "./strategy.ts";

/** Max serialized anonymized request payload size (4 KiB). */
export const MAX_ARBITER_REQUEST_BYTES = 4_096;
/** DeepSeek V4.1 Flash peak pricing from models/prices.toml ($/1M tokens). */
export const DEEPSEEK_FLASH_PEAK_INPUT_USD_PER_MTOK = 0.3;
export const DEEPSEEK_FLASH_PEAK_OUTPUT_USD_PER_MTOK = 1.2;
export const DEFAULT_ARBITER_MAX_OUTPUT_TOKENS = 256;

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
  readonly custody_family: string;
  readonly tier: CapabilityTier;
  readonly scarcity: CandidateScarcity;
  readonly min_remaining_pct: number;
  readonly earliest_reset_min: number | null;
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
  readonly allowedCandidateTokens: ReadonlySet<string>;
}

export interface CandidateTokenBinding {
  readonly candidateToken: string;
  readonly agentId: string;
  readonly agentRevision: number;
  readonly custodyFamily: string;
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
  readonly reasonCode: string;
}

export type ValidatedArbiterResult =
  | {
      readonly ok: true;
      readonly assignments: readonly ValidatedSlotAssignment[];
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
  "Never invent IDs, never assign a slot twice, never suggest tiers below rust_floor.",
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
  maxOutputTokens = DEFAULT_ARBITER_MAX_OUTPUT_TOKENS,
): number {
  const inputUsd = (estimatedInputTokens / 1_000_000) * DEEPSEEK_FLASH_PEAK_INPUT_USD_PER_MTOK;
  const outputUsd = (maxOutputTokens / 1_000_000) * DEEPSEEK_FLASH_PEAK_OUTPUT_USD_PER_MTOK;
  return inputUsd + outputUsd;
}

/**
 * Build a strictly anonymized facts-only request for `supervisor.strategy_eval`.
 * Real session IDs, account IDs, agent IDs, paths, prompts and credentials never
 * leave this boundary.
 */
export function buildTopArbiterRequest(
  slots: readonly ArbiterSlotInput[],
  nowMs: number,
  model = "deepseek-flash",
): BuiltArbiterRequest {
  if (slots.length === 0) {
    throw new Error("buildTopArbiterRequest requires at least one slot");
  }

  const candKeyToToken = new Map<string, string>();
  const candidatesByToken = new Map<string, CandidateTokenBinding>();
  const anonymizedCandidates: AnonymizedCandidateFact[] = [];

  const registerCandidate = (candidate: RankedCandidate): string => {
    const key = `${candidate.agentId}@${candidate.agentRevision}`;
    const existing = candKeyToToken.get(key);
    if (existing) return existing;
    const token = tokenIndex("cand", anonymizedCandidates.length);
    candKeyToToken.set(key, token);
    candidatesByToken.set(token, {
      candidateToken: token,
      agentId: candidate.agentId,
      agentRevision: candidate.agentRevision,
      custodyFamily: candidate.custodyFamily,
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
    });
    return token;
  };

  const slotsByToken = new Map<string, SlotTokenBinding>();
  const orderedSlotTokens: string[] = [];
  const anonymizedSlots: AnonymizedSlotFact[] = [];

  for (let i = 0; i < slots.length; i += 1) {
    const slot = slots[i]!;
    const slotToken = tokenIndex("slot", i);
    const allowedTokens: string[] = [];
    for (const candidate of slot.admissibleCandidates) {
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
    throw new Error(
      `anonymized arbiter payload (${payloadBytes} bytes) exceeds ${MAX_ARBITER_REQUEST_BYTES} byte limit`,
    );
  }

  const chatRequest: ArbiterChatRequest = {
    model,
    temperature: 0,
    max_tokens: DEFAULT_ARBITER_MAX_OUTPUT_TOKENS,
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
    maxEstimatedCostUsd: estimateArbiterCallMaxCostUsd(estimatedInputTokens),
  };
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
  // Support both raw JSON content (direct unit-test payload) and OpenAI chat-completions envelope.
  if (Array.isArray(parsed.choices)) {
    const first = parsed.choices[0];
    if (!isPlainObject(first) || !isPlainObject(first.message)) {
      return { ok: false, code: "missing_choice_message" };
    }
    const content = first.message.content;
    if (typeof content !== "string" || content.trim().length === 0) {
      return { ok: false, code: "empty_message_content" };
    }
    return { ok: true, content };
  }
  return { ok: true, content: rawBody };
}

/**
 * Strictly validate a Top Supervisor response against `tokenMap`.
 *
 * Enforces:
 * - transport/HTTP/budget failure -> deterministic bounded-wake fallback
 * - non-empty strict JSON with reason_code & confidence in [0, 1]
 * - unknown slot_token rejected
 * - duplicate slot_token rejected
 * - unknown candidate_token or candidate outside slot's allowed set rejected
 * - omitted slot deterministically resolves to `wait`
 * - optional full policy + live source-hold revalidation before reservation
 */
export function validateTopArbiterResponse(
  outcome: TopArbiterTransportOutcome,
  tokenMap: ArbiterTokenMap,
  context: {
    readonly nowMs: number;
    readonly sourceResetAtMs: number | null;
    readonly nextUtcBudgetDayMs: number;
    readonly recheckSlotPolicy?: PolicyRecheckFn;
  },
): ValidatedArbiterResult {
  const { nowMs, sourceResetAtMs, nextUtcBudgetDayMs, recheckSlotPolicy } = context;
  const reject = (code: string) => failClosed(code, nowMs, sourceResetAtMs, nextUtcBudgetDayMs);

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
  if (!nonEmptyString(body.reason_code)) return reject("missing_reason_code");
  if (
    typeof body.confidence !== "number" ||
    !Number.isFinite(body.confidence) ||
    body.confidence < 0 ||
    body.confidence > 1
  ) {
    return reject("invalid_confidence");
  }
  if (!Array.isArray(body.assignments)) return reject("missing_assignments_array");

  const shortRationale =
    typeof body.short_rationale === "string" ? body.short_rationale.trim().slice(0, 240) : "";

  const seenSlots = new Set<string>();
  const resolvedBySlot = new Map<string, ValidatedSlotAssignment>();

  for (const item of body.assignments) {
    if (!isPlainObject(item)) return reject("invalid_assignment_item");
    if (!nonEmptyString(item.slot_token)) return reject("missing_slot_token");
    const slotBinding = tokenMap.slotsByToken.get(item.slot_token);
    if (!slotBinding) return reject("unknown_slot_token");
    if (seenSlots.has(item.slot_token)) return reject("duplicate_slot_token");
    seenSlots.add(item.slot_token);

    const action = item.action;
    if (action !== "switch" && action !== "wait" && action !== "ask_owner") {
      return reject("invalid_assignment_action");
    }
    const itemReason = nonEmptyString(item.reason_code) ? item.reason_code : body.reason_code;

    let chosenCandidate: CandidateTokenBinding | null = null;
    if (action === "switch") {
      if (!nonEmptyString(item.candidate_token)) return reject("switch_missing_candidate_token");
      if (!slotBinding.allowedCandidateTokens.has(item.candidate_token)) {
        return reject("candidate_not_allowed_for_slot");
      }
      const boundCandidate = tokenMap.candidatesByToken.get(item.candidate_token);
      if (!boundCandidate) return reject("unknown_candidate_token");
      chosenCandidate = boundCandidate;
    } else if (item.candidate_token !== null && item.candidate_token !== undefined) {
      return reject("non_switch_unexpected_candidate_token");
    }

    if (recheckSlotPolicy) {
      const check = recheckSlotPolicy({
        binding: slotBinding,
        chosenCandidate,
        action,
      });
      if (!check.ok) return reject(check.rejectCode ?? "policy_recheck_failed");
    }

    resolvedBySlot.set(item.slot_token, {
      sessionId: slotBinding.sessionId,
      slotToken: item.slot_token,
      action,
      agentId: chosenCandidate?.agentId ?? null,
      agentRevision: chosenCandidate?.agentRevision ?? null,
      reasonCode: itemReason,
    });
  }

  // Finding #4: An omitted slot deterministically means "wait".
  const assignments: ValidatedSlotAssignment[] = [];
  for (const slotToken of tokenMap.orderedSlotTokens) {
    const existing = resolvedBySlot.get(slotToken);
    if (existing) {
      assignments.push(existing);
    } else {
      const slotBinding = tokenMap.slotsByToken.get(slotToken)!;
      assignments.push({
        sessionId: slotBinding.sessionId,
        slotToken,
        action: "wait",
        agentId: null,
        agentRevision: null,
        reasonCode: "omitted_slot_wait",
      });
    }
  }

  return {
    ok: true,
    assignments,
    reasonCode: body.reason_code,
    confidence: body.confidence,
    shortRationale,
  };
}
