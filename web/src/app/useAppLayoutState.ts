import { useMediaQuery, useTheme } from "@mui/material";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { sameAppChromeSessions, sameDesktopLayoutSessions } from "../sessionIdentity";
import { useClientUpdateSettings } from "../clientUpdatePreferences";
import { useAskedSession } from "../askedSession";
import { setActiveSessionId, useActiveSessionId } from "../controlPlane";
import { useOptionalDesktopWorkspaceLayout } from "../desktop/DesktopWorkspaceController";
import { DESKTOP_COMPACT_WIDTH_QUERY } from "../desktopLayout";
import type { DraftFlush } from "../documents/DraftEditor";
import { draftMissingDirectory } from "../documents/model";
import { leaveDrafts, openDrafts, useDraftRoute } from "../documents/navigation";
import { draftRepository, useDraftLibrary } from "../documents/store";
import type { WorkspaceDraftAction } from "../documents/WorkspaceDraft";
import { useFloatingComposerGeometry } from "../floatingComposerGeometry";
import { claimKeyboard } from "../keyboardClaim";
import { useMobileDrawerSurface } from "../mobileDrawerSurface";
import { useNavbarAtBottom } from "../navbarSettings";
import { setObservabilityContext } from "../observability";
import type { SessionMeta } from "../protocol";
import { sessionProviderAuthShortcut } from "../providerAuthShortcut";
import { useProviderCatalog } from "../providerCatalog";
import { shouldShowSessionErrorSnackbar } from "../sessionErrorNotice";
import { useStoreSelector } from "../store";
import { useBackdropDismiss } from "../useBackdropDismiss";
import type { SettingsControllerHandle } from "./AppWorkspacePrimitives";

function useAppDraftAndStoreSelectors(surface: "desktop" | "touch") {
  const draftRoute = useDraftRoute();
  const draftLibrary = useDraftLibrary();
  useEffect(() => {
    if (draftRoute.active && !draftRoute.id && draftLibrary.loaded) {
      const first = draftLibrary.entries.find(
        (entry) => entry.kind === "document" && !entry.deleted,
      );
      if (first) openDrafts(first.id);
      else leaveDrafts();
    }
  }, [draftRoute.active, draftRoute.id, draftLibrary.loaded, draftLibrary.entries]);
  // Deleting a directory moves its Drafts on the server without a push:
  // fetch the result once the deletion has had time to persist.
  const workspaceDirectories = useStoreSelector((snapshot) => snapshot.sessionFolders.folders);
  const draftDirectoryGone = useMemo(
    () =>
      draftMissingDirectory(
        draftLibrary.entries,
        new Set(workspaceDirectories.map((folder) => folder.id)),
      ),
    [draftLibrary.entries, workspaceDirectories],
  );
  useEffect(() => {
    if (!draftDirectoryGone) return;
    const timer = globalThis.setTimeout(() => void draftRepository().refresh(), 1000);
    return () => globalThis.clearTimeout(timer);
  }, [draftDirectoryGone, workspaceDirectories]);
  const draftBeforeLeave = useRef<DraftFlush>(() => Promise.resolve());
  const [draftAction, setDraftAction] = useState<WorkspaceDraftAction | null>(null);
  // Load the signed Provider catalog once at the app boundary so every
  // presentation helper reads the same dynamic identity registry.
  const { catalog: providerCatalog } = useProviderCatalog();
  const clientUpdateSettings = useClientUpdateSettings();
  const desktopWorkspace = useOptionalDesktopWorkspaceLayout();
  const sessions = useStoreSelector(
    (snapshot) => snapshot.sessions,
    surface === "desktop" ? sameDesktopLayoutSessions : sameAppChromeSessions,
  );
  const trashedSessions = useStoreSelector((snapshot) => snapshot.trashedSessions);
  const lastError = useStoreSelector((snapshot) => snapshot.lastError);
  const sessionsLoaded = useStoreSelector((snapshot) => snapshot.sessionsLoaded);
  // `replica` paints the last known list before the socket answers; only a
  // `live` list is authoritative for pruning and "session gone" notices.
  const sessionsSource = useStoreSelector((snapshot) => snapshot.sessionsSource);
  // The error notice is monotonically `seq`-stamped so the same message
  // text triggers the snackbar twice if it happens again. Tracking the
  // `seq` we've shown means we don't re-open after the user dismisses.
  const [shownErrorSeq, setShownErrorSeq] = useState(0);
  const providerAuthShortcut = useMemo(
    () => sessionProviderAuthShortcut(lastError, sessions, providerCatalog),
    [lastError, providerCatalog, sessions],
  );
  useEffect(() => {
    // No-op on mount; effect exists so future enhancements (e.g. coalescing
    // duplicate messages) have a hook. Keeps the reactive trace explicit.
  }, [lastError?.seq]);
  return {
    draftRoute,
    draftLibrary,
    draftBeforeLeave,
    draftAction,
    setDraftAction,
    clientUpdateSettings,
    desktopWorkspace,
    sessions,
    trashedSessions,
    lastError,
    sessionsLoaded,
    sessionsSource,
    shownErrorSeq,
    setShownErrorSeq,
    providerAuthShortcut,
  };
}

function useAppMobileDrawerShell(args: {
  mobile: boolean;
  phone: boolean;
  navbarAtBottom: boolean;
  onMobileDrawerOpenChange?: ((open: boolean) => void) | undefined;
}) {
  const { mobile, phone, navbarAtBottom, onMobileDrawerOpenChange } = args;
  const columnRef = useRef<HTMLDivElement>(null);
  const mobileLayerRef = useRef<HTMLDivElement>(null);
  const mobilePageRef = useRef<HTMLDivElement>(null);
  const mobileNavFollowRef = useRef<HTMLElement | null>(null);
  const mobileComposerFollowRef = useRef<HTMLDivElement | null>(null);
  const mobileFrostFollowRef = useRef<HTMLDivElement | null>(null);
  const mobileStatusChromeFollowRef = useRef<HTMLDivElement | null>(null);
  const { appBarRef, composerRef } = useFloatingComposerGeometry({
    surfaceRef: columnRef,
    navbarAtBottom,
    enabled: mobile,
  });
  // React detaches and reattaches a changed callback ref even when the DOM
  // node survives. Streamed session updates must not reset the geometry
  // observer, clear its disclosure hold, or publish a temporary zero height.
  const attachAppBar = useCallback(
    (element: HTMLElement | null): void => {
      appBarRef(element);
      mobileNavFollowRef.current = mobile && navbarAtBottom ? element : null;
    },
    [appBarRef, mobile, navbarAtBottom],
  );
  const attachComposer = useCallback(
    (element: HTMLDivElement | null): void => {
      composerRef(element);
      mobileComposerFollowRef.current = mobile ? element : null;
    },
    [composerRef, mobile],
  );
  const [drawerOpen, setDrawerOpen] = useState(false);
  const drawerOpenRef = useRef(false);
  useEffect(() => {
    if (!mobile) return undefined;
    return () => onMobileDrawerOpenChange?.(false);
  }, [mobile, onMobileDrawerOpenChange]);
  const mobileShellRef = useRef<HTMLDivElement>(null);
  const mobileDrawerRef = useRef<HTMLDivElement>(null);
  const mobileDrawerMaskRef = useRef<HTMLDivElement>(null);
  const mobileDrawerDimRef = useRef<HTMLDivElement>(null);
  const settleMobileDrawerRef = useRef<
    | ((
        open: boolean,
        releaseVelocity?: number,
        onSettled?: () => void,
        cachedWidth?: number,
      ) => void)
    | null
  >(null);
  const closeSessionsPeek = useBackdropDismiss<HTMLDivElement>((): void => {
    if (drawerOpen) settleMobileDrawerRef.current?.(false);
  });
  const [dialogOpen, setDialogOpen] = useState(false);
  const openNewSession = useCallback((): void => {
    // Preserve the in-gesture keyboard claim until Create's Title mounts.
    if (mobile) claimKeyboard();
    setDialogOpen(true);
  }, [mobile]);
  const [pendingCreatedSession, setPendingCreatedSession] = useState<SessionMeta | null>(null);
  const settingsControllerRef = useRef<SettingsControllerHandle>(null);
  useMobileDrawerSurface({
    mobile,
    phone,
    onMobileDrawerOpenChange,
    setDrawerOpen,
    columnRef,
    mobileLayerRef,
    mobilePageRef,
    mobileNavFollowRef,
    mobileComposerFollowRef,
    mobileFrostFollowRef,
    mobileStatusChromeFollowRef,
    mobileShellRef,
    mobileDrawerRef,
    mobileDrawerMaskRef,
    mobileDrawerDimRef,
    drawerOpenRef,
    settleMobileDrawerRef,
  });
  return {
    columnRef,
    mobileLayerRef,
    mobilePageRef,
    mobileNavFollowRef,
    mobileComposerFollowRef,
    mobileFrostFollowRef,
    mobileStatusChromeFollowRef,
    attachAppBar,
    attachComposer,
    drawerOpen,
    setDrawerOpen,
    drawerOpenRef,
    mobileShellRef,
    mobileDrawerRef,
    mobileDrawerMaskRef,
    mobileDrawerDimRef,
    settleMobileDrawerRef,
    closeSessionsPeek,
    dialogOpen,
    setDialogOpen,
    openNewSession,
    pendingCreatedSession,
    setPendingCreatedSession,
    settingsControllerRef,
  };
}

export function useAppDraftAndLayout(args: {
  surface: "desktop" | "touch";
  onMobileDrawerOpenChange?: ((open: boolean) => void) | undefined;
}) {
  const { surface, onMobileDrawerOpenChange } = args;
  const store = useAppDraftAndStoreSelectors(surface);
  const {
    draftRoute,
    draftLibrary,
    draftBeforeLeave,
    draftAction,
    setDraftAction,
    clientUpdateSettings,
    desktopWorkspace,
    sessions,
    trashedSessions,
    lastError,
    sessionsLoaded,
    sessionsSource,
    shownErrorSeq,
    setShownErrorSeq,
    providerAuthShortcut,
  } = store;
  const theme = useTheme();
  // Product identity and available space are deliberately separate axes.
  // Touch is the Mobile product; narrowing a Desktop window must never opt it
  // into Mobile's overlay composer, bottom navigation, sheets, or progressive
  // disclosure. Only the Sessions rail is allowed to collapse, below 1100px,
  // leaving the keyboard-first Prompt + Conversation workspace intact. That
  // threshold follows the useful pane floors (roughly 360 Prompt + 520
  // Conversation + rail), not a device label: Desktop spends horizontal space
  // on parallel context without squeezing the actual work panes into slivers.
  const mobile = surface === "touch";
  const phone = useMediaQuery("(max-width:767.95px) and (pointer:coarse)");
  const compactDesktopWidth = useMediaQuery(DESKTOP_COMPACT_WIDTH_QUERY);
  const desktopNavCollapsed = surface === "desktop" && compactDesktopWidth;
  const sessionsInDrawer = mobile || desktopNavCollapsed;
  // A user-collapsed Sessions pane (wide Desktop only) keeps its list mounted
  // but hidden and shows the narrow session switcher rail instead. Compact
  // Desktop already owns Sessions through the drawer above.
  const sessionsCollapsed =
    surface === "desktop" &&
    !compactDesktopWidth &&
    desktopWorkspace?.collapsedPanes.sessions === true;
  // Navbar placement belongs exclusively to the Touch product. When its user
  // picks "bottom", the AppBar moves below the transcript, just
  // above the composer (mobile-browser bottom-bar feel). The modals read the
  // same flag and force their bottom-sheet surface (see BottomSheet
  // `forceSheet`), so a tablet's bottom navbar gets bottom-up modals too
  // rather than centered dialogs.
  const prefersNavbarAtBottom = useNavbarAtBottom();
  const navbarAtBottom = mobile && prefersNavbarAtBottom;
  const floatingPanelHeight = "var(--floating-stack-h, 0px)";
  // One geometry owner measures the complete floating bottom stack. The live
  // frosted material and the settled Transcript inset consume its two outputs;
  // no child panel publishes an independent reservation.
  const shell = useAppMobileDrawerShell({
    mobile,
    phone,
    navbarAtBottom,
    onMobileDrawerOpenChange,
  });
  const activeId = useActiveSessionId();
  const errorOpen = shouldShowSessionErrorSnackbar(lastError, activeId, shownErrorSeq);
  const setActiveId = setActiveSessionId;
  const askedSession = useAskedSession(activeId, sessions, trashedSessions);
  const observabilityMachineId = sessions.find((session) => session.id === activeId)?.machine_id;
  useEffect(() => {
    setObservabilityContext({
      ...(activeId ? { session_id: activeId } : {}),
      ...(observabilityMachineId ? { machine_id: observabilityMachineId } : {}),
    });
  }, [activeId, observabilityMachineId]);
  const [transcriptScrollable, setTranscriptScrollable] = useState(false);
  return {
    draftRoute,
    draftLibrary,
    draftBeforeLeave,
    draftAction,
    setDraftAction,
    clientUpdateSettings,
    desktopWorkspace,
    sessions,
    trashedSessions,
    lastError,
    sessionsLoaded,
    sessionsSource,
    shownErrorSeq,
    setShownErrorSeq,
    providerAuthShortcut,
    theme,
    mobile,
    phone,
    sessionsInDrawer,
    sessionsCollapsed,
    navbarAtBottom,
    floatingPanelHeight,
    activeId,
    errorOpen,
    setActiveId,
    transcriptScrollable,
    setTranscriptScrollable,
    ...shell,
    pendingCreatedSession:
      askedSession === null || shell.pendingCreatedSession?.id === askedSession.id
        ? shell.pendingCreatedSession
        : askedSession,
  };
}
