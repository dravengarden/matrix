import { usePinnedDocRoute } from "../pinnedDocs/navigation";
import { usePinnedDocLibrary, useWorkspacePinnedDocs } from "../pinnedDocs/library";
import {
  docInTrash,
  liveSidebarDocs,
  pinnedDocId,
  pinnedDocKey,
  workspacePinnedDocAvailable,
  type WorkspacePinnedDocs,
} from "../pinnedDocs/model";
import type { SessionPinnedDoc } from "../api/pinnedDocsApi";
import { desktopActiveWorkRoots } from "../desktop/desktopTabWorkingSet";
import { DescriptionOutlined, InsightsOutlined, PublicOutlined } from "@mui/icons-material";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef } from "react";
import type { DesktopTabItem } from "../desktop/DesktopTabStrip";
import { desktopRecentItems, recordDesktopVisit, useDesktopVisits } from "../desktop/sessionVisits";
import { sessionsRailGroups } from "../desktop/sessionsRailGroups";
import {
  desktopRootKey,
  desktopTabs,
  normalizeDesktopTabs,
  pruneDesktopTabs,
  updateDesktopTabs,
  useDesktopTabs,
  withDesktopTab,
} from "../desktop/workspaceTabs";
import type { useDraftRoute } from "../documents/navigation";
import type { useDraftLibrary } from "../documents/store";
import type { SessionMeta } from "../protocol";
import type { SessionFoldersValue } from "../sessionFolders";
import { ProviderIcon } from "../ProviderIcon";
import { NO_COLLAPSED_FOLDERS } from "../SessionList";
import { resolveActiveSession } from "../sessionSelection";
import { SessionRailStatus } from "../SessionRowTitle";
import { buildSessionTree, desktopSessionParents, displayedSessionOrder } from "../sessionTree";
import { withPendingSession, currentTabWork, useAppRailFolderSlice, useSessionChrome } from "./useAppChromeStore";
import { liveDrafts } from "../trashModel";
import { EVALS_TAB_KEY, isEvalsTabKey, openEvalsWorkspace, takeEvalsOpenRequest, useEvalsRoute } from "../evals/route";
import { browserIdOf, browserKey } from "../standaloneBrowser/route";
import { useStandaloneBrowserTabs } from "../standaloneBrowser/tabs";

function TabStatus({ session }: { session: SessionMeta }) {
  const live = useSessionChrome(session.id);
  return <SessionRailStatus session={live ?? session} />;
}

function buildDesktopTabItems(
  surface: "desktop" | "touch",
  tabs: ReturnType<typeof useDesktopTabs>["tabs"],
  draftEntries: ReturnType<typeof useDraftLibrary>["entries"],
  sessionsForView: SessionMeta[],
  docs: WorkspacePinnedDocs,
  currentKey: string | null,
  activeWorkKeys: ReadonlySet<string>,
  exists: (key: string) => boolean,
  browserTitles: ReadonlyMap<string, string> = new Map(),
): DesktopTabItem[] {
  if (surface !== "desktop") return [];
  return tabs.flatMap((tab): DesktopTabItem[] => {
    // The Evals workspace is a singleton tab that is never pruned as deleted.
    if (isEvalsTabKey(tab.key))
      return [{ ...tab, kind: "evals", title: "Evals", leading: <InsightsOutlined data-desktop-tab-icon /> }];
    if (browserIdOf(tab.key))
      return exists(tab.key) || tab.key === currentKey
        ? [{ ...tab, kind: "browser", title: browserTitles.get(tab.key) ?? "Browser", leading: <PublicOutlined data-desktop-tab-icon /> }]
        : [];
    const docId = pinnedDocId(tab.key);
    if (docId) {
      const doc = docs.get(docId);
      return exists(tab.key) || tab.key === currentKey
        ? [
            {
              ...tab,
              kind: "pinned_doc",
              title: doc?.title ?? "Pinned document",
              leading: <DescriptionOutlined data-desktop-tab-icon />,
            },
          ]
        : [];
    }
    if (tab.key.startsWith("draft:")) {
      const id = tab.key.slice(6);
      const draft = draftEntries.find(
        (entry) => entry.kind === "document" && !entry.deleted && entry.id === id,
      );
      if (!draft) return [];
      return [
        {
          ...tab,
          kind: "draft",
          title: draft.title || "Untitled draft",
          leading: <DescriptionOutlined data-desktop-tab-icon />,
        },
      ];
    }
    const session = sessionsForView.find((candidate) => candidate.id === tab.key);
    if (!session) return [];
    return [
      {
        ...tab,
        kind: "session",
        activeWork: activeWorkKeys.has(tab.key),
        title: session.title.startsWith(`${session.provider} · `)
          ? session.title.slice(session.provider.length + 3)
          : session.title,
        leading: (
          <>
            <TabStatus session={session} />
            <ProviderIcon
              provider={session.provider}
              providerVersion={session.provider_version}
              providerDigest={session.provider_generation_digest}
              fontSize="small"
              data-desktop-tab-icon
            />
          </>
        ),
      },
    ];
  });
}

function useCollapsedSessionsRail(
  collapsed: boolean,
  surface: "desktop" | "touch",
  sessions: SessionMeta[],
  drafts: ReturnType<typeof useDraftLibrary>["entries"],
  docs: readonly SessionPinnedDoc[],
  currentKey: string | null,
  { railFolders, railTrashFolders, workspaceOrder }: ReturnType<typeof useAppRailFolderSlice>,
) {
  return useMemo(() => {
    if (!collapsed) return { groups: [] };
    const rows = buildSessionTree(
      displayedSessionOrder(sessions),
      railFolders,
      NO_COLLAPSED_FOLDERS,
      liveDrafts(drafts, railTrashFolders),
      workspaceOrder,
      surface === "desktop" ? {} : undefined,
      docs,
    ).rows;
    return { groups: sessionsRailGroups(rows, currentKey) };
  }, [collapsed, surface, sessions, drafts, docs, currentKey, railFolders, railTrashFolders, workspaceOrder]);
}

function useWorkspacePinProjection(surface: "desktop" | "touch", folders: SessionFoldersValue) {
  const libraryDocs = usePinnedDocLibrary();
  const docs = useMemo(() => liveSidebarDocs(libraryDocs, folders), [libraryDocs, folders]);
  const workspacePins = useWorkspacePinnedDocs(libraryDocs, surface === "desktop");
  const workspaceDocs = useMemo(
    () =>
      [...workspacePins.values()].filter(
        (doc): doc is SessionPinnedDoc => doc !== null && !docInTrash(doc, folders),
      ),
    [workspacePins, folders],
  );
  return { docs, workspacePins, workspaceDocs };
}

/** Opens a tab for the item on screen, right of the tab it was reached from. */
function useDesktopTabArrival({
  surface,
  sessionsForView,
  parents,
  pendingCreatedSession,
  workspaceItemKey,
  tabOpenedFrom,
}: {
  surface: "desktop" | "touch";
  sessionsForView: SessionMeta[];
  parents: ReadonlyMap<string, string>;
  pendingCreatedSession: SessionMeta | null;
  workspaceItemKey: string | null;
  tabOpenedFrom: React.MutableRefObject<string | null>;
}): (id: string) => void {
  const openTab = (key: string): void => {
    const from = tabOpenedFrom.current ? desktopRootKey(tabOpenedFrom.current, parents) : null;
    tabOpenedFrom.current = key;
    if (from === key && desktopTabs().tabs.some((tab) => tab.key === key)) return;
    updateDesktopTabs((state) => withDesktopTab(normalizeDesktopTabs(state, parents), key, from, { activeWorkKeys: currentTabWork(parents, pendingCreatedSession) }));
  };
  useLayoutEffect(() => {
    if (surface === "desktop" && workspaceItemKey) openTab(workspaceItemKey);
  }, [surface, workspaceItemKey, parents, pendingCreatedSession]);
  // A pick opens its tab and visit with the selection, so one render shows all
  // three. The effects cover every other arrival and find nothing left to do.
  return (id: string): void => {
    if (surface !== "desktop" || !sessionsForView.some((session) => session.id === id)) return;
    const key = desktopRootKey(id, parents);
    openTab(key);
    recordDesktopVisit(key);
  };
}

export function useAppDesktopTabsAndVisits(args: {
  surface: "desktop" | "touch";
  sessions: SessionMeta[];
  trashedSessions: SessionMeta[];
  sessionsLoaded: boolean;
  activeId: string | null;
  pendingCreatedSession: SessionMeta | null;
  sessionsCollapsed: boolean;
  draftRoute: ReturnType<typeof useDraftRoute>;
  draftLibrary: ReturnType<typeof useDraftLibrary>;
}) {
  const {
    surface,
    sessions,
    trashedSessions,
    sessionsLoaded,
    activeId,
    pendingCreatedSession,
    sessionsCollapsed,
    draftRoute,
    draftLibrary,
  } = args;
  const sessionsForView = useMemo(
    () => withPendingSession(sessions, pendingCreatedSession),
    [sessions, pendingCreatedSession],
  );
  // The collapsed Sessions rail shows the folder structure (fully expanded,
  // independent of this device's folds).
  const rail = useAppRailFolderSlice();
  const { railFolders, railTrashFolders } = rail;
  const { docs, workspacePins, workspaceDocs } = useWorkspacePinProjection(surface, railTrashFolders);
  const docRoute = usePinnedDocRoute();
  const standaloneDoc = surface === "desktop" ? docRoute : null;
  const evalsActive = useEvalsRoute() && surface === "desktop";
  const browserTabs = useStandaloneBrowserTabs(surface);
  const browserActive = browserTabs.active;
  useEffect(() => {
    // A `?evals=` link read at boot opens the workspace tab on Desktop.
    if (surface === "desktop" && takeEvalsOpenRequest()) openEvalsWorkspace();
  }, [surface]);
  const parents = useMemo(() => surface === "desktop"
    ? desktopSessionParents(sessionsForView, railFolders) : new Map<string, string>(),
    [surface, sessionsForView, railFolders]);
  const activeWorkKeys = useMemo(() => surface === "desktop" ? desktopActiveWorkRoots(sessionsForView, parents) : new Set<string>(), [surface, sessionsForView, parents]);
  const selected = draftRoute.active || standaloneDoc || evalsActive || browserActive
    ? null
    : resolveActiveSession(sessions, activeId, pendingCreatedSession, trashedSessions);
  // Desktop jump list (`␣⇥` previous, `␣O` Recent): every opened Session or
  // Draft, newest first, kept per device.
  const workspaceItemKey = evalsActive ? EVALS_TAB_KEY : browserActive ? browserKey(browserActive) : standaloneDoc ? pinnedDocKey(standaloneDoc) : draftRoute.id
    ? `draft:${draftRoute.id}`
    : selected ? desktopRootKey(selected.id, parents) : null;
  const routeChildId = selected && workspaceItemKey !== selected.id ? selected.id : null;
  // App's ambient focus lifecycle must follow the root, not reassert an
  // incoming child route after the stage has selected that child's reader.
  const owner = routeChildId
    ? sessionsForView.find((session) => session.id === workspaceItemKey) ?? selected
    : selected;
  const active = useSessionChrome(surface === "desktop" ? owner?.id : undefined) ?? owner;
  const collapsedRail = useCollapsedSessionsRail(
    sessionsCollapsed, surface, sessionsForView, draftLibrary.entries, docs, workspaceItemKey, rail,
  );
  useEffect(() => {
    if (surface === "desktop" && workspaceItemKey) recordDesktopVisit(workspaceItemKey);
  }, [surface, workspaceItemKey]);
  const desktopVisits = useDesktopVisits();
  const desktopRecent = useMemo(
    () =>
      surface === "desktop"
        ? desktopRecentItems(desktopVisits, workspaceItemKey, sessionsForView, draftLibrary.entries, undefined, parents, workspaceDocs)
        : [],
    [desktopVisits, draftLibrary.entries, sessionsForView, surface, workspaceItemKey, parents, workspaceDocs],
  );
  // Desktop tabs (desktop/workspaceTabs.ts): the item on screen always has
  // one, opened right of the tab it was reached from.
  const desktopTabState = useDesktopTabs();
  const tabOpenedFrom = useRef<string | null>(null);
  // Also normalize state written by other tab entry points (e.g. Move).
  useLayoutEffect(() => {
    if (surface === "desktop" && normalizeDesktopTabs(desktopTabState, parents) !== desktopTabState) {
      updateDesktopTabs((state) => normalizeDesktopTabs(state, parents));
    }
  }, [surface, parents, desktopTabState]);
  const arriveAtSession = useDesktopTabArrival({
    surface, sessionsForView, parents, pendingCreatedSession, workspaceItemKey, tabOpenedFrom,
  });
  const workspaceItemExists = useCallback(
    (key: string): boolean => {
      if (isEvalsTabKey(key)) return true;
      const browser = browserTabs.exists(key);
      if (browser !== undefined) return browser;
      const id = pinnedDocId(key);
      if (id) return workspacePinnedDocAvailable(workspacePins, id, railTrashFolders);
      return key.startsWith("draft:")
        ? draftLibrary.entries.some(
            (entry) =>
              entry.id === key.slice("draft:".length) &&
              entry.kind === "document" &&
              !entry.deleted,
          )
        : !parents.has(key) && sessionsForView.some((session) => session.id === key);
    },
    [draftLibrary.entries, sessionsForView, parents, workspacePins, railTrashFolders, browserTabs],
  );
  const browserTitles = browserTabs.titles;
  useEffect(() => {
    // Only a complete, current picture may drop a tab as deleted.
    if (surface !== "desktop" || !sessionsLoaded || !draftLibrary.loaded || draftLibrary.error)
      return;
    updateDesktopTabs((state) =>
      pruneDesktopTabs(normalizeDesktopTabs(state, parents), (key) => key === workspaceItemKey || workspaceItemExists(key)),
    );
  }, [
    surface,
    sessionsLoaded,
    draftLibrary.loaded,
    draftLibrary.error,
    workspaceItemExists,
    workspaceItemKey,
    parents,
  ]);
  const desktopTabItems = useMemo(
    (): DesktopTabItem[] =>
      buildDesktopTabItems(surface, normalizeDesktopTabs(desktopTabState, parents).tabs, draftLibrary.entries, sessionsForView, workspacePins, workspaceItemKey, activeWorkKeys, workspaceItemExists, browserTitles),
    [desktopTabState, draftLibrary.entries, sessionsForView, surface, parents, workspacePins, workspaceItemKey, activeWorkKeys, workspaceItemExists, browserTitles],
  );
  const desktopVisitKeys = useMemo(() => desktopVisits.filter((visit) => !parents.has(visit.key)).map((visit) => visit.key), [desktopVisits, parents]);
  // The boot overlay is showing a picture of the last screen; hand over as
  return {
    sessionsForView,
    parents,
    collapsedRail,
    active,
    routeChildId,
    workspaceItemKey,
    desktopRecent,
    workspaceItemExists,
    desktopTabItems,
    desktopVisitKeys,
    tabOpenedFrom,
    arriveAtSession,
  };
}
