import { transition } from "../transition.ts";
import type { ActorSnapshot, EffectIntent, TransitionEnvelope } from "../types.ts";
import {
  evaluateDispatchEligibility,
  onPostExpiryDispatchResult,
  type QuotaHoldState,
  recordAccountWideLimit,
  recordGroupRateLimit,
} from "./quota-hold.ts";

type Snapshot = ActorSnapshot<QuotaHoldState>;
type Proposal = TransitionEnvelope<QuotaHoldState>;

export class ProviderPackError extends Error {
  readonly accountId: string;
  readonly modelGroup: string | null;
  readonly untilMs: number;
  constructor(
    accountId: string,
    modelGroup: string | null,
    untilMs: number,
  ) {
    super(`Dispatch held until ${untilMs}`);
    this.accountId = accountId;
    this.modelGroup = modelGroup;
    this.untilMs = untilMs;
    this.name = "ProviderPackError";
  }
}

export type QuotaHold = {
  readonly accountId: string;
  readonly quotaGroup: string | null;
  readonly resetAtMs: number;
};

function proposeHold(
  snapshot: Snapshot,
  opId: string,
  state: QuotaHoldState,
  quotaGroup: string | null,
  event: "rate_limited" | "quota_extended",
): Proposal {
  const resetAtMs = quotaGroup === null ? state.accountWideHoldUntilMs : state.holds[quotaGroup];
  if (resetAtMs === null || resetAtMs === undefined) throw new Error("Missing quota deadline");
  const hold: QuotaHold = { accountId: state.accountId, quotaGroup, resetAtMs };
  return transition<QuotaHoldState>(snapshot.actorId, snapshot.version, opId)
    .setState(state)
    .appendLog({ event, ...hold })
    .scheduleWake({ atMs: resetAtMs, payload: hold })
    .build();
}

export function proposeRecordRateLimit(
  snapshot: Snapshot,
  opId: string,
  group: string,
  nowMs: number,
  reportedResetAtMs?: number | null,
): Proposal {
  const state = recordGroupRateLimit(snapshot.state, group, nowMs, reportedResetAtMs);
  return proposeHold(snapshot, opId, state, group, "rate_limited");
}

export function proposeAccountWideLimit(
  snapshot: Snapshot,
  opId: string,
  nowMs: number,
  reportedResetAtMs?: number | null,
): Proposal {
  const state = recordAccountWideLimit(snapshot.state, nowMs, reportedResetAtMs);
  return proposeHold(snapshot, opId, state, null, "rate_limited");
}

export function proposeProviderDispatch(
  snapshot: Snapshot,
  opId: string,
  modelGroup: string | null,
  nowMs: number,
  effect: EffectIntent,
  reservedMinor: number,
): Proposal {
  const { actorId, version, state } = snapshot;
  const decision = evaluateDispatchEligibility(state, modelGroup, nowMs);
  if (!decision.eligible)
    throw new ProviderPackError(state.accountId, modelGroup, decision.untilMs);
  const { effectId } = effect;
  return transition<QuotaHoldState>(actorId, version, opId)
    .appendLog({ event: "dispatch_reserved", accountId: state.accountId, modelGroup, effectId })
    .reserveEffect(effect)
    .reserveBudget({ effectId, reservedMinor })
    .build();
}

export function proposeSettleProbeAfterExpiry(
  snapshot: Snapshot,
  opId: string,
  group: string | null,
  nowMs: number,
  usageStillExhausted: boolean,
  reportedResetAtMs?: number | null,
): Proposal {
  const state = onPostExpiryDispatchResult(
    snapshot.state,
    group,
    nowMs,
    usageStillExhausted,
    reportedResetAtMs,
  );
  if (usageStillExhausted) return proposeHold(snapshot, opId, state, group, "quota_extended");
  const event = state === snapshot.state ? "probe_ignored" : "quota_cleared";
  return transition<QuotaHoldState>(snapshot.actorId, snapshot.version, opId)
    .setState(state)
    .appendLog({ event, accountId: state.accountId, quotaGroup: group })
    .build();
}
