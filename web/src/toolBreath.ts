import { cssTint, tokenVar, shadeVar } from "./ui/themes/variables";
import { type Theme } from "@mui/material/styles";
import { UI_MOTION } from "./ui/tokens/designTokens";
import { bottomEdgeLoadingSx } from "./thoughtSurface";
import { TRANSCRIPT_LEADING } from "./transcript/transcriptRowChrome";

// A tool card breathes while its call is in flight. Every animation here MUST
// stay off the compositor: iOS WebKit gives an element with a running opacity,
// transform or filter animation its own layer, and inside the column-reverse
// Transcript scroller that layer can be stranded when rows below change height.
// `background-color`, `background-position`, and `box-shadow` repaint in the
// ordinary flow, so they cannot strand. Never animate opacity, transform or
// filter here. Keyframe `matrix-tool-breath` is hoisted once in MuiCssBaseline.

// Smooth single-curve surface transition. Every status shares identical 2-layer
// box-shadow structure (2 drop shadows in light, 1 drop + 1 inset in dark) and
// avoids unregistered `color-mix()` CSS vars inside keyframes so iOS WebKit
// interpolates running -> settled without discrete flashes or double-paints.
const SURFACE_TRANSITION =
  `background-color ${UI_MOTION.fast}, border-color ${UI_MOTION.fast}, box-shadow ${UI_MOTION.fast}`;

/** The card's fill, plus its breathing while `running`. */
export function toolBreathSx(running: boolean, theme: Theme) {
  const fill = tokenVar("surface.panel");
  const dark = theme.palette.mode === "dark";
  const accentMix = `color-mix(in oklch, ${fill} ${dark ? 80 : 88}%, ${tokenVar("accent.solid")})`;
  return {
    bgcolor: fill,
    ...(running && {
      "--tool-fill": fill,
      "--tool-fill-dim": accentMix,
      animation: "matrix-tool-breath 1.6s ease-in-out infinite",
      animationPlayState: "inherit",
      "@media (prefers-reduced-motion: reduce)": {
        animation: "none",
        bgcolor: accentMix,
      },
    }),
  };
}

/** Leading kind-icon color for a collapsed transcript card.
 *  Always stays in the theme primary accent (even for pending/error/interrupted)
 *  so the left column reads as one consistent action-kind spine while the card
 *  tint and trailing status slot carry execution state. */
export function toolCardIconColor(_status: string, theme: Theme): string {
  return theme.palette.primary.main;
}

function cardShadow(
  dark: boolean,
  primaryShadow: string,
  secondaryLightShadow: string,
  insetDarkHighlight: string,
): string {
  return dark
    ? `${primaryShadow}, inset 0 1px 0 ${insetDarkHighlight}`
    : `${primaryShadow}, ${secondaryLightShadow}`;
}

export function toolAdverseTone(status: string): "error" | "warning" | undefined {
  if (status === "failed") return "error";
  if (status === "interrupted" || status === "cancelled") return "warning";
  return undefined;
}

/** Tonal surface and smooth running sheen for collapsed tool cards.
 *  Completed cards remain clean neutral paper (no green fill) so a tool-heavy
 *  transcript stays airy, while the unified trailing status slot carries
 *  loading / done / error / warning glyphs without horizontal shift. */
export function toolCardStatusSx(status: string, theme: Theme): Record<string, unknown> {
  const fill = tokenVar("surface.panel");
  const dark = theme.palette.mode === "dark";
  const accent = tokenVar("accent.solid");
  const neutralShadow = cardShadow(
    dark,
    dark ? `0 1px 3px ${cssTint(shadeVar(theme.palette.mode), 0.28)}` : "0 2px 7px color-mix(in oklch, var(--cb-text-primary) 3.2%, transparent)",
    "0 1px 2px color-mix(in oklch, var(--cb-text-primary) 4.5%, transparent)",
    "var(--cb-border-specular)",
  );
  const baseMotion = {
    // Reserve the perimeter in every state; the header padding accounts for it.
    border: `${TRANSCRIPT_LEADING.perimeter} solid transparent`,
    animation: "none",
    transition: SURFACE_TRANSITION,
    "@media (prefers-reduced-motion: reduce)": {
      animation: "none",
      transition: "none",
    },
  };

  if (status === "in_progress" || status === "pending") {
    const accentLight = tokenVar("accent.solidHover");
    const runningSurface = `color-mix(in oklch, ${fill} ${dark ? 86 : 88}%, ${accent})`;
    const runningShadow = cardShadow(
      dark,
      `0 2px 12px ${cssTint(accent, dark ? 0.24 : 0.14)}`,
      `0 1px 3px ${cssTint(accent, 0.09)}`,
      "color-mix(in oklch, var(--cb-text-primary) 8%, transparent)",
    );
    return {
      ...baseMotion,
      bgcolor: runningSurface,
      boxShadow: runningShadow,
      "@media (prefers-reduced-motion: reduce)": {
        animation: "none",
        transition: "none",
        bgcolor: runningSurface,
      },
      "&::after": {
        ...bottomEdgeLoadingSx(accent, accentLight, dark, { height: 11 }),
        animationDuration: "2.6s",
      },
    };
  }

  const adverse = toolAdverseTone(status);
  if (adverse) {
    return {
      ...baseMotion,
      bgcolor: tokenVar(`status.${adverse}.bg`),
      borderColor: tokenVar(`status.${adverse}.border`),
      backgroundImage: "none",
      boxShadow: neutralShadow,
    };
  }

  if (status === "completed") {
    return {
      ...baseMotion,
      bgcolor: fill,
      backgroundImage: "none",
      boxShadow: neutralShadow,
    };
  }

  // Unknown status: quiet theme-tinted surface without active sweep.
  const base = `color-mix(in oklch, ${fill} ${dark ? 93 : 95}%, ${accent})`;
  return {
    ...baseMotion,
    bgcolor: base,
    boxShadow: neutralShadow,
  };
}
