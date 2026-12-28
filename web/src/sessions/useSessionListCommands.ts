import { browserIdOf } from "../standaloneBrowser/route";
import { requestFolderRename } from "../rename/renameTargets";
import { pinnedDocId } from "../pinnedDocs/model";
import { executePinnedDocRow } from "./pinnedDocRowCommands";
import type React from "react";
import { useEffect, useLayoutEffect, useRef } from "react";
import { desktopImeOwnsKey } from "../desktop/commands/imeShortcut";
import {
  DESKTOP_MOVE_PICK_EVENT,
  DESKTOP_SESSION_JUMP_EVENT,
} from "../desktop/commands/sessionJump";
import { workspaceCommandKey } from "../desktop/commands/workspaceCommandKey";
import type { DraftMetadata } from "../documents/model";
import type { WorkspaceDraftAction } from "../documents/WorkspaceDraft";
import { isManagedChild } from "../managedCalls";
import { sessionDrawerTargetScroll } from "../mobileDrawerMotion";
import type { SessionMeta } from "../protocol";
import type { useSessionFoldControl } from "../SessionFoldControl";
import {
  type SessionFolder,
  type SessionFoldersValue,
  sessionFolderById,
} from "../sessionFolders";
import { SESSION_FOLDER_CREATED_EVENT, type SessionFolderCreated } from "../SessionFolderUi";
import { requestPickSession } from "../sessionPickRequest";
import { openSessionSettings, requestNewFrom } from "../sessionSettingsOpen";
import type { useTrashTree } from "../SessionTrash";
import { folderIdFromRowKey, type SessionTree } from "../sessionTree";
import { heldReason, heldRow } from "../service/serviceFunctions";
import { notify, organizeSessionsByProject } from "../store";
import { TRASH_ROOT_KEY, type TrashRow } from "../trashModel";
import { useSessionDeleteFocusRestore } from "./useSessionDeleteFocusRestore";
import { useSidebarPeekCommands } from "./useSidebarPeekCommands";
import { handleLocalSessionFoldKey } from "./sessionChildFoldKeys";
import type { FolderNamePrompt } from "./SessionListOverlays";

export type SessionRowCommand =
  | "open"
  | "left"
  | "settings"
  | "move"
  | "newFolder"
  | "rename"
  | "newSession"
  | "trash"
  | "preferences"
  | "replaceOrFork"
  | "toggleChildren";

/** Input that hands the Sessions list back to the user while it settles. */
export const SETTLE_RELEASE_EVENTS = ["wheel", "pointerdown", "touchstart", "keydown"] as const;

export const SESSION_ROW_KEY_COMMANDS: Readonly<Record<string, SessionRowCommand>> = {
  l: "open",
  h: "left",
  s: "settings",
  m: "move",
  n: "newFolder",
  i: "rename",
  r: "rename",
  x: "trash",
  ",": "preferences",
  a: "newSession",
  f: "replaceOrFork",
};

export const SESSION_ROW_EVENTS: Readonly<Record<string, SessionRowCommand>> = {
  "cowboy:desktop-tree-right": "open",
  "cowboy:desktop-tree-left": "left",
  "cowboy:desktop-session-settings": "settings",
  "cowboy:desktop-session-move": "move",
  "cowboy:desktop-folder-new": "newFolder",
  "cowboy:desktop-rename": "rename",
  "cowboy:desktop-toggle-children": "toggleChildren",
};

export interface SessionListCommandContext {
  desktop: boolean;
  activeId: string | null;
  drafts: readonly DraftMetadata[];
  byId: ReadonlyMap<string, SessionMeta>;
  sessionFolders: SessionFoldersValue;
  collapsed: ReadonlySet<string>;
  expandedParentIds: ReadonlySet<string>;
  tree: SessionTree;
  trashTree: ReturnType<typeof useTrashTree>;
  handedOff: ReadonlySet<string>;
  listRef: React.RefObject<HTMLUListElement | null>;
  fold: ReturnType<typeof useSessionFoldControl>;
  toggleChildExpanded: (parentId: string) => void;
  toggleChildShowAll: (parentId: string) => void;
  toggleTrash: (key: string, expanded?: boolean) => void;
  setTrashMenu: (open: boolean) => void;
  setTrashRow: (row: TrashRow | null) => void;
  setPinned: React.Dispatch<React.SetStateAction<boolean>>;
  setFolderCollapsed: (ids: readonly string[], value: boolean) => void;
  setFolderMenu: (next: { folder: SessionFolder; el: HTMLElement } | null) => void;
  setMenuAnchor: (next: { row: SessionMeta; el: HTMLElement } | null) => void;
  setMovePicker: (next: { kind: "session" | "folder"; id: string } | null) => void;
  setNamePrompt: (next: FolderNamePrompt | null) => void;
  setDeleteFolder: (next: SessionFolder | null) => void;
  setDefaultsFolder: (next: string | null) => void;
  focusRow: (key: string) => void;
  focusPrompt: () => void;
  revealSession: (sessionId: string) => void;
  startMovePick: (key: string | null) => void;
  onPick: (id: string) => void;
  onNew: () => void;
  onNewInFolder?: ((folder: string | null) => void) | undefined;
  onDraftAction: (action: WorkspaceDraftAction) => void;
  onRequestRename: (s: SessionMeta) => void;
  onRequestDelete: (s: SessionMeta) => void;
}

function executeSessionOpenOrLeft(
  ctx: SessionListCommandContext,
  command: "open" | "left",
  session: SessionMeta,
  detail: { toggle?: boolean },
): void {
  const parentSessionId = ctx.tree.parentOf.get(session.id);
  const hasFoldedChildren = (ctx.tree.childrenByParent.get(session.id)?.length ?? 0) > 0;
  const isParentExpanded =
    hasFoldedChildren &&
    (ctx.expandedParentIds.has(session.id) ||
      (ctx.activeId !== null && ctx.tree.parentOf.get(ctx.activeId) === session.id));
  if (command === "open") {
    if (hasFoldedChildren && !isParentExpanded && !detail.toggle) {
      ctx.toggleChildExpanded(session.id);
      return;
    }
    ctx.setPinned(false);
    ctx.onPick(session.id);
    ctx.focusPrompt();
    return;
  }
  if (parentSessionId) {
    // A rapid hh from an attached child must reach the parent before the
    // second h collapses it. The visible tree already owns this row.
    const parent = ctx.listRef.current?.querySelector<HTMLElement>(
      `[data-desktop-item="${CSS.escape(parentSessionId)}"]`,
    );
    if (parent) {
      parent.focus({ preventScroll: true });
      parent.scrollIntoView({ block: "nearest" });
    } else ctx.focusRow(parentSessionId);
  } else if (hasFoldedChildren && ctx.expandedParentIds.has(session.id)) {
    ctx.toggleChildExpanded(session.id);
  } else {
    const parent = ctx.tree.folderOf.get(session.id) ?? null;
    if (parent) ctx.focusRow(`folder:${parent}`);
  }
}

function executeTrashRowCommand(
  ctx: SessionListCommandContext,
  command: SessionRowCommand,
  rowKey: string,
  detail: { toggle?: boolean },
): void {
  const row = ctx.trashTree.rows.find((candidate) => candidate.key === rowKey);
  if (rowKey === TRASH_ROOT_KEY) {
    if (command === "open") ctx.toggleTrash(TRASH_ROOT_KEY, detail.toggle ? undefined : true);
    else if (command === "left") ctx.toggleTrash(TRASH_ROOT_KEY, false);
    else if (command === "settings") ctx.setTrashMenu(true);
  } else if (row?.kind === "trash-folder" && (command === "open" || command === "left")) {
    if (command === "left" && !row.expanded) ctx.focusRow(TRASH_ROOT_KEY);
    else ctx.toggleTrash(rowKey, command === "left" ? false : detail.toggle ? undefined : true);
  } else if (row && (command === "open" || command === "settings")) ctx.setTrashRow(row);
  else if (row && command === "left") ctx.focusRow(TRASH_ROOT_KEY);
}

export function executeSessionRowCommand(
  ctx: SessionListCommandContext,
  command: SessionRowCommand,
  rowKey: string,
  el: HTMLElement,
  detail: { toggle?: boolean } = {},
): void {
  if (rowKey.startsWith("child-overflow:")) {
    const parentId = rowKey.slice("child-overflow:".length);
    if (command === "open") ctx.toggleChildShowAll(parentId);
    else if (command === "left") ctx.focusRow(parentId);
    return;
  }
  if (rowKey.startsWith("trash:")) {
    executeTrashRowCommand(ctx, command, rowKey, detail);
    return;
  }
  if (browserIdOf(rowKey)) {
    if (command === "open") ctx.onPick(rowKey);
    return;
  }
  const pinId = pinnedDocId(rowKey);
  if (pinId) {
    executePinnedDocRow(ctx, command, pinId);
    return;
  }
  const folderId = folderIdFromRowKey(rowKey);
  const folder = folderId ? sessionFolderById(ctx.sessionFolders, folderId) : undefined;
  const session = folderId ? undefined : ctx.byId.get(rowKey);
  const draft = ctx.drafts.find((entry) => `draft:${entry.id}` === rowKey);
  if (heldRow(command, session?.id, draft !== undefined)) return;
  if (draft) {
    if (command === "open") {
      ctx.onPick(rowKey);
      ctx.focusPrompt();
    } else if (command === "left") {
      if (draft.parent_id) ctx.focusRow(`folder:${draft.parent_id}`);
    } else if (command === "newFolder") {
      ctx.setNamePrompt({ mode: "create", parent: draft.parent_id });
    } else if (command === "newSession") ctx.onNewInFolder?.(draft.parent_id ?? null);
    else if (command === "move" && ctx.desktop) ctx.startMovePick(rowKey);
    else if (command === "replaceOrFork" || command === "toggleChildren") return;
    else {
      ctx.onDraftAction({
        draft,
        action: command === "settings" || command === "preferences" ? "menu" : command,
      });
    }
    return;
  }
  switch (command) {
    case "open":
      if (folder) {
        const isCollapsed = ctx.collapsed.has(folder.id);
        ctx.setFolderCollapsed([folder.id], detail.toggle ? !isCollapsed : false);
      } else if (session) {
        executeSessionOpenOrLeft(ctx, "open", session, detail);
      }
      return;
    case "left":
      if (folder) {
        if (!ctx.collapsed.has(folder.id)) ctx.setFolderCollapsed([folder.id], true);
        else if (folder.parent) ctx.focusRow(`folder:${folder.parent}`);
        else
          ctx.setFolderCollapsed(
            ctx.sessionFolders.folders.map((f) => f.id),
            true,
          );
      } else if (session) {
        executeSessionOpenOrLeft(ctx, "left", session, detail);
      }
      return;
    case "settings":
      if (folder) ctx.setFolderMenu({ folder, el });
      else if (session) {
        if (ctx.desktop)
          el.closest<HTMLElement>("[data-desktop-item]")?.focus({ preventScroll: true });
        ctx.setMenuAnchor({ row: session, el });
      }
      return;
    case "toggleChildren": {
      if (!session) return;
      const parentId = ctx.tree.parentOf.get(session.id);
      if (parentId) {
        // Move the cursor off the disappearing child before the tree changes.
        // Otherwise the post-delete focus restorer treats the folded row as a
        // deletion and puts the cursor on its former neighbour.
        ctx.listRef.current
          ?.querySelector<HTMLElement>(`[data-desktop-item="${CSS.escape(parentId)}"]`)
          ?.focus({ preventScroll: true });
        ctx.toggleChildExpanded(parentId);
        ctx.focusRow(parentId);
      } else if (ctx.tree.childrenByParent.get(session.id)?.length) {
        ctx.toggleChildExpanded(session.id);
      }
      return;
    }
    case "move":
      if (ctx.desktop) ctx.startMovePick(rowKey);
      else if (folder) ctx.setMovePicker({ kind: "folder", id: folder.id });
      else if (session) ctx.setMovePicker({ kind: "session", id: session.id });
      return;
    case "newFolder":
      ctx.setNamePrompt({
        mode: "create",
        parent: folder ? folder.id : session ? (ctx.tree.folderOf.get(session.id) ?? null) : null,
      });
      return;
    case "rename":
      if (folder) requestFolderRename(folder);
      else if (session) ctx.onRequestRename(session);
      return;
    case "newSession":
      ctx.onNewInFolder?.(
        folder ? folder.id : session ? (ctx.tree.folderOf.get(session.id) ?? null) : null,
      );
      return;
    case "trash": {
      if (folder) {
        ctx.setDeleteFolder(folder);
        return;
      }
      if (!session) return;
      // Post-delete focus restoration is handled deterministically by
      // useSessionDeleteFocusRestore once the deleted row leaves the tree.
      ctx.onRequestDelete(session);
      return;
    }
    case "replaceOrFork": {
      const { handedOff } = ctx;
      if (session && !session.system && !isManagedChild(session) && !handedOff.has(session.id)) {
        requestPickSession(session.id, session);
        requestNewFrom(session.id);
      }
      return;
    }
    case "preferences":
      if (folder) ctx.setDefaultsFolder(folder.id);
      else if (session) {
        requestPickSession(session.id, session);
        openSessionSettings("agent", session.id);
      }
      return;
  }
}

const HELD_FOLDER_ACTIONS: ReadonlySet<string> = new Set(["newFolder", "organize", "move"]);

export function executeFoldersAction(
  ctx: SessionListCommandContext,
  action: string,
  rowKey: string | null,
): void {
  // A folder action without a row creates or arranges folders.
  if (HELD_FOLDER_ACTIONS.has(action) && heldReason("page.folders")) return;
  if (action === "move" && (rowKey ?? ctx.activeId)?.startsWith("draft:") && heldReason("page.drafts")) return;
  if (action === "move" && ctx.desktop) {
    ctx.startMovePick(rowKey ?? ctx.activeId);
    return;
  }
  if (action === "move") {
    const key = rowKey ?? ctx.activeId;
    const draft = ctx.drafts.find((entry) => `draft:${entry.id}` === key);
    if (draft) {
      ctx.onDraftAction({ draft, action: "move" });
      return;
    }
  }
  const currentFolder = ((): string | null => {
    if (!rowKey) return ctx.activeId ? (ctx.tree.folderOf.get(ctx.activeId) ?? null) : null;
    return folderIdFromRowKey(rowKey) ?? ctx.tree.folderOf.get(rowKey) ?? null;
  })();
  switch (action) {
    case "newFolder":
      ctx.setNamePrompt({ mode: "create", parent: currentFolder });
      return;
    case "newSession":
      if (ctx.onNewInFolder) ctx.onNewInFolder(currentFolder);
      else ctx.onNew();
      return;
    case "organize":
      if (organizeSessionsByProject() === 0) notify("Every project already has a folder.");
      return;
    case "collapseAll":
      ctx.setFolderCollapsed(
        ctx.sessionFolders.folders.map((f) => f.id),
        true,
      );
      return;
    case "expandAll":
      ctx.setFolderCollapsed(
        ctx.sessionFolders.folders.map((f) => f.id),
        false,
      );
      return;
    case "fold":
      ctx.fold.run();
      return;
    case "reveal":
      if (ctx.activeId) {
        ctx.revealSession(ctx.activeId);
        ctx.focusRow(ctx.activeId);
      }
      return;
    case "move":
      if (rowKey) {
        const folderId = folderIdFromRowKey(rowKey);
        ctx.setMovePicker(
          folderId ? { kind: "folder", id: folderId } : { kind: "session", id: rowKey },
        );
      } else if (ctx.activeId) ctx.setMovePicker({ kind: "session", id: ctx.activeId });
      return;
  }
}

export function handleDesktopSessionListKeyDown({
  event,
  desktop,
  pinned,
  setPinned,
  listRef,
  runRowCommand,
  runFoldersAction,
}: {
  event: React.KeyboardEvent<HTMLUListElement>;
  desktop: boolean;
  pinned: boolean;
  setPinned: React.Dispatch<React.SetStateAction<boolean>>;
  listRef: React.RefObject<HTMLUListElement | null>;
  runRowCommand: (
    command: SessionRowCommand,
    rowKey: string,
    el: HTMLElement,
    detail?: { toggle?: boolean },
  ) => void;
  runFoldersAction: (action: string, rowKey: string | null) => void;
}): void {
  if (!desktop || (event.target instanceof Element && event.target.closest("input, textarea, [contenteditable=true]"))) return;
  if (desktopImeOwnsKey(event.nativeEvent)) {
    event.stopPropagation();
    return;
  }
  if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey || event.repeat) {
    return;
  }
  const key = workspaceCommandKey(event.nativeEvent);
  const rows = [
    ...(listRef.current?.querySelectorAll<HTMLElement>("[data-desktop-item]") ?? []),
  ].filter((row) => row.offsetParent !== null);
  const focused =
    event.target instanceof Element
      ? event.target.closest<HTMLElement>("[data-desktop-item]")
      : null;
  const current = Math.max(0, focused ? rows.indexOf(focused) : -1);
  const row = rows[current];
  if (!row) return;
  if (!pinned && listRef.current && handleLocalSessionFoldKey(listRef.current, row, key, runFoldersAction)) {
    event.preventDefault();
    event.stopPropagation();
    return;
  }
  if (event.shiftKey) return;
  if (key === "j" || key === "k") {
    event.preventDefault();
    event.stopPropagation();
    if (pinned) {
      row.dispatchEvent(
        new CustomEvent("cowboy:desktop-reorder", {
          bubbles: true,
          detail: { delta: key === "j" ? 1 : -1 },
        }),
      );
      return;
    }
    const next = Math.min(rows.length - 1, Math.max(0, current + (key === "j" ? 1 : -1)));
    rows[next]?.focus({ preventScroll: true });
    rows[next]?.scrollIntoView({ block: "nearest" });
    return;
  }
  if (key === "p") {
    event.preventDefault();
    event.stopPropagation();
    if (
      !pinned &&
      (row.hasAttribute("data-session-child-row") ||
        row.hasAttribute("data-session-child-overflow"))
    ) {
      return;
    }
    setPinned((value) => !value);
    row.focus({ preventScroll: true });
    return;
  }
  if (key === "Escape" && pinned) {
    event.preventDefault();
    event.stopPropagation();
    setPinned(false);
    return;
  }
  const rowKey = row.dataset.desktopItem;
  const command = key === "Enter" ? "open" : SESSION_ROW_KEY_COMMANDS[key];
  if (!rowKey || !command) return;
  if (key === "Enter" && event.target !== row) return;
  event.preventDefault();
  event.stopPropagation();
  runRowCommand(command, rowKey, row, { toggle: key === "Enter" });
}

function useSessionListScrollEffects({
  desktop,
  mobileDrawer,
  mobileDrawerOpen,
  loaded,
  activeId,
  tree,
  movedRow,
  setMovedRow,
  foldersHydrated,
  listRef,
  revealSession,
  revealMovedRow,
}: {
  desktop: boolean;
  mobileDrawer: boolean;
  mobileDrawerOpen: boolean;
  loaded: boolean;
  activeId: string | null;
  tree: SessionTree;
  movedRow: string | null;
  setMovedRow: (key: string | null) => void;
  foldersHydrated: boolean;
  listRef: React.RefObject<HTMLUListElement | null>;
  revealSession: (sessionId: string) => void;
  revealMovedRow: (key: string, folder: string | null) => void;
}): void {
  useLayoutEffect(() => {
    if (!movedRow) return undefined;
    const frame = requestAnimationFrame(() => {
      const list = listRef.current;
      const item = list?.querySelector<HTMLElement>(
        `[data-desktop-item="${CSS.escape(movedRow)}"]`,
      );
      if (!list || !item) return;
      list.scrollTop = sessionDrawerTargetScroll({
        currentScroll: list.scrollTop,
        viewportHeight: list.clientHeight,
        contentHeight: list.scrollHeight,
        itemTop:
          item.getBoundingClientRect().top - list.getBoundingClientRect().top + list.scrollTop,
        itemHeight: item.offsetHeight,
      });
      if (desktop) item.focus({ preventScroll: true });
      setMovedRow(null);
    });
    return () => cancelAnimationFrame(frame);
  }, [movedRow, tree, desktop]);

  const revealMovedRowRef = useRef(revealMovedRow);
  revealMovedRowRef.current = revealMovedRow;
  useEffect(() => {
    const onCreated = (event: Event): void => {
      const { id, parent } = (event as CustomEvent<SessionFolderCreated>).detail;
      revealMovedRowRef.current(`folder:${id}`, parent);
    };
    globalThis.addEventListener(SESSION_FOLDER_CREATED_EVENT, onCreated);
    return () => globalThis.removeEventListener(SESSION_FOLDER_CREATED_EVENT, onCreated);
  }, []);

  const activeFolder = activeId ? tree.folderOf.get(activeId) : undefined;
  useEffect(() => {
    if (activeId) revealSession(activeId);
  }, [activeId, foldersHydrated, activeFolder]);

  const listShown = !mobileDrawer || mobileDrawerOpen;
  const positionedShownRef = useRef(false);
  useLayoutEffect(() => {
    if (!listShown) {
      positionedShownRef.current = false;
      return undefined;
    }
    if (positionedShownRef.current || !loaded) return undefined;
    positionedShownRef.current = true;
    const place = (): void => {
      const list = listRef.current;
      const current = activeId
        ? list?.querySelector<HTMLElement>(`[data-desktop-item="${CSS.escape(activeId)}"]`)
        : null;
      if (!list || !current) return;
      list.scrollTop = sessionDrawerTargetScroll({
        currentScroll: list.scrollTop,
        viewportHeight: list.clientHeight,
        contentHeight: list.scrollHeight,
        itemTop:
          current.getBoundingClientRect().top - list.getBoundingClientRect().top + list.scrollTop,
        itemHeight: current.offsetHeight,
      });
    };
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(place);
    });
    const list = listRef.current;
    if (mobileDrawer || !list) return () => cancelAnimationFrame(frame);
    const settle = new MutationObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(place);
    });
    const release = (): void => {
      settle.disconnect();
      clearTimeout(timer);
      for (const type of SETTLE_RELEASE_EVENTS) list.removeEventListener(type, release);
    };
    const timer = setTimeout(release, 3000);
    settle.observe(list, { childList: true, subtree: true });
    for (const type of SETTLE_RELEASE_EVENTS)
      list.addEventListener(type, release, { passive: true });
    return () => {
      cancelAnimationFrame(frame);
      release();
    };
  }, [activeId, loaded, listShown, mobileDrawer]);
}

function useSessionListDomEventBridge({
  desktop,
  listRef,
  runRowCommandRef,
  runFoldersActionRef,
  selectSessionLabelRef,
  onMovePickKeyRef,
}: {
  desktop: boolean;
  listRef: React.RefObject<HTMLUListElement | null>;
  runRowCommandRef: React.MutableRefObject<
    (
      command: SessionRowCommand,
      rowKey: string,
      el: HTMLElement,
      detail?: { toggle?: boolean },
    ) => void
  >;
  runFoldersActionRef: React.MutableRefObject<(action: string, rowKey: string | null) => void>;
  selectSessionLabelRef: React.MutableRefObject<(label: string) => boolean>;
  onMovePickKeyRef: React.MutableRefObject<(detail: { key: string; pending: boolean }) => void>;
}): void {
  useEffect(() => {
    const list = listRef.current;
    if (!list || !desktop) return undefined;
    const onRowCommand = (event: Event): void => {
      const command = SESSION_ROW_EVENTS[event.type];
      const item =
        event.target instanceof Element
          ? event.target.closest<HTMLElement>("[data-desktop-item]")
          : null;
      const key = item?.dataset.desktopItem;
      if (!command || !item || !key) return;
      event.preventDefault();
      runRowCommandRef.current(
        command,
        key,
        item,
        (event as CustomEvent<{ toggle?: boolean }>).detail ?? {},
      );
    };
    const onFolders = (event: Event): void => {
      const detail = (event as CustomEvent<{ action?: string; row?: string | null }>).detail;
      if (!detail?.action) return;
      event.preventDefault();
      runFoldersActionRef.current(detail.action, detail.row ?? null);
    };
    const onJump = (event: Event): void => {
      const label = (event as CustomEvent<{ label?: string }>).detail?.label;
      if (label !== undefined && selectSessionLabelRef.current(label)) event.preventDefault();
    };
    const onMovePickEvent = (event: Event): void => {
      const detail = (event as CustomEvent<{ key: string; pending: boolean }>).detail;
      if (detail) onMovePickKeyRef.current(detail);
    };
    for (const type of Object.keys(SESSION_ROW_EVENTS)) list.addEventListener(type, onRowCommand);
    list.addEventListener("cowboy:desktop-folders", onFolders);
    list.addEventListener(DESKTOP_SESSION_JUMP_EVENT, onJump);
    list.addEventListener(DESKTOP_MOVE_PICK_EVENT, onMovePickEvent);
    return () => {
      for (const type of Object.keys(SESSION_ROW_EVENTS)) {
        list.removeEventListener(type, onRowCommand);
      }
      list.removeEventListener("cowboy:desktop-folders", onFolders);
      list.removeEventListener(DESKTOP_SESSION_JUMP_EVENT, onJump);
      list.removeEventListener(DESKTOP_MOVE_PICK_EVENT, onMovePickEvent);
    };
  }, [desktop]);
}

export function useSessionListDesktopEffects({
  desktop,
  mobileDrawer,
  mobileDrawerOpen,
  loaded,
  activeId,
  tree,
  movedRow,
  setMovedRow,
  foldersHydrated,
  pinned,
  setPinned,
  sortableOrder,
  listRef,
  revealSession,
  revealMovedRow,
  applyRowOrderRef,
  runRowCommandRef,
  runFoldersActionRef,
  selectSessionLabelRef,
  onMovePickKeyRef,
}: {
  desktop: boolean;
  mobileDrawer: boolean;
  mobileDrawerOpen: boolean;
  loaded: boolean;
  activeId: string | null;
  tree: SessionTree;
  movedRow: string | null;
  setMovedRow: (key: string | null) => void;
  foldersHydrated: boolean;
  pinned: boolean;
  setPinned: React.Dispatch<React.SetStateAction<boolean>>;
  sortableOrder: readonly string[];
  // Kept for the Navigator and SessionList callers; Menu now owns initial focus.
  menuAnchorRowId: string | undefined;
  listRef: React.RefObject<HTMLUListElement | null>;
  revealSession: (sessionId: string) => void;
  revealMovedRow: (key: string, folder: string | null) => void;
  applyRowOrderRef: React.MutableRefObject<
    (order: string[], movedKey: string | null, projectedFolder?: string | null) => void
  >;
  runRowCommandRef: React.MutableRefObject<
    (
      command: SessionRowCommand,
      rowKey: string,
      el: HTMLElement,
      detail?: { toggle?: boolean },
    ) => void
  >;
  runFoldersActionRef: React.MutableRefObject<(action: string, rowKey: string | null) => void>;
  selectSessionLabelRef: React.MutableRefObject<(label: string) => boolean>;
  onMovePickKeyRef: React.MutableRefObject<(detail: { key: string; pending: boolean }) => void>;
}): void {
  useSidebarPeekCommands(desktop);
  useSessionListScrollEffects({
    desktop,
    mobileDrawer,
    mobileDrawerOpen,
    loaded,
    activeId,
    tree,
    movedRow,
    setMovedRow,
    foldersHydrated,
    listRef,
    revealSession,
    revealMovedRow,
  });

  useEffect(() => {
    const list = listRef.current;
    const region = list?.closest<HTMLElement>("[data-desktop-region='sessions.list']");
    if (!list || !region || !desktop) return undefined;
    region.dataset.desktopPinned = pinned ? "true" : "false";
    const onTogglePin = (): void => setPinned((current) => !current);
    const onReleasePin = (): void => setPinned(false);
    list.addEventListener("cowboy:desktop-toggle-pin", onTogglePin);
    list.addEventListener("cowboy:desktop-release-pin", onReleasePin);
    return () => {
      delete region.dataset.desktopPinned;
      list.removeEventListener("cowboy:desktop-toggle-pin", onTogglePin);
      list.removeEventListener("cowboy:desktop-release-pin", onReleasePin);
    };
  }, [desktop, pinned]);

  useEffect(() => {
    const list = listRef.current;
    if (!list) return undefined;
    const onKeyboardReorder = (event: Event): void => {
      const detail = (event as CustomEvent<{ delta?: number }>).detail;
      const item =
        event.target instanceof Element
          ? event.target.closest<HTMLElement>("[data-desktop-item]")
          : null;
      const id = item?.dataset.desktopItem;
      const delta = detail?.delta;
      if (
        !id ||
        (delta !== -1 && delta !== 1) ||
        item?.hasAttribute("data-session-child-row") ||
        item?.hasAttribute("data-session-child-overflow")
      ) {
        return;
      }
      const current = sortableOrder.indexOf(id);
      const next = Math.max(0, Math.min(sortableOrder.length - 1, current + delta));
      if (current < 0 || current === next) return;
      const order = [...sortableOrder];
      order.splice(current, 1);
      order.splice(next, 0, id);
      applyRowOrderRef.current(order, id);
      requestAnimationFrame(() =>
        list
          .querySelector<HTMLElement>(`[data-desktop-item="${CSS.escape(id)}"]`)
          ?.focus({ preventScroll: true }),
      );
    };
    list.addEventListener("cowboy:desktop-reorder", onKeyboardReorder);
    return () => list.removeEventListener("cowboy:desktop-reorder", onKeyboardReorder);
  }, [sortableOrder]);

  useSessionListDomEventBridge({
    desktop,
    listRef,
    runRowCommandRef,
    runFoldersActionRef,
    selectSessionLabelRef,
    onMovePickKeyRef,
  });

  useSessionDeleteFocusRestore(desktop, listRef, tree);
}
