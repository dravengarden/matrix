import { BoltOutlined, DeleteOutline, FolderOutlined } from "@mui/icons-material";
import { Box } from "@mui/material";
import { type ReactNode, useState } from "react";
import { HintTooltip } from "../../HintTooltip";
import { ChoiceMenu } from "../../ui/workbench/ChoiceMenu";
import { DESKTOP_WORKSPACE_KEYS, desktopLeaderLabel } from "../commands/workspaceShortcuts";
import { heldView } from "../../service/serviceFunctions";
import { SIDEBAR_VIEWS, type SidebarView } from "./sidebarViews";

/** The compact view selector opens from the Sessions leader or the pointer.
 * Keep the selected view's name in the menu and its hover hint. */
export function DesktopNavigatorTitle({
  view,
  onViewChange,
  fold,
}: {
  view: SidebarView;
  onViewChange: (view: SidebarView) => void;
  fold?: { label: string; icon: ReactNode; run: () => void } | undefined;
}): React.JSX.Element {
  const [open, setOpen] = useState(false);
  const title = SIDEBAR_VIEWS.find((option) => option.id === view)!.title;
  const chord = desktopLeaderLabel(DESKTOP_WORKSPACE_KEYS.sessionsViewMenu);
  return (
    <HintTooltip title={title} shortcut={chord} tooltipGroup="toolbar" suppressed={open}>
      <Box
        component="span"
        data-desktop-claims="Enter"
        sx={{ display: "inline-flex", minWidth: 0 }}
      >
        <ChoiceMenu
          label="Navigator"
          align="start"
          options={SIDEBAR_VIEWS.map((option) => ({
            ...option,
            held: heldView(option.id),
            icon:
              option.id === "workspace" ? (
                <FolderOutlined />
              ) : option.id === "automations" ? (
                <BoltOutlined />
              ) : (
                <DeleteOutline />
              ),
          }))}
          value={view}
          onChange={onViewChange}
          actions={
            fold ? [{ id: "fold", title: fold.label, icon: fold.icon, key: "Z", chord: "␣SZ" }] : []
          }
          onAction={() => fold?.run()}
          chord={chord}
          open={open}
          onOpenChange={setOpen}
        />
      </Box>
    </HintTooltip>
  );
}
