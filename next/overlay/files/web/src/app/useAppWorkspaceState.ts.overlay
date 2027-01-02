import { clientCause, recordActionFailure } from "../clientFailure";
import type React from "react";
import { useCallback, useEffect, useRef, useState } from "react";
import type { SettingsProductFocus } from "../appSettings";
import { releaseMobileComposerFocus } from "../composer/mobileComposerFocus";
import type { useOptionalDesktopWorkspace } from "../desktop/DesktopWorkspaceController";
import {
  clampComposerColWidth,
  clampPromptRatio,
  collapsedSessionsPromptRatioStore,
  composerColWidthStore,
  DESKTOP_CONVERSATION_MIN,
  DESKTOP_PROMPT_MIN,
  dragCollapses,
} from "../desktopLayout";
import {
  clampSidebarWidth,
  SIDEBAR_MIN,
  sidebarWidthStore,
  useDesktopSplitters,
} from "../desktopSplitters";
import { documentNotice } from "../documents/DocumentNotifications";
import type { DraftFlush } from "../documents/DraftEditor";
import { pinnedDocId } from "../pinnedDocs/model";
import type { ReadingMode } from "../desktop/docReview/annotations";
import { openMobileDoc, openStandalonePinnedDoc, isPinnedDocHash } from "../pinnedDocs/navigation";
import { isEvalsHash, isEvalsTabKey, openEvalsWorkspace } from "../evals/route";
import { browserIdOf, openBrowserWorkspace } from "../standaloneBrowser/route";
import { openDrafts, type useDraftRoute } from "../documents/navigation";
import {
  captureTranscriptViewportAnchor,
  setTranscriptProjection,
  useExploreSessionState,
} from "../explore/exploreStore";
import { openMobileProduct } from "../mobile/appPagerMotion";
import { linkedSession } from "../controlPlane";
import type { SessionMeta } from "../protocol";
import { useSessionFocusLifecycle } from "../sessionFocusLifecycle";
import { PICK_SESSION_EVENT, pickSessionDetail, type PickSessionDetail } from "../sessionPickRequest";
import { admitSuccessor } from "../successorHandoff";
import { useSettledState } from "../settledState";
import type { ProviderSettingsTarget, SettingsTab } from "../SettingsShell";
import { openSession, releaseInactiveHistory, seedCreatedSession, trashItems, useStoreSelector, currentSessions, currentSessionFolders } from "../store";
import { sidebarDescendantCount } from "../sessions/sessionChildGroups";
export { canApplyUpdateNow } from "../store";
import type { Mode as ThemeMode } from "../theme";
import { retainTranscriptViewportSessions } from "../transcriptViewportStore";
import { movedToTrash } from "../trashFeedback";
import { noteNavigation } from "../uiContinuity/marks";
import { sessionForPermanentDeleteFallback, sessionIsWorking } from "../trashModel";
import { useBootPresentation } from "../useBootPresentation";
import { useReliableTouchTap } from "../useReliableTouchTap";
import type { SettingsControllerHandle } from "./AppWorkspacePrimitives";
import { useSessionSwitchMonitoring } from "./useSessionSwitchMonitoring";
export { useAppDesktopTabsAndVisits } from "./useAppDesktopTabs";
export { useAppDraftAndLayout } from "./useAppLayoutState";

export interface ExploreComposeIntent {
  kind: "new_page" | "follow_up";
  targetPageId: string | null;
  knownPageIds: string[];
}

export function useAppDialogAndSplitterState(args: {
  surface: "desktop" | "touch";
  mobile: boolean;
  sessionsCollapsed: boolean;
  desktopWorkspace: ReturnType<typeof useOptionalDesktopWorkspace>;
  setDrawerOpen: React.Dispatch<React.SetStateAction<boolean>>;
  drawerOpenRef: React.MutableRefObject<boolean>;
  onMobileDrawerOpenChange?: ((open: boolean) => void) | undefined;
  settleMobileDrawerRef: React.MutableRefObject<
    ((open: boolean, initialVelocityPxPerMs?: number) => void) | null
  >;
  settingsControllerRef: React.RefObject<SettingsControllerHandle | null>;
}) {
  const {
    surface,
    sessionsCollapsed,
    desktopWorkspace,
    setDrawerOpen,
    drawerOpenRef,
    onMobileDrawerOpenChange,
    settleMobileDrawerRef,
    settingsControllerRef,
  } = args;
  const [exploreComposeIntent, setExploreComposeIntent] =
    useSettledState<ExploreComposeIntent | null>(null);
  const openSettings = useCallback(
    (
      tab: SettingsTab,
      section?: SettingsProductFocus,
      providerTarget?: ProviderSettingsTarget,
    ): void => {
      settingsControllerRef.current?.open(tab, section, providerTarget);
    },
    [],
  );
  const openCodeTap = useReliableTouchTap<HTMLButtonElement>((): void => {
    releaseMobileComposerFocus();
    if (drawerOpenRef.current) {
      drawerOpenRef.current = false;
      onMobileDrawerOpenChange?.(false);
      settleMobileDrawerRef.current?.(false);
    }
    openMobileProduct("review");
  });
  const [sessionsHeaderActions, setSessionsHeaderActions] = useState<HTMLElement | null>(null);
  const splitters = useDesktopSplitters({
    surface,
    sessionsCollapsed,
    desktopWorkspace,
    setDrawerOpen,
  });
  const [pendingDelete, setPendingDelete] = useState<SessionMeta | null>(null);
  const requestDelete = (session: SessionMeta): void => {
    if (surface === "desktop" || sessionIsWorking(session) ||
      sidebarDescendantCount(session.id, currentSessions(), currentSessionFolders()) > 0) {
      setPendingDelete(session);
      return;
    }
    movedToTrash(session, trashItems({ sessions: [session.id] }), {
      onPinnedRefusal: () => setPendingDelete(sessionForPermanentDeleteFallback(session)),
    }).catch((error) => recordActionFailure("delete", "ack", clientCause(error)));
  };
  const newSessionFolderRef = useRef<string | null>(null);
  const [pendingInfo, setPendingInfo] = useState<SessionMeta | null>(null);
  const [pendingReload, setPendingReload] = useState<SessionMeta | null>(null);
  return {
    exploreComposeIntent,
    setExploreComposeIntent,
    openSettings,
    openCodeTap,
    sessionsHeaderActions,
    setSessionsHeaderActions,
    ...splitters,
    pendingDelete,
    setPendingDelete,
    requestDelete,
    newSessionFolderRef,
    pendingInfo,
    setPendingInfo,
    pendingReload,
    setPendingReload,
  };
}

function createWorkspaceItemPicker(args: {
  mobile: boolean;
  beginSwitch: ReturnType<typeof useSessionSwitchMonitoring>;
  draftRoute: ReturnType<typeof useDraftRoute>;
  draftBeforeLeave: React.MutableRefObject<DraftFlush>;
  drawerOpenRef: React.MutableRefObject<boolean>;
  onMobileDrawerOpenChange?: ((open: boolean) => void) | undefined;
  settleMobileDrawerRef: React.MutableRefObject<
    ((open: boolean, initialVelocityPxPerMs?: number) => void) | null
  >;
  setDrawerOpen: React.Dispatch<React.SetStateAction<boolean>>;
  setActiveId: (id: string | null) => void;
  arriveAtSession: (id: string) => void;
}) {
  const {
    mobile,
    beginSwitch,
    draftRoute,
    draftBeforeLeave,
    drawerOpenRef,
    onMobileDrawerOpenChange,
    settleMobileDrawerRef,
    setDrawerOpen,
    setActiveId,
    arriveAtSession,
  } = args;
  function pick(id: string, mode?: ReadingMode): void {
    const measurement = pinnedDocId(id) || isEvalsTabKey(id) || browserIdOf(id) ? undefined : beginSwitch(id);
    if (!draftRoute.id) {
      measurement?.accept();
      selectWorkspaceItem(id, mode);
      return;
    }
    const select = (): void => {
      measurement?.accept();
      selectWorkspaceItem(id, mode);
    };
    void draftBeforeLeave.current().then(select).catch((error: Error) => {
      measurement?.fail();
      documentNotice(error.message);
    });
  }
  function selectWorkspaceItem(id: string, mode?: ReadingMode): void {
    globalThis.dispatchEvent(new CustomEvent("cowboy:transcript-save-viewport"));
    // Whatever was being opened before, the person goes here now (promptTarget.ts).
    globalThis.dispatchEvent(new CustomEvent("matrix-chosen", { detail: id }));
    // Selection is navigation, so acknowledge it in the same input frame.
    // The target shell (session identity, status and composer) can render
    // immediately while its independently-hydrated transcript shows its own
    // structural loading state. Delaying this until the drawer's settle
    // callback made a successful tap look ignored, then changed everything
    // at once after the motion had finished.
    const pinned = pinnedDocId(id);
    const browser = browserIdOf(id);
    const elsewhere = pinned || browser || isEvalsTabKey(id) || id.startsWith("draft:");
    noteNavigation(elsewhere ? "workspace" : "session");
    if (isEvalsTabKey(id)) openEvalsWorkspace();
    else if (browser) openBrowserWorkspace(browser);
    else if (pinned) {
      if (mobile) openMobileDoc({ kind: "pinned_doc", id: pinned });
      else openStandalonePinnedDoc(pinned, mode);
    } else if (id.startsWith("draft:")) openDrafts(id.slice(6));
    else {
      openSession(id);
      setActiveId(id);
      arriveAtSession(id);
    }
    if (mobile) {
      // Close before React can rebind the drawer. A session switch used
      // to remount the controller and restore the still-open ref.
      drawerOpenRef.current = false;
      onMobileDrawerOpenChange?.(false);
      if (settleMobileDrawerRef.current) {
        settleMobileDrawerRef.current(false);
      } else {
        setDrawerOpen(false);
      }
    } else {
      setDrawerOpen(false);
    }
  }
  return { pick, selectWorkspaceItem };
}

export function createInactiveHistoryTrimmer(release: (id: string) => void, delay = 180) {
  let previous: string | null = null;
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  return {
    visit(current: string | null) {
      if (current) {
        clearTimeout(timers.get(current));
        timers.delete(current);
      }
      if (previous && previous !== current) {
        const id = previous;
        timers.set(id, setTimeout(() => {
          timers.delete(id);
          release(id);
        }, delay));
      }
      previous = current;
    },
    clear() {
      for (const timer of timers.values()) clearTimeout(timer);
      timers.clear();
      previous = null;
    },
  };
}

export function useAppSessionEffects(args: {
  surface: "desktop" | "touch";
  themeMode: ThemeMode;
  mobile: boolean;
  sessions: SessionMeta[];
  trashedSessions: SessionMeta[];
  sessionsLoaded: boolean;
  sessionsSource: "none" | "replica" | "live";
  active: SessionMeta | null;
  pendingCreatedSession: SessionMeta | null;
  setPendingCreatedSession: React.Dispatch<React.SetStateAction<SessionMeta | null>>;
  draftRoute: ReturnType<typeof useDraftRoute>;
  draftBeforeLeave: React.MutableRefObject<DraftFlush>;
  restoredFocusRef: React.MutableRefObject<string | null>;
  goneCheckedRef: React.MutableRefObject<boolean>;
  drawerOpenRef: React.MutableRefObject<boolean>;
  onMobileDrawerOpenChange?: ((open: boolean) => void) | undefined;
  settleMobileDrawerRef: React.MutableRefObject<
    ((open: boolean, initialVelocityPxPerMs?: number) => void) | null
  >;
  setDrawerOpen: React.Dispatch<React.SetStateAction<boolean>>;
  setActiveId: (id: string | null) => void;
  arriveAtSession: (id: string) => void;
  setExploreComposeIntent: React.Dispatch<React.SetStateAction<ExploreComposeIntent | null>>;
}) {
  const {
    themeMode,
    mobile,
    sessions,
    trashedSessions,
    sessionsLoaded,
    sessionsSource,
    active,
    pendingCreatedSession,
    setPendingCreatedSession,
    draftRoute,
    draftBeforeLeave,
    restoredFocusRef,
    goneCheckedRef,
    drawerOpenRef,
    onMobileDrawerOpenChange,
    settleMobileDrawerRef,
    setDrawerOpen,
    setActiveId,
    arriveAtSession,
    setExploreComposeIntent,
  } = args;
  const activePainted = useStoreSelector(
    (snapshot) =>
      active === null ||
      snapshot.hydrated.has(active.id) ||
      (snapshot.timelines.get(active.id)?.length ?? 0) > 0,
  );
  useBootPresentation({
    painted: sessionsLoaded && activePainted,
    sessionId: active?.id ?? null,
    themeMode,
    busy: active?.status === "busy" || active?.status === "starting",
  });
  useEffect(() => {
    if (
      pendingCreatedSession &&
      (sessions.some((session) => session.id === pendingCreatedSession.id) ||
        // The live list answered without the linked session.
        (pendingCreatedSession === linkedSession && sessionsSource === "live"))
    ) {
      setPendingCreatedSession(null);
    }
  }, [pendingCreatedSession, sessions, sessionsSource]);
  const exploreState = useExploreSessionState(active?.id ?? "__none__");
  const changeTranscriptProjection = useCallback(
    (sessionId: string, projection: "history" | "explore"): void => {
      const anchor = captureTranscriptViewportAnchor(sessionId);
      setTranscriptProjection(sessionId, projection, anchor);
    },
    [],
  );
  useEffect(() => {
    setExploreComposeIntent(null);
  }, [active?.id, exploreState.projection]);
  const historyTrims = useRef(createInactiveHistoryTrimmer(releaseInactiveHistory));
  useEffect(() => {
    historyTrims.current.visit(active?.id ?? null);
  }, [active?.id]);
  useEffect(() => {
    const trims = historyTrims.current;
    return () => trims.clear();
  }, []);
  useEffect(() => {
    if (sessionsSource !== "live") return;
    retainTranscriptViewportSessions(new Set(sessions.map((session) => session.id)));
  }, [sessions, sessionsSource]);

  useSessionFocusLifecycle({
    active,
    sessions,
    trashedSessions,
    sessionsSource,
    draftActive: draftRoute.active || isPinnedDocHash(globalThis.location?.hash ?? "") || isEvalsHash(globalThis.location?.hash ?? ""),
    restoredFocusRef,
    goneCheckedRef,
  });

  // A surface outside this app (the Mobile connection sheet) opens a session
  // through the same path as a sessions-list tap, so drawer settling and the
  // persisted active id stay owned here.
  useEffect(() => {
    const onPickRequest = (event: Event): void => {
      const id = pickSessionDetail(event);
      const { session: created, handoff } = (event as CustomEvent<Partial<PickSessionDetail>>).detail ?? {};
      if (created?.id === id) {
        seedCreatedSession(created);
        if (handoff) admitSuccessor(created, handoff);
        setPendingCreatedSession(created);
      }
      if (id !== null) pick(id);
    };
    globalThis.addEventListener(PICK_SESSION_EVENT, onPickRequest);
    return () => globalThis.removeEventListener(PICK_SESSION_EVENT, onPickRequest);
  });

  const beginSwitch = useSessionSwitchMonitoring(args.surface, draftRoute.id ? null : active?.id ?? null);
  const { pick, selectWorkspaceItem } = createWorkspaceItemPicker({
    beginSwitch,
    mobile,
    draftRoute,
    draftBeforeLeave,
    drawerOpenRef,
    onMobileDrawerOpenChange,
    settleMobileDrawerRef,
    setDrawerOpen,
    setActiveId,
    arriveAtSession,
  });
  return {
    exploreState,
    changeTranscriptProjection,
    pick,
    selectWorkspaceItem,
  };
}

export function createAppSplitterHandlers(args: {
  desktopWorkspace: ReturnType<typeof useOptionalDesktopWorkspace>;
  sessionsCollapsed: boolean;
  widthRef: React.MutableRefObject<number>;
  colWidthRef: React.MutableRefObject<number>;
  promptRatioRef: React.MutableRefObject<number>;
  setResizing: React.Dispatch<React.SetStateAction<boolean>>;
  setSidebarWidth: React.Dispatch<React.SetStateAction<number>>;
  setSessionsCollapseIntent: React.Dispatch<React.SetStateAction<boolean>>;
  setColResizing: React.Dispatch<React.SetStateAction<boolean>>;
  setColWidth: React.Dispatch<React.SetStateAction<number>>;
  setPromptRatio: React.Dispatch<React.SetStateAction<number>>;
  setWorkCollapseIntent: React.Dispatch<React.SetStateAction<"prompt" | "conversation" | null>>;
}) {
  const {
    desktopWorkspace,
    sessionsCollapsed,
    widthRef,
    colWidthRef,
    promptRatioRef,
    setResizing,
    setSidebarWidth,
    setSessionsCollapseIntent,
    setColResizing,
    setColWidth,
    setPromptRatio,
    setWorkCollapseIntent,
  } = args;
  // VSCode-style divider drag. Pointer capture keeps move/up events flowing
  // to the handle even when the pointer outruns it, so a fast drag never
  // "drops". Only the primary button starts a resize. Width is derived from
  // the pointer delta off the drag's start, re-clamped each move; the final
  // value is persisted on release (see widthRef rationale above).
  function startResize(e: React.PointerEvent<HTMLDivElement>): void {
    if (e.button !== 0) return;
    e.preventDefault();
    const startX = e.clientX;
    const startWidth = widthRef.current;
    const el = e.currentTarget;
    el.setPointerCapture(e.pointerId);
    setResizing(true);
    // Overshooting the minimum folds Sessions away on release; the drag
    // previews that by dimming the rail. Its width stays what it was.
    let collapse = false;
    const onMove = (ev: PointerEvent): void => {
      const raw = startWidth + (ev.clientX - startX);
      const next = desktopWorkspace !== null && dragCollapses(raw, SIDEBAR_MIN);
      if (next !== collapse) {
        collapse = next;
        setSessionsCollapseIntent(next);
      }
      setSidebarWidth(clampSidebarWidth(collapse ? startWidth : raw));
    };
    const onUp = (): void => {
      el.releasePointerCapture(e.pointerId);
      el.removeEventListener("pointermove", onMove);
      el.removeEventListener("pointerup", onUp);
      setResizing(false);
      setSessionsCollapseIntent(false);
      sidebarWidthStore.set(widthRef.current);
      if (collapse) desktopWorkspace?.togglePane("sessions");
    };
    el.addEventListener("pointermove", onMove);
    el.addEventListener("pointerup", onUp);
  }

  // Splitter between the composer column (left) and the transcript (right) in
  // split mode. Same mechanics as startResize: pointer-capture so a fast drag
  // never drops, clamp each move, persist once on release. Drag right → the
  // composer column grows.
  function startColResize(e: React.PointerEvent<HTMLDivElement>): void {
    if (e.button !== 0) return;
    e.preventDefault();
    const startX = e.clientX;
    const startWidth = colWidthRef.current;
    const el = e.currentTarget;
    el.setPointerCapture(e.pointerId);
    setColResizing(true);
    // Measure the rendered geometry: the stored width may exceed what the
    // Conversation floor lets Prompt occupy. Overshooting either pane's
    // floor folds that pane away on release and keeps the stored width.
    const renderedPrompt = el.previousElementSibling?.getBoundingClientRect().width ?? startWidth;
    const containerWidth = el.parentElement?.getBoundingClientRect().width ?? 0;
    let collapse: "prompt" | "conversation" | null = null;
    const ratioLayout = sessionsCollapsed && containerWidth > 0;
    const startRatio = promptRatioRef.current;
    const onMove = (ev: PointerEvent): void => {
      const dx = ev.clientX - startX;
      const rawPrompt = renderedPrompt + dx;
      const next =
        desktopWorkspace === null
          ? null
          : dragCollapses(rawPrompt, DESKTOP_PROMPT_MIN)
            ? "prompt"
            : dragCollapses(containerWidth - rawPrompt, DESKTOP_CONVERSATION_MIN)
              ? "conversation"
              : null;
      if (next !== collapse) {
        collapse = next;
        setWorkCollapseIntent(next);
      }
      if (ratioLayout) {
        setPromptRatio(
          collapse ? startRatio : clampPromptRatio((renderedPrompt + dx) / containerWidth),
        );
      } else {
        setColWidth(clampComposerColWidth(collapse ? startWidth : startWidth + dx));
      }
    };
    const onUp = (): void => {
      el.releasePointerCapture(e.pointerId);
      el.removeEventListener("pointermove", onMove);
      el.removeEventListener("pointerup", onUp);
      setColResizing(false);
      setWorkCollapseIntent(null);
      if (ratioLayout) collapsedSessionsPromptRatioStore.set(promptRatioRef.current);
      else composerColWidthStore.set(colWidthRef.current);
      if (collapse) desktopWorkspace?.togglePane(collapse);
    };
    el.addEventListener("pointermove", onMove);
    el.addEventListener("pointerup", onUp);
  }
  return { startResize, startColResize };
}
