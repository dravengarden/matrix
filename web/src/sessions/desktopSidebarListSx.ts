import { offscreenScrollSx, scrollEngine } from "../scrollPaint";
import { MOVE_CHEVRON_WIDTH } from "./SessionMovePickRows";
import { sidebarRenameLayoutSx } from "../rename/sidebarRenameLayout";
import { desktopInsetRowSx } from "./sessionListRowStyles";
import { cssTint, shadeVar, tokenVar } from "../ui/themes/variables";
import type { Theme } from "@mui/material";
import { UI_ICON, UI_RADIUS, UI_TYPE, uiSize } from "../ui/tokens/designTokens";

/** Shared by the cockpit Navigator and the standalone Sessions list. Legacy
 * automation/Trash controls keep their compact sizes; workspace rows own
 * their own chrome rather than inheriting touch-target geometry. */
export function desktopSidebarListSx(pinned: boolean, engine = scrollEngine): Record<string, unknown> {
  return {
    ...sidebarRenameLayoutSx,
    px: uiSize(6),
    py: uiSize(4),
    "& > [data-session-list-main-row]": {
      ...Object.fromEntries(
        Object.entries(desktopInsetRowSx()).map(([selector, value]) => [
          selector.replaceAll("&&", "&"),
          value,
        ]),
      ),
      pl: uiSize(6),
      ml: "var(--sidebar-row-indent)",
      pr: uiSize(6),
      minHeight: uiSize(30),
      py: uiSize(4),
      "&[data-desktop-folder-row]": {
        height: uiSize(30),
        py: 0,
        gap: uiSize(4),
        containerType: "inline-size",
        containerName: "sidebar-folder",
        fontSize: UI_TYPE.base,
        "&[data-row-depth='0']": { mt: uiSize(4) },
      },
      "&[data-drop-highlight='header']": {
        bgcolor: cssTint(tokenVar("accent.solid"), 0.16),
        boxShadow: `inset 0 0 0 1px ${cssTint(tokenVar("accent.solid"), 0.55)}`,
      },
      "&[data-drop-highlight='body']": { bgcolor: cssTint(tokenVar("accent.solid"), 0.07) },
      "&[data-session-deleting='true']": { pointerEvents: "none", opacity: 0.55 },
      "&[data-dragging-row='true']": {
        cursor: "grabbing",
        bgcolor: "background.paper",
        boxShadow: (t: Theme) =>
          `0 8px 24px ${cssTint(shadeVar(t.palette.mode), t.palette.mode === "dark" ? 0.5 : 0.18)}`,
        "&::before": { display: "none" },
      },
    },
    "& .cowboy-session-grip, & .cowboy-session-actions": {
      width: uiSize(20),
      height: uiSize(24),
      minWidth: 0,
      minHeight: 0,
      p: 0,
      borderRadius: `${UI_RADIUS.inset}px`,
    },
    "& .cowboy-session-grip": { mx: 0 },
    "& .cowboy-session-grip-slot": { width: uiSize(15), height: uiSize(24) },
    "& .cowboy-session-actions": { ml: uiSize(2), mr: 0 },
    "& .cowboy-folder-chevron": { width: MOVE_CHEVRON_WIDTH, height: uiSize(13.5), mx: 0 },
    "& .cowboy-session-grip .MuiSvgIcon-root, & .cowboy-session-actions .MuiSvgIcon-root": {
      fontSize: UI_ICON.sm,
    },
    "& [data-folder-activity]": {
      px: uiSize(3),
      bgcolor: "transparent",
      height: uiSize(16),
    },
    "& [data-session-attention-inbox]": {
      minHeight: uiSize(18),
      height: uiSize(18),
      px: uiSize(3),
      "& .MuiButton-startIcon": { mr: uiSize(2) },
      "& .MuiSvgIcon-root": { fontSize: UI_ICON.xs },
    },
    "& [data-desktop-folder-row] [data-session-attention-inbox]": {
      minHeight: uiSize(16),
      height: uiSize(16),
    },
    // Keep the scroll lane cheap, especially with several moving status
    // glyphs. During a reorder every row must participate in hit testing.
    "& > *": { contain: engine === "webkit" ? "layout" : "layout style paint" },
    "&[data-dragging='true'] > [data-desktop-item]": {
      transition: "transform 0.18s ease",
      userSelect: "none",
    },
    "&:not([data-dragging='true']):not([data-drag-pending='true']) > [data-desktop-item]": {
      ...offscreenScrollSx(uiSize(32), engine),
    },
    "&[data-scrolling='true'] *": {
      transitionDuration: "0s !important",
      transitionDelay: "0s !important",
    },
    "& .cowboy-session-grip:not(.cowboy-folder-chevron)": {
      opacity: pinned ? 1 : 0,
      pointerEvents: pinned ? "auto" : "none",
      visibility: pinned ? "visible" : "hidden",
      "&:hover": { bgcolor: "transparent", color: "text.secondary" },
    },
    "& [data-desktop-row-leading] [data-desktop-row-status]": {
      opacity: pinned ? 0 : 1,
      pointerEvents: pinned ? "none" : "auto",
    },
    "&[data-dragging='true'] [data-desktop-item], &[data-dragging='true'] .cowboy-session-grip": {
      cursor: "grabbing !important",
    },
    "& [data-desktop-row-leading] .cowboy-session-grip": {
      position: "absolute",
      inset: 0,
      width: "100%",
      height: "100%",
      p: 0,
    },
    "& .cowboy-session-actions:not(.Mui-disabled):not([data-menu-open='true'])": {
      opacity: 0,
      transition: "opacity 120ms ease",
      "&:hover": { bgcolor: "transparent", color: "text.primary" },
    },
    "& [data-desktop-item]:hover .cowboy-session-actions": {
      opacity: 1,
      transitionDelay: "120ms",
    },
    "& [data-desktop-item]:focus-within .cowboy-session-actions, & .cowboy-session-actions:focus-visible":
      { opacity: 1, transitionDelay: "0ms" },
  };
}
