import { sessionPlanKey } from "./accountControls";
import { lastKnownRows } from "./lastKnownRows";
import type { MachineSummary, SessionMeta } from "./protocol";
import { managedChildParent } from "./managedCalls";
import { isReasoningOptionId } from "./runConfigPresets";
import {
  currentSessions,
  loadUsageSnapshot,
  requestUsageRefresh,
  submitPrompt,
  useCachedTailSessions,
  useSessionTailCached,
  useSessionObligations,
  useStoreSelector,
  useSyncStatus,
} from "./store";
import { sameSessionQuotaInputs } from "./usageAccounts";
import type { UsageSnapshot } from "./usageLimits";

export {
  loadUsageSnapshot,
  requestUsageRefresh,
  submitPrompt,
  useCachedTailSessions,
  useSessionTailCached,
  useSessionObligations,
  useSyncStatus,
};

export function useAccountReportedPlanKey(accountId: string): string {
  return useStoreSelector((state) => sessionPlanKey(state.sessions, accountId));
}

export function useSessionModelOption(sessionId: string | undefined): string | undefined {
  return useStoreSelector((state) => {
    const value = sessionId
      ? state.configOptions.get(sessionId)?.find((option) => option.id === "model")?.currentValue
      : undefined;
    if (sessionId && !state.configOptions.has(sessionId)) return lastKnownRows()?.models[sessionId];
    return typeof value === "string" ? value : undefined;
  });
}

export function useSessionEffortOption(sessionId: string): string | undefined {
  return useStoreSelector((state) => {
    const value = state.configOptions.get(sessionId)?.find((option) => isReasoningOptionId(option.id))?.currentValue;
    return typeof value === "string" ? value : undefined;
  });
}

export function useSessionByIdFromList(sessionId: string): SessionMeta | undefined {
  return useStoreSelector((state) => state.sessionsById.get(sessionId));
}

export function useSessionById(sessionId: string): SessionMeta | undefined {
  return useStoreSelector((snapshot) => snapshot.sessionsById.get(sessionId));
}

export function useSessionStatus(
  sessionId: string,
  fallback: SessionMeta["status"],
): SessionMeta["status"] {
  return useStoreSelector((snapshot) => snapshot.sessionsById.get(sessionId)?.status ?? fallback);
}

export function readLiveSessionById(sessionId: string): SessionMeta | undefined {
  return currentSessions().find((session) => session.id === sessionId);
}

export function useMachinesAndSessions(): {
  machines: readonly MachineSummary[];
  sessions: readonly SessionMeta[];
} {
  const machines = useStoreSelector((state) => state.machines);
  const sessions = useStoreSelector((state) => state.sessions);
  return { machines, sessions };
}

export function useSessionPendingWork(sessionId: string): boolean {
  return useStoreSelector((snapshot) => {
    const session = snapshot.sessionsById.get(sessionId);
    const queueCount = snapshot.queues.get(sessionId)?.length ?? 0;
    const backgroundTasks = session?.background_tasks ?? 0;
    const att = session?.attention;
    const attentionCount = (att?.approvals ?? 0) + (att?.questions ?? 0) + (att?.other ?? 0);
    return queueCount > 0 || backgroundTasks > 0 || attentionCount > 0;
  });
}

export function useSessionPromptCacheSlice(sessionId: string): {
  timelineWatermark: number;
  liveSignal: string;
  liveActiveTurn: boolean;
  livePendingWork: boolean;
} {
  const timelineWatermark = useStoreSelector((snapshot) => {
    const timeline = snapshot.timelines.get(sessionId);
    if (!timeline) return 0;
    for (let i = timeline.length - 1; i >= 0; i -= 1) {
      const env = timeline[i];
      if (env && env.kind === "turn_end") return env.seq;
    }
    return 0;
  });
  const liveSignal = useStoreSelector((snapshot) => {
    const session = snapshot.sessionsById.get(sessionId);
    const queueCount = snapshot.queues.get(sessionId)?.length ?? 0;
    const backgroundTasks = session?.background_tasks ?? 0;
    const passiveBackgroundTasks = session?.passive_background_tasks ?? 0;
    const att = session?.attention;
    const attentionCount = (att?.approvals ?? 0) + (att?.questions ?? 0) + (att?.other ?? 0);
    const options = snapshot.configOptions.get(sessionId);
    const optionSig = options
      ? options.map((opt) => `${opt.id}=${String(opt.currentValue)}`).join(";")
      : "";
    return session
      ? `${session.status}:${session.usage?.observed_at_ms ?? 0}:${session.context_used}:${queueCount}:${backgroundTasks}:${passiveBackgroundTasks}:${attentionCount}|${optionSig}`
      : `${queueCount}|${optionSig}`;
  });
  const liveActiveTurn = useStoreSelector((snapshot) => {
    const status = snapshot.sessionsById.get(sessionId)?.status;
    return status === "busy" || status === "starting";
  });
  const livePendingWork = useSessionPendingWork(sessionId);
  return { timelineWatermark, liveSignal, liveActiveTurn, livePendingWork };
}

const byParentCache = new WeakMap<readonly SessionMeta[], Map<string, number>>();

/**
 * Running managed calls per parent session, read from the child sessions the
 * list already has (no per-row request). One pass per `sessions` snapshot, so
 * a row selects a number and an unchanged row never re-renders.
 */
export function runningCallsByParent(sessions: readonly SessionMeta[]): Map<string, number> {
  const cached = byParentCache.get(sessions);
  if (cached) return cached;
  const counts = new Map<string, number>();
  for (const session of sessions) {
    if (session.status !== "busy" && session.status !== "starting") continue;
    const parent = managedChildParent(session);
    if (parent) counts.set(parent, (counts.get(parent) ?? 0) + 1);
  }
  byParentCache.set(sessions, counts);
  return counts;
}

export function useRunningChildCallsCount(sessionId: string): number {
  return useStoreSelector(
    (snapshot) => runningCallsByParent(snapshot.sessions).get(sessionId) ?? 0,
  );
}

export function useRecoverableLiveWorker(sessionId: string): boolean {
  return useStoreSelector(
    (snapshot) =>
      snapshot.connected &&
      snapshot.sessionsSource === "live" &&
      snapshot.sessionsById.get(sessionId)?.recoverable_live_worker ===
        true,
  );
}

export function useHasQueuedPrompts(sessionId: string): boolean {
  return useStoreSelector(
    (snapshot) => (snapshot.queues.get(sessionId)?.length ?? 0) > 0,
  );
}

export function useProviderQuotaSlice(
  sessionId: string,
  provider: string,
): {
  snapshot: UsageSnapshot | null;
  sessions: readonly SessionMeta[];
  session: SessionMeta | undefined;
} {
  const snapshot = useStoreSelector((state) => state.usage);
  const sessions = useStoreSelector((state) => state.sessions, sameSessionQuotaInputs);
  const session = useStoreSelector((state) => {
    const candidate = state.sessionsById.get(sessionId);
    return candidate?.provider === provider ? candidate : undefined;
  });
  return { snapshot, sessions, session };
}
