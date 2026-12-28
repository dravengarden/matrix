import {
  Add,
  ChecklistOutlined,
  CreateNewFolderOutlined,
  DeleteOutline,
  DriveFileMoveOutlined,
  DriveFileRenameOutline,
  LabelOutlined,
  Settings as SettingsIcon,
} from "@mui/icons-material";
import {
  Box,
  Button,
  Divider,
  ListItemIcon,
  ListItemText,
  Menu,
  MenuItem,
  Stack,
  Typography,
} from "@mui/material";
import type React from "react";
import { flushSync } from "react-dom";
import { desktopImeOwnsKey } from "../desktop/commands/imeShortcut";
import { workspaceCommandKey } from "../desktop/commands/workspaceCommandKey";
import { DesktopModal as DesktopModalShell } from "../desktop/DesktopModal";
import { Kbd } from "../Kbd";
import { organizeUnboundSessionsByProject } from "./sessionListActions";
import type { SessionListOverlaysProps } from "./SessionListOverlays";
import { newServiceOnly, serviceMark } from "../service/serviceFunctions";

/** The new Matrix keeps no folders in Trash. */
const removal = (): string => (newServiceOnly() ? "Delete folder" : "Move to Trash");

function handleDesktopFolderModalKeyDown(event: React.KeyboardEvent<HTMLElement>): void {
  if (
    desktopImeOwnsKey(event.nativeEvent) ||
    event.metaKey ||
    event.ctrlKey ||
    event.altKey ||
    event.shiftKey
  ) {
    return;
  }
  const key = workspaceCommandKey(event.nativeEvent).toLowerCase();
  const directAction = event.currentTarget.querySelector<HTMLButtonElement>(
    `[data-folder-shortcut="${key}"], [data-folder-shortcut-alt="${key}"]`,
  );
  if (directAction) {
    event.preventDefault();
    event.stopPropagation();
    directAction.click();
    return;
  }
  if (key !== "j" && key !== "k") return;
  const items = [
    ...event.currentTarget.querySelectorAll<HTMLButtonElement>(
      "[data-desktop-folder-actions] button:not(:disabled)",
    ),
  ];
  if (items.length === 0) return;
  event.preventDefault();
  event.stopPropagation();
  const current = items.indexOf(document.activeElement as HTMLButtonElement);
  const next =
    current < 0 ? 0 : Math.max(0, Math.min(items.length - 1, current + (key === "j" ? 1 : -1)));
  items[next]?.focus();
}

export function MobileFolderMenu(props: SessionListOverlaysProps): React.JSX.Element | null {
  const {
    desktop,
    allowNewSession,
    onNewInFolder,
    folderMenu,
    setFolderMenu,
    folderMenuFolder,
    setDefaultsFolder,
    setSelectFolderSessions,
    openFolderName,
    setMovePicker,
    moveItem,
    setProjectPicker,
    unboundProjects,
    setDeleteFolder,
  } = props;
  if (desktop || folderMenu === null) return null;
  return (
    <Menu
      anchorEl={folderMenu.el}
      open
      onClose={(): void => setFolderMenu(null)}
      slotProps={{ paper: { sx: { minWidth: 220 } } }}
    >
      {allowNewSession && onNewInFolder && (
        <MenuItem
          onClick={(): void => {
            flushSync(() => setFolderMenu(null)); // its focus restore must precede the keyboard claim
            if (folderMenuFolder) onNewInFolder(folderMenuFolder.id);
          }}
        >
          <ListItemIcon>
            <Add fontSize="medium" />
          </ListItemIcon>
          <ListItemText primary="New session here" />
        </MenuItem>
      )}
      <MenuItem
        {...serviceMark("folder.defaults")}
        onClick={(): void => {
          if (folderMenuFolder) setDefaultsFolder(folderMenuFolder.id);
          setFolderMenu(null);
        }}
      >
        <ListItemIcon>
          <SettingsIcon fontSize="medium" />
        </ListItemIcon>
        <ListItemText primary="Directory defaults…" />
      </MenuItem>
      <MenuItem
        {...serviceMark("page.trash")}
        onClick={(): void => {
          if (folderMenuFolder) setSelectFolderSessions(folderMenuFolder.id);
          setFolderMenu(null);
        }}
      >
        <ListItemIcon>
          <ChecklistOutlined fontSize="medium" />
        </ListItemIcon>
        <ListItemText primary="Select sessions…" secondary="Delete several sessions" />
      </MenuItem>
      <MenuItem
        onClick={(): void => {
          if (folderMenuFolder) openFolderName({ mode: "create", parent: folderMenuFolder.id });
        }}
      >
        <ListItemIcon>
          <CreateNewFolderOutlined fontSize="medium" />
        </ListItemIcon>
        <ListItemText primary="New folder inside" />
      </MenuItem>
      <MenuItem
        onClick={(): void => {
          if (folderMenuFolder) openFolderName({ mode: "rename", folder: folderMenuFolder });
        }}
      >
        <ListItemIcon>
          <DriveFileRenameOutline fontSize="medium" />
        </ListItemIcon>
        <ListItemText primary="Rename" />
      </MenuItem>
      <MenuItem
        onClick={(): void => {
          if (folderMenuFolder) setMovePicker({ kind: "folder", id: folderMenuFolder.id });
          setFolderMenu(null);
        }}
      >
        <ListItemIcon>
          <DriveFileMoveOutlined fontSize="medium" />
        </ListItemIcon>
        <ListItemText primary="Move to…" />
      </MenuItem>
      {folderMenuFolder?.parent && (
        <MenuItem
          onClick={(): void => {
            moveItem({ kind: "folder", id: folderMenuFolder.id }, null);
            setFolderMenu(null);
          }}
        >
          <ListItemIcon>
            <DriveFileMoveOutlined fontSize="medium" />
          </ListItemIcon>
          <ListItemText primary="Move to Global" secondary="Outside all folders" />
        </MenuItem>
      )}
      <MenuItem
        onClick={(): void => {
          setProjectPicker(folderMenuFolder);
          setFolderMenu(null);
        }}
      >
        <ListItemIcon>
          <LabelOutlined fontSize="medium" />
        </ListItemIcon>
        <ListItemText
          primary="Auto-file project sessions…"
          secondary={folderMenuFolder?.project ?? undefined}
        />
      </MenuItem>
      <Divider />
      {unboundProjects.length > 0 && (
        <MenuItem
          onClick={(): void => {
            organizeUnboundSessionsByProject();
            setFolderMenu(null);
          }}
        >
          <ListItemIcon>
            <LabelOutlined fontSize="medium" />
          </ListItemIcon>
          <ListItemText
            primary="Organize all projects"
            secondary={`Create or bind ${unboundProjects.length} project folders`}
          />
        </MenuItem>
      )}
      <MenuItem
        onClick={(): void => {
          setDeleteFolder(folderMenuFolder);
          setFolderMenu(null);
        }}
        sx={{ color: "error.main" }}
      >
        <ListItemIcon>
          <DeleteOutline fontSize="medium" color="error" />
        </ListItemIcon>
        <ListItemText primary={removal()} />
      </MenuItem>
    </Menu>
  );
}

function DesktopFolderTailActions({
  unboundProjects,
  folderMenuFolder,
  setFolderMenu,
  setDeleteFolder,
}: Pick<
  SessionListOverlaysProps,
  "unboundProjects" | "folderMenuFolder" | "setFolderMenu" | "setDeleteFolder"
>): React.JSX.Element {
  return (
    <>
      <Divider sx={{ my: 0.5 }} />
      {unboundProjects.length > 0 && (
        <Button
          data-folder-shortcut="p"
          fullWidth
          startIcon={<LabelOutlined />}
          onClick={(): void => {
            organizeUnboundSessionsByProject();
            setFolderMenu(null);
          }}
          sx={{ justifyContent: "flex-start" }}
        >
          <Box component="span" sx={{ flex: 1, textAlign: "left" }}>
            Organize all projects ({unboundProjects.length})
          </Box>
          <Kbd keys="P" />
        </Button>
      )}
      <Button
        data-folder-shortcut="x"
        color="error"
        fullWidth
        startIcon={<DeleteOutline />}
        onClick={(): void => {
          setDeleteFolder(folderMenuFolder);
          setFolderMenu(null);
        }}
        sx={{ justifyContent: "flex-start" }}
      >
        <Box component="span" sx={{ flex: 1, textAlign: "left" }}>
          {removal()}
        </Box>
        <Kbd keys="X" />
      </Button>
    </>
  );
}

function DesktopFolderMenuActions(props: SessionListOverlaysProps): React.JSX.Element {
  const {
    allowNewSession,
    onNewInFolder,
    setFolderMenu,
    folderMenuFolder,
    openFolderName,
    setMovePicker,
    setDefaultsFolder,
    setProjectPicker,
    setSelectFolderSessions,
    unboundProjects,
    setDeleteFolder,
  } = props;
  return (
    <Stack data-desktop-folder-actions spacing={0.5} sx={{ p: 2 }}>
      <Typography variant="overline" color="text.secondary" sx={{ px: 1 }}>
        Actions
      </Typography>
      {allowNewSession && onNewInFolder && (
        <Button
          data-folder-shortcut="a"
          autoFocus
          fullWidth
          startIcon={<Add />}
          onClick={(): void => {
            if (folderMenuFolder) onNewInFolder(folderMenuFolder.id);
            setFolderMenu(null);
          }}
          sx={{ justifyContent: "flex-start" }}
        >
          <Box component="span" sx={{ flex: 1, textAlign: "left" }}>
            New session here
          </Box>
          <Kbd keys="A" />
        </Button>
      )}
      <Button
        data-folder-shortcut="n"
        fullWidth
        startIcon={<CreateNewFolderOutlined />}
        onClick={(): void => {
          if (folderMenuFolder) openFolderName({ mode: "create", parent: folderMenuFolder.id });
        }}
        sx={{ justifyContent: "flex-start" }}
      >
        <Box component="span" sx={{ flex: 1, textAlign: "left" }}>
          New folder inside
        </Box>
        <Kbd keys="N" />
      </Button>
      <Button
        data-folder-shortcut="r"
        fullWidth
        startIcon={<DriveFileRenameOutline />}
        onClick={(): void => {
          if (folderMenuFolder) openFolderName({ mode: "rename", folder: folderMenuFolder });
        }}
        sx={{ justifyContent: "flex-start" }}
      >
        <Box component="span" sx={{ flex: 1, textAlign: "left" }}>
          Rename
        </Box>
        <Kbd keys="R" />
      </Button>
      <Button
        data-folder-shortcut="m"
        fullWidth
        startIcon={<DriveFileMoveOutlined />}
        onClick={(): void => {
          if (folderMenuFolder) setMovePicker({ kind: "folder", id: folderMenuFolder.id });
          setFolderMenu(null);
        }}
        sx={{ justifyContent: "flex-start" }}
      >
        <Box component="span" sx={{ flex: 1, textAlign: "left" }}>
          Move to…
        </Box>
        <Kbd keys="M" />
      </Button>
      <Button
        data-folder-shortcut="d"
        {...serviceMark("folder.defaults")}
        data-folder-shortcut-alt=","
        fullWidth
        startIcon={<SettingsIcon />}
        onClick={(): void => {
          if (folderMenuFolder) setDefaultsFolder(folderMenuFolder.id);
          setFolderMenu(null);
        }}
        sx={{ justifyContent: "flex-start" }}
      >
        <Box component="span" sx={{ flex: 1, textAlign: "left" }}>
          Directory defaults…
        </Box>
        <Kbd keys="D" />
      </Button>
      <Button
        data-folder-shortcut="b"
        fullWidth
        startIcon={<LabelOutlined />}
        onClick={(): void => {
          setProjectPicker(folderMenuFolder);
          setFolderMenu(null);
        }}
        sx={{ justifyContent: "flex-start" }}
      >
        <Box component="span" sx={{ flex: 1, textAlign: "left" }}>
          {folderMenuFolder?.project
            ? `Auto-file: ${folderMenuFolder.project}`
            : "Auto-file project sessions…"}
        </Box>
        <Kbd keys="B" />
      </Button>
      <Button
        data-folder-shortcut="s"
        {...serviceMark("page.trash")}
        fullWidth
        startIcon={<ChecklistOutlined />}
        onClick={(): void => {
          if (folderMenuFolder) setSelectFolderSessions(folderMenuFolder.id);
          setFolderMenu(null);
        }}
        sx={{ justifyContent: "flex-start" }}
      >
        <Box component="span" sx={{ flex: 1, textAlign: "left" }}>
          Select sessions…
        </Box>
        <Kbd keys="S" />
      </Button>
      <DesktopFolderTailActions
        unboundProjects={unboundProjects}
        folderMenuFolder={folderMenuFolder}
        setFolderMenu={setFolderMenu}
        setDeleteFolder={setDeleteFolder}
      />
    </Stack>
  );
}

export function DesktopFolderMenu(props: SessionListOverlaysProps): React.JSX.Element | null {
  const { desktop, folderMenu, setFolderMenu, folderMenuFolder, folderMenuCount } = props;
  if (!desktop || folderMenu === null) return null;
  return (
    <DesktopModalShell
      open
      onClose={(): void => setFolderMenu(null)}
      title="Folder"
      description={`${folderMenuFolder?.name ?? ""}${folderMenuFolder?.project && folderMenuFolder.project !== folderMenuFolder.name ? ` · project ${folderMenuFolder.project}` : ""} · ${String(folderMenuCount?.kind === "folder" ? folderMenuCount.sessionCount : 0)} items`}
      width={560}
      onShortcutKeyDown={handleDesktopFolderModalKeyDown}
      shortcutGroups={[
        {
          label: "Navigate",
          slots: [
            { shortcut: "J/K", label: "Move" },
            { shortcut: "Enter", label: "Select" },
          ],
        },
        { slots: [{ shortcut: "Esc", label: "Close" }] },
      ]}
    >
      <DesktopFolderMenuActions {...props} />
    </DesktopModalShell>
  );
}
