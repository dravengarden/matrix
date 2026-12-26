import { cssTint, tokenVar } from "../ui/themes/variables";
import { Add, DriveFileMoveOutlined } from "@mui/icons-material";
import { Box, Button, IconButton, Stack, Tooltip, Typography } from "@mui/material";
import type React from "react";
import { lazy, Suspense } from "react";
import { createPortal } from "react-dom";
import { DesktopShortcut } from "../desktop/commands/DesktopKeycap";
import { DESKTOP_SHORTCUTS } from "../desktop/commands/workspaceShortcuts";
import { desktopEmbeddedControlSx } from "../desktop/DesktopEmbeddedControl";
import { Kbd } from "../Kbd";
import type { SessionMeta } from "../protocol";
import { SessionAttentionMenu } from "../SessionAttention";
import type { useSessionFoldControl } from "../SessionFoldControl";
import { ChromeAction, Text } from "../ui";
import { KeyLayerGate, KeyScope } from "../ui/primitives/KeyScope";
import { DESKTOP_LEADER_FOCUS_ID, useDesktopFocusLayer } from "../desktop/desktopLayerFocusStore";
import { useDesktopLeaderOptional } from "../desktop/commands/leaderContext";
import { UI_BORDER, UI_ICON, UI_RADIUS, UI_TYPE, uiSize } from "../ui/tokens/designTokens";
import { type MovePickSubject, SessionsSpotlight } from "./SessionListChrome";
import { SidebarUnavailableNotice } from "./SidebarUnavailableNotice";

export const DesktopSessionShortcut = lazy(async () => {
  const module = await import("../desktop/DesktopSessionShortcut");
  return { default: module.DesktopSessionShortcut };
});

export let desktopPaneCollapseModule: typeof import("../desktop/DesktopPaneCollapse") | null = null;

export const loadDesktopPaneCollapse = async (): Promise<
  typeof import("../desktop/DesktopPaneCollapse")
> => {
  desktopPaneCollapseModule = await import("../desktop/DesktopPaneCollapse");
  return desktopPaneCollapseModule;
};

export const DesktopSidebarAction = lazy(async () => {
  // The Sessions bar renders first; warm the collapsed rail's module with it.
  void loadDesktopPaneCollapse();
  const module = await import("../desktop/DesktopSidebarAction");
  return { default: module.DesktopSidebarAction };
});

export interface SessionListTopBarProps {
  /** Cockpit has a single header; this slot owns only mode banners. */
  unifiedHeader?: boolean;
  desktop: boolean;
  mobileDrawer: boolean;
  mobileDrawerOpen?: boolean;
  allowNewSession: boolean;
  desktopHeaderActions: HTMLElement | null;
  sessions: SessionMeta[];
  listRef: React.RefObject<HTMLUListElement | null>;
  movePicking: boolean;
  movePick: MovePickSubject | null;
  pinned: boolean;
  fold: ReturnType<typeof useSessionFoldControl>;
  runFoldersAction: (action: string, rowKey: string | null) => void;
  onNew: () => void;
  onPick: (id: string) => void;
}

export function SessionMovePickStrip({ movePick }: { movePick: MovePickSubject }) {
  const leader = useDesktopLeaderOptional();
  useDesktopFocusLayer(
    {
      id: DESKTOP_LEADER_FOCUS_ID,
      kind: "leader",
      label: "Move pick",
      hints: [
        { keys: "a–z", label: "File here" },
        { keys: "⌫", label: "Clear" },
        { keys: "Esc", label: "Cancel" },
      ],
    },
    true,
  );
  return (
    <KeyLayerGate layerId={DESKTOP_LEADER_FOCUS_ID} live>
      <KeyScope focused>
        <Box
          role="status"
          data-move-pick-strip
          sx={{
            display: "flex",
            alignItems: "center",
            gap: uiSize(4),
            height: uiSize(28),
            boxSizing: "border-box",
            px: uiSize(4),
            minWidth: 0,
            border: UI_BORDER.subtle,
            borderRadius: uiSize(UI_RADIUS.control),
            bgcolor: tokenVar("surface.panel"),
          }}
        >
          <DriveFileMoveOutlined sx={{ fontSize: UI_ICON.sm, color: tokenVar("text.muted") }} />
          <Text truncate weight={400} sx={{ flex: 1, minWidth: 0, fontSize: UI_TYPE.base }}>
            Move “{movePick.title}”
          </Text>
          <ChromeAction
            label="Cancel"
            text="Cancel"
            icon={null}
            shortcut="Esc"
            appearance="ghost"
            onClick={() => leader?.close()}
          />
        </Box>
      </KeyScope>
    </KeyLayerGate>
  );
}

function SessionListReorderBanner(): React.JSX.Element {
  return (
    <Box
      role="status"
      sx={{
        mt: 0.75,
        minHeight: 32,
        px: 1,
        display: "flex",
        alignItems: "center",
        gap: 0.75,
        border: 1,
        borderColor: "primary.main",
        borderRadius: 1.25,
        color: "primary.main",
        bgcolor: cssTint(tokenVar("accent.solid"), 0.055),
      }}
    >
      <Typography variant="caption" sx={{ fontWeight: 750, letterSpacing: "0.045em" }}>
        REORDER
      </Typography>
      <Box sx={{ flex: 1 }} />
      <Kbd keys="J/K" />
      <Typography variant="caption" color="text.secondary">
        Move
      </Typography>
      <Kbd keys="Esc" />
      <Typography variant="caption" color="text.secondary">
        Done
      </Typography>
    </Box>
  );
}

/** Desktop's inbox row, below the list: opening it there takes the last rows'
 * space and leaves every row where it was. */
export function SessionListAttentionInbox({
  sessions,
  onPick,
}: {
  sessions: readonly SessionMeta[];
  onPick: (id: string) => void;
}) {
  // Keep the attention inbox out of the tree's hit targets. The previous
  // floating inbox covered folder counts and their revealed row actions.
  // An empty inbox still costs no vertical space.
  return (
    <Box
      sx={{
        display: "flex",
        flexShrink: 0,
        justifyContent: "flex-end",
        px: uiSize(6),
        py: uiSize(2),
        "&:empty": { display: "none" },
        "& [data-session-attention-inbox]": {
          minHeight: uiSize(20),
          height: uiSize(20),
          px: uiSize(4),
          py: 0,
          fontSize: UI_TYPE.sm,
          textTransform: "none",
          bgcolor: tokenVar("surface.panel"),
          border: `1px solid ${tokenVar("border.subtle")}`,
          borderRadius: `${UI_RADIUS.inset}px`,
          "@media (pointer: fine)": { minHeight: uiSize(20) },
        },
      }}
    >
      <SessionAttentionMenu sessions={sessions} onPick={onPick} />
    </Box>
  );
}

export function SessionListTopBar({
  unifiedHeader = false,
  desktop,
  mobileDrawer,
  mobileDrawerOpen = false,
  allowNewSession,
  desktopHeaderActions,
  sessions,
  listRef,
  movePicking,
  movePick,
  pinned,
  fold,
  runFoldersAction,
  onNew,
  onPick,
}: SessionListTopBarProps): React.JSX.Element {
  const legacyControls = !unifiedHeader && !desktopHeaderActions;
  return (
    <>
      {movePicking && movePick && <SessionsSpotlight anchor={listRef} />}
      {/* Desktop keeps this row as low as the top bar's controls: the
          list below is what the sidebar is for. */}
      {desktopHeaderActions &&
        createPortal(
          movePicking && movePick ? (
            <SessionMovePickStrip movePick={movePick} />
          ) : (
            <Suspense fallback={null}>
              {allowNewSession && (
                <DesktopSidebarAction
                  data-desktop-new-session="true"
                  label="Create"
                  detail="Session or Folder · in the current directory"
                  shortcut={DESKTOP_SHORTCUTS.newSession}
                  disabled={movePicking}
                  onClick={(): void => runFoldersAction("newSession", null)}
                >
                  <Add />
                </DesktopSidebarAction>
              )}
              {fold.action && (
                <DesktopSidebarAction
                  data-desktop-sessions-fold="true"
                  label={fold.label}
                  shortcut={DESKTOP_SHORTCUTS.sessionsFold}
                  disabled={movePicking}
                  onClick={fold.run}
                >
                  {fold.icon}
                </DesktopSidebarAction>
              )}
            </Suspense>
          ),
          desktopHeaderActions,
        )}
      {!mobileDrawer && (legacyControls || pinned) && (
        <Box sx={{ p: 1, position: "relative", ...(desktop && { py: 0.5 }) }}>
          {legacyControls && (
            <Stack
              direction="row"
              spacing={0.75}
              alignItems="stretch"
              justifyContent="flex-end"
              sx={movePicking ? { opacity: 0.35, pointerEvents: "none" } : undefined}
            >
              {allowNewSession && (
                <Button
                  data-desktop-new-session={desktop ? "true" : undefined}
                  fullWidth
                  variant="outlined"
                  startIcon={<Add />}
                  onClick={onNew}
                  sx={
                    desktop
                      ? {
                          ...desktopEmbeddedControlSx(),
                          minHeight: "2.25rem",
                          py: 0,
                          fontSize: "0.875rem",
                          minWidth: 0,
                          flexWrap: "wrap",
                          gap: "0.25rem",
                          textTransform: "none",
                          letterSpacing: "normal",
                        }
                      : undefined
                  }
                >
                  Create
                  {desktop && <DesktopShortcut shortcut={DESKTOP_SHORTCUTS.newSession} quiet />}
                </Button>
              )}
              {fold.action && (
                <Tooltip title={fold.label} describeChild>
                  <IconButton
                    aria-label={fold.label}
                    aria-keyshortcuts={desktop ? DESKTOP_SHORTCUTS.sessionsFold : undefined}
                    onClick={fold.run}
                    sx={{
                      ...(desktop && desktopEmbeddedControlSx()),
                      // Desktop carries its `␣SZ` slot beside the glyph.
                      width: desktop ? "auto" : 48,
                      minWidth: desktop ? "2.25rem" : undefined,
                      px: desktop ? "0.5rem" : undefined,
                      py: desktop ? 0 : undefined,
                      gap: desktop ? "0.375rem" : undefined,
                      minHeight: desktop ? "2.25rem" : 48,
                      // The theme sizes every icon button as a 44px
                      // target; this one sets the row's height.
                      height: desktop ? "2.25rem" : undefined,
                      borderRadius: 1.25,
                      flexShrink: 0,
                      fontSize: "1.1rem",
                    }}
                  >
                    {fold.icon}
                    {desktop && <DesktopShortcut shortcut={DESKTOP_SHORTCUTS.sessionsFold} quiet />}
                  </IconButton>
                </Tooltip>
              )}
            </Stack>
          )}
          {desktop && legacyControls && movePicking && movePick && (
            <Box
              sx={{
                position: "absolute",
                inset: 0,
                px: uiSize(4),
                display: "flex",
                alignItems: "center",
                "& > *": { flex: 1 },
              }}
            >
              <SessionMovePickStrip movePick={movePick} />
            </Box>
          )}
          {desktop && pinned && <SessionListReorderBanner />}
        </Box>
      )}
      {!unifiedHeader && (
        <SessionAttentionMenu sessions={sessions} onPick={onPick} hold={mobileDrawerOpen} />
      )}
      {/* The drawer has it in the list, below the system bar. */}
      {!mobileDrawer && <SidebarUnavailableNotice />}
    </>
  );
}
