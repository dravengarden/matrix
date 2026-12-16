import { type MatrixUiTokens, UI_MOTION } from "../tokens/designTokens";

/** The four hover tiers change paint only. The caller owns its fixed border
 * geometry, selected fill, pressed state and keyboard focus ring. */
function hoverPaint(paint: { bgcolor: string; color?: string; borderColor?: string }) {
  return {
    transition: `background-color ${UI_MOTION.instant}, border-color ${UI_MOTION.instant}, color ${UI_MOTION.instant}`,
    "@media (hover: hover)": {
      "&:hover:not(:disabled)": paint,
    },
  } as const;
}

export function uiHoverControl(
  tokens: MatrixUiTokens,
  tone: "neutral" | "primary" | "danger" | "warning" = "neutral",
  selected = false,
) {
  if (tone === "primary") {
    return hoverPaint({
      bgcolor: tokens.accent.solidHover,
      borderColor: tokens.accent.solidHover,
      color: tokens.accent.contrastText,
    });
  }
  if (tone === "danger" || tone === "warning") {
    const status = tokens.tones[tone === "danger" ? "error" : "warning"];
    return hoverPaint({
      bgcolor: `color-mix(in oklch, ${status.solid} 16%, ${status.bg})`,
      borderColor: status.solid,
      color: status.fg,
    });
  }
  return hoverPaint({
    bgcolor: selected ? tokens.element.selectedHover : tokens.surface.hover,
    borderColor: selected ? tokens.accent.softBorder : tokens.border.strong,
    color: selected ? tokens.accent.fg : tokens.text.primary,
  });
}

export function uiHoverGhost(tokens: MatrixUiTokens, selected = false) {
  return hoverPaint({
    bgcolor: selected ? tokens.element.selectedHover : tokens.surface.hover,
    color: selected ? tokens.accent.fg : tokens.text.primary,
  });
}

export function uiHoverRow(tokens: MatrixUiTokens, selected: boolean) {
  return hoverPaint({
    bgcolor: selected ? tokens.element.selectedHover : tokens.surface.hover,
    color: tokens.text.primary,
  });
}

export function uiHoverBadge(tokens: MatrixUiTokens, { clickable }: { clickable: boolean }) {
  return {
    cursor: clickable ? "pointer" : "default",
    ...hoverPaint({
      bgcolor: tokens.surface.hover,
      ...(clickable && { borderColor: tokens.border.strong }),
    }),
  } as const;
}
