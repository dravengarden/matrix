import { accountIdentity, sessionAccountIdentity } from "../accountIdentity";
import { useSessionHasPendingCallApproval, usePendingChildCallApprovals } from "../callApproval";
import { useSyncLive } from "../store/replica";
import { contextCue } from "../contextCue";
import { useExploreSessionState } from "../explore/exploreStore";
import type { SessionMeta } from "../protocol";
import { sessionAttentionLabel } from "../sessionAttentionModel";
import type { SubscriptionSnapshot } from "../subscriptionAccounts";
import { useLiveAwaiting } from "../usePeerWatches";
import { useAnnouncedSessionContext } from "../useSessionContextCueController";
import {
  useRunningChildCallsCount,
  useSessionObligations,
  useSessionTailCached,
} from "../useSessionMetaStore";

/** Same live attention, delivery, cache and context sources as the Mobile
 * badges. Select only this row's data; nothing here hydrates its transcript. */
export function useDesktopSessionRowFacts({
  session,
  active,
  accounts,
  foldedChildren,
}: {
  session: SessionMeta;
  active: boolean;
  accounts: SubscriptionSnapshot | undefined;
  foldedChildren: readonly SessionMeta[] | undefined;
}) {
  const awaiting = useLiveAwaiting(session.awaiting);
  const call = useSessionHasPendingCallApproval(session.id);
  const childCalls = usePendingChildCallApprovals(foldedChildren);
  const childInputs = foldedChildren?.reduce((count, child) => child.startup_failed ? count : count +
    (child.attention?.approvals ?? 0) + (child.attention?.questions ?? 0) +
    (child.attention?.other ?? 0), 0) ?? 0;
  const inputs = Math.max(awaiting?.inputs ?? 0, childInputs + childCalls);
  const attention = sessionAttentionLabel(session, call, inputs);
  const context = useAnnouncedSessionContext(session.id);
  const cue = contextCue(
    session.id,
    context,
    (provider, account) => accountIdentity(accounts, provider, account).short,
  );
  const cached = useSessionTailCached(session.id);
  // Only a row whose glyph depends on the connection renders when it changes.
  const live = useSyncLive(!active && !cached);
  return {
    awaiting,
    attention,
    attentionCount:
      (session.attention?.approvals ?? 0) +
      (session.attention?.questions ?? 0) +
      (session.attention?.other ?? 0) +
      Number(call) +
      inputs,
    account: sessionAccountIdentity(accounts, session),
    cue,
    projection: useExploreSessionState(session.id).projection,
    pending: useSessionObligations(session.id).pending,
    runningCalls: useRunningChildCallsCount(session.id),
    uncached: !live,
  };
}

export type DesktopSessionRowFacts = ReturnType<typeof useDesktopSessionRowFacts>;
