import { cssTint, tokenVar } from "../ui/themes/variables";
import { type Theme } from "@mui/material";
import type React from "react";
import type { Sortable } from "../useSortable";
import { memo } from "react";
import { desktopItemFocusBoxShadow, desktopListItemSx } from "../desktop/DesktopEmbeddedControl";
import { UI_RADIUS, uiSize } from "../ui/tokens/designTokens";

export const CURRENT_ROW_FILL = 0.12;
const DESKTOP_SIDEBAR_INDENT = 12;

// The attached-child row and its inline editor must agree on when the
// Peek slot reserves a second line.
export const SIDEBAR_CHILD_PEEK_WRAP_QUERY =
  "@container sidebar-child-row (max-width: calc(16em + 8px))";

/** Workspace rows use a fill, not an edge or a standing border. The cursor
 * ring is paint-only: opening a session and moving the cursor are independent.
 * The current row keeps the strongest fill, so a cursor that leaves it never
 * looks more selected than the session on screen. */
export function desktopInsetRowSx() {
  const focus = {
    bgcolor: tokenVar("element.selected"),
    outline: "none",
    boxShadow: desktopItemFocusBoxShadow,
    "@media (forced-colors: active)": { outline: "2px solid Highlight", outlineOffset: -2 },
  };
  const currentFocus = { ...focus, bgcolor: tokenVar("element.selectedHover") };
  return {
    border: 0,
    borderRadius: `${UI_RADIUS.inset}px`,
    minWidth: 0,
    bgcolor: "transparent",
    "&:hover": { bgcolor: tokenVar("element.hover") },
    "&&.Mui-selected, &&[data-desktop-current='true']": {
      bgcolor: tokenVar("element.selectedHover"),
    },
    "&&.Mui-selected:hover, &&[data-desktop-current='true']:hover": {
      bgcolor: tokenVar("element.selectedHover"),
    },
    "&:focus-within, &.Mui-focusVisible": focus,
    // The visible portal paints one inset perimeter around the expanded
    // union. Keep this actual row's content, geometry and containment;
    // remove only the redundant header paint at the joined edge.
    "&[data-sidebar-peek-joined]": {
      background: "var(--sidebar-peek-fill) !important",
      boxShadow: "none !important",
      outline: "none !important",
      // Cancel the workspace focus transition in the same paint. A
      // dissolving old shadow/tint would briefly leave a second frame.
      transition: "none !important",
      "&[data-sidebar-peek-joined='bottom']": {
        borderBottomLeftRadius: 0,
        borderBottomRightRadius: 0,
      },
      "&[data-sidebar-peek-joined='top']": {
        borderTopLeftRadius: 0,
        borderTopRightRadius: 0,
      },
    },
    "&&.Mui-selected:focus-within, &&[data-desktop-current='true']:focus-within": currentFocus,
    // The workspace-wide focus stylesheet also paints programmatically
    // focused rows. Keep its ring, but use the sidebar's selected fills.
    "[data-desktop-region='sessions.list'][data-desktop-focused='true'] &.MuiListItemButton-root[data-desktop-item]:focus":
      focus,
    "[data-desktop-region='sessions.list'][data-desktop-focused='true'] &.MuiListItemButton-root[data-desktop-item][data-desktop-current='true']:focus":
      currentFocus,
  };
}

export function sameRowDependencies(
  previous: readonly unknown[],
  next: readonly unknown[],
): boolean {
  return (
    previous.length === next.length &&
    previous.every((value, index) => Object.is(value, next[index]))
  );
}

export const SessionRowMemo = memo(
  function SessionRowMemo({
    render,
  }: {
    deps: readonly unknown[];
    equals?: (previous: readonly unknown[], next: readonly unknown[]) => boolean;
    render: () => React.JSX.Element;
  }): React.JSX.Element {
    return render();
  },
  (previous, next) => (next.equals ?? sameRowDependencies)(previous.deps, next.deps),
);

export interface SessionListRowStyles {
  ROW_END_PR: number | string;
  rowIndentSx: (depth: number, extraPl?: number, extraFinePl?: number) => Record<string, unknown>;
  flushRowSx: Record<string, unknown>;
  treeGuideSx: (depth: number) => Record<string, unknown>;
  dropHighlightSx: (highlight: "header" | "body" | null) => Record<string, unknown>;
  trashRowSx: (depth: number) => Record<string, unknown>;
}

export function buildSessionListRowStyles(
  desktop: boolean,
  mobileDrawer: boolean,
): SessionListRowStyles {
  const ROW_BASE_PL = mobileDrawer ? "0px" : "max(env(safe-area-inset-left), 4px)";
  const ROW_END_PR = desktop
    ? uiSize(6)
    : mobileDrawer
      ? 0
      : "max(env(safe-area-inset-right), 4px)";
  const INDENT_STEP = `calc(${ROW_BASE_PL} + 14px)`;
  const INDENT_FINE_STEP = 12;

  const rowIndentSx = (
    depth: number,
    extraPl = 0,
    extraFinePl = extraPl,
  ): {
    pl: string;
    ml: string;
    "@media (pointer: fine) and (hover: hover)": { pl: string; ml: string };
  } =>
    desktop
      ? {
          pl: uiSize(6 + extraPl),
          ml: uiSize(depth * DESKTOP_SIDEBAR_INDENT),
          "@media (pointer: fine) and (hover: hover)": {
            pl: uiSize(6 + extraPl),
            ml: uiSize(depth * DESKTOP_SIDEBAR_INDENT),
          },
        }
      : {
          pl: `calc(${ROW_BASE_PL} + ${String(extraPl)}px)`,
          ml: `calc(${String(depth)} * ${INDENT_STEP})`,
          "@media (pointer: fine) and (hover: hover)": {
            pl: `${String(extraFinePl)}px`,
            ml: `${String(depth * INDENT_FINE_STEP)}px`,
          },
        };

  const flushRowSx = desktop ? desktopInsetRowSx() : {};

  const treeGuideSx = (depth: number): Record<string, unknown> => {
    if (desktop || depth === 0) return {};
    const levels = Array.from({ length: depth }, (_, level) => level);
    return {
      "&::before": {
        content: '""',
        position: "absolute",
        top: 0,
        bottom: 0,
        left: `calc(-1 * ${String(depth)} * ${INDENT_STEP})`,
        right: 0,
        pointerEvents: "none",
        backgroundImage: (t: Theme) =>
          levels
            .map(() => `linear-gradient(${t.palette.divider}, ${t.palette.divider})`)
            .join(", "),
        backgroundSize: levels.map(() => "1px 100%").join(", "),
        backgroundRepeat: "no-repeat",
        backgroundPosition: levels
          .map((level) => `calc(${String(level)} * ${INDENT_STEP} + ${ROW_BASE_PL} + 14px) 0`)
          .join(", "),
        "@media (pointer: fine) and (hover: hover)": {
          left: `${String(-depth * INDENT_FINE_STEP)}px`,
          backgroundPosition: levels
            .map((level) => `${String(level * INDENT_FINE_STEP + 12)}px 0`)
            .join(", "),
        },
      },
    };
  };

  const dropHighlightSx = (highlight: "header" | "body" | null): Record<string, unknown> =>
    highlight === "header"
      ? {
          bgcolor: (_t: Theme) => cssTint(tokenVar("accent.solid"), 0.16),
          boxShadow: (_t: Theme) => `inset 0 0 0 1px ${cssTint(tokenVar("accent.solid"), 0.55)}`,
        }
      : highlight === "body"
        ? { bgcolor: (_t: Theme) => cssTint(tokenVar("accent.solid"), 0.07) }
        : {};

  const trashRowSx = (depth: number): Record<string, unknown> => ({
    ...(desktop && desktopListItemSx()),
    ...flushRowSx,
    ...treeGuideSx(depth),
    ...rowIndentSx(depth),
    pr: ROW_END_PR,
    "@media (pointer: fine) and (hover: hover)": {
      ...rowIndentSx(depth)["@media (pointer: fine) and (hover: hover)"],
      pr: 0,
      py: 0.25,
    },
  });

  return { ROW_END_PR, rowIndentSx, flushRowSx, treeGuideSx, dropHighlightSx, trashRowSx };
}

/** Unshifted Desktop rows never need the drag's identity or a zero transform.
 * The List supplies their gap transition while a drag is live. Mobile retains
 * its original inline transition and positioning. */
export function sidebarSortableStyle(
  sortable: Sortable,
  id: string,
  desktop: boolean,
): React.CSSProperties {
  const style = sortable.itemStyle(id);
  if (desktop && style.transform === "translateY(0px)") return {};
  return style;
}

export function sidebarSortableMemoKey(
  sortable: Sortable,
  id: string,
  desktop: boolean,
): string | undefined {
  if (sortable.draggingId === id) return "dragging";
  return sidebarSortableStyle(sortable, id, desktop).transform;
}
