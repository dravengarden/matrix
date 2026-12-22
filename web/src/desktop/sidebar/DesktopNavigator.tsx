import { AgentsNavigation } from "../../agents/AgentsNavigation";
import { useRevealRenameRow } from "../../rename/useRevealRenameRow";
import { MovePickRootRow, movePickRowStyles } from "../../sessions/SessionMovePickRows";
import { DesktopCreateAction } from "./DesktopCreateAction";
import { DesktopNavigatorTitle } from "./DesktopNavigatorTitle";
import { useNavigatorState } from "./useNavigatorState";
import type { SidebarView } from "./sidebarViews";
import { SearchOutlined } from "@mui/icons-material";
import { Box, List, Stack, Typography } from "@mui/material";
import type React from "react";
import { memo, useEffect, useMemo, useRef, useState } from "react";
import { desktopScrollbarSx } from "../../desktop/desktopScrollbar";
import { HintTooltip } from "../../HintTooltip";
import {
  DESKTOP_SHORTCUTS,
  DESKTOP_WORKSPACE_KEYS,
  desktopLeaderLabel,
} from "../commands/workspaceShortcuts";
import type { DraftMetadata } from "../../documents/model";
import type { WorkspaceDraftAction } from "../../documents/WorkspaceDraft";
import type { SessionMeta } from "../../protocol";
import { SessionTrashSection } from "../../SessionTrash";
import { desktopSize, glyphSize } from "../../surface/desktopSize";
import { ChromeAction, uiSize } from "../../ui";
import { desktopSidebarListSx } from "../../sessions/desktopSidebarListSx";
import { tokenVar } from "../../ui/themes/variables";
import { useDesktopCommand, useDesktopCommandActions } from "../commands/DesktopCommandProvider";
import { desktopCompositionActive } from "../commands/keyIntent";
import { useDesktopWorkspace } from "../DesktopWorkspaceController";
import type { SessionFoldControl } from "../../SessionFoldControl";
import { TriggerSessionsSection } from "../../TriggerSessions";
import { LoadingState, type MovePickSubject } from "../../sessions/SessionListChrome";
import { SessionListOverlays } from "../../sessions/SessionListOverlays";
import { renderSessionTreeRow } from "../../sessions/SessionListRows";
import { SessionListAttentionInbox, SessionListTopBar, SessionMovePickStrip } from "../../sessions/SessionListTopBar";
import { handleDesktopSessionListKeyDown } from "../../sessions/useSessionListCommands";
import { useSessionListState } from "../../sessions/useSessionListState";

function buildSessionListSx({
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
              fontSize: glyphSize(18),
            },
          },
        }),
  };
}

export interface DesktopNavigatorProps {
  view?: SidebarView;
  onViewChange?: (view: SidebarView) => void;
  /** Set when the App header mounts DesktopNavigatorTitle itself. */
  hideTitle?: boolean;
  onCreate?: () => void;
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
  desktop?: boolean;
  mobileDrawer?: boolean;
  mobileDrawerOpen?: boolean;
  phone?: boolean;
  allowNewSession?: boolean;
  desktopHeaderActions?: HTMLElement | null;
}

function useNavigatorListSx(
  desktop: boolean,
  mobileDrawer: boolean,
  state: ReturnType<typeof useSessionListState>,
) {
  return useMemo(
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
}

/** Search reuses the existing indexed workspace palette (including Drafts)
 * instead of adding another search controller or a second leader router. */
function NavigatorSearchAction({ disabled }: { disabled: boolean }) {
  const { execute } = useDesktopCommandActions();
  const workspace = useDesktopWorkspace();
  const command = useMemo(
    () => ({
      id: "sessions.search",
      title: "Search workspace",
      description: "Find a Session or Draft",
      group: "Session",
      shortcut: "/",
      regions: ["sessions.list"],
      when: () => !disabled && !desktopCompositionActive(),
      run: () => execute("commandPalette.open", { anyScope: true }),
    }),
    [execute, disabled],
  );
  useDesktopCommand(command);
  return (
    <ChromeAction
      label={command.title}
      icon={<SearchOutlined />}
      shortcut="/"
      inScope={workspace.focusedRegion === "sessions.list"}
      disabled={disabled}
      onClick={() => {
        if (!desktopCompositionActive()) command.run();
      }}
    />
  );
}

const NavigatorHeader = memo(function NavigatorHeader({
  onCreate,
  view,
  onViewChange,
  fold,
  movePicking,
  movePick,
  pinned,
}: {
  onCreate: DesktopNavigatorProps["onCreate"];
  view: SidebarView;
  onViewChange: (view: SidebarView) => void;
  fold: Omit<SessionFoldControl, "pulseSx">;
  movePicking: boolean;
  movePick: MovePickSubject | null;
  pinned: boolean;
}) {
  return (
    <Box
      data-desktop-pane-header
      data-desktop-navigator-header
      sx={{
        height: uiSize(32),
        minHeight: uiSize(32),
        boxSizing: "border-box",
        display: "flex",
        alignItems: "center",
        gap: uiSize(4),
        px: uiSize(5),
        flexShrink: 0,
        minWidth: 0,
        position: "relative",
        borderBottom: `1px solid ${tokenVar("border.subtle")}`,
      }}
    >
      {movePicking && movePick ? (
        <Box sx={{ flex: 1, minWidth: 0 }}>
          <SessionMovePickStrip movePick={movePick} />
        </Box>
      ) : (
        <>
          <Box sx={{ flex: 1, minWidth: 0, display: "flex", alignItems: "center" }}>
            <DesktopNavigatorTitle view={view} onViewChange={onViewChange} />
          </Box>
          {view === "workspace" && !movePicking && fold.action && (
            <HintTooltip
              title={fold.label}
              shortcut={DESKTOP_SHORTCUTS.sessionsFold}
              tooltipGroup="toolbar"
              placement="bottom"
            >
              <Box
                component="span"
                data-session-fold={fold.action}
                onMouseDown={(event) => event.preventDefault()}
                sx={{ display: "inline-flex", flexShrink: 0 }}
              >
                <ChromeAction
                  label={fold.label}
                  nativeTitle={false}
                  icon={fold.icon}
                  shortcut={desktopLeaderLabel(DESKTOP_WORKSPACE_KEYS.sessionsFold)}
                  onClick={fold.run}
                />
              </Box>
            </HintTooltip>
          )}
          <AgentsNavigation compact />
          <NavigatorSearchAction disabled={movePicking || pinned} />
          {onCreate && !movePicking && (
            <DesktopCreateAction onCreate={onCreate} />
          )}
        </>
      )}
    </Box>
  );
});

function LegacyNavigatorHeader({
  props,
  view,
  onViewChange,
  movePicking,
}: {
  props: DesktopNavigatorProps;
  view: SidebarView;
  onViewChange: (view: SidebarView) => void;
  movePicking: boolean;
}) {
  return (
    <Box
      sx={{
        px: 1,
        py: 0.5,
        display: "flex",
        justifyContent: "space-between",
        alignItems: "center",
      }}
    >
      <DesktopNavigatorTitle view={view} onViewChange={onViewChange} />
      {props.onCreate && props.allowNewSession !== false && !movePicking && (
        <DesktopCreateAction onCreate={props.onCreate} />
      )}
    </Box>
  );
}

function useNavigatorView(
  props: DesktopNavigatorProps,
  listRef: ReturnType<typeof useNavigatorState>["listRef"],
) {
  const [localView, setLocalView] = useState<SidebarView>("workspace");
  const view = props.view ?? localView;
  useEffect(() => {
    if (view === "workspace") return;
    const selector =
      view === "trash" ? "[data-session-trash-root]" : "[data-session-triggers-root]";
    const row = listRef.current?.querySelector<HTMLElement>(selector);
    if (row?.getAttribute("aria-expanded") === "false") row.click();
  }, [view, props.loaded, listRef]);
  return { view, onViewChange: props.onViewChange ?? setLocalView };
}

function renderNavigatorRows({
  state,
  ordering,
  rowsCtx,
  rowsLive,
  attention,
}: ReturnType<typeof useNavigatorState>, loading: boolean) {
  const desktopRows = rowsCtx.desktop ? { live: rowsLive, attention } : undefined;
  return ordering.sortable.order.map((rowKey) => {
    const row = state.rowByKey.get(rowKey);
    // The Browsers section closes the list; above the first sessions it would
    // travel the whole pane once they load.
    if (loading && row?.kind === "browser") return null;
    return row ? renderSessionTreeRow(row, rowKey, rowsCtx, desktopRows) : null;
  });
}

export function DesktopNavigator(props: DesktopNavigatorProps): React.JSX.Element {
  const controller = useNavigatorState(props);
  const { state, listRef, fold, ordering, styles, runRowCommand, runFoldersAction } = controller;
  const { view, onViewChange } = useNavigatorView(props, listRef);
  useRevealRenameRow(props.desktop !== false, state, onViewChange);
  const {
    sessions,
    activeId,
    onPick,
    onNew,
    onRequestDelete,
    onRequestInfo,
    loaded,
    desktop = true,
    mobileDrawer = false,
    allowNewSession = true,
    desktopHeaderActions = null,
  } = props;
  const listSx = useNavigatorListSx(desktop, mobileDrawer, state);
  const foldRun = useRef(fold.run);
  foldRun.current = fold.run;
  // The icon depends only on the action. Execute against the latest tree.
  const headerFold = useMemo(
    () => ({ action: fold.action, label: fold.label, icon: fold.icon, run: () => foldRun.current() }),
    [fold.action, fold.label],
  );
  const unifiedHeader = desktop && !props.hideTitle && !desktopHeaderActions;
  return (
    <>
      {unifiedHeader && (
        <NavigatorHeader
          onCreate={allowNewSession ? props.onCreate : undefined}
          view={view}
          onViewChange={onViewChange}
          fold={headerFold}
          movePicking={state.movePicking}
          movePick={state.movePick}
          pinned={state.pinned}
        />
      )}
      <Stack
        sx={{
          height: unifiedHeader
            ? undefined
            : desktop || mobileDrawer
              ? "100%"
              : "calc(100% + 76px + env(safe-area-inset-bottom, 0px))",
          flex: unifiedHeader ? 1 : undefined,
          mb: desktop || mobileDrawer ? 0 : "calc(-76px - env(safe-area-inset-bottom, 0px))",
          position: unifiedHeader || mobileDrawer ? "relative" : undefined,
          minHeight: 0,
        }}
      >
        {!props.hideTitle && !unifiedHeader && (
          <LegacyNavigatorHeader
            props={props}
            view={view}
            onViewChange={onViewChange}
            movePicking={state.movePicking}
          />
        )}
        <SessionListTopBar
          unifiedHeader={unifiedHeader}
          desktop={desktop}
          mobileDrawer={mobileDrawer}
          allowNewSession={allowNewSession && !(props.onCreate && !props.hideTitle)}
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
          {state.movePicking && (
            <MovePickRootRow
              label={state.moveLabelOf(null)}
              typed={state.movePrefix}
              onChoose={() => state.performMove(null)}
            />
          )}
          {(view === "workspace" || state.movePicking) && renderNavigatorRows(controller, !loaded && sessions.length === 0)}
          {loaded && !state.movePicking && (
            <>
              {view === "automations" && (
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
              )}
              {view === "trash" && (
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
              )}
            </>
          )}
          {view === "workspace" &&
            sessions.length === 0 &&
            (loaded ? (
              <Typography variant="body2" color="text.secondary" sx={{ p: 2, textAlign: "center" }}>
                No sessions yet.
              </Typography>
            ) : (
              <LoadingState compact />
            ))}
        </List>
        {unifiedHeader && <NavigatorInbox props={props} state={state} />}
        <NavigatorOverlays props={props} state={state} />
      </Stack>
    </>
  );
}

/** Below the list, so a request elsewhere moves no row. */
function NavigatorInbox({
  props,
  state,
}: {
  props: DesktopNavigatorProps;
  state: ReturnType<typeof useSessionListState>;
}): React.JSX.Element | null {
  if (state.movePicking || state.pinned) return null;
  return <SessionListAttentionInbox sessions={props.sessions} onPick={props.onPick} />;
}

function NavigatorOverlays({
  props,
  state,
}: {
  props: DesktopNavigatorProps;
  state: ReturnType<typeof useSessionListState>;
}): React.JSX.Element {
  const {
    desktop = true,
    allowNewSession = true,
    sessions,
    onPick,
    onNewInFolder,
    onRequestDelete,
    onRequestInfo,
    onRequestReload,
  } = props;
  return (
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
  );
}
