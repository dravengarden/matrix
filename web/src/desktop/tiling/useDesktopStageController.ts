import { useCallback, useMemo, useRef, useState, useSyncExternalStore, useEffect, useLayoutEffect } from "react";
import type { DraftMetadata } from "../../documents/model";
import type { DraftFlush } from "../../documents/DraftEditor";
import type { SessionMeta } from "../../protocol";
import type { ReadingMode } from "../docReview/annotations";
import { peekSession } from "../../store";
import {
  closePaneTab,
  closeStagePane,
  createTilingStore,
  focusStagePane,
  PROMPT_DEFAULT_WIDTH,
  resizeStage,
  setStageChrome,
  setTilingPreset,
  SIDEBAR_DEFAULT_WIDTH,
  swapStagePanes,
  togglePaneZoom,
  toggleStageZen,
  visiblePaneSlots,
  type PaneSlotId,
  type TilingPreset,
  type WorkPaneTab,
} from "../stage/tilingStore";
import type { SidebarView } from "../sidebar/sidebarViews";
import { useDesktopWorkspaceActions } from "../DesktopWorkspaceController";
import { useStageNavigation } from "./useStageNavigation";
import {
  activeTab,
  initializeStage,
  observedSessionIds,
  sessionAvailable,
  showWorkTab,
  visibleSessionPanes,
  uniqueVisibleSurfaces,
  writableSession,
  standaloneStageKey,
  stageSessionTab,
} from "./stageModel";
import { usePromptBinding } from "./usePromptBinding";
import { useStageGeometry } from "./useStageGeometry";
import { useStageFleet, useStagePaneSessions, useStableStageMap, useStableStageRoot, type StageFleet } from "./stageFleet";
import { stageResizePatch, type StageSplit } from "./stageGeometry";

const NO_PARENTS = new Map<string, string>();

export interface DesktopStageOptions {
  parents?: ReadonlyMap<string, string>;
  routeChildId?: string | null;
  root: SessionMeta | null;
  rootKey: string | null;
  sessions: readonly SessionMeta[];
  drafts: readonly DraftMetadata[];
  pick: (id: string, mode?: ReadingMode) => void;
  selectWorkspaceItem: (id: string) => void;
  draftBeforeLeave: React.MutableRefObject<DraftFlush>;
  onReload: (session: SessionMeta) => void;
}

function useLayoutStore(rootKey: string | null) {
  const stores = useRef(new Map<string, ReturnType<typeof createTilingStore>>());
  const getLayout = useCallback((key: string) => {
    let store = stores.current.get(key);
    if (!store) {
      store = createTilingStore(key);
      store.update((state) =>
        uniqueVisibleSurfaces(
          initializeStage(state, standaloneStageKey(key) || key === "__empty__" ? null : key),
        ),
      );
      stores.current.set(key, store);
      // These are local UI snapshots, not worker or document leases.
      if (stores.current.size > 50) stores.current.delete(stores.current.keys().next().value!);
    }
    return store;
  }, []);
  const tiling = getLayout(rootKey ?? "__empty__");
  // Read both owners in this render; a newly selected layout must never
  // paint its legacy shell widths before the shared geometry is applied.
  const layout = useSyncExternalStore(
    tiling.layout.subscribe,
    tiling.layout.get,
    tiling.layout.get,
  );
  const shell = useSyncExternalStore(tiling.shell.subscribe, tiling.shell.get, tiling.shell.get);
  const state = useMemo(() => ({ ...layout, ...shell }), [layout, shell]);
  // The combined reducer API routes shell fields to the shared store and
  // pane fields to this workspace (including actions touching both).
  return { getLayout, tiling, state };
}

function useObservedStageSessions(
  ids: readonly string[],
  sessions: ReadonlyMap<string, SessionMeta>,
) {
  const leases = useRef(new Map<string, () => void>());
  useEffect(() => {
    const next = new Set(ids.filter((id) => sessionAvailable(sessions.get(id))));
    for (const [id, release] of leases.current) {
      if (next.has(id)) continue;
      release();
      leases.current.delete(id);
    }
    for (const id of next) {
      if (!leases.current.has(id)) leases.current.set(id, peekSession(id));
    }
  }, [ids, sessions]);
  useEffect(
    () => () => {
      for (const release of leases.current.values()) release();
      leases.current.clear();
    },
    [],
  );
}

// The underlying navigation actions already read live options and workspace
// refs. Only their reactive location and capability are part of the snapshot.
function useStableStageNavigation(options: Parameters<typeof useStageNavigation>[0]) {
  const nav = useStageNavigation(options);
  const { location, canOpenInPane } = nav.navigation;
  return useMemo(
    () => ({
      ...nav,
      navigation: { ...nav.navigation, location, canOpenInPane },
    }),
    [location, canOpenInPane],
  );
}

// Prompt actions close over the binding's store and wanted target. Keep that
// authority intact (in particular, an old binding must not act on a new store).
function useStablePromptBinding(...args: Parameters<typeof usePromptBinding>) {
  const prompt = usePromptBinding(...args);
  const { store, state, targets, bound, select, togglePin } = prompt;
  return useMemo(() => prompt, [store, state, targets, bound, select, togglePin]);
}

function useStableStageGeometry(...args: Parameters<typeof useStageGeometry>) {
  const geometry = useStageGeometry(...args);
  const latest = useRef(geometry);
  latest.current = geometry;
  const actions = useMemo(
    () => ({
      forceSidebarOpen: () => latest.current.forceSidebarOpen(),
      clearForcedSidebar: () => latest.current.clearForcedSidebar(),
    }),
    [],
  );
  const {
    sidebarW,
    promptW,
    railW,
    sidebarAutoFolded,
    sidebarCollapsed,
    fullStage,
    scale,
    widthRef,
  } = geometry;
  return useMemo(
    () => ({
      sidebarW,
      promptW,
      railW,
      sidebarAutoFolded,
      sidebarCollapsed,
      fullStage,
      scale,
      widthRef,
      ...actions,
    }),
    [
      sidebarW,
      promptW,
      railW,
      sidebarAutoFolded,
      sidebarCollapsed,
      fullStage,
      scale,
      widthRef,
      actions,
    ],
  );
}

function useVisibleAttentionPanes(
  root: SessionMeta | null,
  state: import("../stage/tilingStore").TilingState,
  sessions: ReadonlyMap<string, SessionMeta>,
) {
  const projectedAttentionPanes = useMemo(
    () => (root ? visibleSessionPanes(state, sessions) : []),
    [root, state, sessions],
  );
  const attentionPanes = useRef(projectedAttentionPanes);
  if (
    attentionPanes.current.length !== projectedAttentionPanes.length ||
    attentionPanes.current.some(
      (pane, i) =>
        pane.sessionId !== projectedAttentionPanes[i]?.sessionId ||
        pane.paneId !== projectedAttentionPanes[i]?.paneId,
    )
  ) {
    attentionPanes.current = projectedAttentionPanes;
  }
  return attentionPanes.current;
}

export function useDesktopStageController(options: DesktopStageOptions) {
  const { rootKey, drafts, routeChildId } = options;
  const root = useStableStageRoot(options.root);
  const parents = useStableStageMap(options.parents ?? NO_PARENTS);
  const fleet = useStageFleet(options.sessions);
  const allSessions = fleet.get();
  const { tiling, state, getLayout } = useLayoutStore(rootKey);
  // Direct links and sidebar route arrivals keep their child reader on the
  // root layout. Do not replay this when an unrelated session updates.
  const routeChild = routeChildId ? allSessions.get(routeChildId) : undefined;
  const routeArrival = useRef<string | null>(null);
  useLayoutEffect(() => {
    const arrival = routeChildId && rootKey ? JSON.stringify([rootKey, routeChildId]) : null;
    if (routeArrival.current === arrival) return;
    routeArrival.current = arrival;
    if (!rootKey || !routeChild) return;
    tiling.update((state) =>
      uniqueVisibleSurfaces(showWorkTab(
        state, state.focusedPaneId, stageSessionTab(state, routeChild, rootKey, parents),
      )),
    );
    // The shell's ambient consumers (e.g. Code Review) must also bind to
    // Main. The child remains selected in the owner's persisted stage.
    options.selectWorkspaceItem(rootKey);
  }, [rootKey, routeChildId, routeChild, tiling, parents, options.selectWorkspaceItem]);
  const paneSessions = useStagePaneSessions(allSessions, state, root?.id ?? null);
  const prompt = useStablePromptBinding(rootKey ?? "__empty__", state, paneSessions);
  const sessions = useStagePaneSessions(allSessions, state, root?.id ?? null, prompt.state.target?.sessionId);
  const nav = useStableStageNavigation({
    ...options,
    parents,
    sessions: allSessions,
    tiling,
    state,
    getLayout,
    snapshotPrompt: prompt.snapshot,
  });
  const standalone = rootKey?.startsWith("draft:") ?? false;
  const readOnly = !!root?.system || (!!root && !writableSession(root) && !prompt.bound);
  const hasPrompt = !!root && !standalone && !readOnly;
  const geometry = useStableStageGeometry(state, hasPrompt);
  const visiblePanes = useMemo(() => (root ? visiblePaneSlots(state) : []), [root, state]);
  const visibleAttentionPanes = useVisibleAttentionPanes(root, state, sessions);
  useObservedStageSessions(
    useMemo(
      () =>
        root
          ? observedSessionIds(state, prompt.bound?.sessionId).filter((id) => id !== root.id)
          : [],
      [root, state, prompt.bound?.sessionId],
    ),
    sessions,
  );
  const workspace = useDesktopWorkspaceActions();
  const [navigatorView, setNavigatorView] = useState<SidebarView>("workspace");
  const [menu, setMenu] = useState<"layout" | "target" | null>(null);
  const [newTabPane, setNewTabPane] = useState<PaneSlotId | null>(null);
  const [agentsPane, setAgentsPane] = useState<PaneSlotId | null>(null);

  const tabActions = useTabActions(tiling, nav, setNewTabPane);
  const actions = useStageChromeActions({
    tiling,
    nav,
    geometry,
    workspace,
    standalone,
    setMenu,
    setNavigatorView,
  });
  const reloadRef = useRef(options.onReload);
  reloadRef.current = options.onReload;
  const paneActions = useMemo(
    () =>
      stagePaneActions({
        tiling,
        state,
        nav,
        geometry,
        visiblePanes,
        fleet,
        onReload: (session) => reloadRef.current(session),
      }),
    [tiling, state, nav, geometry, visiblePanes, fleet],
  );
  return useMemo(
    () => ({
      root,
      rootKey,
      parents,
      fleet,
      sessions,
      drafts,
      standalone,
      readOnly,
      hasPrompt,
      tiling,
      state,
      prompt,
      geometry,
      visiblePanes,
      visibleAttentionPanes,
      nav,
      navigatorView,
      setNavigatorView,
      menu,
      setMenu,
      newTabPane,
      agentsPane,
      setAgentsPane,
      tabActions,
      ...tabActions,
      ...actions,
      ...paneActions,
    }),
    [
      root,
      rootKey,
      parents,
      fleet,
      sessions,
      drafts,
      standalone,
      readOnly,
      hasPrompt,
      tiling,
      state,
      prompt,
      geometry,
      visiblePanes,
      visibleAttentionPanes,
      nav,
      navigatorView,
      menu,
      newTabPane,
      agentsPane,
      actions,
      tabActions,
      paneActions,
    ],
  );
}

// Navigation reads its live options at gesture time. Keep tab commands
// independent of location, geometry and menus within the same layout store.
function useTabActions(
  tiling: ReturnType<typeof createTilingStore>,
  nav: ReturnType<typeof useStageNavigation>,
  setNewTabPane: React.Dispatch<React.SetStateAction<PaneSlotId | null>>,
) {
  return useMemo(() => {
    function showTab(paneId: PaneSlotId, tab: WorkPaneTab) {
      nav.manualUpdate((current) => showWorkTab(current, paneId, tab));
      nav.focusSlot(tiling.get().focusedPaneId);
    }
    function closeTab(pane: PaneSlotId, id: string) {
      nav.manualUpdate((value) => closePaneTab(value, pane, id));
    }
    return { showTab, closeTab, setNewTabPane };
  }, [tiling, setNewTabPane]);
}

function useStageChromeActions({
  tiling,
  nav,
  geometry,
  workspace,
  standalone,
  setMenu,
  setNavigatorView,
}: {
  tiling: ReturnType<typeof createTilingStore>;
  nav: ReturnType<typeof useStageNavigation>;
  geometry: ReturnType<typeof useStageGeometry>;
  workspace: ReturnType<typeof useDesktopWorkspaceActions>;
  standalone: boolean;
  setMenu: (menu: "layout" | "target" | null) => void;
  setNavigatorView: (view: SidebarView) => void;
}) {
  return useMemo(() => {
    function setLayout(preset: TilingPreset) {
      nav.manualUpdate((current) => uniqueVisibleSurfaces(setTilingPreset(current, preset)));
      setMenu(null);
    }
    function toggleSidebar() {
      nav.cancelPending();
      const current = tiling.get();
      if (current.zenRestore || current.zoomedPaneId !== null) {
        tiling.update((value) => {
          const restored = value.zenRestore ? toggleStageZen(value) : value;
          return setStageChrome({ ...restored, zoomedPaneId: null }, "sidebar", true);
        });
        geometry.forceSidebarOpen();
      } else if (geometry.sidebarAutoFolded || !current.chrome.sidebar) {
        geometry.forceSidebarOpen();
        tiling.update((value) => setStageChrome(value, "sidebar", true));
      } else {
        geometry.clearForcedSidebar();
        tiling.update((value) => setStageChrome(value, "sidebar", false));
      }
    }
    function revealSidebar(view?: SidebarView) {
      if (view) setNavigatorView(view);
      if (geometry.sidebarCollapsed || geometry.fullStage) toggleSidebar();
      requestAnimationFrame(() => workspace.focusPane("sessions"));
    }
    function revealPrompt() {
      if (standalone) return;
      const current = tiling.get();
      if (geometry.promptW === 0)
        tiling.update((value) => {
          const restored = value.zenRestore ? toggleStageZen(value) : value;
          return setStageChrome({ ...restored, zoomedPaneId: null }, "prompt", true);
        });
      if (!current.chrome.prompt) tiling.update((value) => setStageChrome(value, "prompt", true));
    }

    return { setLayout, toggleSidebar, revealSidebar, revealPrompt };
  }, [tiling, nav, geometry, workspace, standalone, setMenu, setNavigatorView]);
}

function stagePaneActions({
  tiling,
  state,
  nav,
  geometry,
  visiblePanes,
  fleet,
  onReload,
}: {
  tiling: ReturnType<typeof createTilingStore>;
  state: import("../stage/tilingStore").TilingState;
  nav: ReturnType<typeof useStageNavigation>;
  geometry: ReturnType<typeof useStageGeometry>;
  visiblePanes: readonly import("../stage/tilingStore").PaneSlot[];
  fleet: StageFleet;
  onReload: DesktopStageOptions["onReload"];
}) {
  return {
    reloadPane: (id = state.focusedPaneId) => {
      const sid = activeTab(tiling.get(), id)?.surface.sessionId;
      const session = sid ? fleet.get().get(sid) : undefined;
      if (sessionAvailable(session) && !session.system) onReload(session);
    },
    focusedTab: activeTab(state),
    focusPane: nav.focusPane,
    toggleZoom: (id = state.focusedPaneId) => {
      nav.manualUpdate((value) => uniqueVisibleSurfaces(togglePaneZoom(focusStagePane(value, id))));
      nav.focusSlot(tiling.get().focusedPaneId);
    },
    toggleZen: () => nav.manualUpdate(toggleStageZen),
    swapPane: (id = state.focusedPaneId) => {
      const other = id === 1 ? visiblePanes.find((pane) => pane.id !== id)?.id : 1;
      if (other)
        nav.manualUpdate((value) => focusStagePane(swapStagePanes(value, id, other), other));
    },
    closePane: (id = state.focusedPaneId) => {
      nav.manualUpdate((value) => closeStagePane(value, id));
      nav.focusSlot(tiling.get().focusedPaneId);
    },
    togglePrompt: () =>
      tiling.update((value) => setStageChrome(value, "prompt", !value.chrome.prompt)),
    expandChrome: () => {
      geometry.forceSidebarOpen();
      tiling.update((value) => ({
        ...value,
        zenRestore: null,
        zoomedPaneId: null,
        chrome: {
          sidebar: true,
          prompt: true,
          topTabs: true,
          statusLine: true,
        },
      }));
    },
    resize: (split: StageSplit, delta: number, extent: number) =>
      tiling.update((value) =>
        resizeStage(value, stageResizePatch(value, split, delta, extent, geometry.scale)),
      ),
    resetSplit: (split: StageSplit) =>
      tiling.update((value) =>
        resizeStage(
          value,
          split === "sidebar"
            ? { sidebarWidth: SIDEBAR_DEFAULT_WIDTH }
            : split === "prompt"
              ? { promptWidth: PROMPT_DEFAULT_WIDTH }
              : split === "columns"
                ? { columnRatio: 0.5 }
                : { rowRatio: 0.5 },
        ),
      ),
  };
}

export type DesktopStageController = ReturnType<typeof useDesktopStageController>;
