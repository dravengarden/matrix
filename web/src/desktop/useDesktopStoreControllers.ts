import { savedDrafts } from "../service/savedDrafts";
import { desktopTopBarTimelineSlice, sameDesktopTopBarTimelineSlice } from "./desktopTopBarTimelineSlice";
import type { ConfigOption, SessionMeta } from "../protocol";
import { sameComposerSheetSession } from "../composerSessionSlice";
import {
  confirmedPending,
  loadUsageSnapshot,
  notify,
  retrySyncNow,
  useHeldDeliveries,
  useQueueEditHoldStatus,
  useStoreSelector,
  useSyncStatus,
  waitForPendingEdit,
} from "../store";
import { composerTimelineSlice, sameComposerTimelineSlice } from "../composerTimelineSlice";
import { managedChildParent } from "../managedCalls";
export { cancelTurn, resetSession, setSessionConfigOptions, submitPrompt } from "../store";

const EMPTY_CONFIG_OPTIONS: ConfigOption[] = [];
const NO_MESSAGES: readonly unknown[] = [];

export function useDesktopTopBarStore(
  sessionId: string,
  sameSessionQuotaInputs: (a: readonly SessionMeta[], b: readonly SessionMeta[]) => boolean,
) {
  const rawOptions = useStoreSelector(
    (snapshot) => snapshot.configOptions.get(sessionId) ?? EMPTY_CONFIG_OPTIONS,
  );
  const session = useStoreSelector(
    (snapshot) => snapshot.sessionsById.get(sessionId),
    sameComposerSheetSession,
  );
  const snapshot = useStoreSelector((state) => state.usage);
  const sessions = useStoreSelector((state) => state.sessions, sameSessionQuotaInputs);
  const connected = useStoreSelector((state) => state.connected);
  return { rawOptions, session, snapshot, sessions, connected };
}

export function useDesktopStatusHasSessionItems(focusedRegion: string | null): boolean {
  return useStoreSelector((snapshot) =>
    focusedRegion === "sessions.list" || focusedRegion === "sessions.rail"
      ? snapshot.sessions.length > 0 || snapshot.sessionFolders.folders.length > 0
      : false,
  );
}

export function useDesktopSessionsLoaded(): boolean {
  return useStoreSelector((snapshot) => snapshot.sessionsLoaded);
}

export function useDesktopPromptRailCounts(sessionId: string): { queued: number; drafts: number } {
  const queued = useStoreSelector((state) => (state.queues.get(sessionId) ?? NO_MESSAGES).length);
  const drafts = useStoreSelector((state) => savedDrafts(sessionId, state.drafts.get(sessionId) ?? []).length);
  return { queued, drafts };
}

export {
  confirmedPending,
  loadUsageSnapshot,
  notify,
  retrySyncNow,
  useHeldDeliveries,
  useQueueEditHoldStatus,
  useSyncStatus,
  waitForPendingEdit,
};

export function useDesktopApprovalTimeline(sessionId: string) {
  return useStoreSelector(
    (snapshot) => composerTimelineSlice(snapshot.timelines.get(sessionId)),
    sameComposerTimelineSlice,
  );
}

export function useDesktopManagedChildParent(sessionId: string) {
  return useStoreSelector((snapshot) => managedChildParent(snapshot.sessionsById.get(sessionId)));
}

export function useDesktopSessionById(sessionId: string) {
  return useStoreSelector((snapshot) => snapshot.sessionsById.get(sessionId));
}

export function useDesktopTopBarTimeline(sessionId: string) {
  return useStoreSelector(
    (snapshot) => desktopTopBarTimelineSlice(snapshot.timelines.get(sessionId)),
    sameDesktopTopBarTimelineSlice,
  );
}
