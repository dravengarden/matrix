import {
  ActorSdkValidationError,
  validateIdentifier,
  validateNonnegativeInteger,
} from "../transition.ts";

export const DEFAULT_RATE_LIMIT_MS = 3_600_000;
export const MAX_QUOTA_RESET_MS = 8 * 86_400_000;

/** One actor per account. Keep expired deadlines until the first probe confirms recovery. */
export interface QuotaHoldState {
  readonly accountId: string;
  readonly holds: Readonly<Record<string, number>>;
  readonly accountWideHoldUntilMs: number | null;
}

export function initialQuotaState(accountId: string): QuotaHoldState {
  validateIdentifier("accountId", accountId);
  return { accountId, holds: {}, accountWideHoldUntilMs: null };
}

export function normalizeResetAtMs(nowMs: number, reportedResetAtMs?: number | null): number {
  validateNonnegativeInteger("nowMs", nowMs);
  if (reportedResetAtMs != null) {
    validateNonnegativeInteger("reportedResetAtMs", reportedResetAtMs);
    if (reportedResetAtMs <= nowMs)
      throw new ActorSdkValidationError("reportedResetAtMs", "be in the future", reportedResetAtMs);
    if (reportedResetAtMs - nowMs <= MAX_QUOTA_RESET_MS) return reportedResetAtMs;
  }
  const fallback = nowMs + DEFAULT_RATE_LIMIT_MS;
  validateNonnegativeInteger("resetAtMs", fallback);
  return fallback;
}

function groupDeadline(state: QuotaHoldState, group: string): number | null {
  validateIdentifier("quotaGroup", group);
  return Object.hasOwn(state.holds, group) ? state.holds[group] : null;
}

export function recordGroupRateLimit(
  state: QuotaHoldState,
  group: string,
  nowMs: number,
  reportedResetAtMs?: number | null,
): QuotaHoldState {
  const resetAtMs = Math.max(
    groupDeadline(state, group) ?? 0,
    normalizeResetAtMs(nowMs, reportedResetAtMs),
  );
  return { ...state, holds: { ...state.holds, [group]: resetAtMs } };
}

export function recordAccountWideLimit(
  state: QuotaHoldState,
  nowMs: number,
  reportedResetAtMs?: number | null,
): QuotaHoldState {
  const resetAtMs = normalizeResetAtMs(nowMs, reportedResetAtMs);
  return {
    ...state,
    accountWideHoldUntilMs: Math.max(state.accountWideHoldUntilMs ?? 0, resetAtMs),
  };
}

export type DispatchEligibility =
  | { readonly eligible: true }
  | { readonly eligible: false; readonly untilMs: number };

export function evaluateDispatchEligibility(
  state: QuotaHoldState,
  modelGroup: string | null,
  nowMs: number,
): DispatchEligibility {
  validateNonnegativeInteger("nowMs", nowMs);
  const accountDeadline = state.accountWideHoldUntilMs;
  if (accountDeadline !== null && accountDeadline > nowMs)
    return { eligible: false, untilMs: accountDeadline };

  let untilMs = 0;
  if (modelGroup !== null) {
    untilMs = groupDeadline(state, modelGroup) ?? 0;
  } else {
    for (const reset of Object.values(state.holds)) untilMs = Math.max(untilMs, reset);
  }
  return untilMs > nowMs ? { eligible: false, untilMs } : { eligible: true };
}

/** null here explicitly targets the account-wide limit. Ignore stale wakes after an extension. */
export function onPostExpiryDispatchResult(
  state: QuotaHoldState,
  group: string | null,
  nowMs: number,
  usageStillExhausted: boolean,
  reportedResetAtMs?: number | null,
): QuotaHoldState {
  validateNonnegativeInteger("nowMs", nowMs);
  const deadline = group === null ? state.accountWideHoldUntilMs : groupDeadline(state, group);
  if (deadline === null || deadline > nowMs) return state;
  if (usageStillExhausted)
    return group === null
      ? recordAccountWideLimit(state, nowMs, reportedResetAtMs)
      : recordGroupRateLimit(state, group, nowMs, reportedResetAtMs);
  if (group === null) return { ...state, accountWideHoldUntilMs: null };
  const { [group]: expired, ...holds } = state.holds;
  return { ...state, holds };
}
