import { UI_MOTION } from "./ui/tokens/designTokens";
import { LoadingMark } from "./ui/primitives/StatusBadge";
import { desktopSize } from "./surface/desktopSize";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import {
  Box,
  Button,
  type ButtonProps,
  CircularProgress,
  IconButton,
  type IconButtonProps,
} from "@mui/material";
import { actionErrorMessage } from "./actionErrorMessage";
import { notify } from "./useDeliveryAndQueueStore";
import {
  NETWORK_PRESS_MIN_MS,
  NETWORK_PROGRESS_DELAY_MS,
  NETWORK_PROGRESS_MIN_MS,
} from "./networkActionPolicy";
import { useReliableTouchTap } from "./useReliableTouchTap";

export interface NetworkActionState {
  pending: boolean;
  progress: boolean;
  run: (action: () => Promise<void> | void) => Promise<boolean>;
}

const wait = (milliseconds: number): Promise<void> =>
  new Promise((resolve) => globalThis.setTimeout(resolve, milliseconds));

/**
 * Shared async-control timing grammar.
 *
 * A click becomes visibly inert immediately, but the progress glyph is delayed
 * so a normal round trip remains a crisp press instead of a spinner flash. Once
 * progress is painted it stays long enough to be perceived. The action promise
 * must resolve from authoritative state/acknowledgement, not an animation timer.
 */
export function useNetworkActionState(): NetworkActionState {
  const [pending, setPending] = useState(false);
  const [progress, setProgress] = useState(false);
  const mounted = useRef(true);
  const running = useRef(false);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const run = useCallback(
    async (action: () => Promise<void> | void): Promise<boolean> => {
      if (running.current) return false;
      running.current = true;
      setPending(true);
      setProgress(false);

      let progressAt = 0;
      const timer = globalThis.setTimeout(() => {
        progressAt = performance.now();
        if (mounted.current) setProgress(true);
      }, NETWORK_PROGRESS_DELAY_MS);

      let succeeded = false;
      try {
        await Promise.all([
          Promise.resolve().then(action),
          wait(NETWORK_PRESS_MIN_MS),
        ]);
        succeeded = true;
      } catch (error) {
        if (!(error instanceof Error && (error.name === "SessionActionCancelled" || (error.name === "AbortError" && error.message === "New message kept in composer")))) {
          notify(actionErrorMessage(error, "The action could not be completed"));
        }
      } finally {
        globalThis.clearTimeout(timer);
        if (progressAt > 0) {
          const remaining = NETWORK_PROGRESS_MIN_MS -
            (performance.now() - progressAt);
          if (remaining > 0) await wait(remaining);
        }
        running.current = false;
        if (mounted.current) {
          setProgress(false);
          setPending(false);
        }
      }
      return succeeded;
    },
    [],
  );

  return { pending, progress, run };
}

// Mount only while actually visible: idle controls must not keep a hidden
// animated ring alive, particularly in lists of network action buttons.
export function ProgressOverlay(
  { visible, size }: { visible: boolean; size: number },
): React.JSX.Element | null {
  if (!visible) return null;
  return (
    <Box
      aria-hidden
      sx={{
        position: "absolute",
        inset: 0,
        display: "grid",
        placeItems: "center",
        pointerEvents: "none",
      }}
    >
      <LoadingMark size={size} decorative />
    </Box>
  );
}

/** Drop-in progress glyph for legacy controls that already own their pending
 * state. Its paint is delayed without another React timer, so list-rendered
 * machine actions can share the same fast-path behaviour. */
export function DelayedNetworkProgress(
  { size = 18, color = "inherit" }: {
    size?: number | string;
    color?:
      | "inherit"
      | "primary"
      | "secondary"
      | "error"
      | "info"
      | "success"
      | "warning";
  },
): React.JSX.Element {
  return (
    <CircularProgress
      size={typeof size === "number" ? desktopSize(size) : size}
      color={color}
      sx={{
        opacity: 0,
        animation: `matrix-network-progress-in ${UI_MOTION.fast} ${
          String(NETWORK_PROGRESS_DELAY_MS)
        }ms forwards`,
        "@keyframes matrix-network-progress-in": {
          from: { opacity: 0, transform: "scale(0.82)" },
          to: { opacity: 1, transform: "scale(1)" },
        },
        "@media (prefers-reduced-motion: reduce)": {
          animation: `matrix-network-progress-still 0ms ${NETWORK_PROGRESS_DELAY_MS}ms forwards`,
          "@keyframes matrix-network-progress-still": { to: { opacity: 1 } },
        },
      }}
    />
  );
}

export interface NetworkButtonProps
  extends Omit<ButtonProps, "onClick" | "action"> {
  networkAction: () => Promise<void> | void;
  children: ReactNode;
  /** Also commit stationary touch when iOS drops the compatibility click. */
  reliableTouch?: boolean;
}

export function NetworkButton(
  { networkAction, children, disabled, reliableTouch = false, sx, ...props }: NetworkButtonProps,
): React.JSX.Element {
  const state = useNetworkActionState();
  const run = (): void => {
    if (!disabled && !state.pending) void state.run(networkAction);
  };
  const tap = useReliableTouchTap<HTMLButtonElement>(run);
  return (
    <Button
      {...props}
      aria-busy={state.pending || undefined}
      disabled={disabled || state.pending}
      onPointerDown={reliableTouch ? tap.onPointerDown : props.onPointerDown}
      onPointerMove={reliableTouch ? tap.onPointerMove : props.onPointerMove}
      onPointerUp={reliableTouch ? tap.onPointerUp : props.onPointerUp}
      onPointerCancel={reliableTouch ? tap.onPointerCancel : props.onPointerCancel}
      onClick={reliableTouch ? tap.onClick : run}
      sx={{
        position: "relative",
        // box-shadow/transform ride along so a NetworkButton used as a sheet's
        // confirm action presses exactly like the shared decision shelf's own
        // buttons (decisionShelf.ts) — this sx would otherwise replace the
        // transition the shelf sets on it.
        transition:
          `opacity ${UI_MOTION.instant}, background-color ${UI_MOTION.instant}, color ${UI_MOTION.instant}, box-shadow ${UI_MOTION.fast}, transform ${UI_MOTION.fast}`,
        "@media (prefers-reduced-motion: reduce)": { transition: "none" },
        ...(state.pending && { opacity: 0.58 }),
        ...(state.progress && { "& .MuiButton-startIcon": { opacity: 0 } }),
        ...sx,
      }}
    >
      <Box
        component="span"
        sx={{
          display: "inline-flex",
          alignItems: "center",
          opacity: state.progress ? 0 : 1,
        }}
      >
        {children}
      </Box>
      <ProgressOverlay visible={state.progress} size={18} />
    </Button>
  );
}

export interface NetworkIconButtonProps
  extends Omit<IconButtonProps, "onClick" | "action"> {
  networkAction: () => Promise<void> | void;
  /** Commit stationary touch on pointerup when iOS drops the compatibility
   * click after scroll momentum. Mouse, keyboard, and assistive clicks retain
   * the native click path. */
  reliableTouch?: boolean;
}

export function NetworkIconButton({
  networkAction,
  reliableTouch = false,
  children,
  disabled,
  sx,
  ...props
}: NetworkIconButtonProps): React.JSX.Element {
  const state = useNetworkActionState();
  const run = (): void => {
    if (disabled || state.pending) return;
    void state.run(networkAction);
  };
  const reliableTap = useReliableTouchTap<HTMLButtonElement>(run);
  return (
    <IconButton
      {...props}
      aria-busy={state.pending || undefined}
      disabled={disabled || state.pending}
      onPointerDown={reliableTouch ? reliableTap.onPointerDown : props.onPointerDown}
      onPointerMove={reliableTouch ? reliableTap.onPointerMove : props.onPointerMove}
      onPointerUp={reliableTouch ? reliableTap.onPointerUp : props.onPointerUp}
      onPointerCancel={reliableTouch ? reliableTap.onPointerCancel : props.onPointerCancel}
      onClick={reliableTouch ? reliableTap.onClick : run}
      sx={{
        position: "relative",
        transition:
          `opacity ${UI_MOTION.instant}, background-color ${UI_MOTION.instant}, color ${UI_MOTION.instant}`,
        "@media (prefers-reduced-motion: reduce)": { transition: "none" },
        ...(state.pending && { opacity: 0.52 }),
        ...sx,
      }}
    >
      <Box
        component="span"
        sx={{ display: "inline-flex", opacity: state.progress ? 0 : 1 }}
      >
        {children}
      </Box>
      <ProgressOverlay visible={state.progress} size={18} />
    </IconButton>
  );
}
