import {
  CheckCircleOutline,
  CloseRounded,
  ErrorOutline,
  InfoOutlined,
  RuleOutlined,
  WarningAmber,
} from "@mui/icons-material";
import { Box, Stack, type SxProps, type Theme } from "@mui/material";
import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Action } from "../primitives/Action";
import type { KeycapState } from "../primitives/Keycap";
import type { KeyScopeKind } from "../primitives/KeyScope";
import { useUiTokens } from "../primitives/useUiTokens";
import {
  type MatrixUiTokens,
  UI_FONT_FAMILY,
  UI_ICON,
  UI_RADIUS,
  UI_TYPE,
  UI_WEIGHT,
  uiSize,
} from "../tokens/designTokens";
import { cssTint, tokenVar } from "../themes/variables";
import { LayerTTooltip } from "../tooltip/LayerTTooltip";
import { TOAST_MAX_WIDTH } from "./toastPlacement";

export type ToastVariant = "error" | "warning" | "info" | "success" | "action" | "approval";
type DataAttributes = { readonly [key: `data-${string}`]: string | boolean | undefined };

export interface ToastAction {
  /** Stable when a pending/toggle action changes its label. */
  id?: string | undefined;
  label: string;
  onClick: () => void;
  kind?: "primary" | "secondary" | "dismiss" | undefined;
  icon?: ReactNode;
  shortcut?: string | undefined;
  shortcutState?: KeycapState | undefined;
  shortcutScope?: KeyScopeKind | undefined;
  ariaLabel?: string | undefined;
  disabled?: boolean | undefined;
  pending?: boolean | undefined;
  iconOnly?: boolean | undefined;
  /** Host command dispatch markers; a programmatic click on this marker is
   * equivalent to pressing the button. No new global keys are installed. */
  attributes?: DataAttributes | undefined;
}

export interface ToastSurfaceProps {
  variant: ToastVariant;
  title: string;
  detail?: ReactNode;
  body?: ReactNode;
  icon?: ReactNode;
  actions?: readonly ToastAction[] | undefined;
  /** A producer owns resolution, not the timeout. Explicit dismissal (if
   * supplied) is still possible. */
  persistent?: boolean | undefined;
  durationMs?: number | undefined;
  onDismiss?: (() => void) | undefined;
  /** Determinate percentage, 0–100. */
  progress?: number | undefined;
  /** Diagnostic metadata, not user-facing headline copy. */
  metadata?: string | undefined;
  tooltip?: ReactNode;
  attributes?: DataAttributes | undefined;
  /** Preserve existing announcement contracts; errors default to alert. */
  role?: "alert" | "status" | undefined;
  sx?: SxProps<Theme> | undefined;
}

export function toastTone(variant: ToastVariant, tokens: MatrixUiTokens) {
  switch (variant) {
    case "error":
    case "warning":
    case "success":
      return tokens.tones[variant];
    default:
      return tokens.tones.accent;
  }
}

function ToastIcon({ variant }: { variant: ToastVariant }) {
  switch (variant) {
    case "error":
      return <ErrorOutline />;
    case "warning":
      return <WarningAmber />;
    case "success":
      return <CheckCircleOutline />;
    case "action":
    case "approval":
      return <RuleOutlined />;
    case "info":
      return <InfoOutlined />;
  }
}

export function toastWashOpacity(mode: MatrixUiTokens["mode"]): number {
  return mode === "dark" ? 0.14 : 0.08;
}

/** A transient notice starts again when interaction ends. Unlike a Snackbar,
 * it does not claim global Escape/click-away (a modal or editor may own it).
 * Key the surface by the producer's event id to restart a repeated notice. */
function useToastLifetime({ persistent, durationMs, onDismiss }: ToastSurfaceProps) {
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const [windowActive, setWindowActive] = useState(true);
  const dismiss = useRef(onDismiss);
  useLayoutEffect(() => {
    dismiss.current = onDismiss;
  }, [onDismiss]);
  const timed = !persistent && durationMs !== undefined && onDismiss !== undefined;
  useEffect(() => {
    if (!timed) return;
    // A persistent/busy notice may have missed a focus event while untimed.
    setWindowActive(true);
    const pause = () => setWindowActive(false);
    const resume = () => setWindowActive(true);
    window.addEventListener("blur", pause);
    window.addEventListener("focus", resume);
    return () => {
      window.removeEventListener("blur", pause);
      window.removeEventListener("focus", resume);
    };
  }, [timed]);
  useEffect(() => {
    if (!timed || hovered || focused || !windowActive) return;
    const timer = globalThis.setTimeout(() => dismiss.current?.(), durationMs);
    return () => globalThis.clearTimeout(timer);
  }, [timed, durationMs, hovered, focused, windowActive]);
  return {
    onMouseEnter: () => setHovered(true),
    onMouseLeave: () => setHovered(false),
    onFocus: () => setFocused(true),
    onBlur: (event: React.FocusEvent<HTMLElement>) => {
      if (!event.currentTarget.contains(event.relatedTarget)) setFocused(false);
    },
  };
}

function ToastActionButton({
  action,
  tone,
  inline = false,
}: {
  action: ToastAction;
  tone: ReturnType<typeof toastTone>;
  inline?: boolean;
}) {
  const tintedPrimary = inline && action.kind === "primary";
  const button = (
    <Action
      variant={
        action.kind === "primary" ? "primary" : action.kind === "dismiss" ? "ghost" : "secondary"
      }
      icon={action.icon}
      iconOnly={action.iconOnly}
      ariaLabel={action.ariaLabel ?? action.label}
      shortcut={action.shortcut}
      shortcutState={action.shortcutState}
      shortcutScope={action.shortcutScope}
      disabled={action.disabled}
      pending={action.pending}
      onClick={action.onClick}
      sx={{
        minWidth: action.iconOnly ? uiSize(24) : 0,
        maxWidth: "100%",
        height: action.iconOnly ? uiSize(24) : "auto",
        minHeight: uiSize(24),
        px: action.iconOnly ? 0 : uiSize(9),
        borderRadius: `${UI_RADIUS.control}px`,
        whiteSpace: "nowrap",
        ...(tintedPrimary
          ? {
              bgcolor: tone.bg,
              color: tone.fg,
              border: `1px solid ${tone.border}`,
              "&:hover": {
                bgcolor: cssTint(tone.solid, 0.2),
                borderColor: tone.fg,
              },
            }
          : {}),
        ...(action.kind === "dismiss" ? { color: tokenVar("text.secondary") } : {}),
      }}
    >
      {action.iconOnly ? undefined : action.label}
    </Action>
  );
  return action.attributes ? (
    <Box
      {...action.attributes}
      sx={{ display: "inline-flex", minWidth: 0, maxWidth: "100%" }}
      onClick={(event) => {
        if (event.target === event.currentTarget && !action.disabled && !action.pending)
          action.onClick();
      }}
    >
      {button}
    </Box>
  ) : (
    button
  );
}

function dismissAction(onDismiss: () => void): ToastAction {
  return {
    kind: "dismiss",
    label: "Dismiss",
    icon: <CloseRounded />,
    iconOnly: true,
    onClick: onDismiss,
  };
}

function ToastActions({
  actions = [],
  onDismiss,
  tone,
}: Pick<ToastSurfaceProps, "actions" | "onDismiss"> & {
  tone: ReturnType<typeof toastTone>;
}) {
  const dismiss = onDismiss && !actions.some((action) => action.kind === "dismiss");
  if (!actions.length && !dismiss) return null;
  return (
    <Stack
      data-ui-toast-actions
      direction="row"
      flexWrap="wrap"
      justifyContent="flex-end"
      gap={uiSize(6)}
    >
      {actions.map((action) => (
        <ToastActionButton key={action.id ?? action.label} action={action} tone={tone} />
      ))}
      {dismiss && <ToastActionButton action={dismissAction(onDismiss)} tone={tone} />}
    </Stack>
  );
}

function ToastProgress({ progress, variant }: { progress: number; variant: ToastVariant }) {
  const palette = toastTone(variant, useUiTokens());
  const percent = Number.isFinite(progress) ? Math.min(100, Math.max(0, progress)) : 0;
  return (
    <Box
      role="progressbar"
      aria-label="Notification progress"
      aria-valuenow={percent}
      sx={{
        bgcolor: palette.bg,
        height: uiSize(2),
        borderRadius: `${UI_RADIUS.pill}px`,
        overflow: "hidden",
      }}
    >
      <Box
        sx={{ bgcolor: palette.fg, height: "100%", transformOrigin: "left" }}
        style={{ transform: `scaleX(${percent / 100})` }}
      />
    </Box>
  );
}

function toastSurfaceSx(
  tokens: MatrixUiTokens,
  tone: ReturnType<typeof toastTone>,
  isRich: boolean,
  downloading: boolean,
) {
  const dark = tokens.mode === "dark";
  const washStart = cssTint(tone.solid, toastWashOpacity(tokens.mode));
  const washEnd = cssTint(tone.solid, dark ? 0.04 : 0.02);
  return {
    width: "fit-content",
    minWidth: `min(${uiSize(260)}, ${TOAST_MAX_WIDTH})`,
    maxWidth: TOAST_MAX_WIDTH,
    boxSizing: "border-box",
    flexShrink: 0,
    position: "relative",
    pointerEvents: "auto",
    bgcolor: downloading ? tokens.surface.elevated : cssTint(tokens.surface.elevated, dark ? 0.86 : 0.9),
    backgroundImage: `linear-gradient(135deg, ${washStart}, ${washEnd})`,
    backdropFilter: downloading ? "none" : "blur(16px) saturate(140%)",
    WebkitBackdropFilter: downloading ? "none" : "blur(16px) saturate(140%)",
    border: `1px solid ${tone.border}`,
    borderRadius: `${isRich ? UI_RADIUS.bubble : UI_RADIUS.panel}px`,
    "&::before": {
      content: '""',
      position: "absolute",
      inset: 0,
      zIndex: -1,
      borderRadius: "inherit",
      boxShadow: `${tokens.shadow.overlay}, 0 6px 22px -6px ${cssTint(tone.solid, dark ? 0.28 : 0.18)}, inset 0 1px 0 ${tokens.border.specular}`,
      pointerEvents: "none",
    },
    color: tokens.text.primary,
    fontFamily: UI_FONT_FAMILY.ui,
    lineHeight: 1.35,
    px: uiSize(11),
    py: uiSize(8),
  } as const;
}

/** Layer N: Frosted Tinted Glass notification card — symmetrical 1px tinted
 * hairline, translucent frosted backdrop, zero left accent stripe. Simple
 * notices stay compact on one row; rich approval/action carriers expand cleanly. */
export function ToastSurface(props: ToastSurfaceProps) {
  const {
    variant,
    title,
    detail,
    icon,
    body,
    actions,
    persistent,
    onDismiss,
    progress,
    metadata,
    tooltip,
    attributes,
    role,
    sx,
  } = props;
  const tokens = useUiTokens();
  const tone = toastTone(variant, tokens);
  const lifetime = useToastLifetime(props);
  const actionList = actions ?? [];
  const nonDismissCount = actionList.filter((action) => action.kind !== "dismiss").length;
  const isRich = body != null || nonDismissCount > 1;
  const inlineActions = !isRich && actionList.length > 0;
  const needsExtraDismiss = onDismiss && !actionList.some((action) => action.kind === "dismiss");
  const headerDismiss = Boolean(!isRich && needsExtraDismiss);
  const heading = (
    <Box
      data-ui-toast-title
      sx={{
        minWidth: 0,
        overflowWrap: "anywhere",
        fontSize: UI_TYPE.base,
        fontWeight: UI_WEIGHT.heading,
        lineHeight: 1.25,
      }}
    >
      {title}
    </Box>
  );
  return (
    <Stack
      {...attributes}
      {...lifetime}
      role={role ?? (variant === "error" ? "alert" : "status")}
      aria-live={variant === "error" && !persistent ? "assertive" : "polite"}
      data-ui-toast={variant}
      data-ui-toast-persistent={persistent ? "true" : undefined}
      data-ui-toast-metadata={metadata}
      gap={uiSize(7)}
      sx={[toastSurfaceSx(tokens, tone, isRich, progress !== undefined), ...(Array.isArray(sx) ? sx : sx ? [sx] : [])]}
    >
      <Stack direction="row" alignItems={isRich ? "flex-start" : "center"} gap={uiSize(8)}>
        <Box
          data-ui-toast-medallion
          aria-hidden="true"
          sx={{
            width: uiSize(18),
            height: uiSize(18),
            flexShrink: 0,
            display: "grid",
            placeItems: "center",
            color: tone.fg,
            "& .MuiSvgIcon-root": { width: UI_ICON.md, height: UI_ICON.md, fontSize: UI_ICON.md },
          }}
        >
          {icon ?? <ToastIcon variant={variant} />}
        </Box>
        <Stack gap={uiSize(2)} sx={{ minWidth: 0, flex: "1 1 auto" }}>
          {tooltip != null || metadata ? (
            <LayerTTooltip density="card" describeChild title={tooltip ?? metadata}>
              {heading}
            </LayerTTooltip>
          ) : (
            heading
          )}
          {detail != null && (
            <Box
              sx={{ fontSize: UI_TYPE.sm, color: tokens.text.secondary, overflowWrap: "anywhere" }}
            >
              {detail}
            </Box>
          )}
        </Stack>
        {(inlineActions || headerDismiss) && (
          <Stack
            data-ui-toast-actions={inlineActions ? "" : undefined}
            direction="row"
            alignItems="center"
            gap={uiSize(4)}
            sx={{ flexShrink: 0 }}
          >
            {inlineActions &&
              actionList.map((action) => (
                <ToastActionButton
                  key={action.id ?? action.label}
                  action={action}
                  tone={tone}
                  inline
                />
              ))}
            {headerDismiss && onDismiss && (
              <ToastActionButton action={dismissAction(onDismiss)} tone={tone} inline />
            )}
          </Stack>
        )}
      </Stack>
      {body != null && (
        <Box
          data-ui-toast-body
          sx={{
            minWidth: 0,
            fontSize: UI_TYPE.md,
            overflowWrap: "anywhere",
            "& pre": { whiteSpace: "pre-wrap", overflowWrap: "anywhere" },
          }}
        >
          {body}
        </Box>
      )}
      {isRich && <ToastActions actions={actionList} onDismiss={onDismiss} tone={tone} />}
      {progress !== undefined && <ToastProgress progress={progress} variant={variant} />}
    </Stack>
  );
}

/** Compact, inert status-bar counterpart of the notification card. */
export function ToastStatusPill({
  label,
  variant = "error",
  icon,
}: {
  label: string;
  variant?: ToastVariant | undefined;
  icon?: ReactNode;
}) {
  const tokens = useUiTokens();
  const tone = toastTone(variant, tokens);
  return (
    <Box
      component="span"
      data-ui-toast-pill={variant}
      sx={{
        display: "inline-flex",
        alignItems: "center",
        gap: uiSize(4),
        height: uiSize(18),
        px: uiSize(6),
        boxSizing: "border-box",
        // status.bg is translucent. Composite it on the calibrated elevated
        // surface, not the bar's possibly darker/lighter subtle surface.
        bgcolor: tokens.surface.elevated,
        backgroundImage: `linear-gradient(${tone.bg}, ${tone.bg})`,
        border: `1px solid ${tone.border}`,
        borderRadius: `${UI_RADIUS.tail}px`,
        color: tone.fg,
        fontSize: UI_TYPE.sm,
        fontWeight: UI_WEIGHT.strong,
        lineHeight: 1,
        whiteSpace: "nowrap",
        "& .MuiSvgIcon-root": {
          width: UI_ICON.xs,
          height: UI_ICON.xs,
          fontSize: UI_ICON.xs,
          flexShrink: 0,
        },
      }}
    >
      {icon ?? <ToastIcon variant={variant} />}
      <span>{label}</span>
    </Box>
  );
}
