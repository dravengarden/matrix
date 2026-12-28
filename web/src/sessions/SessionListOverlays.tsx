import { SidebarPinnedDocActions } from "../pinnedDocs/SidebarPinnedDocActions";
import type React from "react";
import { DeleteFolderToTrashShell } from "../DeleteFolderToTrash";
import { RemoveFolderShell } from "../RemoveFolder";
import { newServiceOnly } from "../service/serviceFunctions";
import { DirectorySessionsSheet } from "../DirectorySessionsSheet";
import type { DraftMetadata } from "../documents/model";
import { FolderDefaultsSheet } from "../FolderDefaultsSheet";
import type { SessionMeta } from "../protocol";
import {
  type SessionFolder,
  type SessionFoldersValue,
  sessionFolderById,
  sessionFolderLocation,
} from "../sessionFolders";
import {
  FolderPickerShell,
  InAppRoot,
  ProjectPickerShell,
} from "../SessionFolderUi";
import type { hibernateAvailability } from "../sessionHibernate";
import {
  TrashItemSheet,
  TrashMenuSheet,
  type useTrashRetention,
  type useTrashTree,
} from "../SessionTrash";
import type { SessionTreeRow } from "../sessionTree";
import { bindSessionFolderProject } from "./useCreateSessionStore";
import type { FolderDeletePlan, TrashRow } from "../trashModel";
import { CreateDialog } from "./CreateSessionDialog";
import { DesktopFolderMenu, MobileFolderMenu } from "./SessionListFolderMenus";
import { DesktopSessionMenu, MobileSessionMenu } from "./SessionListMenus";

export type FolderNamePrompt =
  | { mode: "create"; parent: string | null }
  | { mode: "rename"; folder: SessionFolder };

export interface SessionListOverlaysProps {
  desktop: boolean;
  allowNewSession: boolean;
  sessions: SessionMeta[];
  byId: Map<string, SessionMeta>;
  treeDrafts: readonly DraftMetadata[];
  sessionFolders: SessionFoldersValue;
  folderOf: ReadonlyMap<string, string | null>;
  parentOf: ReadonlyMap<string, string>;
  detachChildSession: (sessionId: string) => void;
  menuAnchor: { row: SessionMeta; el: HTMLElement } | null;
  setMenuAnchor: (next: { row: SessionMeta; el: HTMLElement } | null) => void;
  menuHandedOff: boolean;
  menuSessionMuted: boolean;
  toggleMenuSessionNotifications: () => void;
  menuHibernate: ReturnType<typeof hibernateAvailability>;
  hibernateMenuSession: () => void;
  menuProjection: "history" | "explore";
  setMenuProjection: (projection: "history" | "explore") => void;
  requestRenameFromMenu: () => void;
  folderMenu: { folder: SessionFolder; el: HTMLElement } | null;
  setFolderMenu: (next: { folder: SessionFolder; el: HTMLElement } | null) => void;
  folderMenuFolder: SessionFolder | null;
  folderMenuCount: SessionTreeRow | undefined;
  unboundProjects: readonly string[];
  projectLabels: readonly string[];
  namePrompt: FolderNamePrompt | null;
  setNamePrompt: (next: FolderNamePrompt | null) => void;
  openFolderName: (prompt: FolderNamePrompt) => void;
  movePicker: { kind: "session" | "folder"; id: string } | null;
  setMovePicker: (next: { kind: "session" | "folder"; id: string } | null) => void;
  defaultsFolder: string | null;
  setDefaultsFolder: (next: string | null) => void;
  selectFolderSessions: string | null;
  setSelectFolderSessions: (next: string | null) => void;
  projectPicker: SessionFolder | null;
  setProjectPicker: (next: SessionFolder | null) => void;
  deleteFolder: SessionFolder | null;
  setDeleteFolder: (next: SessionFolder | null) => void;
  deleteFolderPlan: FolderDeletePlan | null;
  trashRow: TrashRow | null;
  setTrashRow: (next: TrashRow | null) => void;
  trashMenu: boolean;
  setTrashMenu: (open: boolean) => void;
  trashTree: ReturnType<typeof useTrashTree>;
  trashRetention: ReturnType<typeof useTrashRetention>;
  setFolderCollapsed: (ids: readonly string[], value: boolean) => void;
  focusRow: (key: string) => void;
  revealSession: (sessionId: string) => void;
  moveItem: (item: { kind: "session" | "folder"; id: string }, folder: string | null) => void;
  onPick: (id: string) => void;
  onNewInFolder?: ((folder: string | null) => void) | undefined;
  onRequestDelete: (s: SessionMeta) => void;
  onRequestInfo: (s: SessionMeta) => void;
  onRequestReload: (s: SessionMeta) => void;
}

function SessionFolderSheets(props: SessionListOverlaysProps): React.JSX.Element {
  const {
    desktop,
    byId,
    sessionFolders,
    folderOf,
    namePrompt,
    setNamePrompt,
    openFolderName,
    movePicker,
    setMovePicker,
    defaultsFolder,
    setDefaultsFolder,
    selectFolderSessions,
    setSelectFolderSessions,
    setFolderCollapsed,
    focusRow,
    moveItem,
  } = props;
  return (
    <>
      {namePrompt?.mode === "create" && (
        <InAppRoot>
          <CreateDialog
            open
            initialVariant="folder"
            folderOnly
            initialFolder={namePrompt.parent}
            onClose={(): void => setNamePrompt(null)}
            onCreated={(): void => {}}
            onFolderCreated={(id, parent): void => {
              if (parent) setFolderCollapsed([parent], false);
              if (desktop) focusRow(`folder:${id}`);
            }}
          />
        </InAppRoot>
      )}
      {movePicker && (
        <FolderPickerShell
          title={
            movePicker.kind === "folder"
              ? `Move "${sessionFolderById(sessionFolders, movePicker.id)?.name ?? ""}" to`
              : `Move "${byId.get(movePicker.id)?.title ?? ""}" to`
          }
          value={sessionFolders}
          current={
            movePicker.kind === "folder"
              ? (sessionFolderById(sessionFolders, movePicker.id)?.parent ?? null)
              : (folderOf.get(movePicker.id) ?? null)
          }
          exclude={movePicker.kind === "folder" ? movePicker.id : null}
          onPick={(folder): void => {
            moveItem(movePicker, folder);
            setMovePicker(null);
          }}
          onNewFolder={(): void =>
            openFolderName({
              mode: "create",
              parent:
                movePicker.kind === "folder"
                  ? (sessionFolderById(sessionFolders, movePicker.id)?.parent ?? null)
                  : (folderOf.get(movePicker.id) ?? null),
            })
          }
          onClose={(): void => setMovePicker(null)}
        />
      )}
      {defaultsFolder && (
        <FolderDefaultsSheet id={defaultsFolder} onClose={(): void => setDefaultsFolder(null)} />
      )}
      {selectFolderSessions && (
        <DirectorySessionsSheet
          id={selectFolderSessions}
          onClose={(): void => setSelectFolderSessions(null)}
        />
      )}
    </>
  );
}

function SessionTrashAndProjectSheets(props: SessionListOverlaysProps): React.JSX.Element {
  const {
    sessions,
    treeDrafts,
    sessionFolders,
    projectLabels,
    projectPicker,
    setProjectPicker,
    deleteFolder,
    setDeleteFolder,
    deleteFolderPlan,
    trashRow,
    setTrashRow,
    trashMenu,
    setTrashMenu,
    trashTree,
    trashRetention,
    revealSession,
    onPick,
  } = props;
  return (
    <>
      {projectPicker && (
        <ProjectPickerShell
          folder={projectPicker}
          labels={[...projectLabels]}
          onPick={(project): void => {
            bindSessionFolderProject(projectPicker.id, project);
            setProjectPicker(null);
          }}
          onClose={(): void => setProjectPicker(null)}
        />
      )}
      {deleteFolder && newServiceOnly() && (
        <RemoveFolderShell folder={deleteFolder} onClose={(): void => setDeleteFolder(null)} />
      )}
      {deleteFolder && deleteFolderPlan && !newServiceOnly() && (
        <DeleteFolderToTrashShell
          folder={deleteFolder}
          plan={deleteFolderPlan}
          liveFolders={sessionFolders}
          sessions={sessions}
          drafts={treeDrafts}
          destination={deleteFolder.parent}
          destinationName={sessionFolderLocation(sessionFolders, deleteFolder.parent)}
          retentionDays={trashRetention.days}
          onClose={(): void => setDeleteFolder(null)}
        />
      )}
      {trashRow && (
        <TrashItemSheet
          row={trashRow}
          tree={trashTree}
          retentionDays={trashRetention.days}
          now={Date.now()}
          onClose={(): void => setTrashRow(null)}
          onOpenSession={(id): void => {
            revealSession(id);
            onPick(id);
          }}
          onOpenDraft={(id): void => onPick(`draft:${id}`)}
          onOpenPinnedDoc={(id): void => onPick(`pinned_doc:${id}`)}
        />
      )}
      {trashMenu && (
        <TrashMenuSheet
          tree={trashTree}
          retention={trashRetention}
          onClose={(): void => setTrashMenu(false)}
        />
      )}
    </>
  );
}

export function SessionListOverlays(props: SessionListOverlaysProps): React.JSX.Element {
  return (
    <>
      <MobileSessionMenu {...props} />
      <DesktopSessionMenu {...props} />
      <MobileFolderMenu {...props} />
      <DesktopFolderMenu {...props} />
      <SidebarPinnedDocActions onPick={props.onPick} />
      <SessionFolderSheets {...props} />
      <SessionTrashAndProjectSheets {...props} />
    </>
  );
}
