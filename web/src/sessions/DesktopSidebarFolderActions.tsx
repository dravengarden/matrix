import {
  Add,
  DeleteOutlineOutlined,
  DriveFileMoveOutlined,
  EditNoteOutlined,
  MoreVert,
  TuneOutlined,
} from "@mui/icons-material";
import { Box } from "@mui/material";
import { type ReactNode, useContext, useMemo } from "react";
import { SidebarActionsSuppressed } from "./DesktopSidebarRowChrome";
import { SidebarPeek } from "./SidebarPeekHost";
import type { FolderRow } from "../sessionTree";
import type { ContextDockAction } from "../ui/primitives/ContextDock";
import { UI_FONT_FAMILY, uiSize } from "../ui/tokens/designTokens";
import { FolderActivityBadges } from "./SessionListBadges";
import type { SessionRowCommand } from "./useSessionListCommands";
import { heldReason, newServiceOnly } from "../service/serviceFunctions";

export function DesktopSidebarFolderActions({
  row,
  canCreate,
  movePicking,
  onNew,
  onMenu,
  runCommand,
  tooltipContent,
  hasInformationGain,
}: {
  row: FolderRow;
  canCreate: boolean;
  movePicking: boolean;
  onNew: () => void;
  onMenu: (anchor: HTMLElement) => void;
  runCommand?: ((command: SessionRowCommand, el: HTMLElement) => void) | undefined;
  tooltipContent?: (() => ReactNode) | undefined;
  hasInformationGain?: ((anchor: HTMLElement) => boolean) | undefined;
}) {
  const suppressed = useContext(SidebarActionsSuppressed);
  const actions = useMemo<ContextDockAction[]>(() => {
    const run = (command: SessionRowCommand) => (anchor: HTMLElement) => {
      anchor.focus({ preventScroll: true });
      runCommand?.(command, anchor);
    };
    return [
      ...(canCreate
        ? [
            {
              key: "A",
              label: `New session in ${row.folder.name}`,
              caption: "New session",
              icon: <Add />,
              onInvoke: (anchor: HTMLElement) => {
                anchor.focus({ preventScroll: true });
                onNew();
              },
            },
          ]
        : []),
      ...(runCommand
        ? [
            {
              key: "R",
              label: `Rename ${row.folder.name}`,
              caption: "Rename",
              icon: <EditNoteOutlined />,
              onInvoke: run("rename"),
            },
            {
              key: "M",
              label: `Move ${row.folder.name}`,
              caption: "Move",
              icon: <DriveFileMoveOutlined />,
              onInvoke: run("move"),
            },
            {
              key: ",",
              label: `Folder defaults ${row.folder.name}`,
              caption: "Defaults",
              icon: <TuneOutlined />,
              // Read when shown: what the service offers is known only once connected.
              get held() {
                return heldReason("folder.defaults");
              },
              onInvoke: run("preferences"),
            },
            {
              key: "X",
              label: newServiceOnly()
                ? `Delete ${row.folder.name}`
                : `Move ${row.folder.name} to Trash`,
              caption: newServiceOnly() ? "Delete" : "Trash",
              icon: <DeleteOutlineOutlined />,
              onInvoke: run("trash"),
            },
          ]
        : []),
      {
        key: "S",
        label: `Folder actions ${row.folder.name}`,
        caption: "More actions",
        icon: <MoreVert />,
        dropdown: true,
        onInvoke: (anchor) => {
          anchor.focus({ preventScroll: true });
          onMenu(anchor);
        },
      },
    ];
  }, [canCreate, onMenu, onNew, row.folder.name, runCommand]);
  return (
    <>
      <Box
        data-desktop-folder-trailing
        sx={{
          display: "flex",
          alignItems: "center",
          justifyContent: "flex-end",
          maxWidth: "45%",
          minWidth: 0,
          flexShrink: 0,
          "&:empty": { display: "none" },
          "@container sidebar-folder (max-width: calc(11em + 6px))": {
            "& [data-desktop-folder-activity]": { display: "none" },
          },
          "& [role='note']": { fontFamily: UI_FONT_FAMILY.mono },
          // The activity/count lane stays in place during Peek.
          minHeight: uiSize(22),
        }}
      >
        <FolderActivityBadges
          activity={row.activity}
          total={row.sessionCount}
          desktop
          inert={movePicking}
        />
      </Box>
      <SidebarPeek
        label={`${row.folder.name} details and actions`}
        enabled={!movePicking && !suppressed}
        actions={actions}
        details={tooltipContent ?? (() => null)}
        hasInformationGain={hasInformationGain}
      />
    </>
  );
}
