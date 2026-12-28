import { sidebarBrowsers } from "../standaloneBrowser/sidebar";
import { browsersCreatable, useStandaloneBrowsers } from "../standaloneBrowser/store";
import { requestFolderRename } from "../rename/renameTargets";
import { knownPinnedDoc, updatePinnedDoc, usePinnedDocLibrary } from "../pinnedDocs/library";
import { liveSidebarDocs, pinnedDocId } from "../pinnedDocs/model";
import type { SessionPinnedDoc } from "../api/pinnedDocsApi";
import { computeMoveTargets, movePickCurrentFolder, movePickKeyIntent } from "./movePickTargets";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { useCallApprovalSessionIds } from "../callApproval";
import { useDesktopLeaderOptional } from "../desktop/commands/leaderContext";
import { publishSessionJumpTargets, sessionJumpLabels } from "../desktop/commands/sessionJump";
import { documentNotice } from "../documents/DocumentNotifications";
import type { DraftMetadata } from "../documents/model";
import { draftRepository } from "../documents/store";
import {
  captureTranscriptViewportAnchor,
  setTranscriptProjection,
  useExploreSessionState,
} from "../explore/exploreStore";
import type { SessionMeta } from "../protocol";
import {
  effectiveSessionFolder,
  folderAncestors,
  projectFolderIndex,
  type SessionFolder,
  type SessionFoldersValue,
  sessionFolderById,
  unboundProjectLabels,
} from "../sessionFolders";
import { useCollapsedSessionFolders, withFoldersCollapsed } from "../SessionFolderUi";
import { hibernateAvailability, hibernateSession, resumesWith } from "../sessionHibernate";
import { useHistorySession, useHistorySessionIds } from "../sessionHistory";
import { sessionProjectLabel } from "../sessionProject";
import { useMinuteClock, useTrashExpanded, useTrashRetention, useTrashTree } from "../SessionTrash";
import {
  BROWSER_SECTION_KEY,
  activeTreeChildId,
  buildSessionTree,
  displayedSessionOrder,
  folderIdFromRowKey,
  foldersRevealing,
  type SessionTreeRow,
  sessionTreeRowKey,
} from "../sessionTree";
import { moveSessionFolder, placeSessions, useStoreSelector } from "../store";
import { useSubscriptionAccounts } from "../subscriptionAccounts";
import {
  sessionNotificationsMuted,
  setSessionNotificationsMuted,
  useSystemNotificationPreferences,
} from "../systemNotifications";
import {
  folderDeletePlan,
  liveDrafts,
  TRASH_ROOT_KEY,
  TRASH_URGENT_MS,
  type TrashRow,
} from "../trashModel";
import { joinedSession } from "../joinedSession";
import { manageSession } from "../service/manageSession";
import { groupSessionChildren } from "./sessionChildGroups";
import type { MovePickSubject } from "./SessionListChrome";
import type { FolderNamePrompt } from "./SessionListOverlays";
import { useSessionChildFold } from "./useSessionChildFold";

export const NO_COLLAPSED_FOLDERS: ReadonlySet<string> = new Set();

function useSessionMenuState(
  menuAnchor: { row: SessionMeta; el: HTMLElement } | null,
  setMenuAnchor: (next: { row: SessionMeta; el: HTMLElement } | null) => void,
  onRequestRename: (s: SessionMeta) => void,
) {
  const menuHandedOff = useHistorySession(menuAnchor?.row.id ?? "");
  useSystemNotificationPreferences();
  const menuSessionMuted = menuAnchor
    ? joinedSession(menuAnchor.row.id)
      ? menuAnchor.row.next_muted === true
      : sessionNotificationsMuted(menuAnchor.row.id)
    : false;
  const toggleMenuSessionNotifications = (): void => {
    if (!menuAnchor) return;
    const id = menuAnchor.row.id;
    if (joinedSession(id))
      void manageSession(id, { kind: "mute", muted: !menuSessionMuted }).catch((error: Error) =>
        documentNotice(error.message),
      );
    else setSessionNotificationsMuted(id, !menuSessionMuted);
    setMenuAnchor(null);
  };
  const sessionMachines = useStoreSelector((snapshot) => snapshot.machines);
  const menuHibernate = menuAnchor ? hibernateAvailability(menuAnchor.row, sessionMachines) : null;
  const hibernateMenuSession = (): void => {
    if (!menuAnchor || menuHibernate !== "ready") return;
    const session = menuAnchor.row;
    setMenuAnchor(null);
    void hibernateSession(session.id)
      .then(() =>
        documentNotice(
          `${session.title || "Session"} is hibernating; it ${resumesWith(session.id)}.`,
        ),
      )
      .catch((error: Error) => documentNotice(error.message));
  };
  const menuProjection = useExploreSessionState(
    menuAnchor?.row.id ?? "__session-menu-none__",
  ).projection;
  const setMenuProjection = (projection: "history" | "explore"): void => {
    if (!menuAnchor) return;
    const sessionId = menuAnchor.row.id;
    const anchor = captureTranscriptViewportAnchor(sessionId);
    setTranscriptProjection(sessionId, projection, anchor);
    setMenuAnchor(null);
  };
  const requestRenameFromMenu = (): void => {
    const session = menuAnchor?.row;
    if (!session) return;
    flushSync(() => setMenuAnchor(null));
    onRequestRename(session);
  };
  return {
    menuHandedOff,
    menuSessionMuted,
    toggleMenuSessionNotifications,
    menuHibernate,
    hibernateMenuSession,
    menuProjection,
    setMenuProjection,
    requestRenameFromMenu,
  };
}

function useSessionOverlayModalStates() {
  const [folderMenu, setFolderMenu] = useState<{ folder: SessionFolder; el: HTMLElement } | null>(
    null,
  );
  const [namePrompt, setNamePrompt] = useState<FolderNamePrompt | null>(null);
  const [movePicker, setMovePicker] = useState<{ kind: "session" | "folder"; id: string } | null>(
    null,
  );
  const [movedRow, setMovedRow] = useState<string | null>(null);
  const [projectPicker, setProjectPicker] = useState<SessionFolder | null>(null);
  const [defaultsFolder, setDefaultsFolder] = useState<string | null>(null);
  const [selectFolderSessions, setSelectFolderSessions] = useState<string | null>(null);
  const [deleteFolder, setDeleteFolder] = useState<SessionFolder | null>(null);
  const [trashRow, setTrashRow] = useState<TrashRow | null>(null);
  const [trashMenu, setTrashMenu] = useState(false);

  const openFolderName = (prompt: FolderNamePrompt): void => {
    flushSync(() => {
      setFolderMenu(null);
      setMovePicker(null);
      if (prompt.mode === "rename") requestFolderRename(prompt.folder);
      else setNamePrompt(prompt);
    });
  };

  return {
    folderMenu,
    setFolderMenu,
    namePrompt,
    setNamePrompt,
    movePicker,
    setMovePicker,
    movedRow,
    setMovedRow,
    projectPicker,
    setProjectPicker,
    defaultsFolder,
    setDefaultsFolder,
    selectFolderSessions,
    setSelectFolderSessions,
    deleteFolder,
    setDeleteFolder,
    trashRow,
    setTrashRow,
    trashMenu,
    setTrashMenu,
    openFolderName,
  };
}

function useSessionListMovePickActions({
  leader,
  sessionFolders,
  drafts,
  byId,
  movePick,
  setMovePick,
  movePrefix,
  setMovePrefix,
  moveTargets,
  revealMovedRow,
  moveItem,
}: {
  leader: ReturnType<typeof useDesktopLeaderOptional>;
  sessionFolders: ReturnType<typeof useStoreSelector<SessionFoldersValue>>;
  drafts: readonly DraftMetadata[];
  byId: ReadonlyMap<string, SessionMeta>;
  movePick: MovePickSubject | null;
  setMovePick: (next: MovePickSubject | null) => void;
  movePrefix: string;
  setMovePrefix: (next: string) => void;
  moveTargets: readonly { folder: string | null; label: string }[];
  revealMovedRow: (key: string, folder: string | null) => void;
  moveItem: (item: { kind: "session" | "folder"; id: string }, folder: string | null) => void;
}) {
  const startMovePick = (key: string | null): void => {
    if (!key || !leader) return;
    const folderId = folderIdFromRowKey(key);
    const draft = key.startsWith("draft:")
      ? drafts.find((entry) => `draft:${entry.id}` === key)
      : undefined;
    const docId = pinnedDocId(key);
    const doc = docId ? knownPinnedDoc(docId) : undefined;
    const subject: MovePickSubject | null = doc && doc.trashed_at_ms == null
      ? { kind: "pinned_doc", id: doc.id, key, title: doc.title, currentFolder: doc.promoted_to_sidebar ? doc.sidebar_folder_id || null : undefined }
      : folderId
      ? {
          kind: "folder",
          id: folderId,
          key,
          title: sessionFolderById(sessionFolders, folderId)?.name ?? "Folder",
        }
      : draft
        ? { kind: "draft", id: draft.id, key, title: draft.title || "Untitled" }
        : byId.has(key)
          ? { kind: "session", id: key, key, title: byId.get(key)!.title }
          : null;
    if (!subject) return;
    setMovePrefix("");
    setMovePick(subject);
    leader.open("move");
  };
  const performMove = (folder: string | null): void => {
    const subject = movePick;
    if (!subject) return;
    setMovePick(null);
    setMovePrefix("");
    leader?.close();
    if (subject.kind === "pinned_doc") {
      void updatePinnedDoc(subject.id, { promoted_to_sidebar: true, sidebar_folder_id: folder ?? "" })
        .then(() => revealMovedRow(subject.key, folder))
        .catch((error: Error) => documentNotice(error.message));
      return;
    }
    if (subject.kind === "draft") {
      void draftRepository()
        .document(subject.id)
        .hydrate()
        .then(() =>
          draftRepository().document(subject.id).change({ type: "move", parent_id: folder }),
        )
        .then(() => revealMovedRow(subject.key, folder))
        .catch((error: Error) => documentNotice(error.message));
      return;
    }
    moveItem({ kind: subject.kind, id: subject.id }, folder);
  };
  const onMovePickKey = (detail: { key: string; pending: boolean }): void => {
    const intent = movePickKeyIntent(moveTargets, movePrefix, detail.key);
    if (intent.kind === "choose") {
      performMove(intent.folder);
      return;
    }
    setMovePrefix(intent.prefix);
    detail.pending = true;
  };
  const onMovePickKeyRef = useRef(onMovePickKey);
  onMovePickKeyRef.current = onMovePickKey;

  return { startMovePick, performMove, onMovePickKeyRef };
}

function useListRows(
  rows: readonly SessionTreeRow[],
  movePicking: boolean,
  movePick: MovePickSubject | null,
) {
  const listRows = useMemo(
    () =>
      movePicking && movePick
        ? rows.filter((row) => row.kind === "folder" || sessionTreeRowKey(row) === movePick.key)
        : rows,
    [movePicking, movePick, rows],
  );
  const rowKeys = useMemo(() => listRows.map(sessionTreeRowKey), [listRows]);
  const rowByKey = useMemo(
    () => new Map(listRows.map((row): [string, SessionTreeRow] => [sessionTreeRowKey(row), row])),
    [listRows],
  );
  return { listRows, rowKeys, rowByKey };
}

/** Publish the Desktop session jump targets (`␣` labels) for the rows shown. */
function usePublishSessionJumpTargets(
  desktop: boolean,
  displayedSessions: readonly SessionMeta[],
  jumpLabels: ReturnType<typeof sessionJumpLabels>,
  jumpActiveId: string | null,
): void {
  useEffect(() => {
    if (!desktop) return;
    publishSessionJumpTargets(
      displayedSessions.flatMap((session) => {
        const label = jumpLabels.get(session);
        return label
          ? [
              {
                label,
                id: session.id,
                title: session.title,
                detail: sessionProjectLabel(session) ?? "",
                current: session.id === jumpActiveId,
              },
            ]
          : [];
      }),
    );
  }, [jumpActiveId, desktop, displayedSessions, jumpLabels]);
}

function useSessionListTreeAndJump({
  sessions,
  drafts,
  treeDrafts,
  treeDocs,
  sessionFolders,
  collapsed,
  activeId,
  desktop,
}: {
  sessions: SessionMeta[];
  drafts: readonly DraftMetadata[];
  treeDrafts: readonly DraftMetadata[];
  treeDocs: readonly SessionPinnedDoc[];
  sessionFolders: SessionFoldersValue;
  collapsed: ReadonlySet<string>;
  activeId: string | null;
  desktop: boolean;
}) {
  const displayedSessions = useMemo(() => displayedSessionOrder(sessions), [sessions]);
  const jumpLabels = useMemo(() => sessionJumpLabels(displayedSessions), [displayedSessions]);
  const leader = useDesktopLeaderOptional();
  const sessionLabelsShown = desktop && leader?.armed === true && leader.layer === "sessions";
  const [movePick, setMovePick] = useState<MovePickSubject | null>(null);
  const [movePrefix, setMovePrefix] = useState("");
  const movePicking =
    desktop && movePick !== null && leader?.armed === true && leader.layer === "move";

  useEffect(() => {
    if (movePicking || movePick === null) return;
    setMovePick(null);
    setMovePrefix("");
  }, [movePicking, movePick]);

  usePublishSessionJumpTargets(desktop, displayedSessions, jumpLabels, sessionLabelsShown ? activeId : null);

  const workspaceOrder = useStoreSelector((snapshot) => snapshot.workspaceOrder);
  const callApprovalIdsJson = useCallApprovalSessionIds();
  const callApprovalSessionIds = useMemo(
    () => new Set<string>(JSON.parse(callApprovalIdsJson) as string[]),
    [callApprovalIdsJson],
  );
  const preliminaryParentOf = useMemo(() => {
    const projects = projectFolderIndex(sessionFolders);
    const folderOf = new Map<string, string | null>();
    for (const session of displayedSessions) {
      folderOf.set(session.id, effectiveSessionFolder(session, sessionFolders, projects));
    }
    return groupSessionChildren(
      displayedSessions,
      folderOf,
      callApprovalSessionIds,
      sessionFolders.placement,
    ).parentOf;
  }, [displayedSessions, sessionFolders, callApprovalSessionIds]);
  const childFold = useSessionChildFold(preliminaryParentOf, activeId);
  const detachChildSession = useCallback(
    (sessionId: string): void => {
      void childFold.detach(sessionId, true).catch((error: Error) => documentNotice(error.message));
    },
    [childFold.detach],
  );
  const activeFoldedChildId = activeTreeChildId(preliminaryParentOf, activeId);
  const standaloneBrowsers = useStandaloneBrowsers();
  const creatable = desktop && browsersCreatable(standaloneBrowsers);
  const treeBrowsers = useMemo(() => sidebarBrowsers(standaloneBrowsers), [standaloneBrowsers]);
  const tree = useMemo(
    () =>
      buildSessionTree(
        displayedSessions,
        sessionFolders,
        movePicking ? NO_COLLAPSED_FOLDERS : collapsed,
        treeDrafts,
        workspaceOrder,
        {
          expandedParents: childFold.expandedParentIds,
          showAllParents: childFold.showAllParentIds,
          activeId: activeFoldedChildId,
          callApprovalSessionIds,
        },
        treeDocs,
        treeBrowsers,
        creatable,
      ),
    [
      collapsed,
      displayedSessions,
      sessionFolders,
      treeDrafts,
      treeDocs,
      treeBrowsers,
      creatable,
      workspaceOrder,
      movePicking,
      childFold.expandedParentIds,
      childFold.showAllParentIds,
      activeFoldedChildId,
      callApprovalSessionIds,
    ],
  );
  const { listRows, rowKeys, rowByKey } = useListRows(tree.rows, movePicking, movePick);
  const moveTargets = useMemo(
    () =>
      computeMoveTargets({
        movePicking,
        movePick,
        sessionFolders,
        drafts,
        tree,
        listRows,
      }),
    [movePicking, movePick, sessionFolders, drafts, tree, listRows],
  );
  const moveLabelOf = (folder: string | null): string | undefined =>
    moveTargets.find((target) => target.folder === folder)?.label;

  return {
    displayedSessions,
    jumpLabels,
    leader,
    sessionLabelsShown,
    movePick,
    setMovePick,
    movePrefix,
    setMovePrefix,
    movePicking,
    tree,
    rowKeys,
    rowByKey,
    moveTargets,
    moveLabelOf,
    expandedParentIds: childFold.expandedParentIds,
    toggleChildExpanded: childFold.toggleExpanded,
    toggleChildShowAll: childFold.toggleShowAll,
    revealChildren: childFold.revealChildren,
    detachChildSession,
  };
}

function useSessionNavigationHelpers({
  sessions,
  sessionFolders,
  tree,
  listRef,
  setCollapsed,
  setMovedRow,
}: {
  sessions: SessionMeta[];
  sessionFolders: SessionFoldersValue;
  tree: ReturnType<typeof buildSessionTree>;
  listRef: React.RefObject<HTMLUListElement | null>;
  setCollapsed: ReturnType<typeof useCollapsedSessionFolders>[1];
  setMovedRow: (key: string | null) => void;
}) {
  const unboundProjects = useMemo(
    () => unboundProjectLabels(sessions, sessionFolders),
    [sessions, sessionFolders],
  );
  const projectLabels = useMemo((): string[] => {
    const out = new Set<string>();
    for (const s of sessions) {
      const label = sessionProjectLabel(s);
      if (label) out.add(label);
    }
    return [...out].sort();
  }, [sessions]);

  const setFolderCollapsed = (ids: readonly string[], value: boolean): void =>
    setCollapsed((previous) => withFoldersCollapsed(previous, ids, value));
  const focusRow = (key: string): void => {
    requestAnimationFrame(() =>
      listRef.current
        ?.querySelector<HTMLElement>(`[data-desktop-item="${CSS.escape(key)}"]`)
        ?.focus({ preventScroll: true }),
    );
  };
  const focusPrompt = (): void => {
    requestAnimationFrame(() => {
      const prompt = document.querySelector<HTMLElement>("[data-desktop-region='prompt.composer']");
      const target = prompt?.querySelector<HTMLElement>(
        "[data-vim-command-sink], .cm-content[contenteditable='true']",
      );
      target?.focus({ preventScroll: true });
    });
  };
  const revealSession = (sessionId: string): void =>
    setFolderCollapsed(foldersRevealing(tree, sessionFolders, sessionId), false);
  const revealMovedRow = (key: string, folder: string | null): void => {
    if (folder) setFolderCollapsed([folder, ...folderAncestors(sessionFolders, folder)], false);
    setMovedRow(key);
  };
  const moveItem = (
    item: { kind: "session" | "folder"; id: string },
    folder: string | null,
  ): void => {
    const current =
      item.kind === "folder"
        ? (sessionFolderById(sessionFolders, item.id)?.parent ?? null)
        : (tree.folderOf.get(item.id) ?? null);
    if (folder === current) return;
    if (item.kind === "folder") moveSessionFolder(item.id, folder);
    else placeSessions([item.id], folder);
    revealMovedRow(item.kind === "folder" ? `folder:${item.id}` : item.id, folder);
  };
  return {
    unboundProjects,
    projectLabels,
    setFolderCollapsed,
    focusRow,
    focusPrompt,
    revealSession,
    revealMovedRow,
    moveItem,
  };
}

export function useListScrolling(
  listRef: React.RefObject<HTMLUListElement | null>,
  desktop: boolean,
) {
  const scrollingRef = useRef(false);
  useEffect(() => {
    const list = listRef.current;
    if (!desktop || !list) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const clear = () => {
      scrollingRef.current = false;
      delete list.dataset.scrolling;
    };
    const scroll = () => {
      if (!scrollingRef.current) {
        scrollingRef.current = true;
        list.dataset.scrolling = "true";
      }
      clearTimeout(timer);
      timer = setTimeout(clear, 120);
    };
    // The sortable measures all row rectangles before publishing its drag state.
    // Reveal skipped rows on grip capture, before that measurement (including touch holds).
    const release = () => {
      delete list.dataset.dragPending;
    };
    const prepare = (event: PointerEvent) => {
      if (
        event.target instanceof Element &&
        event.target.closest(".matrix-session-grip:not(.matrix-folder-chevron)")
      ) {
        list.dataset.dragPending = "true";
      }
    };
    list.addEventListener("pointerdown", prepare, { capture: true, passive: true });
    window.addEventListener("pointerup", release);
    window.addEventListener("pointercancel", release);
    list.addEventListener("scroll", scroll, { passive: true });
    return () => {
      list.removeEventListener("pointerdown", prepare, true);
      window.removeEventListener("pointerup", release);
      window.removeEventListener("pointercancel", release);
      release();
      list.removeEventListener("scroll", scroll);
      clearTimeout(timer);
      clear();
    };
  }, [listRef, desktop]);
  return scrollingRef;
}

function usePinnedRowAttributes(
  listRef: React.RefObject<HTMLUListElement | null>,
  desktop: boolean,
  pinned: boolean,
  rowKeys: readonly string[],
) {
  // Keep the row-level keyboard focus selector in sync for both list hosts,
  // without making Order mode a dependency of the expensive row content.
  useLayoutEffect(() => {
    if (!desktop) return;
    if (listRef.current) {
      if (pinned) listRef.current.dataset.pinned = "true";
      else delete listRef.current.dataset.pinned;
    }
    for (const row of listRef.current?.querySelectorAll<HTMLElement>(
      "[data-desktop-session-row], [data-desktop-folder-row]",
    ) ?? []) {
      if (pinned) row.dataset.desktopPinActive = "true";
      else delete row.dataset.desktopPinActive;
    }
  }, [desktop, pinned, rowKeys, listRef]);
}

function useSessionListTrashState(drafts: readonly DraftMetadata[], connected: boolean) {
  const trashFolders = useStoreSelector((snapshot) => snapshot.trashFolders);
  const treeDrafts = useMemo(() => liveDrafts(drafts, trashFolders), [drafts, trashFolders]);
  const docs = usePinnedDocLibrary();
  const treeDocs = useMemo(() => liveSidebarDocs(docs, trashFolders), [docs, trashFolders]);
  const [trashExpanded, toggleTrash] = useTrashExpanded();
  const trashRetention = useTrashRetention(connected);
  const trashTree = useTrashTree(drafts, trashExpanded, trashRetention.days);
  const trashNow = useMinuteClock(
    trashExpanded.has(TRASH_ROOT_KEY) ||
      (trashTree.soonest !== null && trashTree.soonest - Date.now() < TRASH_URGENT_MS),
  );
  return { treeDrafts, treeDocs, trashExpanded, toggleTrash, trashRetention, trashTree, trashNow };
}

export function useSessionListState({
  sessions,
  drafts,
  activeId,
  desktop,
  onRequestRename,
  listRef,
}: {
  sessions: SessionMeta[];
  drafts: readonly DraftMetadata[];
  activeId: string | null;
  desktop: boolean;
  onRequestRename: (s: SessionMeta) => void;
  listRef: React.RefObject<HTMLUListElement | null>;
}) {
  const scrollingRef = useListScrolling(listRef, desktop);
  const deletingSessionIds = useStoreSelector((snapshot) => snapshot.deletingSessionIds);
  const connected = useStoreSelector((snapshot) => snapshot.connected);
  const { data: accounts } = useSubscriptionAccounts(connected);
  const [pinned, setPinned] = useState(false);
  const [menuAnchor, setMenuAnchor] = useState<{ row: SessionMeta; el: HTMLElement } | null>(null);
  const handedOff = useHistorySessionIds();
  const menuState = useSessionMenuState(menuAnchor, setMenuAnchor, onRequestRename);
  const modals = useSessionOverlayModalStates();

  const byId = useMemo(() => new Map(sessions.map((s) => [s.id, s])), [sessions]);
  const sessionFolders = useStoreSelector((snapshot) => snapshot.sessionFolders);
  const [collapsed, setCollapsed] = useCollapsedSessionFolders();
  const trash = useSessionListTrashState(drafts, connected);
  const { treeDrafts, treeDocs } = trash;
  const {
    displayedSessions,
    jumpLabels,
    leader,
    sessionLabelsShown,
    movePick,
    setMovePick,
    movePrefix,
    setMovePrefix,
    movePicking,
    tree,
    rowKeys,
    rowByKey,
    moveTargets,
    moveLabelOf,
    expandedParentIds,
    toggleChildExpanded,
    toggleChildShowAll,
    revealChildren,
    detachChildSession,
  } = useSessionListTreeAndJump({
    sessions,
    drafts,
    treeDrafts,
    treeDocs,
    sessionFolders,
    collapsed,
    activeId,
    desktop,
  });

  usePinnedRowAttributes(listRef, desktop, pinned, rowKeys);

  const nav = useSessionNavigationHelpers({
    sessions,
    sessionFolders,
    tree,
    listRef,
    setCollapsed,
    setMovedRow: modals.setMovedRow,
  });

  const { startMovePick, performMove, onMovePickKeyRef } = useSessionListMovePickActions({
    leader,
    sessionFolders,
    drafts,
    byId,
    movePick,
    setMovePick,
    movePrefix,
    setMovePrefix,
    moveTargets,
    revealMovedRow: nav.revealMovedRow,
    moveItem: nav.moveItem,
  });

  const folderMenuFolder = modals.folderMenu?.folder ?? null;
  const folderMenuCount = folderMenuFolder
    ? tree.rows.find((r) => r.kind === "folder" && r.folder.id === folderMenuFolder.id)
    : undefined;
  const deleteFolderPlan = useMemo(
    () =>
      modals.deleteFolder
        ? folderDeletePlan(modals.deleteFolder.id, sessions, sessionFolders, treeDrafts, treeDocs)
        : null,
    [modals.deleteFolder, sessions, sessionFolders, treeDrafts, treeDocs],
  );

  return {
    scrollingRef,
    deletingSessionIds,
    accounts,
    pinned,
    setPinned,
    menuAnchor,
    setMenuAnchor,
    handedOff,
    ...menuState,
    ...modals,
    byId,
    sessionFolders,
    collapsed,
    // Folder-wide commands replace the set. Preserve the independent browser fold.
    setCollapsed: (update: Parameters<typeof setCollapsed>[0]) =>
      setCollapsed((previous) => withFoldersCollapsed(
        update(previous), [BROWSER_SECTION_KEY], previous.has(BROWSER_SECTION_KEY),
      )),
    ...trash,
    displayedSessions,
    jumpLabels,
    sessionLabelsShown,
    movePick,
    movePrefix,
    movePicking,
    tree,
    rowKeys,
    rowByKey,
    moveLabelOf,
    moveCurrentFolder: movePick
      ? movePickCurrentFolder(movePick, sessionFolders, drafts, tree)
      : undefined,
    expandedParentIds,
    toggleChildExpanded,
    toggleChildShowAll,
    revealChildren,
    detachChildSession,
    ...nav,
    startMovePick,
    performMove,
    onMovePickKeyRef,
    folderMenuFolder,
    folderMenuCount,
    deleteFolderPlan,
  };
}
