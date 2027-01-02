import { Box, ButtonBase, type SxProps, type Theme } from "@mui/material";
import type { ReactNode } from "react";
import {
  UI_FONT_FAMILY,
  UI_ICON,
  UI_ICON_STEPS,
  UI_MOTION,
  UI_RADIUS,
  UI_TYPE,
  UI_TYPOGRAPHY_VARIANTS,
  UI_WEIGHT,
  type UiIconSize,
  type UiTone,
  uiIconDesignPx,
  uiIconSize,
  uiSize,
} from "../tokens/designTokens";
import { useUiTokens } from "./useUiTokens";
// Render-time use only, so the StatusGlyph ↔ LoadingMark import cycle is inert.
import { type GlyphStatus, glyphStatusFromWord, StatusGlyph } from "./StatusGlyph";

// Rotation and pulse keyframes are hoisted once in MuiCssBaseline
// (loadingProgress.ts) so mounting additional size/tone variants never
// re-injects duplicate @keyframes rules via Emotion's StyleSheet.

export interface StatusDotProps {
  tone?: UiTone | undefined;
  pulse?: boolean | undefined;
  size?: UiIconSize | undefined;
  label?: string | undefined;
}

export function StatusDot({
  tone = "neutral",
  pulse = false,
  size = 7,
  label,
}: StatusDotProps): React.JSX.Element {
  const tokens = useUiTokens();
  const color = tokens.tones[tone].solid;
  return (
    <Box
      component="span"
      role={label ? "img" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
      data-mobile-css-animation={pulse ? "" : undefined}
      sx={{
        display: "inline-block",
        width: uiIconSize(size),
        height: uiIconSize(size),
        borderRadius: `${String(UI_RADIUS.pill)}px`,
        bgcolor: color,
        flexShrink: 0,
        boxShadow: tone !== "neutral" ? `0 0 0 ${uiSize(2)} ${tokens.tones[tone].bg}` : "none",
        ...(pulse
          ? {
              animation: "matrix-status-dot-pulse 1.8s ease-in-out infinite",
              animationPlayState: "inherit",
              "@media (prefers-reduced-motion: reduce)": { animation: "none" },
            }
          : {}),
      }}
    />
  );
}

export interface LoadingMarkProps {
  tone?: UiTone | undefined;
  size?: UiIconSize | undefined;
  label?: string | undefined;
  /** When a surrounding status row or glyph already supplies the name. */
  decorative?: boolean | undefined;
  /** The work is the one of the last contact, not of now. */
  still?: boolean | undefined;
}

/**
 * Unified compact loading glyph replacing legacy text "Working" chips.
 * Conveys live execution without inflating row height or reflowing text.
 */
export function LoadingMark({
  tone = "accent",
  size = "sm",
  label = "Running",
  decorative = false,
  still = false,
}: LoadingMarkProps): React.JSX.Element {
  const tokens = useUiTokens();
  const color = tokens.tones[tone].solid;
  return (
    <Box
      component="span"
      role={decorative ? undefined : "status"}
      aria-label={decorative ? undefined : label}
      aria-hidden={decorative || undefined}
      data-mobile-css-animation=""
      sx={{
        display: "inline-block",
        width: uiIconSize(size),
        height: uiIconSize(size),
        borderRadius: "50%",
        border: `${uiSize(1.75)} solid ${tokens.tones[tone].bg}`,
        borderTopColor: color,
        borderRightColor: color,
        flexShrink: 0,
        boxSizing: "border-box",
        contain: "layout style",
        transformOrigin: "center",
        animation: "matrix-loading-rotate 780ms linear infinite",
        animationPlayState: "inherit",
        "@media (prefers-reduced-motion: reduce)": { animation: "none" },
        ...(still ? { animation: "none" } : {}),
      }}
    />
  );
}

export interface StatusBadgeProps {
  label: string;
  /**
   * The lifecycle glyph this badge stands for. Pass it whenever the label is
   * a state, so glyph-vs-pill is the caller's explicit choice; a label that
   * is a known lifecycle word is still drawn as its glyph as a guard (L20).
   */
  glyph?: GlyphStatus | undefined;
  tone?: UiTone | undefined;
  icon?: ReactNode | undefined;
  dot?: boolean | undefined;
  loading?: boolean | undefined;
  mono?: boolean | undefined;
  /** Glyph size; the surrounding data badge leaves room for it. */
  size?: UiIconSize | undefined;
  sx?: SxProps<Theme> | undefined;
}

/**
 * Inert data pill consolidating legacy StatusChip, TaskChip, CallBadge,
 * StateChip, VerdictChip, EntryBadge, and ScheduleBadge.
 *
 * Badge rule (L20/L48): only data (versions, counts, sizes) keeps a pill.
 * A lifecycle word (`Done`, `Running`, `Failed`, `Queued`…) is drawn as its
 * `StatusGlyph` with the word as tooltip and accessible name, and an empty
 * label draws nothing — so a caller can never ship a word pill or a blank one.
 */
export function StatusBadge({
  label,
  glyph,
  tone = "neutral",
  icon,
  dot = false,
  loading = false,
  mono = false,
  size = "sm",
  sx,
}: StatusBadgeProps): React.JSX.Element | null {
  const tokens = useUiTokens();
  const palette = tokens.tones[tone];
  if (label.trim() === "" && !icon && !dot && !loading) return null;
  const lifecycle = glyph ?? glyphStatusFromWord(label);
  if (lifecycle) {
    return (
      <Box
        component="span"
        data-ui-status-badge={tone}
        sx={[
          { display: "inline-flex", alignItems: "center", flexShrink: 0 },
          ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
        ]}
      >
        <StatusGlyph status={lifecycle} label={label} size={size} />
      </Box>
    );
  }

  const iconPx = uiIconDesignPx(size);
  const compact = iconPx <= UI_ICON_STEPS[0];
  return (
    <Box
      component="span"
      data-ui-status-badge={tone}
      sx={[
        {
          display: "inline-flex",
          alignItems: "center",
          gap: uiSize(5),
          height: uiSize(Math.max(16, iconPx + 4.5)),
          px: compact ? uiSize(6) : uiSize(7),
          borderRadius: `${String(UI_RADIUS.inset)}px`,
          bgcolor: palette.bg,
          border: `1px solid ${palette.border}`,
          color: palette.fg,
          ...UI_TYPOGRAPHY_VARIANTS.chip,
          ...(mono ? { fontFamily: UI_FONT_FAMILY.mono } : {}),
          fontSize: compact ? UI_TYPE.xs : UI_TYPE.sm,
          letterSpacing: mono ? "0.01em" : "0.005em",
          fontVariantNumeric: "tabular-nums",
          whiteSpace: "nowrap",
          flexShrink: 0,
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    >
      {loading ? <LoadingMark tone={tone} size={size} label={label} /> : null}
      {!loading && dot ? <StatusDot tone={tone} size={6} /> : null}
      {!loading && icon ? (
        <Box
          component="span"
          sx={{
            display: "inline-flex",
            alignItems: "center",
            fontSize: uiIconSize(size),
            "& .MuiSvgIcon-root": { fontSize: "inherit" },
          }}
        >
          {icon}
        </Box>
      ) : null}
      <span>{label}</span>
    </Box>
  );
}

export interface TagProps {
  label: string;
  tone?: UiTone | undefined;
  selected?: boolean | undefined;
  leading?: ReactNode | undefined;
  trailing?: ReactNode | undefined;
  onClick?: (() => void) | undefined;
  onRemove?: (() => void) | undefined;
  ariaLabel?: string | undefined;
  sx?: SxProps<Theme> | undefined;
}

/**
 * Interactive tag/filter pill kept cleanly distinct from inert `StatusBadge`.
 */
export function Tag({
  label,
  tone = "neutral",
  selected = false,
  leading,
  trailing,
  onClick,
  onRemove,
  ariaLabel,
  sx,
}: TagProps): React.JSX.Element {
  const tokens = useUiTokens();
  const palette = selected ? tokens.tones.accent : tokens.tones[tone];

  const baseSx = {
    display: "inline-flex",
    alignItems: "center",
    gap: uiSize(5),
    height: uiSize(22),
    px: uiSize(8),
    borderRadius: `${String(UI_RADIUS.inset)}px`,
    bgcolor: selected ? tokens.accent.softBg : palette.bg,
    border: `1px solid ${selected ? tokens.accent.softBorder : palette.border}`,
    color: selected ? tokens.accent.fg : palette.fg,
    fontSize: UI_TYPE.sm,
    fontWeight: selected ? UI_WEIGHT.strong : UI_WEIGHT.medium,
    lineHeight: 1,
    whiteSpace: "nowrap",
    // Leading/trailing bare icons fit the tag without resizing composed slots.
    "& > .MuiSvgIcon-root": { fontSize: UI_ICON.sm },
    transition: `background-color ${UI_MOTION.fast}, border-color ${UI_MOTION.fast}`,
  };

  if (onClick && !onRemove) {
    return (
      <ButtonBase
        aria-label={ariaLabel ?? label}
        aria-pressed={selected}
        onClick={onClick}
        sx={[
          baseSx,
          {
            "@media (hover: hover)": {
              "&:hover": {
                bgcolor: selected ? tokens.accent.softBg : tokens.surface.hover,
                borderColor: tokens.border.strong,
              },
            },
          },
          ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
        ]}
      >
        {leading}
        <span>{label}</span>
        {trailing}
      </ButtonBase>
    );
  }

  return (
    <Box component="span" sx={[baseSx, ...(Array.isArray(sx) ? sx : sx ? [sx] : [])]}>
      {leading}
      {onClick ? (
        <ButtonBase onClick={onClick} sx={{ font: "inherit", color: "inherit" }}>
          {label}
        </ButtonBase>
      ) : (
        <span>{label}</span>
      )}
      {trailing}
      {onRemove ? (
        <ButtonBase
          aria-label={`Remove ${label}`}
          onClick={onRemove}
          sx={{
            ml: "2px",
            width: uiSize(16),
            height: uiSize(16),
            borderRadius: "4px",
            fontSize: UI_TYPE.sm,
            color: tokens.text.muted,
            "&:hover": { color: tokens.text.primary, bgcolor: tokens.surface.hover },
          }}
        >
          ×
        </ButtonBase>
      ) : null}
    </Box>
  );
}
