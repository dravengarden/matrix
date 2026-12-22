import { useMemo } from "react";
import { sameAppChromeSessions, sameSessionChromeMeta } from "../sessionIdentity";
import { desktopActiveWorkRoots } from "../desktop/desktopTabWorkingSet";
import type { DesktopTabItem } from "../desktop/DesktopTabStrip";
import type { ClientCapacity, ConfigOption, Envelope, MachineSummary, SessionMeta } from "../protocol";
import { TOP_LEVEL_PLACEMENT, type SessionFoldersValue } from "../sessionFolders";
import { rt, setState } from "../store/state";
import { currentSessions, retrySyncNow, useStoreSelector, useSyncStatus } from "../store";

export { retrySyncNow, useSyncStatus };

const EMPTY_CONFIG_OPTIONS: readonly ConfigOption[] = [];

export function useAppChromeSessions(): SessionMeta[] {
  return useStoreSelector((snapshot) => snapshot.sessions, sameAppChromeSessions);
}

export function useAppSessionsLoaded(): boolean {
  return useStoreSelector((snapshot) => snapshot.sessionsLoaded);
}

// Session deltas append to the oldest-first wire list. Preserve that
// position and the authoritative array identity once the delta arrives.
export function withPendingSession(sessions: SessionMeta[], pending: SessionMeta | null): SessionMeta[] {
  return pending && !sessions.some((row) => row.id === pending.id) ? [...sessions, pending] : sessions;
}

export function useDesktopFleet(pending: SessionMeta | null) {
  const sessions = useAppChromeSessions();
  return useMemo(() => withPendingSession(sessions, pending), [sessions, pending]);
}

export function createdPlacement(folders: SessionFoldersValue, id: string, folder: string | null) {
  if (Object.hasOwn(folders.placement, id)) return folders;
  return { ...folders, placement: { ...folders.placement, [id]: folder ?? TOP_LEVEL_PLACEMENT } };
}

// Overlay only the current live view. Session/title deltas reuse that view,
// and the next folders patch replaces it from the untouched replica.
export function previewCreatedPlacement(id: string, folder: string | null): void {
  const { sessionFolders, sessionsById, trashFolders } = rt.state;
  if (sessionsById.has(id)) return;
  const live = createdPlacement(sessionFolders, id, folder);
  if (live === sessionFolders) return;
  rt.liveFoldersCache = { raw: trashFolders, live };
  setState({ ...rt.state, sessionFolders: live });
}

export function useSessionChrome(id: string | undefined) {
  return useStoreSelector(
    (state) => id ? state.sessionsById.get(id) : undefined,
    sameSessionChromeMeta,
  );
}

// Protect work under child tabs too. Resolve against the latest list at
// visit time even if the layout skipped intervening status broadcasts.
export function currentTabWork(parents: ReadonlyMap<string, string>, pending: SessionMeta | null) {
  return tabWork(currentSessions(), parents, pending);
}

function tabWork(
  sessions: readonly SessionMeta[],
  parents: ReadonlyMap<string, string>,
  pending: SessionMeta | null,
) {
  return desktopActiveWorkRoots(
    pending && !sessions.some((row) => row.id === pending.id) ? [...sessions, pending] : sessions,
    parents,
  );
}

export function useLiveTabWork(
  items: DesktopTabItem[],
  parents: ReadonlyMap<string, string>,
  pending: SessionMeta | null,
) {
  // Recompute once per list, even if many token frames arrive while the
  // selected flags stay equal. Closed tabs cannot invalidate the top bar.
  const select = useMemo(() => {
    let last: SessionMeta[] | undefined;
    let flags: boolean[] = [];
    return (sessions: SessionMeta[]) => {
      if (sessions !== last) {
        const work = tabWork(sessions, parents, pending);
        flags = items.map((item) => work.has(item.key));
        last = sessions;
      }
      return flags;
    };
  }, [items, parents, pending]);
  const flags = useStoreSelector(
    (state) => select(state.sessions),
    (a, b) => a === b || (a.length === b.length && a.every((flag, index) => flag === b[index])),
  );
  return useMemo(
    () => items.map((item, i) =>
      item.kind === "session" ? { ...item, activeWork: flags[i]! } : item,
    ),
    [items, flags],
  );
}

export function useAppSessionDetailSlice(sessionId: string): {
  timeline: Envelope[] | undefined;
  hydrated: boolean;
  connected: boolean;
  session: SessionMeta | undefined;
  rawConfigOptions: readonly ConfigOption[];
} {
  const timeline = useStoreSelector((snapshot) => snapshot.timelines.get(sessionId));
  const hydrated = useStoreSelector((snapshot) => snapshot.hydrated.has(sessionId));
  const connected = useStoreSelector((snapshot) => snapshot.connected);
  const session = useSessionChrome(sessionId);
  const rawConfigOptions = useStoreSelector(
    (snapshot) => snapshot.configOptions.get(sessionId) ?? EMPTY_CONFIG_OPTIONS,
  );
  return { timeline, hydrated, connected, session, rawConfigOptions };
}

export function useAppRailFolderSlice(): {
  railFolders: SessionFoldersValue;
  railTrashFolders: SessionFoldersValue;
  workspaceOrder: readonly string[];
} {
  const railFolders = useStoreSelector((snapshot) => snapshot.sessionFolders);
  const railTrashFolders = useStoreSelector((snapshot) => snapshot.trashFolders);
  const workspaceOrder = useStoreSelector((snapshot) => snapshot.workspaceOrder);
  return { railFolders, railTrashFolders, workspaceOrder };
}

export function useActiveCapacityState(): ClientCapacity | undefined {
  return useStoreSelector((state) => state.activeCapacity);
}

export function useSetupMachinesSlice(): {
  pushedMachines: readonly MachineSummary[];
  pushedMachinesLoaded: boolean;
} {
  const pushedMachines = useStoreSelector((snapshot) => snapshot.machines);
  const pushedMachinesLoaded = useStoreSelector((snapshot) => snapshot.machinesLoaded);
  return { pushedMachines, pushedMachinesLoaded };
}

export function useStoreMachines(): readonly MachineSummary[] {
  return useStoreSelector((state) => state.machines);
}
