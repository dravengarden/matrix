import type React from "react";
import { useMemo, useRef } from "react";
import type { WorkspaceDraftAction } from "../../documents/WorkspaceDraft";
import type { SessionMeta } from "../../protocol";
import { effectiveSessionFolder, folderAncestors, projectFolderIndex } from "../../sessionFolders";
import { sameAppChromeSessions } from "../../sessionIdentity";
import { useSessionFoldControl } from "../../SessionFoldControl";
import type { SessionListRowsContext } from "../../sessions/SessionListRows";
import { buildSessionListRowStyles } from "../../sessions/sessionListRowStyles";
import {
  executeFoldersAction,
  executeSessionRowCommand,
  type SessionRowCommand,
  useSessionListDesktopEffects,
} from "../../sessions/useSessionListCommands";
import { useSessionListOrdering } from "../../sessions/useSessionListOrdering";
import { useSessionListState } from "../../sessions/useSessionListState";
import type { DesktopNavigatorProps } from "./DesktopNavigator";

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

export function useNavigatorState({
  sessions,
  drafts,
  activeId,
  onDraftAction,
  onPick,
  onNew,
  onNewInFolder,
  onRequestDelete,
  onRequestInfo,
  onRequestRename,
  loaded,
  desktop = true,
  mobileDrawer = false,
  mobileDrawerOpen = false,
  allowNewSession = true,
}: DesktopNavigatorProps) {
  const listRef = useRef<HTMLUListElement>(null);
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
    reading: { sessions: state.byId, activeId, held: mobileDrawer && mobileDrawerOpen },
    mobileDrawer,
    listRef,
    revealMovedRow: state.revealMovedRow,
  });

  const { runRowCommand, runFoldersAction } = useNavigatorCommands({
    desktop,
    activeId,
    drafts,
    state,
    listRef,
    fold,
    onPick,
    onNew,
    onNewInFolder,
    onDraftAction,
    onRequestRename,
    onRequestDelete,
    mobileDrawer,
    mobileDrawerOpen,
    loaded,
    ordering,
  });
  const rowLive = useRef({ onPick, onRequestInfo, activeId, runRowCommand });
  rowLive.current = { onPick, onRequestInfo, activeId, runRowCommand };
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

  // Row chrome may bail out for many frames; event handlers must still use
  // the latest navigation tree and actions. Attention has its own provider
  // below the list so that it cannot invalidate the row wrappers.
  const { live: rowsLive, attention } = useSidebarRows(rowsCtx, state.tree.folderOf);
  return {
    state,
    listRef,
    fold,
    ordering,
    styles,
    rowsCtx,
    rowsLive,
    attention,
    runRowCommand,
    runFoldersAction,
  };
}

function useNavigatorCommands({
  desktop,
  activeId,
  drafts,
  state,
  listRef,
  fold,
  onPick,
  onNew,
  onNewInFolder,
  onDraftAction,
  onRequestRename,
  onRequestDelete,
  mobileDrawer,
  mobileDrawerOpen,
  loaded,
  ordering,
}: Pick<
  DesktopNavigatorProps,
  | "activeId"
  | "drafts"
  | "onPick"
  | "onNew"
  | "onNewInFolder"
  | "onDraftAction"
  | "onRequestRename"
  | "onRequestDelete"
  | "loaded"
> & {
  desktop: boolean;
  mobileDrawer: boolean;
  mobileDrawerOpen: boolean;
  state: ReturnType<typeof useSessionListState>;
  listRef: React.RefObject<HTMLUListElement | null>;
  fold: ReturnType<typeof useSessionFoldControl>;
  ordering: ReturnType<typeof useSessionListOrdering>;
}) {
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

  return { runRowCommand, runFoldersAction };
}

// Keep the shared attention index (including cross-folder parent links), but
// change a provider's identity only when its own inputs change. Live getters
// also give independently subscribed approval menus the current snapshot.
function attentionValue(live: React.RefObject<SessionListRowsContext>) {
  return {
    get sessions() { return live.current.sessions; },
    get folders() { return live.current.sessionFolders; },
    onPick: (id: string) => live.current.onPick(id),
  };
}

type AttentionEntry = {
  members: SessionMeta[];
  placement: (string | undefined)[];
  value: ReturnType<typeof attentionValue>;
};

export function folderAttentionValues(
  live: React.RefObject<SessionListRowsContext>,
  folderOf: ReadonlyMap<string, string | null>,
  previous: ReadonlyMap<string, AttentionEntry>,
) {
  const { sessions, sessionFolders: folders } = live.current;
  const projects = projectFolderIndex(folders);
  const next = new Map<string, AttentionEntry>();
  const ancestors = new Map<string, string[]>();
  for (const { id } of folders.folders) {
    ancestors.set(id, [id, ...folderAncestors(folders, id)]);
    next.set(id, { members: [], placement: [], value: attentionValue(live) });
  }
  for (const session of sessions) {
    // Unplaced children may follow a parent outside their project folder.
    const own = effectiveSessionFolder(session, folders, projects);
    const parent = folderOf.get(session.id);
    const ids = new Set(ancestors.get(own ?? ""));
    if (parent && parent !== own) for (const id of ancestors.get(parent) ?? []) ids.add(id);
    for (const id of ids) {
      const entry = next.get(id);
      if (!entry) continue;
      entry.members.push(session);
      entry.placement.push(folders.placement[session.id], parent ?? undefined, own ?? undefined);
    }
  }
  for (const [id, entry] of next) {
    const old = previous.get(id);
    if (old && sameAppChromeSessions(old.members, entry.members) &&
      entry.placement.every((item, index) => old.placement[index] === item)) next.set(id, old);
  }
  return next;
}

export function useSidebarRows(rows: SessionListRowsContext, folderOf: ReadonlyMap<string, string | null>) {
  const live = useRef(rows);
  live.current = rows;
  const previous = useRef(new Map<string, AttentionEntry>());
  const attention = useMemo(() => {
    const values = folderAttentionValues(live, folderOf, previous.current);
    previous.current = values;
    return (folder: string) => values.get(folder)?.value ?? null;
  }, [rows.sessions, rows.sessionFolders, folderOf]);
  return { live, attention };
}
