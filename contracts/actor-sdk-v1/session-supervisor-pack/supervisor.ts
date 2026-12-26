import {
  ActorSdkValidationError,
  transition,
  validateIdentifier,
  validateNonnegativeInteger,
} from "../transition.ts";
import type { ActorSnapshot, TransitionEnvelope } from "../types.ts";

export const SUPERVISOR_COMPONENT_ID = "session-supervisor";
export const DELEGATED_QUOTA_WAIT_MS: number = 10 * 60 * 1_000;
const MAX_NOTIFIED_CAUSES = 64;

export type QuotaHoldStatus = "confirmed" | "none" | "unknown";

export interface QuotaHoldFact {
  readonly status: QuotaHoldStatus;
  readonly accountId: string | null;
  readonly providerId: string | null;
  readonly quotaGroup: string | null;
  readonly causeId: string | null;
  readonly causeEpoch: string | null;
  readonly reason: string | null;
  readonly resetAtMs: number | null;
  readonly observedAtMs: number | null;
}

export interface DelegatedChildWatchFact {
  readonly childSessionId: string;
  readonly childTitle: string;
  readonly promptId: string;
  readonly taskId: string | null;
  readonly startedAtMs: number;
  readonly promptStillQueued: boolean;
  readonly quotaHold: QuotaHoldFact;
}

export interface UsableAgentFact {
  readonly agentId: string;
  readonly name: string;
  readonly providerId: string;
  readonly accountId: string;
}

export interface SupervisionSnapshot {
  readonly type: "observe";
  readonly sessionId: string;
  readonly accountId?: string | null;
  readonly incarnation: number;
  readonly clearGen: number;
  readonly sessionRev: number;
  readonly accountControlRev: number;
  readonly nowMs: number;
  readonly isReplay: boolean;
  readonly hasWaitingWork: boolean;
  readonly quotaHold: QuotaHoldFact;
  readonly watchedChildren: readonly DelegatedChildWatchFact[];
  readonly usableAgents: readonly UsableAgentFact[];
}

export type SupervisorCaseKind = "session_quota_hold" | "delegated_quota_hold";

export interface ActiveDelegatedBlock {
  readonly childSessionId: string;
  readonly childTitle: string;
  readonly promptId: string;
  readonly taskId: string | null;
  readonly startedAtMs: number;
  readonly waitingMs: number;
  readonly causeId: string;
  readonly causeEpoch: string;
  readonly accountId: string | null;
  readonly providerId: string | null;
  readonly quotaGroup: string | null;
  readonly reason: string;
  readonly resetAtMs: number | null;
}

export interface SupervisorNotice {
  readonly caseKind: SupervisorCaseKind;
  readonly causeId: string;
  readonly causeEpoch: string;
  readonly accountId: string | null;
  readonly providerId: string | null;
  readonly quotaGroup: string | null;
  readonly reason: string;
  readonly resetAtMs: number | null;
  readonly usableAgents: readonly UsableAgentFact[];
  readonly delegatedChildren: readonly ActiveDelegatedBlock[];
}

export interface NotificationProposal {
  readonly caseKind: SupervisorCaseKind;
  readonly causeId: string;
  readonly causeEpoch: string;
  readonly accountId: string | null;
  readonly providerId: string | null;
  readonly reason: string;
  readonly resetAtMs: number | null;
}

export interface SupervisorState {
  readonly sessionId: string;
  readonly incarnation: number;
  readonly clearGen: number;
  readonly lastSessionRev: number;
  readonly lastAccountId?: string | null;
  readonly lastAccountControlRev: number;
  readonly lastObservedAtMs: number;
  readonly lastObservationApplied?: boolean;
  readonly notice: SupervisorNotice | null;
  readonly notifiedCauses: readonly string[];
  readonly pendingNotifications: readonly NotificationProposal[];
}

export type SupervisorInput = SupervisionSnapshot;

type ConfirmedHold = {
  readonly accountId: string | null;
  readonly providerId: string | null;
  readonly quotaGroup: string | null;
  readonly causeId: string;
  readonly causeEpoch: string;
  readonly reason: string;
  readonly resetAtMs: number | null;
};

function nonEmptyString(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0;
}

function validOptionalTimestamp(value: unknown): value is number | null {
  return value === null || (typeof value === "number" && Number.isSafeInteger(value) && value > 0);
}

/**
 * Only a structured, non-expired, explicitly confirmed quota hold qualifies.
 * Unknown, missing, malformed or already-expired facts stay inert.
 */
export function activeConfirmedHold(
  fact: QuotaHoldFact | null | undefined,
  nowMs: number,
): ConfirmedHold | null {
  if (fact == null || fact.status !== "confirmed") return null;
  if (
    !nonEmptyString(fact.causeId) ||
    !nonEmptyString(fact.causeEpoch) ||
    !nonEmptyString(fact.reason)
  ) {
    return null;
  }
  if (!validOptionalTimestamp(fact.resetAtMs)) return null;
  if (fact.resetAtMs !== null && fact.resetAtMs <= nowMs) return null;
  return {
    accountId: nonEmptyString(fact.accountId) ? fact.accountId : null,
    providerId: nonEmptyString(fact.providerId) ? fact.providerId : null,
    quotaGroup: nonEmptyString(fact.quotaGroup) ? fact.quotaGroup : null,
    causeId: fact.causeId,
    causeEpoch: fact.causeEpoch,
    reason: fact.reason,
    resetAtMs: fact.resetAtMs,
  };
}

function sanitizeUsableAgents(raw: readonly UsableAgentFact[] | undefined): UsableAgentFact[] {
  if (raw === undefined || !Array.isArray(raw)) return [];
  const seen = new Set<string>();
  const out: UsableAgentFact[] = [];
  const agents: readonly UsableAgentFact[] = raw;
  for (const agent of agents) {
    if (agent == null || !nonEmptyString(agent.agentId) || !nonEmptyString(agent.name)) continue;
    if (!nonEmptyString(agent.providerId) || !nonEmptyString(agent.accountId)) continue;
    if (seen.has(agent.agentId)) continue;
    seen.add(agent.agentId);
    out.push({
      agentId: agent.agentId,
      name: agent.name,
      providerId: agent.providerId,
      accountId: agent.accountId,
    });
  }
  return out;
}

function activeDelegatedBlocks(
  children: readonly DelegatedChildWatchFact[] | undefined,
  nowMs: number,
): ActiveDelegatedBlock[] {
  if (children === undefined || !Array.isArray(children)) return [];
  const out: ActiveDelegatedBlock[] = [];
  const watches: readonly DelegatedChildWatchFact[] = children;
  for (const child of watches) {
    if (child == null || !child.promptStillQueued) continue;
    if (!nonEmptyString(child.childSessionId) || !nonEmptyString(child.promptId)) continue;
    if (
      !Number.isSafeInteger(child.startedAtMs) ||
      child.startedAtMs <= 0 ||
      child.startedAtMs > nowMs
    ) {
      continue;
    }
    const waitingMs = nowMs - child.startedAtMs;
    if (waitingMs < DELEGATED_QUOTA_WAIT_MS) continue;
    const hold = activeConfirmedHold(child.quotaHold, nowMs);
    if (hold === null) continue;
    out.push({
      childSessionId: child.childSessionId,
      childTitle: nonEmptyString(child.childTitle) ? child.childTitle : child.childSessionId,
      promptId: child.promptId,
      taskId: nonEmptyString(child.taskId) ? child.taskId : null,
      startedAtMs: child.startedAtMs,
      waitingMs,
      causeId: hold.causeId,
      causeEpoch: hold.causeEpoch,
      accountId: hold.accountId,
      providerId: hold.providerId,
      quotaGroup: hold.quotaGroup,
      reason: hold.reason,
      resetAtMs: hold.resetAtMs,
    });
  }
  out.sort(
    (left, right) => {
      const time = left.startedAtMs - right.startedAtMs;
      if (time !== 0) return time;
      const session = left.childSessionId.localeCompare(right.childSessionId);
      return session !== 0 ? session : left.promptId.localeCompare(right.promptId);
    },
  );
  return out;
}

function causeKey(causeId: string, causeEpoch: string): string {
  return `${causeId}\u001f${causeEpoch}`;
}

function rememberCause(existing: readonly string[], key: string): string[] {
  if (existing.includes(key)) return [...existing];
  const next = [...existing, key];
  return next.length > MAX_NOTIFIED_CAUSES ? next.slice(next.length - MAX_NOTIFIED_CAUSES) : next;
}

function validateSnapshot(actorId: string, input: SupervisionSnapshot): void {
  if (input == null || input.type !== "observe") {
    throw new ActorSdkValidationError("type", "be observe", input?.type);
  }
  validateIdentifier("sessionId", input.sessionId);
  if (actorId !== `supervisor:${input.sessionId}`) {
    throw new ActorSdkValidationError("actorId", "match sessionId", actorId);
  }
  validateNonnegativeInteger("incarnation", input.incarnation);
  validateNonnegativeInteger("clearGen", input.clearGen);
  validateNonnegativeInteger("sessionRev", input.sessionRev);
  validateNonnegativeInteger("accountControlRev", input.accountControlRev);
  validateNonnegativeInteger("nowMs", input.nowMs);
  if (input.nowMs <= 0) {
    throw new ActorSdkValidationError("nowMs", "be positive", input.nowMs);
  }
}

function keepUnchanged(
  actorId: string,
  version: number,
  opId: string,
  state: SupervisorState,
  event: string,
): TransitionEnvelope<SupervisorState> {
  const next: SupervisorState = {
    ...state,
    lastAccountId: nonEmptyString(state.lastAccountId) ? state.lastAccountId : null,
    lastObservationApplied: false,
    pendingNotifications: [],
  };
  return transition<SupervisorState>(actorId, version, opId)
    .setState(next)
    .appendLog({ event, sessionId: state.sessionId })
    .build();
}

/**
 * Pure observation-only transition for one opted-in session's Supervisor actor.
 * Never proposes prompts, switches, model calls, wakes or provider RPCs.
 */
export function proposeSupervision(
  { actorId, version, state }: ActorSnapshot<SupervisorState | null>,
  opId: string,
  input: SupervisorInput,
): TransitionEnvelope<SupervisorState> {
  validateSnapshot(actorId, input);

  let notifiedCauses: readonly string[] = state?.notifiedCauses ?? [];
  const incomingAccountId = nonEmptyString(input.accountId) ? input.accountId : null;

  if (state !== null) {
    if (input.incarnation < state.incarnation) {
      return keepUnchanged(actorId, version, opId, state, "ignored_stale_incarnation");
    }
    if (input.incarnation === state.incarnation) {
      if (input.clearGen < state.clearGen) {
        return keepUnchanged(actorId, version, opId, state, "ignored_stale_clear_gen");
      }
      const priorAccountId = nonEmptyString(state.lastAccountId) ? state.lastAccountId : null;
      const sameAccount = incomingAccountId === priorAccountId;
      if (
        input.clearGen === state.clearGen &&
        (input.sessionRev < state.lastSessionRev ||
          (sameAccount && input.accountControlRev < state.lastAccountControlRev))
      ) {
        return keepUnchanged(actorId, version, opId, state, "ignored_stale_revision");
      }
    }
  }

  const usableAgents = sanitizeUsableAgents(input.usableAgents);
  const directHold = input.hasWaitingWork
    ? activeConfirmedHold(input.quotaHold, input.nowMs)
    : null;
  const delegatedChildren = activeDelegatedBlocks(input.watchedChildren, input.nowMs);

  let notice: SupervisorNotice | null = null;
  const activeCauses: NotificationProposal[] = [];

  if (directHold !== null) {
    notice = {
      caseKind: "session_quota_hold",
      causeId: directHold.causeId,
      causeEpoch: directHold.causeEpoch,
      accountId: directHold.accountId,
      providerId: directHold.providerId,
      quotaGroup: directHold.quotaGroup,
      reason: directHold.reason,
      resetAtMs: directHold.resetAtMs,
      usableAgents,
      delegatedChildren,
    };
    activeCauses.push({
      caseKind: "session_quota_hold",
      causeId: directHold.causeId,
      causeEpoch: directHold.causeEpoch,
      accountId: directHold.accountId,
      providerId: directHold.providerId,
      reason: directHold.reason,
      resetAtMs: directHold.resetAtMs,
    });
  } else if (delegatedChildren[0] !== undefined) {
    const first = delegatedChildren[0];
    notice = {
      caseKind: "delegated_quota_hold",
      causeId: first.causeId,
      causeEpoch: first.causeEpoch,
      accountId: first.accountId,
      providerId: first.providerId,
      quotaGroup: first.quotaGroup,
      reason: first.reason,
      resetAtMs: first.resetAtMs,
      usableAgents,
      delegatedChildren,
    };
  }

  for (const child of delegatedChildren) {
    const duplicate = activeCauses.some(
      (item) => item.causeId === child.causeId && item.causeEpoch === child.causeEpoch,
    );
    if (!duplicate) {
      activeCauses.push({
        caseKind: "delegated_quota_hold",
        causeId: child.causeId,
        causeEpoch: child.causeEpoch,
        accountId: child.accountId,
        providerId: child.providerId,
        reason: child.reason,
        resetAtMs: child.resetAtMs,
      });
    }
  }

  const pendingNotifications: NotificationProposal[] = [];
  for (const proposal of activeCauses) {
    const key = causeKey(proposal.causeId, proposal.causeEpoch);
    if (notifiedCauses.includes(key)) continue;
    notifiedCauses = rememberCause(notifiedCauses, key);
    if (!input.isReplay) {
      pendingNotifications.push(proposal);
    }
  }

  const nextState: SupervisorState = {
    sessionId: input.sessionId,
    incarnation: input.incarnation,
    clearGen: input.clearGen,
    lastSessionRev: input.sessionRev,
    lastAccountId: incomingAccountId,
    lastAccountControlRev: input.accountControlRev,
    lastObservedAtMs: input.nowMs,
    lastObservationApplied: true,
    notice,
    notifiedCauses,
    pendingNotifications,
  };

  return transition<SupervisorState>(actorId, version, opId)
    .setState(nextState)
    .appendLog({
      event: notice !== null ? notice.caseKind : "observed_clear",
      sessionId: input.sessionId,
      clearGen: input.clearGen,
      notifyCount: pendingNotifications.length,
      replay: input.isReplay,
    })
    .build();
}
