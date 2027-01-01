import { readNativeFunction } from "../../nativeBridge";
import { useDesktopFleet, useLiveTabWork } from "../../app/useAppChromeStore";
import { requestSessionRename } from "../../rename/renameTargets";
import { NativeReleaseUpdatePrompt } from "@cowboy/app-shell";
import { Box, Stack } from "@mui/material";
import { FullscreenExitOutlined } from "@mui/icons-material";
import { memo, Suspense, useContext, useCallback, useEffect, useMemo, type ComponentProps, type ReactNode } from "react";
import type {
  useAppDraftAndLayout,
  useAppDesktopTabsAndVisits,
  useAppDialogAndSplitterState,
  useAppSessionEffects,
} from "../../app/useAppWorkspaceState";
import type { StoreSessionList } from "../../appSessionChrome";
import { AppCockpitMainPaneBody } from "../../app/AppMainPaneBody";
import { AppCockpitSidebarChrome } from "../../app/AppSidebarAndDrawer";
import { AppCockpitTopBar } from "../../app/AppTopBar";
import { ChromeAction, uiSize } from "../../ui";
import { DesktopAttentionBanner, DesktopAttentionProvider } from "../attention";
import {
  DesktopPriorSendDecisionHost,
  DesktopShellResilienceHost,
} from "../DesktopShellResilienceHost";
import { DesktopTopBarAlerts } from "../DesktopTopBarSessionActions";
import { DesktopConnectionNotice } from "../DesktopConnectionNotice";
import { useDesktopStageController } from "./useDesktopStageController";
import { DesktopStageContext, useDesktopStage } from "./stageContext";
import { AgentsGroupContext } from "./agentsContext";
import { useAgentsGroupController } from "./useAgentsGroupController";
import { DesktopCockpitCommands } from "./DesktopCockpitCommands";
import { DesktopStageStatus } from "./DesktopStageStatus";
import {
  ShellActionContext,
  UpdateStatusContext,
  useShellActions,
  useStageResilience,
  useUpdatePauseKeys,
} from "./useStageResilience";

type ShellProps = {
  layout: ReturnType<typeof useAppDraftAndLayout>;
  ui: ReturnType<typeof useAppDialogAndSplitterState>;
  nav: ReturnType<typeof useAppDesktopTabsAndVisits>;
  sessionFx: ReturnType<typeof useAppSessionEffects>;
  listProps: ComponentProps<typeof StoreSessionList>;
  dialogs: ReactNode;
};

function AgentsHost({ parent, children }: { parent: string | undefined; children: ReactNode }) {
  const agents = useAgentsGroupController(parent ?? "");
  return (
    <AgentsGroupContext.Provider value={parent ? agents : null}>
      {children}
    </AgentsGroupContext.Provider>
  );
}

function CockpitTopBar({ layout, nav, ui }: ShellProps) {
  const openSettings = useCallback(() => ui.openSettings("settings"), [ui.openSettings]);
  const items = useLiveTabWork(nav.desktopTabItems, nav.parents, layout.pendingCreatedSession);
  return (
    <AppCockpitTopBar
      sessions={layout.sessions}
      workspaceItemExists={nav.workspaceItemExists}
      beforeDraftRename={(id) => layout.draftRoute.id === id ? layout.draftBeforeLeave.current() : Promise.resolve()}
      workspaceItemKey={nav.workspaceItemKey}
      desktopTabItems={items}
      desktopVisitKeys={nav.desktopVisitKeys}
      onOpenSettings={openSettings}
    />
  );
}

const WorkArea = memo(function WorkArea(props: ComponentProps<typeof AppCockpitMainPaneBody>) {
  const pauseKeys = useUpdatePauseKeys(useShellActions());
  return (
    <Stack
      {...pauseKeys}
      data-cockpit-work-area
      sx={{ position: "relative", flex: 1, minWidth: 0, minHeight: 0, overflow: "hidden" }}
    >
      <Suspense fallback={null}>
        <AppCockpitMainPaneBody {...props} />
      </Suspense>
      {/* Transient chrome never participates in the stage's flex geometry.
          Empty overlay rails must not steal pointer input from the editor. */}
      <Stack
        data-cockpit-overlays
        sx={{
          position: "absolute",
          top: uiSize(8),
          left: uiSize(8),
          right: uiSize(8),
          zIndex: 20,
          gap: uiSize(4),
          pointerEvents: "none",
          "& > *": { pointerEvents: "auto" },
        }}
      >
        <ResilienceRail />
        <DesktopAttentionBanner />
      </Stack>
    </Stack>
  );
});

function ResilienceRail() {
  const stage = useDesktopStage();
  return (
    <Box data-cockpit-resilience sx={{ display: "contents", "& > *": { pointerEvents: "auto" } }}>
      {stage.state.zenRestore && (
        <Stack direction="row" alignItems="center" sx={{ alignSelf: "flex-start" }}>
          <ChromeAction
            icon={<FullscreenExitOutlined />}
            label="Exit Zen"
            shortcut="␣UZ"
            onClick={stage.toggleZen}
          />
        </Stack>
      )}
      <DesktopConnectionNotice />
      <DesktopTopBarAlerts floating />
      <ResilienceStatus />
    </Box>
  );
}

function ResilienceStatus() {
  const shell = useShellActions();
  const update = useContext(UpdateStatusContext);
  return <DesktopShellResilienceHost {...shell} {...(update ? { update: { update } } : {})} />;
}

function CockpitNavigator({ listProps, ui }: ShellProps) {
  const sessions = useDesktopFleet(listProps.pendingCreatedSession);
  const navigator = useMemo(
    () => ({ ...listProps, sessions, desktop: true }),
    [listProps, sessions],
  );
  return <AppCockpitSidebarChrome navigator={navigator} openSettings={ui.openSettings} />;
}

// Account recovery reads live usage. Keep those updates inside the
// provider so unchanged recovery actions leave the workspace alone.
function ShellActions({ layout, ui, children }: ShellProps & { children: ReactNode }) {
  const { actions, update } = useStageResilience(layout.clientUpdateSettings, ui.openSettings);
  return (
    <ShellActionContext.Provider value={actions}>
      <UpdateStatusContext.Provider value={update}>{children}</UpdateStatusContext.Provider>
    </ShellActionContext.Provider>
  );
}

const CockpitContent = memo(function CockpitContent(props: ShellProps) {
  const { layout, ui, nav, dialogs } = props;
  const openSettings = useCallback(() => ui.openSettings("settings"), [ui.openSettings]);
  const rename = useMemo(() => {
    const active = nav.active;
    return active && !layout.draftRoute.id ? () => requestSessionRename(active) : undefined;
  }, [nav.active, layout.draftRoute.id]);
  return (
    <ShellActions {...props}>
      <DesktopCockpitCommands
        onNewSession={layout.openNewSession}
        onOpenSettings={openSettings}
        recent={nav.desktopRecent}
        onRenameSession={rename}
      >
        <DesktopPriorSendDecisionHost />
        <NativeReleaseUpdatePrompt
          appId="xyz.stormbird.matrix"
          manifestUrl="/native-release.json"
        />
        <CockpitTopBar {...props} />
        <Box sx={{ display: "flex", flex: 1, minHeight: 0, width: "100%", overflow: "hidden" }}>
          <Suspense fallback={null}>
            <CockpitNavigator {...props} />
          </Suspense>
          <WorkArea
            sessionsLoaded={layout.sessionsLoaded}
            draftRouteId={layout.draftRoute.id}
            draftBeforeLeave={layout.draftBeforeLeave}
            openNewSession={layout.openNewSession}
            openSettings={ui.openSettings}
          />
        </Box>
        <DesktopStageStatus />
        {dialogs}
      </DesktopCockpitCommands>
    </ShellActions>
  );
});

export function DesktopCockpitShell(props: ShellProps) {
  // The outer DesktopApp commits while this boot-critical lazy module is
  // still pending. Only this shell's successful, sustained mount can settle
  // the document's recovery ledger. Cleanup cancels the settlement on a crash.
  useEffect(
    () =>
      readNativeFunction<() => (() => void) | undefined>(
        "__matrixDesktopBootReady",
        "__cowboyDesktopBootReady",
      )?.(),
    [],
  );
  const { layout, nav, ui, sessionFx } = props;
  const sessions = useDesktopFleet(layout.pendingCreatedSession);
  const stage = useDesktopStageController({
    root: nav.active,
    parents: nav.parents,
    routeChildId: nav.routeChildId,
    rootKey: nav.workspaceItemKey,
    sessions,
    drafts: layout.draftLibrary.entries,
    pick: sessionFx.pick,
    selectWorkspaceItem: sessionFx.selectWorkspaceItem,
    draftBeforeLeave: layout.draftBeforeLeave,
    onReload: ui.setPendingReload,
  });
  return (
    <Box
      ref={stage.geometry.widthRef}
      data-cockpit-shell
      sx={{
        display: "flex",
        flexDirection: "column",
        flex: 1,
        minHeight: 0,
        minWidth: 0,
        overflow: "hidden",
      }}
    >
      <DesktopStageContext.Provider value={stage}>
        <DesktopAttentionProvider
          visiblePanes={stage.visibleAttentionPanes}
          navigation={stage.nav.navigation}
        >
          {/* Keep the Navigator and shell mounted when crossing between a
              standalone Draft and a session. Its folds and focus are local
              workbench state, not part of the session's Agent roster. */}
          <AgentsHost parent={stage.root?.id}>
            <CockpitContent {...props} />
          </AgentsHost>
        </DesktopAttentionProvider>
      </DesktopStageContext.Provider>
    </Box>
  );
}
