import { tokenVar } from "../../themes/variables";
import { UI_FONT_FAMILY, UI_TYPE, UI_WEIGHT, uiSize } from "../../tokens/designTokens";

export type TooltipDensity = "compact" | "card";

/** The same surface for raw MuiTooltip and the Layer T wrapper. */
export function tooltipSurface(density: TooltipDensity) {
  return {
    backgroundColor: tokenVar("surface.elevated"),
    color: tokenVar("text.primary"),
    border: `1px solid ${tokenVar("border.default")}`,
    borderRadius: uiSize(density === "card" ? 8 : 6),
    boxShadow: tokenVar("shadow.overlay"),
    padding: density === "card" ? 0 : `${uiSize(4)} ${uiSize(8)}`,
    fontFamily: UI_FONT_FAMILY.ui,
    fontSize: UI_TYPE.xs,
    fontWeight: UI_WEIGHT.medium,
    lineHeight: 1.35,
    maxWidth: uiSize(density === "card" ? 340 : 280),
    boxSizing: "border-box",
    overflowWrap: "anywhere",
  } as const;
}

export const TOOLTIP_VIEWPORT_PADDING = { top: 8, right: 8, bottom: 36, left: 8 } as const;

/** The 36 CSS-px floor clears the default Status Bar. At larger font scales
 * use its actual height, not just the default geometry. Measured only
 * while a hint is opening/visible, never for resting anchors. */
export function tooltipViewportPadding() {
  const height =
    globalThis.document?.querySelector("[data-desktop-status-line]")?.getBoundingClientRect()
      .height ?? 0;
  return { ...TOOLTIP_VIEWPORT_PADDING, bottom: Math.max(36, height + 8) };
}

export function tooltipViewportModifiers(
  padding: { top: number; right: number; bottom: number; left: number } = TOOLTIP_VIEWPORT_PADDING,
) {
  // Popper 2's detectOverflow takes a padding value, not a callback.
  return [
    { name: "flip", options: { padding, rootBoundary: "viewport" } },
    {
      name: "preventOverflow",
      options: { padding, rootBoundary: "viewport", altAxis: true, tether: false },
    },
  ];
}

/** A tooltip paints above the current focus plane but below the always-live
 * Status Bar (whose slot is max(snackbar, layer-top) + 10). Never register
 * a tooltip as another plane in the focus stack. */
export function tooltipLayerZIndex(snackbar: number): string {
  return `calc(max(${snackbar}, var(--matrix-desktop-layer-top-z, 0)) + 1)`;
}
