import { BootSkeleton } from "./BootSkeleton";
import { MobileBtwSheet } from "./btw/MobileBtwSheet";
import { Box, Stack } from "@mui/material";
import type React from "react";
import { whenReady } from "./whenReady";
import { flushSync } from "react-dom";
import { requestDraftRename, requestSessionRename } from "./rename/renameTargets";
import { AppDialogsHost } from "./app/AppDialogsHost";
import { AppMainPaneBody, AppMobileChromeBackdrop } from "./app/AppMainPaneBody";
import {
    AppDesktopSidebarChrome,
    AppMobileSessionsDrawer,
    AppSidebarHeader,
} from "./app/AppSidebarAndDrawer";
import { AppTopBar } from "./app/AppTopBar";
import {
    createAppSplitterHandlers,
    useAppDesktopTabsAndVisits,
    useAppDialogAndSplitterState,
    useAppDraftAndLayout,
    useAppSessionEffects,
} from "./app/useAppWorkspaceState";
import { StoreSessionList } from "./appSessionChrome";
import { desktopFocusRootSx } from "./desktop/desktopFocusPrimitives";
import { openAppSettings } from "./appSettings";
import { mobileComposerFocusMotion } from "./mobileComposerPrimitives";
import { isBundleRecoveryUrl } from "./moduleRecovery";
import {
    mobileDrawerRailHitSx,
    mobilePeekRestLayerSx,
    mobilePresentationMovingRootSx,
} from "./mobilePresentationMotion";
import { MobilePinnedDocSheetHost } from "./pinnedDocs/MobilePinnedDocSheetHost";
import { PriorSendDecisionSheet } from "./PriorSendDecisionSheet";
import { CURRENT_ROW_FILL } from "./SessionList";
import type { Mode as ThemeMode } from "./theme";
export { CreateDialog } from "./SessionList";

type Cockpit = typeof import("./desktop/tiling/DesktopCockpitShell").DesktopCockpitShell;
const DesktopCockpitShell = whenReady<React.ComponentProps<Cockpit>>(async () => {
    // WebKit can remember a rejected import across same-window navigation.
    // A recovery document must not select the cockpit module that just failed.
    const module: typeof import("./desktop/tiling/DesktopCockpitShell") = isBundleRecoveryUrl(globalThis.location.href)
        // @ts-expect-error Vite owns query-qualified module identities at build time.
        ? await import("./desktop/tiling/DesktopCockpitShell?bundle-recovery")
        : await import("./desktop/tiling/DesktopCockpitShell");
    return module.DesktopCockpitShell;
}, () => <BootSkeleton />);

export function App({
    themeMode,
    onSetThemeMode,
    surface,
    onMobileDrawerOpenChange,
}: {
    themeMode: ThemeMode;
    onSetThemeMode: (m: ThemeMode) => void;
    surface: "desktop" | "touch";
    onMobileDrawerOpenChange?: (open: boolean) => void;
}): React.JSX.Element {
    const layout = useAppDraftAndLayout({ surface, onMobileDrawerOpenChange });
    const ui = useAppDialogAndSplitterState({
        surface,
        mobile: layout.mobile,
        sessionsCollapsed: layout.sessionsCollapsed,
        desktopWorkspace: layout.desktopWorkspace,
        setDrawerOpen: layout.setDrawerOpen,
        drawerOpenRef: layout.drawerOpenRef,
        onMobileDrawerOpenChange,
        settleMobileDrawerRef: layout.settleMobileDrawerRef,
        settingsControllerRef: layout.settingsControllerRef,
    });
    const nav = useAppDesktopTabsAndVisits({
        surface,
        sessions: layout.sessions,
        trashedSessions: layout.trashedSessions,
        sessionsLoaded: layout.sessionsLoaded,
        activeId: layout.activeId,
        pendingCreatedSession: layout.pendingCreatedSession,
        sessionsCollapsed: layout.sessionsCollapsed,
        draftRoute: layout.draftRoute,
        draftLibrary: layout.draftLibrary,
    });
    const sessionFx = useAppSessionEffects({
        surface,
        themeMode,
        mobile: layout.mobile,
        sessions: layout.sessions,
        trashedSessions: layout.trashedSessions,
        sessionsLoaded: layout.sessionsLoaded,
        sessionsSource: layout.sessionsSource,
        active: nav.active,
        pendingCreatedSession: layout.pendingCreatedSession,
        setPendingCreatedSession: layout.setPendingCreatedSession,
        draftRoute: layout.draftRoute,
        draftBeforeLeave: layout.draftBeforeLeave,
        restoredFocusRef: layout.restoredFocusRef,
        goneCheckedRef: layout.goneCheckedRef,
        drawerOpenRef: layout.drawerOpenRef,
        onMobileDrawerOpenChange,
        settleMobileDrawerRef: layout.settleMobileDrawerRef,
        setDrawerOpen: layout.setDrawerOpen,
        setActiveId: layout.setActiveId,
        arriveAtSession: nav.arriveAtSession,
        setExploreComposeIntent: ui.setExploreComposeIntent,
    });
    const { startResize, startColResize } = createAppSplitterHandlers({
        desktopWorkspace: layout.desktopWorkspace,
        sessionsCollapsed: layout.sessionsCollapsed,
        widthRef: ui.widthRef,
        colWidthRef: ui.colWidthRef,
        promptRatioRef: ui.promptRatioRef,
        setResizing: ui.setResizing,
        setSidebarWidth: ui.setSidebarWidth,
        setSessionsCollapseIntent: ui.setSessionsCollapseIntent,
        setColResizing: ui.setColResizing,
        setColWidth: ui.setColWidth,
        setPromptRatio: ui.setPromptRatio,
        setWorkCollapseIntent: ui.setWorkCollapseIntent,
    });

    const { mobile, drawerOpen, sessionsLoaded } = layout;

    const list: React.ReactElement<React.ComponentProps<typeof StoreSessionList>> = (
        <StoreSessionList
            pendingCreatedSession={layout.pendingCreatedSession}
            drafts={layout.draftLibrary.entries}
            onDraftAction={(action) => flushSync(() => {
                if (action.action === "rename") {
                    requestDraftRename(action.draft, "sidebar", () =>
                        layout.draftRoute.id === action.draft.id ? layout.draftBeforeLeave.current() : Promise.resolve());
                } else layout.setDraftAction(action);
            })}
            activeId={nav.workspaceItemKey}
            onPick={sessionFx.pick}
            onNew={layout.openNewSession}
            onNewInFolder={(folder): void => {
                ui.newSessionFolderRef.current = folder;
                layout.openNewSession();
            }}
            allowNewSession
            desktopHeaderActions={surface === "desktop" && !layout.sessionsInDrawer && !layout.sessionsCollapsed
                ? ui.sessionsHeaderActions
                : null}
            onClose={layout.mobile
                ? (): void => layout.settleMobileDrawerRef.current?.(false)
                : undefined}
            onOpenSettings={mobile
                ? (): void => openAppSettings({ section: "agent" })
                : undefined}
            onOpenAbout={layout.mobile
                ? (): void => openAppSettings({ tab: "info" })
                : undefined}
            onRequestDelete={ui.requestDelete}
            onRequestInfo={(s): void => ui.setPendingInfo(s)}
            onRequestReload={(s): void => ui.setPendingReload(s)}
            onRequestRename={(s): void => {
                flushSync(() => requestSessionRename(s));
            }}
            loaded={sessionsLoaded}
            desktop={surface === "desktop"}
            mobileDrawer={layout.mobile}
            mobileDrawerOpen={layout.mobile && layout.drawerOpen}
            phone={layout.phone}
        />
    );

    const sidebarHeader = (
        <AppSidebarHeader
            surface={surface}
            sessionsCollapsed={layout.sessionsCollapsed}
            active={nav.active}
            desktopWorkspace={layout.desktopWorkspace}
            openSettings={ui.openSettings}
            setSessionsHeaderActions={ui.setSessionsHeaderActions}
        />
    );

    const dialogs = (
        <AppDialogsHost
            mobile={layout.mobile}
            navbarAtBottom={layout.navbarAtBottom}
            themeMode={themeMode}
            onSetThemeMode={onSetThemeMode}
            draftAction={layout.draftAction}
            setDraftAction={layout.setDraftAction}
            draftBeforeLeave={layout.draftBeforeLeave}
            draftRouteId={layout.draftRoute.id}
            dialogOpen={layout.dialogOpen}
            setDialogOpen={layout.setDialogOpen}
            newSessionFolderRef={ui.newSessionFolderRef}
            setPendingCreatedSession={layout.setPendingCreatedSession}
            setActiveId={layout.setActiveId}
            drawerOpenRef={layout.drawerOpenRef}
            onMobileDrawerOpenChange={onMobileDrawerOpenChange}
            settleMobileDrawerRef={layout.settleMobileDrawerRef}
            setDrawerOpen={layout.setDrawerOpen}
            pendingDelete={ui.pendingDelete}
            setPendingDelete={ui.setPendingDelete}
            pendingReload={ui.pendingReload}
            setPendingReload={ui.setPendingReload}
            pendingInfo={ui.pendingInfo}
            setPendingInfo={ui.setPendingInfo}
            settingsControllerRef={layout.settingsControllerRef}
            activeSession={nav.active}
            errorOpen={layout.errorOpen}
            lastError={layout.lastError}
            setShownErrorSeq={layout.setShownErrorSeq}
            providerAuthShortcut={layout.providerAuthShortcut}
            openSettings={ui.openSettings}
        />
    );

    return (
        <Box
            data-desktop-workspace-root={surface === "desktop" ? "true" : undefined}
            sx={{
                display: "flex",
                flexDirection: "column",
                height: "100%",
                minHeight: 0,
                width: "100%",
                overflow: "hidden",
                ...(mobile && {
                    "&:has([data-detent-sheet='true']) [data-detent-sheet-chrome='true']": {
                        opacity: 0,
                        pointerEvents: "none",
                    },
                }),
                ...(surface === "desktop" && {
                    borderTop: 1,
                    borderColor: "divider",
                    ...desktopFocusRootSx(CURRENT_ROW_FILL),
                }),
            }}
        >
            {surface === "desktop" ? (
                <DesktopCockpitShell
                    layout={layout}
                    ui={ui}
                    nav={nav}
                    sessionFx={sessionFx}
                    listProps={list.props}
                    dialogs={dialogs}
                />
            ) : (
            <>
            <PriorSendDecisionSheet />
            <Box
                ref={layout.mobileShellRef}
                data-mobile-drawer-presented={mobile && drawerOpen ? "true" : undefined}
                sx={{
                    display: "flex",
                    flex: 1,
                    minHeight: 0,
                    width: "100%",
                    position: "relative",
                    overflow: layout.mobile ? "hidden" : "clip",
                    ...mobilePeekRestLayerSx,
                    ...mobilePresentationMovingRootSx("data-mobile-drawer-moving"),
                    ...mobileDrawerRailHitSx,
                }}
            >
                <AppMobileSessionsDrawer
                    mobile={layout.mobile}
                    navbarAtBottom={layout.navbarAtBottom}
                    sessionsInDrawer={layout.sessionsInDrawer}
                    drawerOpen={layout.drawerOpen}
                    setDrawerOpen={layout.setDrawerOpen}
                    mobileDrawerRef={layout.mobileDrawerRef}
                    mobileDrawerMaskRef={layout.mobileDrawerMaskRef}
                    list={list}
                />
                <AppDesktopSidebarChrome
                    sessionsInDrawer={layout.sessionsInDrawer}
                    sessionsCollapsed={layout.sessionsCollapsed}
                    collapsedRail={nav.collapsedRail}
                    draftRouteId={layout.draftRoute.id}
                    active={nav.active}
                    pick={sessionFx.pick}
                    openNewSession={layout.openNewSession}
                    openSettings={ui.openSettings}
                    sidebarWidth={ui.sidebarWidth}
                    sessionsCollapseIntent={ui.sessionsCollapseIntent}
                    resizing={ui.resizing}
                    desktopWorkspace={layout.desktopWorkspace}
                    startResize={startResize}
                    sidebarHeader={sidebarHeader}
                    list={list}
                />
                <Stack
                    ref={layout.columnRef}
                    data-mobile-session-surface={mobile ? "true" : undefined}
                    sx={{
                        flex: 1,
                        height: mobile ? "100%" : undefined,
                        minWidth: 0,
                        position: "relative",
                        overflow: "hidden",
                        zIndex: mobile ? 1 : undefined,
                        bgcolor: mobile ? "transparent" : "background.default",
                        // The sliding children own hits. This wrapper stays
                        // full-width; leaving it clickable would swallow
                        // Sessions-row taps through the revealed rail.
                        pointerEvents: mobile ? "none" : undefined,
                        pb: "var(--kb-inset, 0px)",
                        "&:has([data-mobile-focus-composer='true'][data-mobile-keyboard-open='true']:focus-within) [data-mobile-session-nav='true'], &:has([data-answer-keyboard='true']) [data-mobile-session-nav='true']": {
                            minHeight: 0,
                            maxHeight: 0,
                            opacity: 0,
                            transform: "translateY(10px)",
                            pointerEvents: "none",
                            overflow: "hidden",
                            paddingTop: 0,
                            paddingBottom: 0,
                            transition: `max-height ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}, min-height ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}, opacity 90ms ease, transform ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}, padding ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}`,
                        },
                        "&:has([data-mobile-focus-composer='true'][data-mobile-keyboard-open='true']:focus-within) [data-mobile-composer-shell-material='true'], &:has([data-answer-keyboard='true']) [data-mobile-composer-shell-material='true']": {
                            opacity: "0 !important",
                        },
                    }}
                >
                    <Box
                        ref={layout.mobile ? layout.mobileLayerRef : undefined}
                        sx={
                            layout.mobile
                                ? {
                                    flex: 1,
                                    minHeight: 0,
                                    width: "100%",
                                    display: "flex",
                                    flexDirection: "column",
                                    position: "relative",
                                    isolation: "isolate",
                                    bgcolor: "transparent",
                                    pointerEvents: "none",
                                    backfaceVisibility: "hidden",
                                    transformOrigin: "left center",
                                }
                                : { display: "contents" }
                        }
                    >
                        <AppMobileChromeBackdrop
                            mobile={layout.mobile}
                            splitActive={ui.splitActive}
                            navbarAtBottom={layout.navbarAtBottom}
                            draftRouteId={layout.draftRoute.id}
                            drawerOpen={layout.drawerOpen}
                            floatingPanelHeight={layout.floatingPanelHeight}
                            transcriptScrollable={layout.transcriptScrollable}
                            theme={layout.theme}
                            mobileDrawerDimRef={layout.mobileDrawerDimRef}
                            mobileFrostFollowRef={layout.mobileFrostFollowRef}
                            mobileStatusChromeFollowRef={layout.mobileStatusChromeFollowRef}
                            closeSessionsPeek={layout.closeSessionsPeek}
                            settleMobileDrawerRef={layout.settleMobileDrawerRef}
                        />
                        <AppTopBar
                            surface={surface}
                            mobile={layout.mobile}
                            splitActive={ui.splitActive}
                            navbarAtBottom={layout.navbarAtBottom}
                            sessionsInDrawer={layout.sessionsInDrawer}
                            sessionsCollapsed={layout.sessionsCollapsed}
                            drawerOpen={layout.drawerOpen}
                            setDrawerOpen={layout.setDrawerOpen}
                            settleMobileDrawerRef={layout.settleMobileDrawerRef}
                            attachAppBar={layout.attachAppBar}
                            active={nav.active}
                            draftRoute={layout.draftRoute}
                            draftLibrary={layout.draftLibrary}
                            setDraftAction={layout.setDraftAction}
                            sessions={layout.sessions}
                            workspaceItemExists={nav.workspaceItemExists}
                            workspaceItemKey={nav.workspaceItemKey}
                            desktopTabItems={nav.desktopTabItems}
                            desktopVisitKeys={nav.desktopVisitKeys}
                            tabOpenedFrom={nav.tabOpenedFrom}
                            pick={sessionFx.pick}
                            exploreState={sessionFx.exploreState}
                            changeTranscriptProjection={sessionFx.changeTranscriptProjection}
                            openCodeTap={ui.openCodeTap}
                        />
                        <AppMainPaneBody
                            mobile={layout.mobile}
                            splitActive={ui.splitActive}
                            navbarAtBottom={layout.navbarAtBottom}
                            sessionsLoaded={layout.sessionsLoaded}
                            sessionsCollapsed={layout.sessionsCollapsed}
                            active={nav.active}
                            draftRouteId={layout.draftRoute.id}
                            draftBeforeLeave={layout.draftBeforeLeave}
                            setDraftAction={layout.setDraftAction}
                            settleMobileDrawerRef={layout.settleMobileDrawerRef}
                            mobilePageRef={layout.mobilePageRef}
                            attachComposer={layout.attachComposer}
                            transcriptScrollable={layout.transcriptScrollable}
                            setTranscriptScrollable={layout.setTranscriptScrollable}
                            exploreState={sessionFx.exploreState}
                            changeTranscriptProjection={sessionFx.changeTranscriptProjection}
                            exploreComposeIntent={ui.exploreComposeIntent}
                            setExploreComposeIntent={ui.setExploreComposeIntent}
                            colWidth={ui.colWidth}
                            colResizing={ui.colResizing}
                            startColResize={startColResize}
                            workCollapseIntent={ui.workCollapseIntent}
                            promptRatio={ui.promptRatio}
                            openNewSession={layout.openNewSession}
                            openSettings={ui.openSettings}
                        />
                    </Box>
                </Stack>
            </Box>
            {nav.active && <MobileBtwSheet key={nav.active.id} id={nav.active.id} />}
            <MobilePinnedDocSheetHost />
            {dialogs}
            </>
            )}
        </Box>
    );
}
