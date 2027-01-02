import {
  OPEN_CARD_BROWSER,
  parseBrowserRoute,
  openBrowserWorkspace,
} from "../standaloneBrowser/route";
import { refreshBrowsersSoon } from "../standaloneBrowser/store";
import { discardSignal } from "../discardSignal";
import { SessionActionCancelled } from "../sessionActionWait";
import { useSessionInfo } from "../sessions/useSessionInfo";
import { Alert, Button, Snackbar, Typography } from "@mui/material";
import type React from "react";
import {
  forwardRef,
  memo,
  useCallback,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
} from "react";
import {
  appSettingsFromEvent,
  OPEN_APP_SETTINGS_EVENT,
  type SettingsProductFocus,
} from "../appSettings";
import { scheduleDesktopEditorInsertForSession } from "../desktop/editorInsert";
import { StableCreateDialog } from "../appSessionChrome";
import { DeleteSessionShell } from "../DeleteSessionShell";
import { useSessionTrashCount } from "../sessions/useSessionTrashCount";
import { type DraftFlush } from "../documents/DraftEditor";
import { leaveDrafts } from "../documents/navigation";
import { WorkspaceDraftActions, type WorkspaceDraftAction } from "../documents/WorkspaceDraft";
import { MOBILE_NOTICE_BOTTOM } from "../floatingComposerGeometry";
import { useNavbarAtBottom } from "../navbarSettings";
import type { SessionMeta } from "../protocol";
import { ResourceLightbox } from "../ResourceLightbox";
import { AutomationDeepLinkDialog } from "../automations/AutomationDeepLinkDialog";
import { EnvironmentRequestDialog } from "../projectEnvironments/EnvironmentRequestDialog";
import { CardeaReviewDialog } from "../auth/CardeaReviewDialog";
import { SESSION_FOLDER_SHEET_HOST } from "../SessionFolderUi";
import { SessionOverviewRows } from "../SessionList";
import { SessionReloadDialog } from "../SessionReloadDialog";
import {
  type ProviderSettingsIntent,
  type ProviderSettingsTarget,
  SettingsShell,
  type SettingsTab,
} from "../SettingsShell";
import { MobileBrowserRoute } from "../standaloneBrowser/MobileBrowserRoute";
import { Sheet } from "../Sheet";
import { RenameHost } from "../rename/RenameHost";
import { releaseMobileComposerFocus } from "../composer/mobileComposerFocus";
import type { ProviderAuthShortcut } from "../providerAuthShortcut";
import type { ErrorNotice } from "../store/types";
import { deleteSession, stopAndTrashSession, trashItems } from "./appDialogActions";
import { movedToTrash } from "../trashFeedback";
import { sessionForPermanentDeleteFallback } from "../trashModel";
import { UNDO_NOTICE_MS } from "../undoHistory";
import { ToastStack, ToastSurface } from "../ui/toast";
import type { Mode as ThemeMode } from "../theme";
import type { SettingsControllerHandle } from "./AppWorkspacePrimitives";
import { previewCreatedPlacement, useSyncStatus } from "./useAppChromeStore";
import { isDesktopConnectionOutage } from "../desktop/shell/resilienceModel";
import type { SyncPhase } from "../syncStatus";
import { isFetchFailure, NETWORK_FAILURE_MESSAGE } from "../actionErrorMessage";

export const SettingsController = memo(
  forwardRef<
    SettingsControllerHandle,
    {
      mobile: boolean;
      themeMode: ThemeMode;
      onSetThemeMode: (m: ThemeMode) => void;
    }
  >(function SettingsController({ mobile, themeMode, onSetThemeMode }, ref) {
    const [open, setOpen] = useState(false);
    const [initialTab, setInitialTab] = useState<SettingsTab>("settings");
    const [initialSection, setInitialSection] = useState<SettingsProductFocus>("agent");
    const providerRequestSequence = useRef(0);
    const [initialProviderIntent, setInitialProviderIntent] = useState<
      ProviderSettingsIntent | undefined
    >(undefined);
    const openSettings = useCallback(
      (
        tab: SettingsTab,
        section: SettingsProductFocus = "agent",
        providerTarget?: ProviderSettingsTarget,
      ): void => {
        // A full-cover Mobile sheet ends the current Composer focus session.
        // This stays inside the isolated controller so the focus boundary does
        // not also schedule a render of the transcript/composer owner.
        if (mobile) releaseMobileComposerFocus();
        setInitialTab(tab);
        setInitialSection(section);
        if (providerTarget) {
          providerRequestSequence.current += 1;
          setInitialProviderIntent({
            ...providerTarget,
            requestId: providerRequestSequence.current,
          });
        } else {
          setInitialProviderIntent(undefined);
        }
        setOpen(true);
      },
      [mobile],
    );
    useEffect(() => {
      const onOpen = (event: Event): void => {
        const detail = appSettingsFromEvent(event);
        openSettings(detail.tab ?? "settings", detail.section ?? "agent");
      };
      globalThis.addEventListener(OPEN_APP_SETTINGS_EVENT, onOpen);
      return () => {
        globalThis.removeEventListener(OPEN_APP_SETTINGS_EVENT, onOpen);
      };
    }, [openSettings]);
    useEffect(() => {
      if (mobile) return;
      const openBrowser = (event: Event) => {
        const route = (event as CustomEvent<{ route: string }>).detail?.route;
        if (!route || !parseBrowserRoute(route)) return;
        event.preventDefault();
        setOpen(false);
        refreshBrowsersSoon();
        openBrowserWorkspace(route);
      };
      globalThis.addEventListener(OPEN_CARD_BROWSER, openBrowser);
      return () => globalThis.removeEventListener(OPEN_CARD_BROWSER, openBrowser);
    }, [mobile]);
    useImperativeHandle(ref, () => ({ open: openSettings }), [openSettings]);
    return (
      <SettingsShell
        open={open}
        onClose={(): void => setOpen(false)}
        initialTab={initialTab}
        initialSection={initialSection}
        initialProviderIntent={initialProviderIntent}
        themeMode={themeMode}
        onSetThemeMode={onSetThemeMode}
      />
    );
  }),
);

/** Subscribe only while the responsive session Trash confirmation is open. */
function PendingDeleteDialog({
  pendingDelete,
  setPendingDelete,
}: {
  pendingDelete: SessionMeta;
  setPendingDelete: React.Dispatch<React.SetStateAction<SessionMeta | null>>;
}) {
  const descendantCount = useSessionTrashCount(pendingDelete.id);
  return (
    <DeleteSessionShell
      session={pendingDelete}
      descendantCount={descendantCount}
      onClose={() => setPendingDelete((current) => current === pendingDelete ? null : current)}
      onStopAndTrash={async (owner) => {
        const target = pendingDelete;
        await movedToTrash(
          target,
          target.status === "busy" ? stopAndTrashSession(target.id, owner) : trashItems({ sessions: [target.id] }, owner),
          {
            descendantCount,
            onPinnedRefusal: () => setPendingDelete((current) => current === target ? sessionForPermanentDeleteFallback(target) : current),
          },
        );
        // A pinned refusal replaces the confirmation with a new decision.
        // Do not close that successor, or an independently replaced target.
        setPendingDelete((current) => current === target ? null : current);
      }}
      onDeletePermanently={async (owner) => {
        try {
          await deleteSession(pendingDelete.id, { owner });
        } catch (error) {
          // Preserve the existing modal settlement: the command owner already
          // recorded a real failure; an unsent cancellation has no effect.
          discardSignal(error instanceof SessionActionCancelled ? "cancelled" : "already_reported", error);
        } finally {
          setPendingDelete((current) => current === pendingDelete ? null : current);
        }
      }}
    />
  );
}

export function SessionInfoShell({
  session,
  onClose,
}: {
  session: SessionMeta | null;
  onClose: () => void;
}): React.JSX.Element | null {
  const navbarAtBottom = useNavbarAtBottom();
  const { info, error } = useSessionInfo(session?.id);
  if (!session) return null;
  let body: React.JSX.Element;
  if (error) {
    body = (
      <Typography color="error" variant="body2" sx={{ p: 1 }}>
        Couldn't load session info.
      </Typography>
    );
  } else if (!info) {
    body = (
      <Typography variant="body2" sx={{ p: 1, color: "text.secondary" }}>
        Loading…
      </Typography>
    );
  } else {
    body = <SessionOverviewRows info={info} live={session} />;
  }
  return (
    <Sheet
      forceSheet={navbarAtBottom}
      cover={navbarAtBottom}
      open
      onClose={onClose}
      title="Session info"
      islandContext={
        navbarAtBottom
          ? {
              title: session.title || "Session info",
              status: session.status,
              facts: [
                { label: "Provider", value: session.provider },
                { label: "Workspace", value: session.cwd },
              ],
            }
          : undefined
      }
    >
      {body}
    </Sheet>
  );
}

/** The view also supports local success feedback; server ErrorNotice still
 * carries its established three severities. */
type AppNotice = Omit<ErrorNotice, "severity"> & {
  severity?: "error" | "warning" | "info" | "success";
};

/** ErrorNotice has no transport-origin tag. Match only bare, global network
 * copy that the outage card already explains, never errors naming an action
 * or a session (e.g. "Could not save draft: connection lost"). */
export function isRedundantConnectionError(
  notice: AppNotice | null | undefined,
  phase: SyncPhase,
  providerAuth: boolean,
): boolean {
  if (
    !notice ||
    !isDesktopConnectionOutage(phase) ||
    providerAuth ||
    notice.sessionId !== undefined ||
    notice.severity === "info" ||
    notice.severity === "success"
  )
    return false;
  const message = notice.message.trim().replace(/^(?:TypeError|Error):\s*/i, "");
  return (
    message === NETWORK_FAILURE_MESSAGE ||
    isFetchFailure(new TypeError(message)) ||
    /^(?:(?:the )?(?:matrix |network |websocket )?connection (?:lost|closed|failed|reset|disconnected|error)|network error|websocket (?:failed|closed|disconnected|error)|disconnected|offline|(?:failed to connect to|disconnected from) matrix(?: server)?)\.?$/i.test(
      message,
    )
  );
}

export interface AppDialogsHostProps {
  mobile: boolean;
  navbarAtBottom: boolean;
  themeMode: ThemeMode;
  onSetThemeMode: (mode: ThemeMode) => void;
  draftAction: WorkspaceDraftAction | null;
  setDraftAction: React.Dispatch<React.SetStateAction<WorkspaceDraftAction | null>>;
  draftBeforeLeave: React.MutableRefObject<DraftFlush>;
  draftRouteId: string | null;
  dialogOpen: boolean;
  setDialogOpen: React.Dispatch<React.SetStateAction<boolean>>;
  newSessionFolderRef: React.MutableRefObject<string | null>;
  setPendingCreatedSession: React.Dispatch<React.SetStateAction<SessionMeta | null>>;
  setActiveId: (id: string | null) => void;
  drawerOpenRef: React.MutableRefObject<boolean>;
  onMobileDrawerOpenChange?: ((open: boolean) => void) | undefined;
  settleMobileDrawerRef: React.MutableRefObject<
    ((open: boolean, initialVelocityPxPerMs?: number) => void) | null
  >;
  setDrawerOpen: React.Dispatch<React.SetStateAction<boolean>>;
  pendingDelete: SessionMeta | null;
  setPendingDelete: React.Dispatch<React.SetStateAction<SessionMeta | null>>;
  pendingReload: SessionMeta | null;
  setPendingReload: React.Dispatch<React.SetStateAction<SessionMeta | null>>;
  pendingInfo: SessionMeta | null;
  setPendingInfo: React.Dispatch<React.SetStateAction<SessionMeta | null>>;
  settingsControllerRef: React.RefObject<SettingsControllerHandle | null>;
  activeSession: SessionMeta | null;
  errorOpen: boolean;
  lastError: AppNotice | null | undefined;
  setShownErrorSeq: React.Dispatch<React.SetStateAction<number>>;
  providerAuthShortcut: ProviderAuthShortcut | null;
  openSettings: (
    tab: SettingsTab,
    section?: SettingsProductFocus,
    providerTarget?: ProviderSettingsTarget,
  ) => void;
}

interface AppErrorSnackbarProps {
  mobile: boolean;
  errorOpen: boolean;
  lastError: AppNotice | null | undefined;
  setShownErrorSeq: React.Dispatch<React.SetStateAction<number>>;
  providerAuthShortcut: ProviderAuthShortcut | null;
  openSettings: (
    tab: SettingsTab,
    section?: SettingsProductFocus,
    providerTarget?: ProviderSettingsTarget,
  ) => void;
}

export function AppErrorSnackbar(props: AppErrorSnackbarProps): React.JSX.Element | null {
  if (!props.errorOpen) return null;
  return props.mobile ? <AppErrorNotice {...props} /> : <DesktopAppErrorNotice {...props} />;
}

function DesktopAppErrorNotice(props: AppErrorSnackbarProps) {
  const { phase } = useSyncStatus();
  const { lastError, providerAuthShortcut, setShownErrorSeq } = props;
  const suppressed = isRedundantConnectionError(lastError, phase, providerAuthShortcut !== null);
  const seq = suppressed ? lastError?.seq : undefined;
  useEffect(() => {
    // Consume the redundant notice, rather than letting stale disconnect
    // copy resurface over the Reconnected card when the socket goes live.
    if (seq !== undefined) setShownErrorSeq((previous) => Math.max(previous, seq));
  }, [seq, setShownErrorSeq]);
  return suppressed ? null : <AppErrorNotice {...props} />;
}

function AppErrorNotice(props: AppErrorSnackbarProps): React.JSX.Element {
  const { mobile, lastError, setShownErrorSeq, providerAuthShortcut, openSettings } = props;
  const dismiss = (): void => setShownErrorSeq(lastError?.seq ?? 0);
  const authenticate = providerAuthShortcut
    ? () => {
        dismiss();
        openSettings("providers", undefined, {
          providerId: providerAuthShortcut.providerId,
          autoBeginAuthentication: true,
        });
      }
    : undefined;
  const offered = lastError?.action;
  const action = providerAuthShortcut && authenticate
    ? { label: providerAuthShortcut.actionLabel, run: authenticate }
    : offered && {
        label: offered.label,
        run: () => {
          dismiss();
          offered.run();
        },
      };
  if (!mobile) {
    return (
      <ToastStack>
        <ToastSurface
          key={lastError?.seq}
          variant={providerAuthShortcut ? "error" : (lastError?.severity ?? "error")}
          title={providerAuthShortcut?.message ?? lastError?.message ?? ""}
          role="alert"
          durationMs={UNDO_NOTICE_MS}
          onDismiss={dismiss}
          actions={
            action ? [{ label: action.label, kind: "primary", onClick: action.run }] : undefined
          }
        />
      </ToastStack>
    );
  }
  return (
    <Snackbar
      open
      // One duration for every notice (hover pauses it).
      autoHideDuration={UNDO_NOTICE_MS}
      onClose={dismiss}
      anchorOrigin={{
        vertical: "bottom",
        horizontal: "center",
      }}
      // Lift above the measured Composer stack on mobile so the toast
      // never covers the input or its action row.
      sx={{
        bottom: {
          xs: MOBILE_NOTICE_BOTTOM,
          sm: 24,
        },
      }}
    >
      <Alert
        severity={lastError?.severity ?? "error"}
        variant="filled"
        action={
          action ? (
            <Button color="inherit" size="small" onClick={action.run}>
              {action.label}
            </Button>
          ) : undefined
        }
        onClose={dismiss}
        sx={{ maxWidth: 480 }}
      >
        {providerAuthShortcut?.message ?? lastError?.message ?? ""}
      </Alert>
    </Snackbar>
  );
}

export function AppDialogsHost(props: AppDialogsHostProps): React.JSX.Element {
  const {
    mobile,
    themeMode,
    onSetThemeMode,
    draftAction,
    setDraftAction,
    draftBeforeLeave,
    draftRouteId,
    dialogOpen,
    setDialogOpen,
    newSessionFolderRef,
    setPendingCreatedSession,
    setActiveId,
    settleMobileDrawerRef,
    setDrawerOpen,
    pendingDelete,
    setPendingDelete,
    pendingReload,
    setPendingReload,
    pendingInfo,
    setPendingInfo,
    settingsControllerRef,
    errorOpen,
    lastError,
    setShownErrorSeq,
    providerAuthShortcut,
    openSettings,
  } = props;
  return (
    <>
      {mobile && <MobileBrowserRoute />}
      {draftAction && (
        <WorkspaceDraftActions
          key={draftAction.draft.id + draftAction.action}
          request={draftAction}
          onClose={() => setDraftAction(null)}
          beforeLeave={draftBeforeLeave}
          activeId={draftRouteId}
          onRemoved={leaveDrafts}
        />
      )}
      <StableCreateDialog
        open={dialogOpen}
        initialFolder={newSessionFolderRef.current}
        onClose={(): void => {
          newSessionFolderRef.current = null;
          setDialogOpen(false);
        }}
        previewPlacement={previewCreatedPlacement}
        onCreated={(session): void => {
          // The daemon returns a durable Starting session before its
          // Machine workspace and worker are ready. Select it now so
          // preparation belongs to the destination page, not to the
          // creation sheet. Do not defer this state behind drawer
          // animation: the id already names a real persisted session.
          setPendingCreatedSession(session);
          setActiveId(session.id);
          if (!mobile) scheduleDesktopEditorInsertForSession(session.id);
          // Creation already records placement on the Controller.
          // Do not enqueue a second move to a directory which may
          // have been removed while the workspace was preparing.
          newSessionFolderRef.current = null;
          if (mobile && settleMobileDrawerRef.current) {
            settleMobileDrawerRef.current(false, 0);
          } else {
            setDrawerOpen(false);
          }
        }}
      />
      {pendingDelete && (
        <PendingDeleteDialog key={`${pendingDelete.id}:${pendingDelete.status}:${pendingDelete.worker_pinned ?? false}`} pendingDelete={pendingDelete} setPendingDelete={setPendingDelete} />
      )}
      {/* Folder sheets opened from inside the Sessions list mount here,
                beside the session shells: outside the Mobile drawer layer and
                inside the keyboard-resized app box (see SessionFolderUi). */}
      <div {...{ [SESSION_FOLDER_SHEET_HOST]: "" }} />
      <RenameHost desktop={!mobile} />
      <SessionInfoShell session={pendingInfo} onClose={(): void => setPendingInfo(null)} />
      {pendingReload && (
        <SessionReloadDialog session={pendingReload} onClose={(): void => setPendingReload(null)} />
      )}
      <ResourceLightbox />
      <AutomationDeepLinkDialog />
      <EnvironmentRequestDialog />
      <CardeaReviewDialog />
      <SettingsController
        ref={settingsControllerRef}
        mobile={mobile}
        themeMode={themeMode}
        onSetThemeMode={onSetThemeMode}
      />
      <AppErrorSnackbar
        mobile={mobile}
        errorOpen={errorOpen}
        lastError={lastError}
        setShownErrorSeq={setShownErrorSeq}
        providerAuthShortcut={providerAuthShortcut}
        openSettings={openSettings}
      />
    </>
  );
}
