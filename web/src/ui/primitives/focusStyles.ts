import { tokenVar } from "../themes/variables";
import { UI_BORDER, UI_FOCUS, UI_MOTION } from "../tokens/designTokens";

const { edge, itemEdge, halo } = UI_FOCUS;
const cushion = (color: string, opacity: number) =>
  `color-mix(in oklch, ${color} ${opacity}%, transparent)`;

/**
 * 3-Tier Hierarchical Native-Accent Focus:
 * - Floating modals/popups stay calm (quiet accent hairline + clean elevation,
 *   no competing neon halo around outer shells).
 * - Primary workspace panes (Prompt, Sessions, Transcript) carry a clear,
 *   tasteful native-accent perimeter frame + gentle inward aura.
 * - Active leaf items & controls carry the crisp luminous focal target ring.
 * All paints come from the live theme; no consumer mixes its own focus color.
 */
export function uiFocusSurfaceBoxShadow(shadowOverlay?: string): string {
  const rim = `0 0 0 1px ${cushion(edge, 14)}`;
  return shadowOverlay && shadowOverlay !== "none" ? `${rim}, ${shadowOverlay}` : rim;
}

export function uiFocusRegionBoxShadow(): string {
  return `inset 0 0 0 2px ${cushion(edge, 20)}, inset 0 0 6px 0 ${halo}`;
}

export function uiFocusModalPaneBoxShadow(): string {
  return `inset 0 0 0 1px ${cushion(edge, 14)}`;
}

export function uiFocusItemBoxShadow(clipSafe = false): string {
  const hairline = UI_BORDER.focusItem;
  return clipSafe
    ? `${hairline}, inset 0 0 0 2.5px ${cushion(itemEdge, 20)}, inset 0 0 5px 0 ${halo}`
    : `${hairline}, 0 0 0 2.5px ${cushion(itemEdge, 20)}, 0 0 5px 0 ${halo}`;
}

export function uiFocusControlBoxShadow(clipSafe = false): string {
  const inset = clipSafe ? "inset " : "";
  return `${inset}0 0 0 1px ${edge}, ${inset}0 0 0 2.5px ${cushion(edge, 20)}`;
}

/** Keep both edges of a focus transfer smooth. Additional paint properties
 * may transition with focus; layout properties must never participate. */
export function uiFocusTransition(...paint: readonly ("background-color" | "color")[]): string {
  return [UI_FOCUS.transition, ...paint.map((property) => `${property} ${UI_MOTION.fast}`)].join(
    ", ",
  );
}

/** Reserve real space around outer item shadows in scrolling popup lists.
 * This is a fixed physical gutter, just like the focus hairline. */
export const UI_FOCUS_ITEM_GUTTER = "8px";

function forcedOutline(inset: boolean) {
  return {
    "@media (forced-colors: active)": {
      outline: "2px solid Highlight",
      outlineOffset: inset ? "-2px" : "0px",
      boxShadow: "none",
    },
  } as const;
}

/** Floating surfaces always have a reserved 1px border. Keep outer modal/popup
 * shells calm so inner panes and the active leaf row hold visual priority. */
export function uiFocusSurfaceSx(focused = true, shadowOverlay = tokenVar("shadow.overlay")) {
  return {
    border: focused ? `1px solid ${cushion(edge, 42)}` : UI_BORDER.subtle,
    boxShadow: focused ? uiFocusSurfaceBoxShadow(shadowOverlay) : shadowOverlay,
    transition: UI_FOCUS.transition,
    "@media (forced-colors: active)": {
      borderColor: focused ? "Highlight" : undefined,
      boxShadow: "none",
    },
  } as const;
}

/** Quieter sub-pane focus inside a modal cockpit so nested panes never stack
 * three competing glowing boxes around the active list row. */
export function uiFocusModalPaneSx(focused = true, restingBorder = "transparent") {
  return {
    borderColor: focused ? cushion(edge, 48) : restingBorder,
    boxShadow: focused ? uiFocusModalPaneBoxShadow() : "none",
    outline: "none",
    transition: UI_FOCUS.transition,
    "@media (forced-colors: active)": {
      borderColor: focused ? "Highlight" : restingBorder,
      boxShadow: "none",
      outline: focused ? "2px solid Highlight" : "none",
      outlineOffset: "-2px",
    },
  } as const;
}

export function uiFocusModalPaneFrameSx(focused: boolean, restingBorder = "transparent") {
  return {
    content: '""',
    position: "absolute",
    inset: 0,
    boxSizing: "border-box",
    border: "1px solid transparent",
    borderRadius: "inherit",
    pointerEvents: "none",
    zIndex: 3,
    ...uiFocusModalPaneSx(focused, restingBorder),
  } as const;
}

/** Region paint assumes a reserved 1px border (usually on a paint-only
 * pseudo-element). The entire cushion and bloom are inward, never clipped
 * by a pane, splitter or viewport edge. */
export function uiFocusRegionSx(focused = true, restingBorder = "transparent") {
  return {
    borderColor: focused ? edge : restingBorder,
    boxShadow: focused ? uiFocusRegionBoxShadow() : "none",
    outline: "none",
    transition: UI_FOCUS.transition,
    "@media (forced-colors: active)": {
      borderColor: focused ? "Highlight" : restingBorder,
      boxShadow: "none",
      outline: focused ? "2px solid Highlight" : "none",
      outlineOffset: "-2px",
    },
  } as const;
}

/** The frame sits above opaque pane children and cannot capture a pointer
 * or change measurement. Keep the host non-scrolling. */
export function uiFocusRegionFrameSx(focused: boolean, restingBorder = "transparent") {
  return {
    content: '""',
    position: "absolute",
    inset: 0,
    boxSizing: "border-box",
    border: "1px solid transparent",
    borderRadius: "inherit",
    pointerEvents: "none",
    zIndex: 3,
    ...uiFocusRegionSx(focused, restingBorder),
  } as const;
}

/** Rows retain their geometry, including when a selected row becomes the
 * cursor. A scrollport with flush rows uses the wholly inset variant. */
export function uiFocusItemSx(clipSafe = false, focused = true) {
  return {
    outline: "none",
    boxShadow: focused ? uiFocusItemBoxShadow(clipSafe) : "none",
    transition: uiFocusTransition("background-color"),
    ...(focused ? forcedOutline(clipSafe) : {}),
  } as const;
}

/** A list with separate selection and cursor marks needs only the opaque
 * item edge. Tab focus and the virtual cursor share the same paint. */
export function uiFocusItemEdgeSx(focused: boolean) {
  const edge = { boxShadow: UI_BORDER.focusItem, ...forcedOutline(true) };
  return {
    ...uiFocusItemSx(true, false),
    ...(focused && edge),
    "&&:focus-visible, &&.Mui-focusVisible": edge,
  } as const;
}

/** Interactive controls have their own edge, not the stronger row edge.
 * Flush controls (tabs, rails and edge-to-edge strips) may paint inward. */
export function uiFocusControlSx(clipSafe = false) {
  return {
    outline: "none",
    boxShadow: uiFocusControlBoxShadow(clipSafe),
    ...forcedOutline(clipSafe),
  } as const;
}

/** Native keyboard focus, including ButtonBase's programmatic modality
 * class. Spread after hover styles so they cannot drop the halo transition.
 * A solid control keeps its contrast-bearing fill: the touch hover reset in
 * MUI also matches a keyboard-operated touchscreen laptop. */
export function uiFocusControlChromeSx(clipSafe = false, focusedBackground?: string) {
  return {
    transition: uiFocusTransition("background-color", "color"),
    "&&:focus-visible, &&.Mui-focusVisible": {
      ...uiFocusControlSx(clipSafe),
      ...(focusedBackground !== undefined && {
        backgroundColor: `${focusedBackground} !important`,
      }),
    },
  } as const;
}

/** Desktop shells also contain native controls and legacy MUI chrome.
 * Give those the same treatment without decorating editor internals.
 * More-specific item selectors and explicit clip-safe controls own their
 * own tier; the defaults do not introduce a focus target or selection. */
export function uiFocusDesktopControlsSx(cursorLive = true) {
  const controls =
    ":is(button, a[href], summary, [role='button'], [role='tab']):not(:where([data-ui-row] > button))";
  const fields =
    ":is(input:not([type='hidden']), textarea, select):not(:where(.MuiInputBase-root *, [data-ui-field] *, [data-input-picker-search] *, .cm-editor *))";
  return {
    // A resting default must not replace a component's other motion.
    [`& :where(${controls})`]: { transition: uiFocusTransition("background-color", "color") },
    [`& ${controls}:is(:focus-visible, .Mui-focusVisible)`]: uiFocusControlSx(),
    [`& :where(${fields})`]: { transition: UI_FOCUS.transition },
    [`& ${fields}:focus`]: uiFocusControlSx(),
    "& [data-input-picker-search]": { transition: uiFocusTransition("background-color") },
    "& [data-input-picker-search]:focus-within": {
      borderColor: "transparent",
      ...uiFocusControlSx(),
    },
    "& [data-desktop-field-cursor]:focus": {
      ...uiFocusControlSx(true),
      transition: UI_FOCUS.transition,
    },
    "& .MuiInputBase-root": { transition: UI_FOCUS.transition },
    "& .MuiInputBase-root.Mui-focused:not(:where([data-input-picker-search] *, [data-ui-field] *))":
      uiFocusControlSx(),
    "& .MuiOutlinedInput-root.Mui-focused .MuiOutlinedInput-notchedOutline": {
      borderWidth: 1,
      borderColor: "transparent",
    },
    // A type-to-filter list keeps focus on its input, with its cursor on
    // a different option. Unlike an ordinary selected option, this cursor
    // attribute describes the transient keyboard target.
    "& [data-ui-fuzzy-row][aria-selected='true'], & [data-modal-cursor='true']": uiFocusItemSx(
      true,
      cursorLive,
    ),
    // Legacy virtual cursors have explicit markers too. Do not confuse the
    // current branch/committed theme with the independently moving cursor.
    "& [data-lineage-cursor='true'] [data-lineage-row-card], & button[aria-pressed='true']:has([data-theme-swatch])":
      uiFocusItemSx(true, cursorLive),
    "& [data-lineage-current='true']:not([data-lineage-cursor='true']) [data-lineage-row-card]": {
      borderColor: "transparent",
      boxShadow: "none",
    },
    "& [role='tab'][aria-selected='true']:not(:focus-within)": {
      borderColor: "transparent",
      boxShadow: "none",
    },
  } as const;
}
