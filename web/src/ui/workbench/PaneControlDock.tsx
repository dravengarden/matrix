import { Box } from "@mui/material";
import { type ReactNode, type RefObject, useLayoutEffect, useRef } from "react";
import { useUiTokens } from "../primitives/useUiTokens";
import { UI_FONT_FAMILY, UI_RADIUS, UI_TYPE, uiSize } from "../tokens/designTokens";

export interface PaneControlDockProps {
  children: ReactNode;
  /** A transient surface positioned above the row, never another toolbar. */
  overlay?: ReactNode;
  /** Ref on the full-width viewport overlay host for responsive width measurement. */
  hostRef?: RefObject<HTMLDivElement | null> | undefined;
  /** Optional responsive density marker for diagnostics and tests. */
  density?: "full" | "compact" | "narrow" | undefined;
  /** The row centers itself again when this changes: what the user did to it. */
  centerKey?: string | undefined;
}

/**
 * The row is centered, so an item that joins it on its own would slide every
 * control sideways by half its width. Hold the left edge instead and grow to
 * the right while there is room; a new pane width or `centerKey` centers it.
 */
function useHeldLeftEdge(bar: RefObject<HTMLDivElement | null>, centerKey: string | undefined) {
  useLayoutEffect(() => {
    const row = bar.current;
    const pane = row?.parentElement;
    if (!row || !pane || typeof ResizeObserver !== "function") return;
    row.style.translate = "";
    let centered = row.offsetWidth;
    let available = pane.clientWidth;
    const observer = new ResizeObserver(() => {
      const width = row.offsetWidth;
      if (pane.clientWidth !== available || centered === 0) {
        available = pane.clientWidth;
        centered = width;
      }
      const room = Math.max(0, (available - width) / 2 - DOCK_SIDE_ROOM);
      const shift = Math.max(-room, Math.min(room, (width - centered) / 2));
      // A transform keeps this outside layout, so the observer cannot loop.
      row.style.translate = shift === 0 ? "" : `${String(shift)}px 0`;
    });
    observer.observe(row);
    observer.observe(pane);
    return () => observer.disconnect();
  }, [bar, centerKey]);
}

const DOCK_SIDE_ROOM = 8;

/**
 * One floating row in a pane's viewport. The full-height, pointer-transparent
 * anchor also gives an absolute popover a height boundary in short tiles.
 * Only the row and its overlay take pointer input; neither consumes space
 * in the reader's layout.
 */
export function PaneControlDock({
  children,
  overlay,
  hostRef,
  density,
  centerKey,
}: PaneControlDockProps) {
  const tokens = useUiTokens();
  const barRef = useRef<HTMLDivElement>(null);
  useHeldLeftEdge(barRef, centerKey);
  const bar = {
    display: "flex",
    flexDirection: "row",
    flex: "0 0 auto",
    alignItems: "center",
    gap: uiSize(3),
    maxWidth: "100%",
    height: `calc(${uiSize(28)} + 2px)`,
    pointerEvents: "auto",
    px: uiSize(3),
    py: uiSize(2),
    fontFamily: UI_FONT_FAMILY.ui,
    fontSize: UI_TYPE.sm,
    color: tokens.text.secondary,
    whiteSpace: "nowrap",
    bgcolor: tokens.surface.elevated,
    border: `1px solid ${tokens.border.subtle}`,
    borderRadius: `${UI_RADIUS.panel}px`,
    boxShadow: tokens.shadow.overlay,
    boxSizing: "border-box",
    overflowX: "auto",
    overflowY: "hidden",
    scrollbarWidth: "none",
    "& > *": { flexShrink: 0 },
  } as const;
  return (
    <Box
      ref={hostRef}
      data-ui-pane-control-dock=""
      data-ui-pane-control-dock-density={density}
      sx={{
        position: "absolute",
        inset: 0,
        "--matrix-pane-dock-overlay-bottom": `calc(${uiSize(44)} + 2px)`,
        zIndex: 4,
        px: uiSize(8),
        pb: uiSize(10),
        pointerEvents: "none",
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        justifyContent: "flex-end",
        minHeight: 0,
        minWidth: 0,
      }}
    >
      <Box ref={barRef} data-ui-pane-control-dock-main="" sx={bar}>
        {children}
      </Box>
      {overlay}
    </Box>
  );
}

export function PaneControlDockDivider() {
  const tokens = useUiTokens();
  return (
    <Box
      component="span"
      aria-hidden
      sx={{ width: "1px", height: uiSize(14), bgcolor: tokens.border.subtle, flexShrink: 0 }}
    />
  );
}
