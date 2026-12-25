import { Box, Skeleton, type SxProps, type Theme } from "@mui/material";
import { createContext, type ReactNode, useContext, useEffect } from "react";
import { type LoadingSurfaceName, markPlaceholder } from "./loadingMarks";
import {
  UI_RADIUS,
  UI_SPACE,
  type UiIconSize,
  type UiRadiusTokens,
  type UiTone,
  uiSize,
} from "../tokens/designTokens";
import { LoadingMark } from "./StatusBadge";
import { Text } from "./layout";
import { useUiTokens } from "./useUiTokens";

/** Set inside a `LoadingSurface`, which already counts what it contains. */
const Counted = createContext(false);

/**
 * Names the place a placeholder stands in, for the flicker signals
 * (docs/ui-continuity.md). It draws nothing and holds no state. Pass the
 * reveal delay of a placeholder that mounts hidden, so that an unrevealed one
 * does not count as shown.
 */
export function LoadingSurface({
  name,
  delayMs = 0,
  children,
}: {
  name: LoadingSurfaceName;
  delayMs?: number | undefined;
  children: ReactNode;
}): React.JSX.Element {
  useEffect(() => markPlaceholder(name, delayMs), [name, delayMs]);
  return <Counted.Provider value={true}>{children}</Counted.Provider>;
}

export interface LoadingLineProps {
  label: string;
  paused?: boolean | undefined;
  size?: UiIconSize | undefined;
  tone?: UiTone | undefined;
  action?: ReactNode | undefined;
  sx?: SxProps<Theme> | undefined;
}

/** An inline wait caption; the caller owns any retry or continue action. */
export function LoadingLine({
  label,
  paused = false,
  size = "sm",
  tone = "accent",
  action,
  sx,
}: LoadingLineProps): React.JSX.Element {
  return (
    <Box
      sx={[
        {
          display: "inline-flex",
          alignItems: "center",
          flexWrap: "wrap",
          gap: uiSize(UI_SPACE.sm),
          minWidth: 0,
          maxWidth: "100%",
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    >
      <Box
        role="status"
        sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(UI_SPACE.xs), minWidth: 0 }}
      >
        {!paused && <LoadingMark size={size} tone={tone} decorative />}
        <Text role="caption" tone="secondary">
          {label}
        </Text>
      </Box>
      {action}
    </Box>
  );
}

const stillSweep = { animation: "none", width: "55%", opacity: 0.72 } as const;

export interface LoadingSweepBarProps {
  /** Omit when another visible status already describes the preparation. */
  label?: string | undefined;
  paused?: boolean | undefined;
  sx?: SxProps<Theme> | undefined;
}

/** Indeterminate preparation, not a measured percentage or a button spinner. */
export function LoadingSweepBar({
  label,
  paused = false,
  sx,
}: LoadingSweepBarProps): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Box
      role={label ? "progressbar" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
      data-mobile-css-animation=""
      sx={[
        {
          position: "relative",
          width: "100%",
          height: uiSize(3),
          flexShrink: 0,
          overflow: "hidden",
          borderRadius: `${UI_RADIUS.pill}px`,
          bgcolor: tokens.tones.accent.bg,
          "&::after": {
            content: '""',
            position: "absolute",
            inset: 0,
            width: "38%",
            borderRadius: "inherit",
            bgcolor: tokens.tones.accent.solid,
            animation: "matrix-loading-sweep 1.65s cubic-bezier(.4,0,.2,1) infinite",
            animationPlayState: "inherit",
            ...(paused ? stillSweep : {}),
          },
          "@media (prefers-reduced-motion: reduce)": { "&::after": stillSweep },
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    />
  );
}

interface SkeletonShapeProps {
  /** Design px, or a relative CSS width (e.g. "75%"). */
  width?: number | string | undefined;
  paused?: boolean | undefined;
  sx?: SxProps<Theme> | undefined;
}

type SkeletonTone = "neutral" | "accent";

function SkeletonShape({
  width = "100%",
  height,
  radius,
  tone = "neutral",
  paused = false,
  sx,
}: SkeletonShapeProps & {
  height: number;
  radius: keyof UiRadiusTokens;
  tone?: SkeletonTone | undefined;
}): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Skeleton
      aria-hidden
      variant="rounded"
      animation={paused ? false : "wave"}
      sx={[
        {
          width: typeof width === "number" ? uiSize(width) : width,
          height: uiSize(height),
          maxWidth: "100%",
          flexShrink: 0,
          bgcolor: tone === "accent" ? tokens.accent.softBg : tokens.surface.hover,
          borderRadius: `${UI_RADIUS[radius]}px`,
          "&::after": { animationPlayState: "inherit" },
          "@media (prefers-reduced-motion: reduce)": { "&::after": { animation: "none" } },
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    />
  );
}

const LINE_HEIGHT = { sm: 9, md: 11, lg: 14 } as const;

export interface SkeletonLineProps extends SkeletonShapeProps {
  size?: keyof typeof LINE_HEIGHT | undefined;
}

/** A text-sized placeholder, with restrained inset corners. */
export function SkeletonLine({ size = "md", ...props }: SkeletonLineProps): React.JSX.Element {
  return <SkeletonShape {...props} height={LINE_HEIGHT[size]} radius="inset" />;
}

export interface SkeletonBlockProps extends SkeletonShapeProps {
  /** Design px; converted to a root-relative height. */
  height?: number | undefined;
  radius?: keyof UiRadiusTokens | undefined;
  tone?: SkeletonTone | undefined;
}

/** An unloaded control, card, tile or message bubble. */
export function SkeletonBlock({
  height = 38,
  radius = "control",
  ...props
}: SkeletonBlockProps): React.JSX.Element {
  return <SkeletonShape {...props} height={height} radius={radius} />;
}

export interface SkeletonConversationTurn {
  /** Right-aligned user bubble instead of left-aligned assistant prose. */
  mine: boolean;
  lines: readonly string[];
}

// Abstract geometry only. A reader may supply its existing placeholder
// widths; this composition knows nothing about sessions or restore state.
const DEFAULT_TURNS: readonly SkeletonConversationTurn[] = [
  { mine: false, lines: ["88%", "74%", "46%"] },
  { mine: true, lines: ["52%"] },
  { mine: false, lines: ["92%", "81%", "63%", "38%"] },
  { mine: false, lines: ["71%", "54%"] },
  { mine: true, lines: ["36%"] },
  { mine: false, lines: ["86%", "69%", "44%"] },
  { mine: true, lines: ["48%"] },
  { mine: false, lines: ["90%", "77%", "51%"] },
  { mine: false, lines: ["68%", "41%"] },
  { mine: true, lines: ["42%"] },
  { mine: false, lines: ["84%", "62%"] },
  { mine: false, lines: ["93%", "70%", "47%"] },
];

export interface SkeletonConversationProps {
  turns?: readonly SkeletonConversationTurn[] | undefined;
  fadeEdge?: "top" | "bottom" | undefined;
  paused?: boolean | undefined;
  compact?: boolean | undefined;
  sx?: SxProps<Theme> | undefined;
}

/**
 * Inert conversation-shaped loading content. Its parent owns the reading
 * gutter, bounded space (if any), accessible status and loading lifecycle.
 * Without a faded edge it stands for the whole conversation, and counts as that
 * place unless a `LoadingSurface` around it names another one.
 */
export function SkeletonConversation({
  turns = DEFAULT_TURNS,
  fadeEdge,
  paused = false,
  compact = false,
  sx,
}: SkeletonConversationProps): React.JSX.Element {
  const whole = !useContext(Counted) && fadeEdge === undefined;
  useEffect(() => (whole ? markPlaceholder("conversation") : undefined), [whole]);
  const mask = fadeEdge
    ? `linear-gradient(to ${fadeEdge === "top" ? "bottom" : "top"}, transparent, var(--cb-text-primary) 18%)`
    : undefined;
  return (
    <Box
      aria-hidden
      sx={[
        {
          display: "flex",
          flexDirection: "column",
          justifyContent: fadeEdge === "top" ? "flex-end" : "flex-start",
          gap: uiSize(compact ? UI_SPACE.md : UI_SPACE.xl),
          width: "100%",
          minWidth: 0,
          minHeight: 0,
          overflow: "hidden",
          pointerEvents: "none",
          userSelect: "none",
          WebkitUserSelect: "none",
          maskImage: mask,
          WebkitMaskImage: mask,
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    >
      {turns.map((turn, index) =>
        turn.mine ? (
          <SkeletonBlock
            key={index}
            width={turn.lines[0] ?? "50%"}
            height={compact ? 28 : 38}
            radius="bubble"
            tone="accent"
            paused={paused}
            sx={{ maxWidth: "75%", alignSelf: "flex-end" }}
          />
        ) : (
          <Box
            key={index}
            sx={{
              display: "flex",
              flexDirection: "column",
              flexShrink: 0,
              gap: uiSize(compact ? UI_SPACE.xs : UI_SPACE.sm),
            }}
          >
            {turn.lines.map((width, line) => (
              <SkeletonLine key={line} width={width} size={compact ? "md" : "lg"} paused={paused} />
            ))}
          </Box>
        ),
      )}
    </Box>
  );
}
