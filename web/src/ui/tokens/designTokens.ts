/** Pure geometry tokens and the structured semantic colour view. */
import { CSS_TOKENS } from "../themes/variables";
import { resolvedTheme, THEMES, themeForAppearance } from "../themes/registry";
import type { ThemeTokens } from "../themes/types";

export type UiMode = "dark" | "light";

export type UiTone = "neutral" | "accent" | "info" | "success" | "warning" | "error";

export type UiDensity = "compact" | "comfortable" | "touch";

export interface UiRadiusTokens {
  /** Flush list/tree rows and edge-to-edge splits. */
  readonly flush: 0;
  /** Bubble tail and micro-indicator tags. */
  readonly tail: 3;
  /** Machined keycaps, inset tabs, compact badges, list rows, capsules. */
  readonly inset: 4;
  /** Standard buttons, fields, cards, workbench tiles, floating chips. */
  readonly control: 6;
  /** Raised panels, Decision bars, popovers, desktop modals. */
  readonly panel: 8;
  /** Transcript message bubbles and compact mobile composer card. */
  readonly bubble: 10;
  /** Named Mobile floating context island / top floating chip. */
  readonly island: 10;
  /** Raised Mobile detent sheets (restrained, never overly bubbly). */
  readonly sheet: 12;
  /** Named Mobile inset confirmation card. */
  readonly actionSheet: 12;
  /** Strictly reserved for tiny circular status dots and thin progress tracks. */
  readonly pill: 999;
}

export const UI_RADIUS: UiRadiusTokens = {
  flush: 0,
  tail: 3,
  inset: 4,
  control: 6,
  panel: 8,
  bubble: 10,
  island: 10,
  sheet: 12,
  actionSheet: 12,
  pill: 999,
};

/** Physical hairlines only. Compose complete focus treatments in focusStyles.ts
 * (UI_FOCUS), not by painting another local border or shadow. */
export const UI_BORDER = {
  subtle: "1px solid var(--cb-border-subtle)",
  default: "1px solid var(--cb-border-default)",
  strong: "1px solid var(--cb-border-strong)",
  focus: "1px solid var(--cb-border-focus)",
  focusItem: "inset 0 0 0 1px var(--cb-border-focusItem)",
  dashed: "1.5px dashed var(--cb-border-focus)",
} as const;

export const UI_SPACE = {
  xxs: 2,
  xs: 4,
  sm: 8,
  md: 12,
  lg: 16,
  xl: 24,
  xxl: 32,
} as const;

export const UI_TOUCH_TARGET = {
  /** Minimum physical target for frequent coarse-pointer actions (CSS px). */
  frequent: 44,
  /** Primary Mobile bottom navigation & Review workbench controls (CSS px). */
  primary: 48,
} as const;

/**
 * Desktop pointer hit targets (requirements L36), in design px: icon buttons
 * and chips reach at least `icon` (28) and rows at least `row` (32). A
 * control drawn smaller (the 24px chrome chip) extends its hit area with
 * `uiHitSlop` instead of growing — no layout change.
 */
export const UI_HIT_TARGET = { icon: 28, row: 32 } as const;

/**
 * Spread into a control's `sx`: an invisible frame that grows the hit area
 * of a `drawnPx`-tall control to `UI_HIT_TARGET.icon`. `both` grows every
 * side; `block` grows only top and bottom — for a control packed beside
 * another hit target in a tight row (a tab's close × next to its keycap),
 * where sideways slop would steal the neighbour's clicks.
 */
export function uiHitSlop(
  drawnPx: number,
  axis: "both" | "block" = "both",
): Record<string, unknown> {
  const slop = Math.max(0, (UI_HIT_TARGET.icon - drawnPx) / 2);
  if (slop === 0) return {};
  const grow = uiSize(-slop);
  return {
    position: "relative",
    "&::after": {
      content: '""',
      position: "absolute",
      ...(axis === "both" ? { inset: grow } : { top: grow, bottom: grow, left: 0, right: 0 }),
    },
  };
}

/**
 * Gap between a modal and the window edge, in CSS px. A viewport-level
 * limit (requirements L50): it does not follow the font scale, so a
 * workspace modal keeps the same breathing room at 50% and 100%.
 */
export const UI_VIEWPORT_MARGIN_PX = 24;

export const UI_MOTION = {
  instant: "90ms cubic-bezier(0.2, 0, 0, 1)",
  fast: "140ms cubic-bezier(0.2, 0, 0, 1)",
  sheet: "240ms cubic-bezier(0.32, 0.72, 0, 1)",
  armingMs: 400,
  asyncPressMinMs: 90,
  asyncSpinnerDelayMs: 180,
  asyncSpinnerMinMs: 280,
} as const;

/** Live semantic paint references shared by the four luminous focus tiers.
 * The halo is supplementary: the opaque edge carries the contrast. */
export const UI_FOCUS = {
  edge: CSS_TOKENS.border.focus,
  itemEdge: CSS_TOKENS.border.focusItem,
  halo: CSS_TOKENS.accent.focusHalo,
  transition: `border-color ${UI_MOTION.fast}, box-shadow ${UI_MOTION.fast}`,
} as const;

/**
 * Desktop root font size at the default font scale (16px × 0.65). Chrome is
 * authored in pixels *at this default*; `uiSize` turns them into scale-relative
 * lengths so every height, gap, icon, keycap and glyph scales with the user's
 * global font size together — text can never outgrow its control, nor float in
 * an oversized one (FOCUS.md "One sizing unit").
 */
export const UI_DEFAULT_ROOT_PX = 10.4;

/** A chrome length: `px` at the default font scale. Use the explicit UI unit
 * rather than the browser's (potentially minimum-font-size-clamped) rem. */
export function uiSize(px: number): string {
  return `calc(${String(Number((px / UI_DEFAULT_ROOT_PX).toFixed(4)))} * var(--matrix-ui-unit, var(--cowboy-ui-unit, 1rem)))`;
}

/** Functional glyphs, in design px at the default Desktop root font size. */
export const UI_ICON_STEPS = [11.5, 13.5, 15, 18, 22] as const;

const UI_ICON_PX = {
  xs: UI_ICON_STEPS[0],
  sm: UI_ICON_STEPS[1],
  md: UI_ICON_STEPS[2],
  lg: UI_ICON_STEPS[3],
  xl: UI_ICON_STEPS[4],
} as const;

export const UI_ICON = {
  xs: uiSize(UI_ICON_PX.xs),
  sm: uiSize(UI_ICON_PX.sm),
  md: uiSize(UI_ICON_PX.md),
  lg: uiSize(UI_ICON_PX.lg),
  xl: uiSize(UI_ICON_PX.xl),
} as const;

export type UiIconSize = keyof typeof UI_ICON | number;

export function uiIconSize(size: UiIconSize): string {
  return typeof size === "number" ? uiSize(size) : UI_ICON[size];
}

/** For parametric geometry (SVG viewBoxes and the inset of a running ring). */
export function uiIconDesignPx(size: UiIconSize): number {
  return typeof size === "number" ? size : UI_ICON_PX[size];
}

/**
 * The type scale, in px at the default font scale. Every Desktop chrome text and
 * keycap uses one of these steps; nothing smaller than `xs`.
 */
export const UI_TYPE_STEPS = [9.5, 10.5, 11.5, 12.5, 13.5, 15, 18, 22, 28] as const;

export const UI_TYPE = {
  /** Keycaps, counts inside chips. */
  xs: uiSize(9.5),
  /** Meta, micro labels, chip labels. */
  sm: uiSize(10.5),
  /** Captions, secondary UI text. */
  md: uiSize(11.5),
  /** Body UI text, controls. */
  base: uiSize(12.5),
  /** Row titles, emphasised controls, transcript body. */
  lg: uiSize(13.5),
  /** Pane / document sub-titles. */
  xl: uiSize(15),
  /** Document titles. */
  "2xl": uiSize(18),
  "3xl": uiSize(22),
  display: uiSize(28),
} as const;

/**
 * A type step expressed relative to its text context, for shared renderers
 * (Markdown, transcript rows) that also run on Mobile at other root sizes.
 * Inside a context set at `context` (Desktop transcript prose: `lg`) the
 * result lands exactly on `step`; elsewhere it keeps the same proportion.
 */
export function uiTypeEm(step: number, context: number = 13.5): string {
  return `${String(Number((step / context).toFixed(4)))}em`;
}

/**
 * Font weights. Desktop chrome uses only these four plus 700 for overline caps.
 * Legacy values map by range: <500 -> regular; 500-579 -> medium (list rows and
 * menu rows share one title weight); 580-669 -> strong (chips, active tabs,
 * emphasis); 670+ -> heading, except uppercase overline caps (700). `Text`
 * roles: title/section heading, body/caption/reading regular, micro/mono
 * medium, chip strong, overline 700.
 */
export const UI_WEIGHT = {
  /** Body text, prose, details, inputs. */
  regular: 450,
  /** List/menu row titles, chips' secondary text, mono values. */
  medium: 540,
  /** Chip labels, active tabs, emphasised values. */
  strong: 620,
  /** Titles, section headings, popover titles. */
  heading: 680,
  /** Uppercase overline captions only. */
  overline: 700,
} as const;

/**
 * The one chip / chrome-action label: ChromeAction, ChoiceMenu chips (every
 * tone), settings value controls. Monospace counts keep the same size.
 */
export const UI_CHIP_LABEL = { fontSize: UI_TYPE.sm, fontWeight: UI_WEIGHT.strong } as const;

export const UI_FONT_FAMILY = {
  ui: 'system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, "Noto Sans", sans-serif',
  reading: 'var(--matrix-reading-font, var(--cowboy-reading-font, "Source Serif 4", "Noto Serif SC", Georgia, serif))',
  mono: 'ui-monospace, "SF Mono", "JetBrains Mono", Menlo, Consolas, monospace',
} as const;

/** The semantic text roles, shared by Text and other chrome renderers. */
export const UI_TYPOGRAPHY_VARIANTS = {
  title: {
    fontFamily: UI_FONT_FAMILY.ui,
    fontSize: UI_TYPE.xl,
    fontWeight: UI_WEIGHT.heading,
    lineHeight: 1.3,
    letterSpacing: "-0.015em",
  },
  section: {
    fontFamily: UI_FONT_FAMILY.ui,
    fontSize: UI_TYPE.lg,
    fontWeight: UI_WEIGHT.heading,
    lineHeight: 1.35,
    letterSpacing: "-0.01em",
  },
  body: {
    fontFamily: UI_FONT_FAMILY.ui,
    fontSize: UI_TYPE.base,
    fontWeight: UI_WEIGHT.regular,
    lineHeight: 1.48,
  },
  reading: {
    fontFamily: UI_FONT_FAMILY.reading,
    fontSize: UI_TYPE.xl,
    fontWeight: UI_WEIGHT.regular,
    lineHeight: "var(--matrix-reading-line-height, var(--cowboy-reading-line-height, 1.6))",
  },
  caption: {
    fontFamily: UI_FONT_FAMILY.ui,
    fontSize: UI_TYPE.md,
    fontWeight: UI_WEIGHT.regular,
    lineHeight: 1.38,
  },
  micro: {
    fontFamily: UI_FONT_FAMILY.ui,
    fontSize: UI_TYPE.sm,
    fontWeight: UI_WEIGHT.medium,
    lineHeight: 1.25,
  },
  mono: {
    fontFamily: UI_FONT_FAMILY.mono,
    fontSize: UI_TYPE.md,
    fontWeight: UI_WEIGHT.medium,
    lineHeight: 1.4,
  },
  overline: {
    fontFamily: UI_FONT_FAMILY.ui,
    fontSize: UI_TYPE.xs,
    fontWeight: UI_WEIGHT.overline,
    lineHeight: 1.2,
    letterSpacing: "0.08em",
    textTransform: "uppercase",
  },
  chip: {
    fontFamily: UI_FONT_FAMILY.ui,
    ...UI_CHIP_LABEL,
    lineHeight: 1,
  },
} as const;

export interface UiTonePalette {
  readonly fg: string;
  readonly bg: string;
  readonly border: string;
  readonly solid: string;
  readonly solidText: string;
}

/** Legacy names are aliases, never a second source of colour. */
function toneView(tone: {
  fg: string;
  bg: string;
  border: string;
  solid: string;
  onSolid: string;
}): UiTonePalette {
  return { ...tone, solidText: tone.onSolid };
}

export function uiTokensFor(mode: UiMode, t: ThemeTokens = CSS_TOKENS) {
  return {
    ...t,
    mode,
    surface: { ...t.surface, hover: t.element.hover, selected: t.element.selected },
    accent: {
      ...t.accent,
      main: t.accent.solid,
      secondary: t.accent.fg,
      softBg: t.accent.bg,
      softBorder: t.accent.border,
      contrastText: t.accent.onSolid,
    },
    tones: {
      neutral: toneView(t.status.neutral),
      accent: toneView(t.accent),
      info: toneView(t.status.info),
      success: toneView(t.status.success),
      warning: toneView(t.status.warning),
      error: toneView(t.status.error),
    },
    radius: UI_RADIUS,
  };
}

export type MatrixUiTokens = ReturnType<typeof uiTokensFor>;

const TOKEN_VIEWS = { dark: uiTokensFor("dark"), light: uiTokensFor("light") };
export function uiTokenReferences(mode: UiMode): MatrixUiTokens {
  return TOKEN_VIEWS[mode];
}

/** Compatibility for the not-yet-migrated Storybook specimens. This no longer
 * derives colours from an accent seed; it selects a complete registered
 * theme by its concrete palette and returns its resolved values. Remove when
 * the parallel Drafts/Foundation picker migration lands. */
export interface TokenSeed {
  readonly mode: UiMode;
  readonly canvas: string;
  readonly paper: string;
  readonly primary: string;
  readonly secondary: string;
  readonly primaryContrastText: string;
  readonly textPrimary: string;
  readonly textSecondary: string;
}

export function resolveMatrixUiTokens(seed: TokenSeed): MatrixUiTokens {
  const def =
    THEMES.find(
      (theme) =>
        theme.appearance === seed.mode &&
        theme.palette.canvas === seed.canvas &&
        theme.palette.accent === seed.primary,
    ) ?? themeForAppearance(seed.mode);
  return uiTokensFor(seed.mode, resolvedTheme(def).nested);
}

/**
 * Allowlisted, plain-JSON theme subset safe to pass across a sandboxed
 * Widget / DOM App / MCP App bridge without exposing MUI or React internals.
 */
export interface SerializableGuestTheme {
  readonly mode: UiMode;
  readonly canvas: string;
  readonly panel: string;
  readonly border: string;
  readonly text: string;
  readonly textMuted: string;
  readonly accent: string;
  readonly success: string;
  readonly warning: string;
  readonly error: string;
  readonly info: string;
}

export function serializeGuestTheme(
  theme: import("../themes/types").ResolvedTheme,
): SerializableGuestTheme {
  const tokens = uiTokensFor(theme.appearance, theme.nested);
  return {
    mode: tokens.mode,
    canvas: tokens.surface.canvas,
    panel: tokens.surface.panel,
    border: tokens.border.subtle,
    text: tokens.text.primary,
    textMuted: tokens.text.secondary,
    accent: tokens.accent.main,
    success: tokens.tones.success.fg,
    warning: tokens.tones.warning.fg,
    error: tokens.tones.error.fg,
    info: tokens.tones.info.fg,
  };
}

/**
 * Single canonical thin scrollbar stylesheet applied across all Matrix panes,
 * code blocks, transcripts, sidebars, and modals (dark/light aware).
 */
export function buildUnifiedScrollbarStyles(
  tokens: MatrixUiTokens,
): Record<string, Record<string, string | number>> {
  const { thumb, thumbHover, track } = tokens.scrollbar;
  return {
    "*": {
      scrollbarWidth: "thin",
      scrollbarColor: `${thumb} ${track}`,
    },
    "*::-webkit-scrollbar": {
      width: "7px",
      height: "7px",
    },
    "*::-webkit-scrollbar-track": {
      background: track,
    },
    "*::-webkit-scrollbar-corner": {
      background: "transparent",
    },
    "*::-webkit-scrollbar-thumb": {
      backgroundColor: thumb,
      borderRadius: "999px",
      border: "2px solid transparent",
      backgroundClip: "content-box",
      minHeight: "28px",
      minWidth: "28px",
    },
    "*::-webkit-scrollbar-thumb:hover": {
      backgroundColor: thumbHover,
    },
    "*::-webkit-scrollbar-thumb:active": {
      backgroundColor: thumbHover,
    },
    "[data-ui-tab-track]": {
      scrollbarWidth: "none",
    },
    "[data-ui-tab-track]::-webkit-scrollbar": {
      display: "none",
    },
  };
}
