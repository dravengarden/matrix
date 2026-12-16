// Desktop's region/keyboard ownership projection of the shared focusStyles.
//
// Every Desktop workspace region — Sessions, collapsed Sessions rail, Prompt
// Composer / Draft, Plan, Queue, Drafts, Calls, Conversation, Explore Page
// Index, Review Navigator / Document / Inspector, Tasks Roster / Reader, and
// Top Bar — shares ONE paint-only perimeter frame primitive (`::after` overlay
// with `inset: 0; pointer-events: none`).
//
// Invariants:
//   1. Zero layout shift: focus transitions never toggle border-width,
//      padding, margin, or box dimensions.
//   2. Universal coverage: zero `:not(...)` exclusions for workspace regions.
//   3. Scroll stability: every `[data-desktop-region]` is a non-scrolling
//      frame host so its `::after` perimeter stays pinned to the region
//      viewport while inner lists, transcripts, or editors scroll.
//   4. Layered hierarchy: crisp hairline + outline cushion + optical bloom
//      (shared region/item/control tiers), with a calm pane header indicator.

import { cssTint, tokenVar, shadeVar } from "../ui/themes/variables";
import { type Theme } from "@mui/material";
import { desktopFocusBoundary, desktopFocusFill } from "../theme";
import { UI_RADIUS } from "../ui/tokens/designTokens";
import { TRANSCRIPT_LEADING } from "../transcript/transcriptRowChrome";
import {
  uiFocusControlBoxShadow,
  uiFocusControlSx,
  uiFocusDesktopControlsSx,
  uiFocusItemBoxShadow,
  uiFocusItemSx,
  uiFocusModalPaneSx,
  uiFocusRegionBoxShadow,
  uiFocusRegionFrameSx,
  uiFocusRegionSx,
  uiFocusSurfaceSx,
  uiFocusTransition,
} from "../ui/primitives/focusStyles";

/** Opaque restrained primary-mixed accent edge so the perimeter stays calm and
 *  understated while remaining immediately discernible over white canvases,
 *  shaded headers, companion rails, and dark editor backgrounds. */
export function desktopFocusEdgeColor(theme: Theme): string {
  return desktopFocusBoundary(theme);
}

/** Opaque primary-mixed accent edge for focused Desktop items/rows — one notch
 *  crisper than `desktopFocusEdgeColor` so the active cursor reads clearly
 *  inside a focused region (including over selected-row fills) without harsh
 *  full-saturation chrome. */
export function desktopItemFocusEdgeColor(_theme: Theme): string {
  return tokenVar("border.focusItem");
}

/** Legacy sx callback for the shared, clip-safe item tier. Most workspace
 * lists fill their scrollports; padded cards opt into the outer halo directly. */
export function desktopItemFocusBoxShadow(_theme: Theme): string {
  return uiFocusItemBoxShadow(true);
}

/** Whisper-soft inner bloom tint paired with the pixel-snapped 1px perimeter
 *  border so active focus reads calmly without a harsh solid band. */
export function desktopFocusHaloColor(_theme: Theme): string {
  return tokenVar("accent.focusHalo");
}

/** Paint-only feathered inset glow paired with the 1px ::after border. */
export function desktopRegionFocusBoxShadow(_theme: Theme): string {
  return uiFocusRegionBoxShadow();
}

/** Subtle surface lift for bounded auxiliary cards (Plan, Queue, Drafts,
 *  Calls) while they own region focus. Writing/reading canvases stay pure. */
export function desktopAuxRegionFocusBg(_theme: Theme): string {
  return tokenVar("accent.focusFill");
}

/** Shared control / card focus ring aligned with the region perimeter palette. */
export function desktopControlFocusRing(_theme: Theme): string {
  return uiFocusControlBoxShadow();
}

// Option A single-region pane perimeter promotion:
// When a pane with a PaneHeader (Prompt, Conversation) or rail header
// (collapsed Sessions rail) owns focus AND contains only ONE visible region
// (not `[hidden]`, not inside `[hidden]`, and not `:empty`), promote the
// shared paint-only `::after` frame onto the outer `[data-desktop-pane]` so
// the header sits seamlessly inside the highlight with zero double seam below
// it. Multi-region panes (Review split, Tasks split, Prompt with Plan/Queue/
// Drafts) keep the perimeter tightly on the focused sub-region.
const VISIBLE_FOCUSED_REGION =
  "[data-desktop-region][data-desktop-focused='true']:not([hidden]):not([hidden] *):not(:empty)";
const VISIBLE_UNFOCUSED_REGION =
  "[data-desktop-region]:not([data-desktop-focused='true']):not([hidden]):not([hidden] *):not(:empty)";
export const PROMOTABLE_DESKTOP_PANE_SELECTOR =
  "& [data-desktop-pane]:not([data-desktop-region]):has(> [data-desktop-pane-header], > [data-desktop-sessions-rail-head])";
export const PROMOTED_DESKTOP_PANE_SELECTOR = `${PROMOTABLE_DESKTOP_PANE_SELECTOR}[data-desktop-pane-focused='true']:has(${VISIBLE_FOCUSED_REGION}):not(:has(${VISIBLE_UNFOCUSED_REGION}))`;

const PERIMETER_AFTER_BASE = uiFocusRegionFrameSx(false);
const PERIMETER_AFTER_FOCUSED = uiFocusRegionSx();
const COVERED_WORKSPACE =
  "html[data-desktop-overlay-active]:not([data-desktop-overlay-active='']) &[data-desktop-workspace-root]";
const OUTSIDE_LAYER =
  ":not(:where([data-ui-exclusive-layer], [data-ui-exclusive-layer] *, [data-desktop-focus-layer] *, [role='dialog'] *, [role='menu'] *))";

/** Unboxed transcript records need a little clearance inside the focus edge.
 * Keep their resting geometry stable, and keep Mobile's caption rows dense. */
export const TRANSCRIPT_INLINE_FOCUS_SURFACE_SX = {
  px: TRANSCRIPT_LEADING.inset,
  "[data-desktop-item] &": {
    py: 0.5,
    borderRadius: `${UI_RADIUS.control}px`,
  },
} as const;

const TRANSCRIPT_FOCUS_SURFACE = ":is([data-transcript-focus-surface], [data-transcript-message-body])";

function transcriptSurfacePaintSx(active: boolean): Record<string, unknown> {
  return {
    ...uiFocusItemSx(true, active),
    // Cards have a loading sweep (::after, zIndex 0) and content above it.
    // An inset shadow on their background can disappear behind either.
    // Move the same paint onto the card's own inward overlay above both;
    // don't change clipping, status animation, hit testing or geometry.
    "&[data-transcript-focus-surface]": {
      ...uiFocusItemSx(true, false),
      position: "relative",
      "&::before": {
        content: '""',
        position: "absolute",
        inset: 0,
        boxSizing: "border-box",
        borderRadius: "inherit",
        pointerEvents: "none",
        zIndex: 2,
        ...uiFocusItemSx(true, active),
      },
    },
  };
}

/** Reader-marked items (`data-reader-focused-message`) use the same clip-safe
 * visual-surface paint as DOM-focused transcript rows, never boxing the padded
 * row wrapper or painting a background wash across inter-row whitespace. */
export function transcriptReaderCursorSx(active: boolean): Record<string, unknown> {
  const surface = TRANSCRIPT_FOCUS_SURFACE;
  const rowWithSurface = `&& [data-reader-focused-message="true"]:has(${surface})`;
  return {
    [`&& [data-reader-focused-message="true"]:not(:has(${surface}))`]: {
      ...uiFocusItemSx(true, active),
      borderRadius: `${UI_RADIUS.control}px`,
    },
    [rowWithSurface]: {
      outline: "none",
      boxShadow: "none",
      bgcolor: "transparent",
    },
    [`${rowWithSurface} ${surface}`]: transcriptSurfacePaintSx(active),
  };
}

function transcriptItemFocusSx() {
  const surface = TRANSCRIPT_FOCUS_SURFACE;
  const itemWithSurface = `[data-desktop-item]:has(${surface})`;
  const focusedItem = `& [data-desktop-region='conversation.transcript'][data-desktop-focused='true'] ${itemWithSurface}:is(:focus, :focus-visible)`;
  const keyboardItem = `& ${itemWithSurface}:focus-visible`;
  const activeTranscriptItem =
    "[data-desktop-transcript-scroller] [data-desktop-item]:is(:focus, :focus-visible, [data-reader-focused-message='true'])";
  return {
    // Even records without a dedicated surface must fit within the scrollport.
    [`& [data-desktop-transcript-scroller] [data-desktop-item]:not(:has(${surface})):is(:focus, :focus-visible)`]: {
      ...uiFocusItemSx(true),
      borderRadius: `${UI_RADIUS.control}px`,
    },
    // Keep the keyboard cursor on the padded row, but paint on the actual
    // card/bubble, never in the vertical whitespace between transcript items.
    [`${focusedItem}, ${keyboardItem}`]: {
      outline: "none",
      boxShadow: "none",
      bgcolor: "transparent",
    },
    [`${focusedItem} ${surface}, ${keyboardItem} ${surface}`]: transcriptSurfacePaintSx(true),
    // Soften the outer Conversation pane perimeter while an inner transcript
    // item owns focus so a full-width assistant card never shows two competing
    // bright focus frames 8px apart.
    [`${PROMOTED_DESKTOP_PANE_SELECTOR}:has(${activeTranscriptItem})::after`]:
      uiFocusModalPaneSx(),
    [`& [data-desktop-region='conversation.transcript'][data-desktop-focused='true']:has(${activeTranscriptItem})::after`]:
      uiFocusModalPaneSx(),
    [`${COVERED_WORKSPACE} ${itemWithSurface}${OUTSIDE_LAYER}:is(:focus, :focus-visible) ${surface}`]: {
      ...uiFocusItemSx(true, false),
      "&[data-transcript-focus-surface]::before": uiFocusItemSx(true, false),
    },
  };
}

/** Root Desktop focus stylesheet mounted on the main Session workspace
 *  (`App.tsx`), standalone Draft workspace (`DraftWorkspace.tsx`), and
 *  portaled modal workspaces (`DesktopModal.tsx`). */
export function desktopFocusRootSx(currentRowFill = 0.07): Record<string, unknown> {
  return {
    ...uiFocusDesktopControlsSx(),
    // Tier 1: Universal paint-only perimeter frame on EVERY Desktop region.
    // Zero perimeter exclusions — every region paints the exact same `::after`
    // overlay; inset overlays keep `position: absolute` via host attribute.
    "& [data-desktop-region]": {
      position: "relative",
      outline: "none",
      transition: "background-color 120ms ease",
      "&[data-desktop-region-position='absolute']": {
        position: "absolute",
      },
      "&::after": PERIMETER_AFTER_BASE,
    },
    "& [data-desktop-region][data-desktop-focused='true']::after": PERIMETER_AFTER_FOCUSED,
    // Single-region panes promote the identical paint-only `::after` perimeter
    // onto the outer pane (enclosing its PaneHeader) and clear the inner region
    // overlay so no double seam forms directly below the header divider.
    [PROMOTABLE_DESKTOP_PANE_SELECTOR]: {
      position: "relative",
      "&::after": PERIMETER_AFTER_BASE,
    },
    [`${PROMOTED_DESKTOP_PANE_SELECTOR}::after`]: PERIMETER_AFTER_FOCUSED,
    [`${PROMOTED_DESKTOP_PANE_SELECTOR} [data-desktop-region][data-desktop-focused='true']::after`]:
      uiFocusRegionSx(false),
    // Bounded Prompt auxiliary docks add a calm surface lift beneath the
    // shared perimeter frame so they separate softly inside stacked/companion
    // columns without altering layout.
    "& [data-desktop-region='prompt.queued'][data-desktop-focused='true'], & [data-desktop-region='prompt.draft'][data-desktop-focused='true']":
      {
        bgcolor: desktopAuxRegionFocusBg,
      },
    "& [data-desktop-region='prompt.plan'][data-desktop-focused='true'] > [data-desktop-plan-surface]":
      {
        bgcolor: desktopAuxRegionFocusBg,
      },
    // The full-height Composer delegates its perimeter focus cue to the shared
    // region `::after` overlay; suppress native browser focus rings.
    "& [data-desktop-region='prompt.composer']:focus-visible": {
      outline: "none",
      boxShadow: "none",
    },
    // Tier 2: Calm, symmetrical pane-header grounding across Sessions, Prompt,
    // and Conversation — text elevation + shared 6px dot, zero harsh top bars.
    "& [data-desktop-pane] > [data-desktop-pane-header]": {
      color: "text.secondary",
      bgcolor: (t: Theme) =>
        cssTint(shadeVar(t.palette.mode), t.palette.mode === "dark" ? 0.14 : 0.022),
      boxShadow: "none",
      transition: "background-color 140ms ease, color 140ms ease",
    },
    "& [data-desktop-pane][data-desktop-pane-focused='true'] > [data-desktop-pane-header]": {
      color: "text.primary",
      bgcolor: "background.default",
      boxShadow: "none",
    },
    "& [data-desktop-pane][data-desktop-pane-focused='true'] > [data-desktop-pane-header] [data-desktop-pane-dot]":
      {
        opacity: 1,
      },
    // Top Bar combines the shared perimeter frame with a quiet fill while
    // keeping `color="inherit"` children neutral until individually focused.
    "& [data-desktop-region='topbar.controls'][data-desktop-focused='true']": {
      bgcolor: desktopFocusFill,
      boxShadow: "none",
    },
    // The unified Cockpit top bar exposes global leader shortcuts on its own
    // controls and never paints a full-width purple focus frame or tint fill.
    "& [data-cockpit-topbar][data-desktop-focused='true']": {
      bgcolor: tokenVar("surface.subtle"),
      boxShadow: "none",
    },
    "& [data-cockpit-topbar][data-desktop-focused='true']::after": uiFocusRegionSx(false),
    "& [data-desktop-region='topbar.controls'][data-desktop-focused='true'] [data-desktop-item]:focus":
      {
        ...uiFocusControlSx(true),
        bgcolor: (t: Theme) =>
          cssTint(tokenVar("accent.solid"), t.palette.mode === "dark" ? 0.14 : 0.1),
      },
    // Unified clip-safe item cursor inside scrollable regions. Keep the
    // transition on the resting row so both ends of a focus transfer fade.
    "& [data-desktop-item]": { transition: uiFocusTransition("background-color") },
    "& [data-desktop-item]:is([data-desktop-current='true'], [aria-selected='true'], .Mui-selected):not(:focus-within)":
      { borderColor: "transparent", boxShadow: "none" },
    "& [data-desktop-item]:focus-visible[data-slot-target-reach='reachable']": {
      ...uiFocusItemSx(true),
    },
    "& [data-desktop-item]:focus-visible": {
      ...uiFocusItemSx(true),
      bgcolor: (t: Theme) =>
        cssTint(tokenVar("accent.solid"), t.palette.mode === "dark" ? 0.12 : 0.08),
    },
    ...transcriptItemFocusSx(),
    // These virtual cursors retain native focus on a search field.
    "& [data-message-jump-popover]": uiFocusSurfaceSx(),
    "& [data-message-jump-entry][aria-selected='true'], & [data-desktop-region='cockpit.artifact'][data-desktop-focused='true'] [data-artifact-file-option][aria-selected='true']":
      uiFocusItemSx(true),
    // Unlike list rows, work tabs and their overflow trigger are controls.
    "& :is([data-desktop-tab], [data-desktop-tabs-overflow-menu]):focus-visible": {
      ...uiFocusControlSx(true),
    },
    // Session selection and keyboard focus stay distinct: the filled row is
    // the open session, while j/k moves a keyboard cursor that l/Enter opens.
    // MUI's :focus-visible is not retained reliably across programmatic
    // focus() on macOS, so draw the cursor from real DOM :focus while Sessions
    // owns focus.
    "& [data-desktop-region='sessions.list'][data-desktop-focused='true'] [data-desktop-item]:focus":
      {
        ...uiFocusItemSx(true),
        bgcolor: (t: Theme) =>
          cssTint(tokenVar("accent.solid"), t.palette.mode === "dark" ? 0.08 : 0.05),
        "& .matrix-session-grip": {
          color: "primary.main",
        },
        "& .matrix-session-shortcut": {
          opacity: "1 !important",
        },
      },
    "& [data-desktop-region='sessions.list'][data-desktop-focused='true'] [data-desktop-item][data-desktop-current='true']:focus":
      {
        bgcolor: (_t: Theme) => cssTint(tokenVar("accent.solid"), currentRowFill + 0.04),
        ...uiFocusItemSx(true),
      },
    "& [data-desktop-region='sessions.list'][data-desktop-pinned='true'] [data-desktop-item][data-desktop-pin-active='true']:focus":
      {
        bgcolor: (_t: Theme) => cssTint(tokenVar("accent.solid"), 0.105),
        ...uiFocusItemSx(true),
      },
    // The workspace remembers its cursor when a popup/leader/modal takes
    // the keys. Retained focus is not the live halo; an inline popup still
    // paints its own focus treatment.
    [`${COVERED_WORKSPACE} :is([data-desktop-region], [data-ui-focus-frame])[data-desktop-focused='true']${OUTSIDE_LAYER}::after`]:
      uiFocusRegionSx(false),
    [`${PROMOTED_DESKTOP_PANE_SELECTOR.replace("&", COVERED_WORKSPACE)}::after`]:
      uiFocusRegionSx(false),
    [`${COVERED_WORKSPACE} :is([data-desktop-item], [data-desktop-field-cursor], button, a[href], [role='button'], [role='tab'])${OUTSIDE_LAYER}:is(:focus, :focus-visible, .Mui-focusVisible)`]:
      uiFocusItemSx(true, false),
  };
}
