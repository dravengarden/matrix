import { JoinedAccess } from "../JoinedAccess";
import { joinedSession } from "../joinedSession";
import { useAppSessionsLoaded } from "./useAppChromeStore";
import { requestDraftRename, requestSessionRename } from "../rename/renameTargets";
import { RenameLabel, renameSlot, renameSlotSx } from "../rename/renameSlots";
import { DesktopPinnedDocPill } from "../desktop/tiling/DesktopPinnedDocPill";
import { cssTint, tokenVar } from "../ui/themes/variables";
import {
  Close as CloseIcon,
  Code as CodeIcon,
  Menu as MenuIcon,
  MoreVert,
  FullscreenOutlined,
  KeyboardDoubleArrowRight,
  ViewSidebarOutlined,
} from "@mui/icons-material";
import {
  AppBar,
  Box,
  IconButton,
  Stack,
  Toolbar,
  Tooltip,
  Typography,
} from "@mui/material";
import type React from "react";
import { lazy, Suspense } from "react";
import { flushSync } from "react-dom";
import { SessionControls } from "../Composer";
import { releaseMobileComposerFocus } from "../composer/mobileComposerFocus";
import { DESKTOP_SHORTCUTS } from "../desktop/commands/workspaceShortcuts";
import { desktopShortcutCaps } from "../desktop/commands/DesktopKeycap";
import type { DesktopTabItem } from "../desktop/DesktopTabStrip";
import type { useDraftLibrary } from "../documents/store";
import type { WorkspaceDraftAction } from "../documents/WorkspaceDraft";
import type { useExploreSessionState } from "../explore/exploreStore";
import { HintTooltip } from "../HintTooltip";
import { BOTTOM_NAV_PADDING } from "../mobile/bottomNavigation";
import { mobileComposerFocusMotion } from "../mobileComposerPrimitives";
import type { SessionMeta } from "../protocol";
import { ProviderIcon } from "../ProviderIcon";
import { SessionRailStatus } from "../SessionRowTitle";
import { desktopSize } from "../surface/desktopSize";
import { ChromeAction } from "../ui/workbench/ChromeAction";
import { useUiTokens } from "../ui/primitives/useUiTokens";
import { uiSize } from "../ui/tokens/designTokens";
import { useDesktopStage } from "../desktop/tiling/stageContext";

import { useDesktopAttention } from "../desktop/attention/attentionContext";

import type { useReliableTouchTap } from "../useReliableTouchTap";
import {
  DesktopRegionShortcut,
  DesktopTabStrip,
  DesktopTopBarControls,
} from "./AppWorkspacePrimitives";

export interface AppTopBarProps {
  surface: "desktop" | "touch";
  mobile: boolean;
  splitActive: boolean;
  navbarAtBottom: boolean;
  sessionsInDrawer: boolean;
  sessionsCollapsed: boolean;
  drawerOpen: boolean;
  setDrawerOpen: React.Dispatch<React.SetStateAction<boolean>>;
  settleMobileDrawerRef: React.MutableRefObject<
    ((open: boolean, initialVelocityPxPerMs?: number) => void) | null
  >;
  attachAppBar: (element: HTMLElement | null) => void;
  active: SessionMeta | null;
  draftRoute: { active: boolean; id: string | null };
  draftLibrary: ReturnType<typeof useDraftLibrary>;
  setDraftAction: React.Dispatch<React.SetStateAction<WorkspaceDraftAction | null>>;
  workspaceItemKey: string | null;
  desktopTabItems: DesktopTabItem[];
  desktopVisitKeys: string[];
  sessions: SessionMeta[];
  workspaceItemExists: (key: string) => boolean;
  tabOpenedFrom: React.MutableRefObject<string | null>;
  pick: (id: string) => void;
  exploreState: ReturnType<typeof useExploreSessionState>;
  changeTranscriptProjection: (sessionId: string, projection: "history" | "explore") => void;
  openCodeTap: ReturnType<typeof useReliableTouchTap<HTMLButtonElement>>;
}

function AppTopBarSessionIdentity(props: AppTopBarProps): React.JSX.Element {
  const {
    surface,
    mobile,
    sessionsInDrawer,
    drawerOpen,
    setDrawerOpen,
    settleMobileDrawerRef,
    active,
  } = props;
  return (
    <>
      {/* Whenever the Sessions rail is hidden, its drawer toggle
                            leads the bar. This does not change the product surface. */}
      {sessionsInDrawer && (
        // No `edge="start"`: its negative left margin pulled the
        // hamburger tight to the screen edge, while Code (no
        // edge="end") sits at the Toolbar's normal gutter — so the
        // bar read lopsided. Dropping it gives the hamburger the
        // same gutter, symmetric with the Code control on the right.
        <IconButton
          aria-label={drawerOpen ? "Close sessions" : "Open sessions"}
          onClick={(): void => {
            if (mobile) settleMobileDrawerRef.current?.(!drawerOpen);
            else setDrawerOpen(true);
          }}
          onPointerDown={(event): void => {
            if (event.pointerType === "touch") {
              event.currentTarget.dataset.touchActivated = "true";
            }
          }}
          onPointerEnter={(event): void => {
            if (event.pointerType === "mouse") {
              delete event.currentTarget.dataset.touchActivated;
            }
          }}
          // Unified 44px box + fixed 24px glyph (global
          // MuiIconButton) keeps the hamburger aligned with
          // the slash button below it at any font scale.
          sx={{
            mr: 1,
            // iPad can advertise hover because a trackpad is
            // connected, then leave :hover latched after a
            // finger tap. Remember touch activation until a
            // real mouse enters, so ordinary content taps do
            // not leave this button looking selected.
            "&[data-touch-activated='true']:hover, &[data-touch-activated='true'].Mui-focusVisible":
              {
                bgcolor: "transparent",
              },
            "&[data-touch-activated='true']:active": {
              bgcolor: "action.selected",
            },
          }}
        >
          {drawerOpen ? <CloseIcon /> : <MenuIcon />}
        </IconButton>
      )}
      {active ? (
        // Status is a leading dot (color = state); the
        // ProviderIcon already names the agent, so the title
        // drops the redundant "provider · " prefix the
        // daemon stores and shows just the cwd (or the
        // user's custom rename). Full string in the tooltip.
        <Stack
          data-desktop-active-session={surface === "desktop" ? "true" : undefined}
          direction="row"
          alignItems="center"
          spacing={0.75}
          sx={{
            minWidth: 0,
            // A long title must end in an ellipsis inside
            // this cap, never run under the controls.
            overflow: "hidden",
            // Desktop gives the title only the width its
            // text needs (up to the cap). The old 280px
            // flex basis left a large dead zone after a
            // short title while squeezing the controls.
            flex: surface === "desktop" ? "0 1 auto" : 1,
            maxWidth: surface === "desktop" ? 320 : "none",
            ...(surface === "desktop" &&
              sessionsInDrawer &&
              !drawerOpen && {
                // When the Sessions rail is collapsed,
                // this is the only visible session tab.
                // Transfer the selected material here;
                // the drawer row owns it again when open.
                minHeight: 34,
                px: 0.75,
                border: 1,
                borderColor: cssTint(tokenVar("accent.solid"), 0.38),
                borderRadius: 1.5,
                bgcolor: cssTint(tokenVar("accent.solid"), 0.13),
                boxShadow: `inset 0 0 0 1px ${cssTint(tokenVar("accent.solid"), 0.08)}`,
              }),
          }}
        >
          <SessionRailStatus session={active} />
          <ProviderIcon
            provider={active.provider}
            providerVersion={active.provider_version}
            providerDigest={active.provider_generation_digest}
            fontSize="small"
            sx={{ flexShrink: 0 }}
          />
          <Tooltip title={active.title} enterDelay={400}>
            <Typography variant="subtitle1" noWrap
              {...renameSlot(active.id, "title")}
              onDoubleClick={(event) => {
                if (surface === "desktop" && !joinedSession(active.id)) requestSessionRename(active, "title", event.currentTarget);
              }}
              sx={{ minWidth: 0, flex: "0 1 auto", ...renameSlotSx }}>
              <RenameLabel>
              {active.title.startsWith(`${active.provider} · `)
                ? active.title.slice(active.provider.length + 3)
                : active.title}
              </RenameLabel>
            </Typography>
          </Tooltip>
        </Stack>
      ) : null}
    </>
  );
}

function AppTopBarTrailingActions(props: AppTopBarProps): React.JSX.Element {
  const {
    surface,
    active,
    draftRoute,
    draftLibrary,
    setDraftAction,
    exploreState,
    changeTranscriptProjection,
    openCodeTap,
  } = props;
  return (
    <>
      <JoinedAccess />
      {surface === "desktop" ? (
        // Session controls may fill leftover width; an empty
        // toolbar does not reserve space without a session.
        <Box
          // The width the top-bar strip must fit inside.
          // DesktopTopBarControls observes this element to
          // pick its density; scrolling is now only the
          // last resort, not the first answer to a narrow
          // pane (desktop/topBarDensity.ts).
          data-desktop-topbar-scroller
          sx={{
            flex: active ? 1 : "0 0 auto",
            ml: "auto",
            minWidth: 0,
            overflowX: active ? "auto" : "visible",
            overflowY: "hidden",
            scrollbarWidth: "thin",
            "&::-webkit-scrollbar": { height: 4 },
            "&::-webkit-scrollbar-thumb": {
              bgcolor: "action.disabled",
              borderRadius: 99,
            },
          }}
        >
          <Stack
            direction="row"
            alignItems="center"
            sx={{
              width: "max-content",
              minWidth: active ? "100%" : "auto",
            }}
          >
            {active && !joinedSession(active.id) && (
              <Suspense fallback={null}>
                <DesktopTopBarControls sessionId={active.id} status={active.status} />
              </Suspense>
            )}
            {active && !joinedSession(active.id) && (
              <Suspense fallback={null}>
                <DesktopRegionShortcut
                  shortcut={DESKTOP_SHORTCUTS.focusTopbar}
                  title="Focus Top Bar"
                  singleKeycap={DESKTOP_SHORTCUTS.focusTopbar}
                  sx={{ mx: 0.5 }}
                />
              </Suspense>
            )}
          </Stack>
        </Box>
      ) : (
        <>
          {active && (
            <SessionControls
              sessionId={active.id}
              status={active.status}
              projection={exploreState.projection}
              onProjectionChange={(projection): void =>
                changeTranscriptProjection(active.id, projection)
              }
            />
          )}
          {draftRoute.id && (
            <IconButton
              aria-label="Draft actions"
              onClick={() => {
                const draft = draftLibrary.entries.find((entry) => entry.id === draftRoute.id);
                if (draft) flushSync(() => setDraftAction({ draft, action: "menu" }));
              }}
            >
              <MoreVert />
            </IconButton>
          )}
          {!draftRoute.active && !joinedSession(active?.id) && (
            <HintTooltip title="Code">
              <IconButton
                data-mobile-open-code="true"
                onPointerDown={(event): void => {
                  if (event.pointerType === "touch") {
                    event.currentTarget.dataset.touchActivated = "true";
                  } else if (event.pointerType === "mouse") {
                    delete event.currentTarget.dataset.touchActivated;
                  }
                  // By click time iOS may already have moved
                  // document.activeElement to this navbar
                  // button. Release the Composer while the
                  // originating gesture still owns it so
                  // its :focus-within height cannot outlive
                  // the software keyboard.
                  releaseMobileComposerFocus();
                  openCodeTap.onPointerDown(event);
                }}
                onPointerEnter={(event): void => {
                  if (event.pointerType === "mouse") {
                    delete event.currentTarget.dataset.touchActivated;
                  }
                }}
                onKeyDown={(event): void => {
                  delete event.currentTarget.dataset.touchActivated;
                }}
                onPointerMove={openCodeTap.onPointerMove}
                onPointerUp={openCodeTap.onPointerUp}
                onPointerCancel={openCodeTap.onPointerCancel}
                onClick={openCodeTap.onClick}
                aria-label="Open code"
                sx={{
                  // Trailing before a session title fills the row, too.
                  ml: "auto",
                  // iOS WebKit latches the synthetic hover
                  // generated by a finger tap. Keep the
                  // pressed frame, then return the control
                  // to its neutral material after release.
                  "&[data-touch-activated='true']:hover, &[data-touch-activated='true'].Mui-focusVisible":
                    {
                      bgcolor: "transparent",
                    },
                  "&[data-touch-activated='true']:active": {
                    bgcolor: "action.selected",
                  },
                }}
              >
                <CodeIcon />
              </IconButton>
            </HintTooltip>
          )}
        </>
      )}
    </>
  );
}

function AppDesktopTabBar(props: AppTopBarProps): React.JSX.Element {
  const {
    surface,
    sessionsInDrawer,
    sessionsCollapsed,
    desktopTabItems,
    workspaceItemKey,
    desktopVisitKeys,
    workspaceItemExists,
    pick,
    sessions,
  } = props;
  return (
    <>
      {surface === "desktop" && (
        <Suspense fallback={null}>
          <DesktopTabStrip
            items={desktopTabItems}
            currentKey={workspaceItemKey}
            visits={desktopVisitKeys}
            exists={workspaceItemExists}
            onOpen={pick}
            onRename={(key): void => {
              const session = sessions.find((candidate) => candidate.id === key);
              if (session && !joinedSession(session.id)) requestSessionRename(session, "tab");
              else {
                const draft = props.draftLibrary.entries.find((candidate) => `draft:${candidate.id}` === key);
                if (draft) requestDraftRename(draft, "tab");
              }
            }}
            sx={{
              ...(sessionsInDrawer && {
                "@media (display-mode: window-controls-overlay)": {
                  pl: "calc(env(titlebar-area-x, 0px) + 12px)",
                },
              }),
              ...(sessionsCollapsed && {
                "@media (display-mode: window-controls-overlay)": {
                  pl: "calc(max(0px, env(titlebar-area-x, 0px) - 56px) + 12px)",
                },
              }),
            }}
          />
        </Suspense>
      )}
    </>
  );
}

export function AppTopBar(props: AppTopBarProps): React.JSX.Element {
  const {
    surface,
    mobile,
    splitActive,
    navbarAtBottom,
    sessionsInDrawer,
    sessionsCollapsed,
    attachAppBar,
    draftRoute,
  } = props;
  return (
    <>
      <AppDesktopTabBar {...props} />
      <AppBar
        data-mobile-session-nav={navbarAtBottom ? "true" : undefined}
        data-mobile-drawer-follow={mobile && navbarAtBottom ? "true" : undefined}
        data-detent-sheet-chrome="true"
        ref={attachAppBar}
        position="static"
        // `color="transparent"` + an explicit theme surface, NOT
        // `color="default"`: MUI's "default" AppBar resolves to a
        // hardcoded grey (grey[100]/grey[900]) that ignores cowboy's
        // lavender palette — the bar read grey while the iOS status
        // bar (applyThemeColor → theme-color meta) and the app body
        // (background.default) were both lavender. Pin it to
        // `background.default` so status bar → navbar → transcript are
        // one continuous themed surface in light AND dark.
        color="transparent"
        elevation={0}
        sx={{
          // Bottom mode: TRANSPARENT — the single frosted slab behind it
          // (above) provides the glass, so the navbar + composer share ONE
          // blur context with no seam. Just lift the content above the slab
          // (zIndex 2 > slab's 1 > transcript's 0). Top mode keeps the solid
          // themed surface (leading edge, nothing scrolls behind it).
          // BOTH modes now: transparent + lifted above the transcript
          // (zIndex 2 > the frosted slab's 1 > transcript's 0), so the
          // slab behind provides the glass and content scrolls under the
          // bar. (Was a solid `background.default` in top mode.)
          bgcolor: "transparent",
          position: "relative",
          pointerEvents: mobile ? "auto" : undefined,
          flexShrink: mobile && navbarAtBottom ? 0 : undefined,
          zIndex: mobile ? 3 : 2,
          // DetentSheet is intentionally inline, so this AppBar's
          // stacking context can otherwise sit above a sheet's
          // bottom action island and receive the tap instead.
          color: "text.primary",
          maxHeight: navbarAtBottom ? 96 : undefined,
          // Do not transition `transform` here. The Sessions
          // drawer writes translate3d onto this bar every
          // touchmove; a 240ms transform transition makes the
          // bottom chrome trail the peek by a half-beat.
          transition: `max-height ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}, min-height ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}, opacity 110ms ease 70ms, padding ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}`,
          "@media (prefers-reduced-motion: reduce)": {
            transition: "none",
          },
          // Split mode: the frosted slab that drew the bar's bottom
          // hairline is dropped, so the bar owns its own divider here
          // (it's a solid top bar above the two columns, not a float).
          ...(splitActive && { borderBottom: 1, borderColor: "divider" }),
          // Bottom mode (mobile, navbar-pos=bottom): flex `order` puts
          // the bar at the VERY bottom — below the transcript (0) AND
          // the composer (1) — for a mobile-browser bottom-bar feel.
          // Top mode: order 0, first child.
          order: navbarAtBottom ? 2 : 0,
          // Agent and Review share the established bottom navigation
          // baseline. Landscape side insets clear the rounded corners.
          pt: navbarAtBottom ? 0 : "var(--matrix-system-top-clearance, var(--cowboy-system-top-clearance))",
          pb: navbarAtBottom ? BOTTOM_NAV_PADDING : 0,
          pl: navbarAtBottom ? "env(safe-area-inset-left, 0px)" : 0,
          pr: navbarAtBottom ? "env(safe-area-inset-right, 0px)" : 0,
          ...(mobile && draftRoute.id && { display: "none" }),
        }}
      >
        <Toolbar
          {...(surface === "desktop"
            ? {
                "data-desktop-region": "topbar.controls",
                "data-desktop-axis": "horizontal",
                tabIndex: -1,
              }
            : {})}
          variant="dense"
          sx={{
            // No border in either mode — the frosted slab behind the bar
            // (top slab in desktop mode, bottom slab in mobile) owns the
            // edge hairline + shadow, so a divider here would just be a
            // double line / seam.
            borderBottom: 0,
            borderTop: 0,
            borderColor: "divider",
            // Hug the 44px icon row: the dense Toolbar's 48px min-height
            // floated the icons with ~2px above, widening the gap to the
            // composer's action row. Let the icons drive the height.
            minHeight: desktopSize(44),
            "@media (min-width: 600px)": { minHeight: desktopSize(44) },
            // Narrow installed PWA: the sidebar has collapsed to a
            // drawer, so this bar is full-width and the macOS window
            // controls now overlay ITS left (the hamburger). Inset
            // past them only in that mode — when the sidebar is
            // visible the controls sit over it instead (see
            // sidebarHeader), and this bar must stay flush.
            // (On Desktop the tab bar above is that top row.)
            ...(sessionsInDrawer &&
              surface !== "desktop" && {
                "@media (display-mode: window-controls-overlay)": {
                  pl: "calc(env(titlebar-area-x, 0px) + 12px)",
                },
              }),
            // The collapsed Sessions rail is narrower than the
            // window controls, so they overhang this bar too.
            ...(sessionsCollapsed &&
              surface !== "desktop" && {
                "@media (display-mode: window-controls-overlay)": {
                  pl: "calc(max(0px, env(titlebar-area-x, 0px) - 56px) + 12px)",
                },
              }),
          }}
        >
          <AppTopBarSessionIdentity {...props} />
          <AppTopBarTrailingActions {...props} />
        </Toolbar>
      </AppBar>
    </>
  );
}

const DesktopLayoutMenu = lazy(async () => {
  const module = await import("../desktop/tiling/DesktopStageMenus");
  return { default: module.DesktopLayoutMenu };
});
const DesktopCockpitGlobalActions = lazy(async () => {
  const module = await import("../desktop/DesktopGlobalActions");
  return { default: module.DesktopCockpitGlobalActions };
});

type AppCockpitTopBarProps = Pick<
  AppTopBarProps,
  | "desktopTabItems"
  | "workspaceItemKey"
  | "desktopVisitKeys"
  | "workspaceItemExists"
  | "sessions"
> & { onOpenSettings: () => void; beforeDraftRename: (id: string) => Promise<void> };

function CockpitTopBarAction({
  label,
  shortcut,
  tooltipShortcut = shortcut,
  icon,
  active,
  keepFocus,
  testAttr,
  onClick,
}: {
  label: string;
  shortcut: string;
  tooltipShortcut?: string;
  icon: React.ReactNode;
  active?: boolean;
  keepFocus?: boolean;
  testAttr?: Record<string, string>;
  onClick: () => void;
}) {
  return (
    <HintTooltip
      title={label}
      shortcut={tooltipShortcut}
      tooltipGroup="toolbar"
      placement="bottom"
    >
      <Box
        component="span"
        {...testAttr}
        onMouseDown={keepFocus ? (event) => event.preventDefault() : undefined}
        sx={{ display: "inline-flex", flexShrink: 0 }}
      >
        <ChromeAction
          icon={icon}
          label={label}
          nativeTitle={false}
          shortcut={shortcut}
          active={active}
          onClick={onClick}
        />
      </Box>
    </HintTooltip>
  );
}

/** Trailing actions load after the bar; their room is there from the start, so
 * the ones already on screen stay under the pointer. */
const LAYOUT_MENU_WIDTH = 84.5;
const SETTINGS_WIDTH = 50;

function ActionRoom({ width }: { width: number }) {
  return <Box aria-hidden sx={{ width: uiSize(width), flexShrink: 0 }} />;
}

export function AppCockpitTopBar(props: AppCockpitTopBarProps) {
  const sessionsLoaded = useAppSessionsLoaded();
  const stage = useDesktopStage();
  const attention = useDesktopAttention();
  const tokens = useUiTokens();
  const session = stage.prompt.bound
    ? (stage.sessions.get(stage.prompt.bound.sessionId) ?? null)
    : stage.root;
  const pick = (id: string) => {
    attention?.cancelAutoReturn();
    stage.nav.pick(id);
  };
  const sidebarOpen = stage.geometry.sidebarW > 0;
  return (
    <>
      {stage.state.chrome.topTabs && (
        <Stack
          data-cockpit-topbar
          data-desktop-region="topbar.controls"
          data-desktop-axis="horizontal"
          direction="row"
          alignItems="center"
          tabIndex={-1}
          sx={{
            height: uiSize(32),
            minHeight: uiSize(32),
            width: "100%",
            boxSizing: "border-box",
            flexShrink: 0,
            gap: uiSize(6),
            px: uiSize(6),
            bgcolor: tokenVar("surface.subtle"),
            borderBottom: `1px solid ${tokenVar("border.subtle")}`,
            overflowX: "auto",
            scrollbarWidth: "none",
            "&::-webkit-scrollbar": { display: "none" },
            // The window controls now sit above both the sidebar and stage.
            "@media (display-mode: window-controls-overlay)": {
              pl: "calc(env(titlebar-area-x, 0px) + 12px)",
              pr: "calc(max(0px, 100vw - env(titlebar-area-x, 0px) - env(titlebar-area-width, 100vw)) + 6px)",
              WebkitAppRegion: "drag",
              "& button, & [role='tab'], & [role='button']": { WebkitAppRegion: "no-drag" },
            },
          }}
        >
          <JoinedAccess />
          <CockpitTopBarAction
            label={sidebarOpen ? "Fold Sessions" : "Expand Sessions"}
            shortcut={desktopShortcutCaps(DESKTOP_SHORTCUTS.toggleSessions).join(" ")}
            tooltipShortcut={DESKTOP_SHORTCUTS.toggleSessions}
            icon={<ViewSidebarOutlined sx={{ transform: "scaleX(-1)" }} />}
            active={sidebarOpen}
            keepFocus
            testAttr={{ "data-ui-sidebar-toggle": "true" }}
            onClick={stage.toggleSidebar}
          />
          <Box
            aria-hidden
            sx={{
              width: "1px",
              height: uiSize(14),
              bgcolor: tokens.border.subtle,
              flexShrink: 0,
            }}
          />
          {/* The strip's room, so the actions after it do not travel once it loads. */}
          <Suspense fallback={<Box sx={{ flex: 1 }} />}>
            <DesktopTabStrip
              unified
              items={props.desktopTabItems}
              currentKey={props.workspaceItemKey}
              visits={props.desktopVisitKeys}
              exists={props.workspaceItemExists}
              onOpen={pick}
              onRename={(key) => {
                const target = props.sessions.find((candidate) => candidate.id === key);
                if (target && !joinedSession(target.id)) requestSessionRename(target, "tab");
                else {
                  const draft = stage.drafts.find((candidate) => `draft:${candidate.id}` === key);
                  if (draft) requestDraftRename(draft, "tab", () => props.beforeDraftRename(draft.id));
                }
              }}
            />
          </Suspense>
          {stage.root && !stage.root.system && <DesktopPinnedDocPill />}
          {stage.hasPrompt && stage.geometry.promptW === 0 && (
            <CockpitTopBarAction
              label="Expand Prompt"
              shortcut={desktopShortcutCaps(DESKTOP_SHORTCUTS.togglePrompt).join(" ")}
              tooltipShortcut={DESKTOP_SHORTCUTS.togglePrompt}
              icon={<KeyboardDoubleArrowRight />}
              onClick={stage.revealPrompt}
            />
          )}
          {stage.root && !stage.root.system ? (
            <Suspense fallback={<ActionRoom width={LAYOUT_MENU_WIDTH} />}>
              <Box sx={{ flexShrink: 0 }}>
                <DesktopLayoutMenu />
              </Box>
            </Suspense>
          ) : !sessionsLoaded ? (
            <ActionRoom width={LAYOUT_MENU_WIDTH} />
          ) : (
            <CockpitTopBarAction
              label="Stage Zen"
              shortcut="␣UZ"
              icon={<FullscreenOutlined />}
              onClick={stage.toggleZen}
            />
          )}
          <Suspense fallback={<ActionRoom width={SETTINGS_WIDTH} />}>
            <DesktopCockpitGlobalActions
              root={stage.root}
              session={session}
              onOpenSettings={props.onOpenSettings}
            />
          </Suspense>
        </Stack>
      )}
      {/* Dialogs and session commands have one persistent owner, even in Zen. */}
      {session && !session.system && !joinedSession(session.id) && (
        <Suspense fallback={null}>
          <DesktopTopBarControls sessionId={session.id} status={session.status} headless />
        </Suspense>
      )}
    </>
  );
}
