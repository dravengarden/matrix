import { uiSize } from "../ui/tokens/designTokens";
import { AgentsNavigation } from "../agents/AgentsNavigation";
import { DetentSheet, MobileSheetDismiss } from "@cowboy/app-shell";
import { KeyboardDoubleArrowLeft, ViewListOutlined } from "@mui/icons-material";
import { Box, Stack, Toolbar, Typography, useTheme } from "@mui/material";
import type React from "react";
import { lazy, Suspense } from "react";
import type { SettingsProductFocus } from "../appSettings";
import { DESKTOP_SHORTCUTS } from "../desktop/commands/workspaceShortcuts";
import { DESKTOP_TOP_STRIP_HEIGHT } from "../desktop/DesktopEmbeddedControl";
import type { useOptionalDesktopWorkspace } from "../desktop/DesktopWorkspaceController";
import type { sessionsRailGroups } from "../desktop/sessionsRailGroups";
import { SIDEBAR_MAX, SIDEBAR_MIN } from "../desktopSplitters";
import { HintTooltip } from "../HintTooltip";
import { mobileSpatialDrawerShadow } from "../mobileDrawerDepth";
import { MOBILE_SESSION_DRAWER_WIDTH } from "../mobileDrawerMotion";
import type { SessionMeta } from "../protocol";
import { DesktopSidebarAction } from "../SessionList";
import { SessionRailStatus } from "../SessionRowTitle";
import type { ProviderSettingsTarget, SettingsTab } from "../SettingsShell";
import { readerTopEdge } from "../readerTopEdge";
import { desktopSize, glyphSize } from "../surface/desktopSize";
import {
  DesktopExtensionsActivity,
  DesktopRailGlobalActions,
  DesktopSessionsRail,
  DesktopSettingsAction,
  DesktopSplitterHint,
  SESSIONS_ACTIVITY_SLOT_FIT_SX,
} from "./AppWorkspacePrimitives";

export interface AppSidebarHeaderProps {
  surface: "desktop" | "touch";
  sessionsCollapsed: boolean;
  active: SessionMeta | null;
  desktopWorkspace: ReturnType<typeof useOptionalDesktopWorkspace>;
  openSettings: (
    tab: SettingsTab,
    section?: SettingsProductFocus,
    providerTarget?: ProviderSettingsTarget,
  ) => void;
  setSessionsHeaderActions: React.Dispatch<React.SetStateAction<HTMLElement | null>>;
}

export function AppSidebarHeader(props: AppSidebarHeaderProps): React.JSX.Element {
  const {
    surface,
    sessionsCollapsed,
    active,
    desktopWorkspace,
    openSettings,
    setSessionsHeaderActions,
  } = props;
  return (
    <Box data-desktop-pane-header sx={{ flexShrink: 0 }}>
      <Toolbar
        data-desktop-sessions-activity-bar
        variant="dense"
        sx={{
          ...SESSIONS_ACTIVITY_SLOT_FIT_SX,
          borderBottom: 1,
          borderColor: "divider",
          gap: desktopSize(6),
          px: desktopSize(10),
          // Match DesktopTabStrip's Row-1 height so the sidebar hairline
          // runs cleanly into the tab strip's bottom border.
          height: DESKTOP_TOP_STRIP_HEIGHT,
          minHeight: DESKTOP_TOP_STRIP_HEIGHT,
          boxSizing: "border-box",
          "@media (min-width: 600px)": { minHeight: DESKTOP_TOP_STRIP_HEIGHT, px: desktopSize(10) },
          // Installed desktop PWA (manifest `display_override:
          // window-controls-overlay`): the browser's title bar is gone and
          // content reaches the window's top edge. macOS overlays its window
          // controls (the traffic lights) top-left — i.e. over this sidebar
          // brand — so inset past them and make the bar a drag handle (no
          // other drag surface exists once the title bar is removed).
          // `env(titlebar-area-x)` is 0 unless WCO is active, so the media
          // query keeps this scoped to the installed PWA.
          "@media (display-mode: window-controls-overlay)": {
            pl: "calc(env(titlebar-area-x, 0px) + 12px)",
            WebkitAppRegion: "drag",
          },
        }}
      >
        {surface === "desktop" ? (
          <Suspense fallback={null}>
            <Box
              data-desktop-sessions-activities
              role="toolbar"
              aria-label="Sessions views"
              sx={{
                display: "flex",
                alignItems: "center",
                gap: desktopSize(6),
                WebkitAppRegion: "no-drag",
              }}
            >
              <DesktopSidebarAction
                data-desktop-sessions-view="sessions"
                label="Sessions"
                shortcut={DESKTOP_SHORTCUTS.focusSessions}
                active
                onClick={(): void => desktopWorkspace?.focusPane("sessions")}
              >
                <ViewListOutlined />
              </DesktopSidebarAction>
              {!sessionsCollapsed && (
                <DesktopExtensionsActivity sessionId={active?.id} machineId={active?.machine_id} />
              )}
            </Box>
            <Box sx={{ flex: 1 }} />
            {!sessionsCollapsed && (
              <DesktopSettingsAction onOpenSettings={(): void => openSettings("settings")} />
            )}
            <DesktopSidebarAction
              data-desktop-pane-collapse="sessions"
              label="Collapse Sessions"
              shortcut={DESKTOP_SHORTCUTS.toggleSessions}
              onClick={(): void => desktopWorkspace?.togglePane("sessions")}
            >
              <KeyboardDoubleArrowLeft />
            </DesktopSidebarAction>
          </Suspense>
        ) : (
          <Typography
            variant="overline"
            sx={{
              color: "text.secondary",
              fontWeight: 700,
              letterSpacing: "0.09em",
              lineHeight: 1,
            }}
          >
            Sessions
          </Typography>
        )}
        {surface === "touch" && <AgentsNavigation />}
      </Toolbar>
      {surface === "desktop" && (
        <Box
          data-desktop-sessions-view-title
          sx={{
            minHeight: desktopSize(34),
            px: desktopSize(10),
            display: "flex",
            alignItems: "center",
            gap: desktopSize(6),
          }}
        >
          <Box
            component="span"
            data-desktop-pane-dot
            aria-hidden
            sx={{
              width: uiSize(6),
              height: uiSize(6),
              borderRadius: "50%",
              bgcolor: "primary.main",
              opacity: 0,
              transition: "opacity 140ms ease",
              flexShrink: 0,
            }}
          />
          <Typography
            variant="overline"
            color="inherit"
            noWrap
            sx={{
              flex: "1 1 auto",
              minWidth: 0,
              fontSize: glyphSize(11),
              fontWeight: 700,
              letterSpacing: "0.09em",
              lineHeight: 1,
            }}
          >
            Sessions
          </Typography>
          <Box
            data-desktop-sessions-header-actions
            role="toolbar"
            aria-label="Sessions actions"
            ref={setSessionsHeaderActions}
            sx={{ display: "flex", alignItems: "center", gap: desktopSize(6), flexShrink: 0 }}
          />
        </Box>
      )}
    </Box>
  );
}

export interface AppNavigationChromeProps {
  surface: "desktop" | "touch";
  mobile: boolean;
  sessionsInDrawer: boolean;
  sessionsCollapsed: boolean;
  drawerOpen: boolean;
  setDrawerOpen: React.Dispatch<React.SetStateAction<boolean>>;
  navbarAtBottom: boolean;
  mobileDrawerRef: React.RefObject<HTMLDivElement | null>;
  mobileDrawerMaskRef: React.RefObject<HTMLDivElement | null>;
  collapsedRail: { groups: ReturnType<typeof sessionsRailGroups> };
  draftRouteId: string | null;
  active: SessionMeta | null;
  pick: (id: string) => void;
  openNewSession: () => void;
  openSettings: (
    tab: SettingsTab,
    section?: SettingsProductFocus,
    providerTarget?: ProviderSettingsTarget,
  ) => void;
  sidebarWidth: number;
  sessionsCollapseIntent: boolean;
  resizing: boolean;
  desktopWorkspace: ReturnType<typeof useOptionalDesktopWorkspace>;
  startResize: (e: React.PointerEvent<HTMLDivElement>) => void;
  sidebarHeader: React.ReactNode;
  list: React.ReactNode;
}

export function AppMobileSessionsDrawer(
  props: Pick<
    AppNavigationChromeProps,
    | "mobile"
    | "navbarAtBottom"
    | "sessionsInDrawer"
    | "drawerOpen"
    | "setDrawerOpen"
    | "mobileDrawerRef"
    | "mobileDrawerMaskRef"
    | "list"
  >,
): React.JSX.Element {
  const theme = useTheme();
  const {
    mobile,
    navbarAtBottom,
    sessionsInDrawer,
    drawerOpen,
    setDrawerOpen,
    mobileDrawerRef,
    mobileDrawerMaskRef,
    list,
  } = props;
  return (
    <>
      {mobile && (
        <Box
          ref={mobileDrawerRef}
          aria-hidden={!drawerOpen}
          sx={{
            position: "absolute",
            zIndex: 0,
            inset: 0,
            overflow: "hidden",
            bgcolor: "background.default",
            backfaceVisibility: "hidden",
            isolation: "isolate",
            transform: "translate3d(0, 0, 0)",
            // The closed list stays mounted behind the page. A ring repaints
            // its layer every frame, and iOS WebKit then rebuilds the touch
            // region of every row in it (docs/mobile-spatial-presentation.md §5).
            "&[aria-hidden='true'] .MuiCircularProgress-root": {
              animationPlayState: "paused",
            },
          }}
        >
          <Stack
            role="navigation"
            aria-label="Sessions"
            sx={{
              width: MOBILE_SESSION_DRAWER_WIDTH,
              height: "100%",
              minWidth: 0,
              overflow: "hidden",
              bgcolor: "background.default",
              pointerEvents: "auto",
              position: "relative",
              ...readerTopEdge(theme, "var(--matrix-system-top-clearance, var(--cowboy-system-top-clearance, 0px))"),
              pl: "env(safe-area-inset-left, 0px)",
              "@media (min-width: 768px)": {
                width: "var(--mobile-drawer-width, min(52%, 440px))",
              },
            }}
          >
            <Box sx={{ flex: 1, minHeight: 0 }}>{list}</Box>
          </Stack>
        </Box>
      )}
      {mobile && (
        <Box
          ref={mobileDrawerMaskRef}
          aria-hidden="true"
          sx={{
            position: "absolute",
            zIndex: 0,
            top: 0,
            bottom: 0,
            left: 0,
            width: 28,
            bgcolor: "background.default",
            // The mask used to carry a projected shadow. Obsidian
            // keeps a hard paper|page join, so the strip is only
            // paint insurance in the peek color.
            boxShadow: drawerOpen ? mobileSpatialDrawerShadow("left") : "none",
            pointerEvents: "none",
            backfaceVisibility: "hidden",
            overflow: "visible",
          }}
        />
      )}
      {sessionsInDrawer && !mobile && (
        <DetentSheet
          open={drawerOpen}
          onClose={(): void => setDrawerOpen(false)}
          anchor={navbarAtBottom ? "bottom" : "top"}
          ariaLabel="Sessions"
          // Mobile uses a full-screen frosted workspace so long session
          // lists never compete with the transcript behind the sheet.
          // Compact Desktop retains its top-anchored content sizing.
          frosted
          cover={navbarAtBottom}
          surfaceColor={theme.palette.background.default}
          footer={
            navbarAtBottom ? (
              <MobileSheetDismiss onClose={(): void => setDrawerOpen(false)} />
            ) : undefined
          }
          footerOverlay={navbarAtBottom}
        >
          {/* DetentSheet's body has no side padding, so the list spans
                        the full width on its own — render it directly. (A former
                        `mx: -2` here "cancelled" a px:2 the sheet no longer has,
                        so it just bled the rows 16px PAST the viewport, clipping
                        the grip/kebab circles at the screen edge. The row's own
                        px gutter below insets the controls instead.) */}
          {list}
        </DetentSheet>
      )}
    </>
  );
}

export function AppDesktopSidebarChrome(
  props: Omit<
    AppNavigationChromeProps,
    | "surface"
    | "mobile"
    | "navbarAtBottom"
    | "drawerOpen"
    | "setDrawerOpen"
    | "mobileDrawerRef"
    | "mobileDrawerMaskRef"
  >,
): React.JSX.Element | null {
  const {
    sessionsInDrawer,
    sessionsCollapsed,
    collapsedRail,
    draftRouteId,
    active,
    pick,
    openNewSession,
    openSettings,
    sidebarWidth,
    sessionsCollapseIntent,
    resizing,
    desktopWorkspace,
    startResize,
    sidebarHeader,
    list,
  } = props;
  if (sessionsInDrawer) return null;
  return (
    <>
      {sessionsCollapsed && (
        <Suspense fallback={null}>
          <DesktopSessionsRail
            groups={collapsedRail.groups}
            activeId={draftRouteId ? `draft:${draftRouteId}` : (active?.id ?? null)}
            allowNewSession
            onPick={pick}
            onNew={openNewSession}
            footer={
              <DesktopRailGlobalActions
                sessionId={active?.id}
                machineId={active?.machine_id}
                onOpenSettings={(): void => openSettings("settings")}
              />
            }
            renderStatus={(session: SessionMeta): React.ReactNode => <SessionRailStatus session={session} />}
          />
        </Suspense>
      )}
      <Stack
        data-desktop-pane="sessions"
        data-desktop-pane-collapsed={sessionsCollapsed ? "true" : undefined}
        data-desktop-region="sessions.list"
        data-desktop-reorderable="true"
        data-desktop-focus-default
        tabIndex={-1}
        sx={{
          width: sidebarWidth,
          flexShrink: 0,
          height: "100%",
          // Collapsed Sessions stays mounted: its list still owns
          // the ␣␣ session labels and folder state.
          display: sessionsCollapsed ? "none" : "flex",
          opacity: sessionsCollapseIntent ? 0.38 : 1,
          transition: "opacity 120ms ease",
        }}
      >
        {sidebarHeader}
        <Box sx={{ flex: 1, minHeight: 0 }}>{list}</Box>
      </Stack>
      {!sessionsCollapsed && (
        <HintTooltip
          title="Resize layout"
          shortcut={DESKTOP_SHORTCUTS.resize}
          followCursor
          // A pointer hint: selecting the splitter by keyboard shows
          // its own Resize hint instead.
          disableFocusListener
          placement="right"
          suppressed={resizing || desktopWorkspace?.selectedSplitter === "sessions-prompt"}
        >
          <Box
            role="separator"
            aria-orientation="vertical"
            aria-label="Resize sidebar"
            aria-valuemin={SIDEBAR_MIN}
            aria-valuemax={SIDEBAR_MAX}
            aria-valuenow={Math.round(sidebarWidth)}
            data-desktop-splitter="sessions-prompt"
            data-desktop-splitter-selected={
              desktopWorkspace?.selectedSplitter === "sessions-prompt" ? "true" : undefined
            }
            tabIndex={-1}
            onPointerDown={startResize}
            sx={{
              // Single 1px flex hairline — identical to
              // prompt-conversation and review-navigator so no
              // borderRight + ::after double-seam can ever form.
              flex: "0 0 auto",
              alignSelf: "stretch",
              width: "1px",
              bgcolor:
                resizing || desktopWorkspace?.selectedSplitter === "sessions-prompt"
                  ? "primary.main"
                  : "divider",
              transition: "background-color 120ms",
              position: "relative",
              cursor: "col-resize",
              touchAction: "none",
              zIndex: 3,
              "&::after": {
                content: '""',
                position: "absolute",
                top: 0,
                bottom: 0,
                left: "-11px",
                right: "-11px",
              },
              "&:hover": { bgcolor: "primary.main" },
              "&:focus": { outline: "none" },
            }}
          >
            {desktopWorkspace?.selectedSplitter === "sessions-prompt" && (
              <Suspense fallback={null}>
                <DesktopSplitterHint />
              </Suspense>
            )}
          </Box>
        </HintTooltip>
      )}
    </>
  );
}

/** Only evaluated when DesktopCockpitShell mounts. Mobile's sidebar module
 * does not load the tiling, Navigator or Agents controller graph. */
export const AppCockpitSidebarChrome = lazy(async () => {
  const module = await import("../desktop/tiling/CockpitSidebarChrome");
  return { default: module.AppCockpitSidebarChrome };
});
