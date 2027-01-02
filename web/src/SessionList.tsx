import { MovePickRootRow, movePickRowStyles } from "./sessions/SessionMovePickRows";
import { List, Stack, Typography } from "@mui/material";
import type React from "react";
import { useMemo, useRef } from "react";
import { desktopScrollbarSx } from "./desktop/desktopScrollbar";
import type { DraftMetadata } from "./documents/model";
import type { WorkspaceDraftAction } from "./documents/WorkspaceDraft";
import { MobileSessionsDock } from "./MobileSessionsDock";
import type { SessionMeta } from "./protocol";
import { useSessionFoldControl } from "./SessionFoldControl";
import { SessionsSyncedCaption } from "./SessionOfflineBadges";
import { InfoRow, SessionOverviewRows } from "./SessionOverviewRows";
import { SessionTrashSection } from "./SessionTrash";
import { desktopSize } from "./surface/desktopSize";
import { TriggerSessionsSection } from "./TriggerSessions";
import {
  CreateDialog,
  NO_SESSIONS,
  type WorkspaceChoice,
  type WorkspaceWorkItem,
} from "./sessions/CreateSessionDialog";
import {
  DesktopSessionInfoPanel,
  FolderActivityBadges,
  LoadingState,
  MovePickLabel,
  type MovePickSubject,
  SessionProjectionBadge,
  SessionsSpotlight,
} from "./sessions/SessionListChrome";
import { SessionListOverlays } from "./sessions/SessionListOverlays";
import { useSidebarRows } from "./desktop/sidebar/useNavigatorState";
import { renderSessionTreeRow, type SessionListRowsContext } from "./sessions/SessionListRows";
import { SidebarUnavailableNotice } from "./sessions/SidebarUnavailableNotice";
import { desktopSidebarListSx } from "./sessions/desktopSidebarListSx";
import {
  buildSessionListRowStyles,
  CURRENT_ROW_FILL,
  SessionRowMemo,
} from "./sessions/sessionListRowStyles";
import {
  DesktopSessionShortcut,
  DesktopSidebarAction,
  desktopPaneCollapseModule,
  loadDesktopPaneCollapse,
  SessionListTopBar,
} from "./sessions/SessionListTopBar";
import {
  executeFoldersAction,
  executeSessionRowCommand,
  handleDesktopSessionListKeyDown,
  SESSION_ROW_EVENTS,
  SESSION_ROW_KEY_COMMANDS,
  type SessionRowCommand,
  SETTLE_RELEASE_EVENTS,
  useSessionListDesktopEffects,
} from "./sessions/useSessionListCommands";
import {
  NO_PLACES,
  type RowPlaces,
  SessionRowsGap,
  useMobileSessionRows,
} from "./sessions/useMobileSessionRows";
import { useSessionListOrdering } from "./sessions/useSessionListOrdering";
import { NO_COLLAPSED_FOLDERS, useSessionListState } from "./sessions/useSessionListState";

export {
  CreateDialog,
  CURRENT_ROW_FILL,
  DesktopSessionInfoPanel,
  DesktopSessionShortcut,
  DesktopSidebarAction,
  desktopPaneCollapseModule,
  FolderActivityBadges,
  InfoRow,
  LoadingState,
  loadDesktopPaneCollapse,
  MovePickLabel,
  type MovePickSubject,
  NO_COLLAPSED_FOLDERS,
  NO_SESSIONS,
  SESSION_ROW_EVENTS,
  SESSION_ROW_KEY_COMMANDS,
  SessionOverviewRows,
  SessionProjectionBadge,
  type SessionRowCommand,
  SessionRowMemo,
  SessionsSpotlight,
  SETTLE_RELEASE_EVENTS,
  type WorkspaceChoice,
  type WorkspaceWorkItem,
};

export function buildSessionListSx({
  desktop,
  mobileDrawer,
  pinned,
  movePicking,
  movePick,
}: {
  desktop: boolean;
  mobileDrawer: boolean;
  pinned: boolean;
  movePicking: boolean;
  movePick: MovePickSubject | null;
}): Record<string, unknown> {
  return {
    ...(movePicking && movePick ? movePickRowStyles(movePick) : {}),
    flex: 1,
    overflowY: "auto",
    pt: mobileDrawer ? "calc(var(--matrix-system-top-clearance, var(--cowboy-system-top-clearance, 0px)) + 20px)" : undefined,
    scrollPaddingTop: mobileDrawer
      ? "calc(var(--matrix-system-top-clearance, var(--cowboy-system-top-clearance, 0px)) + 20px)"
      : undefined,
    overflowX: "hidden",
    ...(desktop ? desktopScrollbarSx : {}),
    pb: desktop
      ? undefined
      : mobileDrawer
        ? "calc(84px + env(safe-area-inset-bottom, 0px))"
        : "calc(76px + env(safe-area-inset-bottom, 0px))",
    ...(desktop
      ? desktopSidebarListSx(pinned)
      : {
          "& .matrix-session-grip": { mx: "-10px" },
          "& .matrix-session-grip-slot": { width: 24 },
          "& .matrix-session-actions": { ml: 0 },
          "& .matrix-folder-chevron": { width: 28, mx: 0 },
          "@media (pointer: fine) and (hover: hover)": {
            py: 0.5,
            "& .matrix-session-grip, & .matrix-session-actions": {
              width: desktopSize(24),
              minWidth: 0,
              height: desktopSize(32),
              minHeight: 0,
              borderRadius: "6px",
            },
            "& .matrix-session-grip": { mx: desktopSize(-4) },
            "& .matrix-session-grip-slot": { width: desktopSize(16), height: desktopSize(32) },
            "& .matrix-session-actions": { ml: 0.25, mr: 0 },
            "& .matrix-folder-chevron": { width: 24, mx: 0 },
            "& .matrix-session-grip .MuiSvgIcon-root, & .matrix-session-actions .MuiSvgIcon-root": {
              fontSize: "1.125rem",
            },
          },
        }),
  };
}

function EmptySessionList({ loaded }: { loaded: boolean }): React.JSX.Element {
  return loaded ? (
    <Typography variant="body2" color="text.secondary" sx={{ p: 2, textAlign: "center" }}>
      No sessions yet.
    </Typography>
  ) : (
    <LoadingState compact />
  );
}

function buildSessionListRowsContext(params: {
  desktop: boolean;
  mobileDrawer: boolean;
  allowNewSession: boolean;
  sessions: SessionMeta[];
  activeId: string | null;
  state: ReturnType<typeof useSessionListState>;
  ordering: ReturnType<typeof useSessionListOrdering>;
  fold: ReturnType<typeof useSessionFoldControl>;
  styles: ReturnType<typeof buildSessionListRowStyles>;
  rowLive: SessionListRowsContext["rowLive"];
  hoverPrefetchTimer: React.MutableRefObject<ReturnType<typeof setTimeout> | undefined>;
  onPick: (id: string) => void;
  onDraftAction: (action: WorkspaceDraftAction) => void;
  onNewInFolder?: ((folder: string | null) => void) | undefined;
}) {
  const { state, ordering } = params;
  return {
    desktop: params.desktop,
    mobileDrawer: params.mobileDrawer,
    allowNewSession: params.allowNewSession,
    sessions: params.sessions,
    sessionFolders: state.sessionFolders,
    activeId: params.activeId,
    deletingSessionIds: state.deletingSessionIds,
    handedOff: state.handedOff,
    accounts: state.accounts,
    pinned: state.pinned,
    setPinned: state.setPinned,
    movePicking: state.movePicking,
    movePrefix: state.movePrefix,
    moveCurrentFolder: state.moveCurrentFolder,
    moveLabelOf: state.moveLabelOf,
    performMove: state.performMove,
    sessionLabelsShown: state.sessionLabelsShown,
    jumpLabels: state.jumpLabels,
    sortable: ordering.sortable,
    dropFolderName: ordering.dropFolderName,
    dropHighlight: ordering.dropHighlight,
    fold: params.fold,
    styles: params.styles,
    menuAnchor: state.menuAnchor,
    setMenuAnchor: state.setMenuAnchor,
    folderMenu: state.folderMenu,
    setFolderMenu: state.setFolderMenu,
    setFolderCollapsed: state.setFolderCollapsed,
    revealMovedRow: state.revealMovedRow,
    rowLive: params.rowLive,
    hoverPrefetchTimer: params.hoverPrefetchTimer,
    scrollingRef: state.scrollingRef,
    onPick: params.onPick,
    onDraftAction: params.onDraftAction,
    onNewInFolder: params.onNewInFolder,
    childrenByParent: state.tree.childrenByParent,
    childSummaries: state.tree.childSummaries,
    expandedParentIds: state.expandedParentIds,
    toggleChildExpanded: state.toggleChildExpanded,
    toggleChildShowAll: state.toggleChildShowAll,
    detachChildSession: state.detachChildSession,
  };
}

export function SessionList({
  sessions,
  drafts,
  activeId,
  onDraftAction,
  onPick,
  onNew,
  onNewInFolder,
  onClose,
  onOpenSettings,
  onOpenAbout,
  onRequestDelete,
  onRequestInfo,
  onRequestReload,
  onRequestRename,
  loaded,
  desktop,
  mobileDrawer = false,
  mobileDrawerOpen = false,
  phone = false,
  allowNewSession = true,
  desktopHeaderActions = null,
}: {
  sessions: SessionMeta[];
  drafts: readonly DraftMetadata[];
  onDraftAction: (action: WorkspaceDraftAction) => void;
  activeId: string | null;
  onPick: (id: string) => void;
  onNew: () => void;
  /** "New session here" from a folder: the created session is filed there. */
  onNewInFolder?: ((folder: string | null) => void) | undefined;
  onClose?: (() => void) | undefined;
  onOpenSettings?: (() => void) | undefined;
  onOpenAbout?: (() => void) | undefined;
  onRequestDelete: (s: SessionMeta) => void;
  onRequestInfo: (s: SessionMeta) => void;
  onRequestReload: (s: SessionMeta) => void;
  onRequestRename: (s: SessionMeta) => void;
  loaded: boolean;
  desktop: boolean;
  mobileDrawer?: boolean;
  mobileDrawerOpen?: boolean;
  phone?: boolean;
  allowNewSession?: boolean;
  desktopHeaderActions?: HTMLElement | null;
}): React.JSX.Element {
  const listRef = useRef<HTMLUListElement>(null);
  const placesRef = useRef<() => RowPlaces>(NO_PLACES);
  const hoverPrefetchTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  const state = useSessionListState({
    sessions,
    drafts,
    activeId,
    desktop,
    onRequestRename,
    listRef,
  });

  const fold = useSessionFoldControl({
    listRef,
    tree: state.tree,
    folders: state.sessionFolders,
    collapsed: state.collapsed,
    setCollapsed: (next) => state.setCollapsed(() => next),
    activeId,
    bottomInset: mobileDrawer ? 84 : 0,
    onLocate: state.setMovedRow,
  });

  const ordering = useSessionListOrdering({
    tree: state.tree,
    rowKeys: state.rowKeys,
    rowByKey: state.rowByKey,
    sessionFolders: state.sessionFolders,
    reading: { sessions: state.listedById, activeId, held: mobileDrawer && mobileDrawerOpen },
    mobileDrawer,
    listRef,
    placesRef,
    revealMovedRow: state.revealMovedRow,
  });
  const mountedRows = useMobileSessionRows(listRef, placesRef, {
    open: mobileDrawer ? mobileDrawerOpen : null,
    order: ordering.sortable.order,
    rowByKey: state.rowByKey,
    targets: [activeId, state.movedRow],
  });

  const commandCtx = {
    desktop,
    activeId,
    drafts,
    byId: state.byId,
    sessionFolders: state.sessionFolders,
    collapsed: state.collapsed,
    expandedParentIds: state.expandedParentIds,
    tree: state.tree,
    trashTree: state.trashTree,
    handedOff: state.handedOff,
    listRef,
    fold,
    toggleChildExpanded: state.toggleChildExpanded,
    toggleChildShowAll: state.toggleChildShowAll,
    toggleTrash: state.toggleTrash,
    setTrashMenu: state.setTrashMenu,
    setTrashRow: state.setTrashRow,
    setPinned: state.setPinned,
    setFolderCollapsed: state.setFolderCollapsed,
    setFolderMenu: state.setFolderMenu,
    setMenuAnchor: state.setMenuAnchor,
    setMovePicker: state.setMovePicker,
    setNamePrompt: state.setNamePrompt,
    setDeleteFolder: state.setDeleteFolder,
    setDefaultsFolder: state.setDefaultsFolder,
    focusRow: state.focusRow,
    focusPrompt: state.focusPrompt,
    revealSession: state.revealSession,
    startMovePick: state.startMovePick,
    onPick,
    onNew,
    onNewInFolder,
    onDraftAction,
    onRequestRename,
    onRequestDelete,
  };

  const runRowCommand = (
    command: SessionRowCommand,
    rowKey: string,
    el: HTMLElement,
    detail: { toggle?: boolean } = {},
  ): void => executeSessionRowCommand(commandCtx, command, rowKey, el, detail);
  const rowLive = useRef({ onPick, onRequestInfo, activeId, runRowCommand });
  rowLive.current = { onPick, onRequestInfo, activeId, runRowCommand };
  const runRowCommandRef = useRef(runRowCommand);
  runRowCommandRef.current = runRowCommand;

  const selectSessionLabel = (label: string): boolean => {
    const session = state.displayedSessions.find(
      (candidate) => state.jumpLabels.get(candidate) === label,
    );
    if (!session || session.id === activeId) return false;
    state.revealSession(session.id);
    state.setPinned(false);
    onPick(session.id);
    state.focusRow(session.id);
    return true;
  };
  const selectSessionLabelRef = useRef(selectSessionLabel);
  selectSessionLabelRef.current = selectSessionLabel;

  const runFoldersAction = (action: string, rowKey: string | null): void =>
    executeFoldersAction(commandCtx, action, rowKey);
  const runFoldersActionRef = useRef(runFoldersAction);
  runFoldersActionRef.current = runFoldersAction;

  useSessionListDesktopEffects({
    desktop,
    mobileDrawer,
    mobileDrawerOpen,
    loaded,
    activeId,
    tree: state.tree,
    movedRow: state.movedRow,
    setMovedRow: state.setMovedRow,
    foldersHydrated: state.sessionFolders.folders.length > 0,
    pinned: state.pinned,
    setPinned: state.setPinned,
    sortableOrder: ordering.sortable.order,
    menuAnchorRowId: state.menuAnchor?.row.id,
    listRef,
    revealSession: state.revealSession,
    revealMovedRow: state.revealMovedRow,
    applyRowOrderRef: ordering.applyRowOrderRef,
    runRowCommandRef,
    runFoldersActionRef,
    selectSessionLabelRef,
    onMovePickKeyRef: state.onMovePickKeyRef,
  });

  const styles = useMemo(
    () => buildSessionListRowStyles(desktop, mobileDrawer),
    [desktop, mobileDrawer],
  );
  const rowsCtx = buildSessionListRowsContext({
    desktop,
    mobileDrawer,
    allowNewSession,
    sessions,
    activeId,
    state,
    ordering,
    fold,
    styles,
    rowLive,
    hoverPrefetchTimer,
    onPick,
    onDraftAction,
    onNewInFolder,
  });

  const sharedRows = useSidebarRows(rowsCtx, state.tree.folderOf);
  const listSx = useMemo(
    () =>
      buildSessionListSx({
        desktop,
        mobileDrawer,
        pinned: state.pinned,
        movePicking: state.movePicking,
        movePick: state.movePick,
      }),
    [desktop, mobileDrawer, state.pinned, state.movePicking, state.movePick],
  );
  return (
    <Stack
      sx={{
        height:
          desktop || mobileDrawer ? "100%" : "calc(100% + 76px + env(safe-area-inset-bottom, 0px))",
        mb: desktop || mobileDrawer ? 0 : "calc(-76px - env(safe-area-inset-bottom, 0px))",
        position: mobileDrawer ? "relative" : undefined,
        minHeight: 0,
      }}
    >
      <SessionListTopBar
        desktop={desktop}
        mobileDrawer={mobileDrawer}
        mobileDrawerOpen={mobileDrawerOpen}
        allowNewSession={allowNewSession}
        desktopHeaderActions={desktopHeaderActions}
        sessions={sessions}
        listRef={listRef}
        movePicking={state.movePicking}
        movePick={state.movePick}
        pinned={state.pinned}
        fold={fold}
        runFoldersAction={runFoldersAction}
        onNew={onNew}
        onPick={onPick}
      />
      <List
        dense
        ref={listRef}
        data-dragging={ordering.sortable.drag ? "true" : undefined}
        data-desktop-fold-action={desktop ? (fold.action ?? undefined) : undefined}
        data-mobile-overflow-layer={mobileDrawer ? "true" : undefined}
        onKeyDownCapture={(event): void =>
          handleDesktopSessionListKeyDown({
            event,
            desktop,
            pinned: state.pinned,
            setPinned: state.setPinned,
            listRef,
            runRowCommand,
            runFoldersAction,
          })
        }
        data-move-picking={state.movePicking ? "true" : undefined}
        sx={listSx}
      >
        {mobileDrawer && <SessionsSyncedCaption hold={mobileDrawerOpen} />}
        {mobileDrawer && <SidebarUnavailableNotice />}
        {state.movePicking && (
          <MovePickRootRow
            label={state.moveLabelOf(null)}
            typed={state.movePrefix}
            onChoose={() => state.performMove(null)}
          />
        )}
        {mountedRows.map((rowKey) => {
          if (typeof rowKey !== "string") return <SessionRowsGap key={rowKey.gap[0]} {...rowKey} />;
          const row = state.rowByKey.get(rowKey);
          return row ? renderSessionTreeRow(row, rowKey, rowsCtx, sharedRows) : null;
        })}
        {loaded && !state.movePicking && (
          <>
            <TriggerSessionsSection
              sessions={state.displayedSessions}
              accounts={state.accounts}
              activeId={activeId}
              onPick={onPick}
              onRequestDelete={onRequestDelete}
              onRequestInfo={onRequestInfo}
              rowSx={styles.trashRowSx}
              now={state.trashNow}
            />
            <SessionTrashSection
              tree={state.trashTree}
              expanded={state.trashExpanded}
              onToggle={(key): void => state.toggleTrash(key)}
              retentionDays={state.trashRetention.days}
              now={state.trashNow}
              desktop={desktop}
              rowSx={styles.trashRowSx}
              onOpenRow={state.setTrashRow}
              onOpenMenu={(): void => state.setTrashMenu(true)}
            />
          </>
        )}
        {sessions.length === 0 && <EmptySessionList loaded={loaded} />}
      </List>
      {mobileDrawer && (
        <MobileSessionsDock
          phone={phone}
          fold={fold}
          onNew={allowNewSession ? onNew : undefined}
          onClose={onClose}
          onOpenAbout={onOpenAbout}
          onOpenSettings={onOpenSettings}
        />
      )}
      <SessionListOverlays
        desktop={desktop}
        allowNewSession={allowNewSession}
        sessions={sessions}
        byId={state.byId}
        treeDrafts={state.treeDrafts}
        sessionFolders={state.sessionFolders}
        folderOf={state.tree.folderOf}
        parentOf={state.tree.parentOf}
        detachChildSession={state.detachChildSession}
        menuAnchor={state.menuAnchor}
        setMenuAnchor={state.setMenuAnchor}
        menuHandedOff={state.menuHandedOff}
        menuSessionMuted={state.menuSessionMuted}
        toggleMenuSessionNotifications={state.toggleMenuSessionNotifications}
        menuHibernate={state.menuHibernate}
        hibernateMenuSession={state.hibernateMenuSession}
        menuProjection={state.menuProjection}
        setMenuProjection={state.setMenuProjection}
        requestRenameFromMenu={state.requestRenameFromMenu}
        folderMenu={state.folderMenu}
        setFolderMenu={state.setFolderMenu}
        folderMenuFolder={state.folderMenuFolder}
        folderMenuCount={state.folderMenuCount}
        unboundProjects={state.unboundProjects}
        projectLabels={state.projectLabels}
        namePrompt={state.namePrompt}
        setNamePrompt={state.setNamePrompt}
        openFolderName={state.openFolderName}
        movePicker={state.movePicker}
        setMovePicker={state.setMovePicker}
        defaultsFolder={state.defaultsFolder}
        setDefaultsFolder={state.setDefaultsFolder}
        selectFolderSessions={state.selectFolderSessions}
        setSelectFolderSessions={state.setSelectFolderSessions}
        projectPicker={state.projectPicker}
        setProjectPicker={state.setProjectPicker}
        deleteFolder={state.deleteFolder}
        setDeleteFolder={state.setDeleteFolder}
        deleteFolderPlan={state.deleteFolderPlan}
        trashRow={state.trashRow}
        setTrashRow={state.setTrashRow}
        trashMenu={state.trashMenu}
        setTrashMenu={state.setTrashMenu}
        trashTree={state.trashTree}
        trashRetention={state.trashRetention}
        setFolderCollapsed={state.setFolderCollapsed}
        focusRow={state.focusRow}
        revealSession={state.revealSession}
        moveItem={state.moveItem}
        onPick={onPick}
        onNewInFolder={onNewInFolder}
        onRequestDelete={onRequestDelete}
        onRequestInfo={onRequestInfo}
        onRequestReload={onRequestReload}
      />
    </Stack>
  );
}
