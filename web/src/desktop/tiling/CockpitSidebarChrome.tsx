import { Box, Stack } from "@mui/material";
import type { AppSidebarHeaderProps } from "../../app/AppSidebarAndDrawer";
import { DesktopNavigator, type DesktopNavigatorProps } from "../sidebar/DesktopNavigator";
import { DesktopSessionsRailView } from "../DesktopSessionsRail";
import { sidebarCurrentKey } from "../../sessions/sidebarCurrentKey";
import { useDesktopStage } from "./stageContext";
import { useCockpitNavigator } from "./useCockpitNavigator";
import { DesktopStageSplitter } from "./DesktopStageSplitter";
import { useDesktopAttention } from "../attention/attentionContext";
import { tokenVar } from "../../ui/themes/variables";
import { SessionRailStatus } from "../../SessionRowTitle";

/** v4's desktop Navigator slot. Its view state is controlled by the same
 * stage command owner as the title menu; no Mobile drawer is mounted here. */
export function AppCockpitSidebarChrome({
  navigator,
}: {
  navigator: DesktopNavigatorProps;
  openSettings: AppSidebarHeaderProps["openSettings"];
}): React.JSX.Element {
  const stage = useDesktopStage();
  const { groups } = useCockpitNavigator();
  const attention = useDesktopAttention();
  const pick = (id: string) => {
    attention?.cancelAutoReturn();
    stage.nav.pick(id);
  };
  const shown = stage.geometry.sidebarW > 0;
  return (
    <>
      {stage.geometry.railW > 0 && (
        <Box
          sx={{
            width: stage.geometry.railW,
            minWidth: 0,
            flexShrink: 0,
            "& > nav": { width: "100%" },
            // The window-wide top bar now owns the rail toggle and settings.
            "& [data-desktop-sessions-rail-head]": { display: "none" },
          }}
        >
          <DesktopSessionsRailView
            groups={groups}
            activeId={stage.rootKey}
            allowNewSession
            onPick={pick}
            onNew={navigator.onNew}
            onExpand={() => stage.revealSidebar("workspace")}
            onViewChange={stage.revealSidebar}
            expandButton={null}
            renderStatus={(session) => <SessionRailStatus session={session} />}
          />
        </Box>
      )}
      <Stack
        data-cockpit-navigator
        data-desktop-pane="sessions"
        data-desktop-region="sessions.list"
        data-desktop-reorderable="true"
        data-desktop-focus-default
        data-desktop-pane-collapsed={shown ? undefined : "true"}
        tabIndex={-1}
        hidden={!shown}
        sx={{
          isolation: "isolate",
          width: stage.geometry.sidebarW,
          display: shown ? "flex" : "none",
          flexShrink: 0,
          height: "100%",
          minWidth: 0,
          overflow: "hidden",
          bgcolor: tokenVar("surface.subtle"),
        }}
      >
        <DesktopNavigator
          {...navigator}
          desktop
          view={stage.navigatorView}
          onViewChange={stage.setNavigatorView}
          activeId={sidebarCurrentKey(
            stage.rootKey,
            stage.focusedTab?.surface.sessionId,
            stage.sessions,
            stage.parents,
          )}
          onPick={pick}
          onCreate={navigator.onNew}
          hideTitle={false}
          desktopHeaderActions={null}
        />
      </Stack>
      {shown && <DesktopStageSplitter id="sidebar" />}
    </>
  );
}
