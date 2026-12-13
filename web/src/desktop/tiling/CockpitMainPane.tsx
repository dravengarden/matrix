import { memo, useEffect, useRef } from "react";
import { pinnedDocId } from "../../pinnedDocs/model";
import { standalonePinnedDocMode } from "../../pinnedDocs/navigation";
import { StagePinnedDoc } from "./StagePinnedDoc";
import { EvalsWorkspaceTab } from "../../evals/EvalsLazy";
import { isEvalsTabKey } from "../../evals/route";
import { browserIdOf } from "../../standaloneBrowser/route";
import { StandaloneBrowserTile } from "../../standaloneBrowser/StandaloneBrowserTile";
import { Box, Stack } from "@mui/material";
import { DraftEditor } from "../../documents/DraftEditor";
import { DesktopCockpitWorkspace } from "../DesktopWorkspace";
import { DesktopEmptyWorkspaceStage } from "../DesktopShellResilienceHost";
import { useStageFleetSnapshot } from "./stageFleet";
import { useDesktopStage } from "./stageContext";
import { useDesktopCommandActions } from "../commands/commandRegistryStore";
import { EmptyWorkspaceState } from "../../app/AppWorkspacePrimitives";
import { LoadingState } from "../../SessionList";
import type { AppMainPaneBodyProps } from "../../app/AppMainPaneBody";

export const AppCockpitMainPaneBody = memo(function AppCockpitMainPaneBody({
  sessionsLoaded,
  draftRouteId,
  draftBeforeLeave,
  openNewSession,
  openSettings,
}: Pick<
  AppMainPaneBodyProps,
  | "sessionsLoaded"
  | "draftRouteId"
  | "draftBeforeLeave"
  | "openNewSession"
  | "openSettings"
>) {
  const stage = useDesktopStage();
  const fleet = useStageFleetSnapshot(stage.fleet, !stage.root && !stage.rootKey);
  const commands = useDesktopCommandActions();
  if (isEvalsTabKey(stage.rootKey)) return <EvalsWorkspaceTab />;
  const browserId = browserIdOf(stage.rootKey);
  if (browserId) return <StandaloneBrowserTile key={browserId} id={browserId} />;
  const docId = pinnedDocId(stage.rootKey);
  if (docId) return <StandalonePinnedDoc key={docId} id={docId} />;
  if (draftRouteId) {
    return (
      <Box
        data-cockpit-standalone
        data-workspace-document={draftRouteId}
        sx={{
          flex: 1,
          display: "flex",
          flexDirection: "column",
          minWidth: 0,
          minHeight: 0,
          overflow: "hidden",
        }}
      >
        <DraftEditor
          key={draftRouteId}
          id={draftRouteId}
          beforeLeave={draftBeforeLeave}
        />
      </Box>
    );
  }
  if (stage.root) return <DesktopCockpitWorkspace />;
  if (sessionsLoaded && fleet.size === 0)
    return (
      <DesktopEmptyWorkspaceStage
        newSession={openNewSession}
        settings={() => openSettings("settings")}
        commands={() => commands.execute("commandPalette.open", { anyScope: true })}
      />
    );
  return (
    <Stack alignItems="center" justifyContent="center" sx={{ flex: 1, minHeight: 0 }}>
      {sessionsLoaded ? <EmptyWorkspaceState onNewSession={openNewSession} /> : <LoadingState />}
    </Stack>
  );
});

function StandalonePinnedDoc({ id }: { id: string }) {
  const mode = standalonePinnedDocMode(id);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let frame = 0;
    let attempts = 60;
    const active = document.activeElement;
    const focus = () => {
      if (document.activeElement !== active && document.activeElement !== document.body) return;
      const reader = ref.current?.querySelector<HTMLElement>("[data-desktop-focus-default]");
      if (reader) reader.focus({ preventScroll: true });
      else if (--attempts > 0) frame = requestAnimationFrame(focus);
    };
    frame = requestAnimationFrame(focus);
    return () => cancelAnimationFrame(frame);
  }, [id]);
  return (
    <Box
      ref={ref}
      data-cockpit-standalone
      data-desktop-pane="conversation"
      tabIndex={-1}
      sx={{
        flex: 1,
        display: "flex",
        flexDirection: "column",
        minWidth: 0,
        minHeight: 0,
        overflow: "hidden",
      }}
    >
      <StagePinnedDoc
        id={id}
        focused
        {...(mode ? { mode } : {})}
        close={() => {
          globalThis.location.hash = "";
        }}
      />
    </Box>
  );
}
