import { Box, Grow, Popper, type PopperProps, Tooltip, type TooltipProps, useTheme } from "@mui/material";
import {
  cloneElement,
  type MouseEvent as ReactMouseEvent,
  type ReactElement,
  type PointerEvent as ReactPointerEvent,
  type Ref,
  useContext,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { focusLayerStore } from "../primitives/KeyScope";
import { acquireLayerT, layerTGroup } from "./layerT";
import { contextDockOwnsHint } from "../primitives/layerT/contextDockHosts";
import { HeldControl } from "./heldControl";
import { type TooltipGroup, tooltipStorm } from "./tooltipStorm";
import {
  type TooltipDensity,
  tooltipLayerZIndex,
  tooltipSurface,
  tooltipViewportModifiers,
  tooltipViewportPadding,
  TOOLTIP_VIEWPORT_PADDING,
} from "./tooltipSurface";

export type LazyTooltipContent = TooltipProps["title"] | (() => TooltipProps["title"]);

export function resolveLayerTTitle(
  title: LazyTooltipContent,
  open: boolean,
): TooltipProps["title"] {
  return typeof title === "function" ? (open ? title() : "") : title;
}

export interface LayerTTooltipProps extends Omit<TooltipProps, "title"> {
  title: LazyTooltipContent;
  density?: TooltipDensity | undefined;
  interactive?: boolean | undefined;
  suppressed?: boolean | undefined;
  tooltipGroup?: TooltipGroup | undefined;
  /** Evaluate at rested hover admission, so a truncated-title hint needs no
   * layout reads on swept-over rows or observer per resting row. */
  hasInformationGain?: ((anchor: Element) => boolean) | undefined;
}

type AnchorHandlers = {
  ref?: Ref<Element> | undefined;
  "aria-label"?: string | undefined;
  "aria-describedby"?: string | undefined;
  onMouseOver?: (event: ReactMouseEvent<Element>) => void;
  onMouseLeave?: (event: ReactMouseEvent<Element>) => void;
  onPointerOver?: (event: ReactPointerEvent<Element>) => void;
  onPointerLeave?: (event: ReactPointerEvent<Element>) => void;
  "data-ui-tooltip-group"?: TooltipGroup | undefined;
};

function contains(element: Element | null | undefined, target: EventTarget | null): boolean {
  return target instanceof Node && element?.contains(target) === true;
}

function assignRef<T>(ref: Ref<T> | undefined, value: T | null): void {
  if (typeof ref === "function") ref(value);
  else if (ref && "current" in ref) (ref as { current: T | null }).current = value;
}

function layerTSlots({
  slotProps,
  componentsProps,
  density,
  canInteract,
  snackbar,
  open,
}: Pick<LayerTTooltipProps, "slotProps" | "componentsProps"> & {
  density: TooltipDensity;
  canInteract: boolean;
  snackbar: number;
  open: boolean;
}): TooltipProps["slotProps"] {
  const surface = tooltipSurface(density);
  const padding = open ? tooltipViewportPadding() : TOOLTIP_VIEWPORT_PADDING;
  return {
    ...slotProps,
    popper: (ownerState) => {
      const caller =
        typeof slotProps?.popper === "function"
          ? slotProps.popper(ownerState)
          : (slotProps?.popper ?? componentsProps?.popper);
      return {
        ...caller,
        sx: [
          { zIndex: tooltipLayerZIndex(snackbar), ...(!canInteract && { pointerEvents: "none" }) },
          ...(Array.isArray(caller?.sx) ? caller.sx : caller?.sx ? [caller.sx] : []),
        ],
        popperOptions: {
          ...caller?.popperOptions,
          modifiers: [
            { name: "offset", options: { offset: [0, 6] } },
            ...(caller?.popperOptions?.modifiers ?? []),
            ...tooltipViewportModifiers(padding),
          ],
        },
      };
    },
    tooltip: (ownerState) => {
      const caller =
        typeof slotProps?.tooltip === "function"
          ? slotProps.tooltip(ownerState)
          : (slotProps?.tooltip ?? componentsProps?.tooltip);
      return {
        ...caller,
        "data-ui-layer-t": "",
        "data-ui-tooltip-density": density,
        sx: [
          surface,
          {
            maxWidth: `min(${surface.maxWidth}, calc(100vw - 16px))`,
            maxHeight: `calc(100dvh - ${padding.top + padding.bottom}px)`,
            overflowY: "auto",
            margin: 0,
            ".MuiTooltip-popper[data-popper-placement] &": { margin: 0 },
            ...(canInteract && { userSelect: "text" }),
          },
          ...(Array.isArray(caller?.sx) ? caller.sx : caller?.sx ? [caller.sx] : []),
        ],
      };
    },
    transition: (ownerState) => {
      const caller =
        typeof slotProps?.transition === "function"
          ? slotProps.transition(ownerState)
          : (slotProps?.transition ?? componentsProps?.transition);
      return { ...caller, timeout: { enter: 120, exit: 0 } };
    },
  };
}

/** Mounted ONLY for the single admitted open tooltip in the viewport (0 at rest).
 * Keeps identical MUI Popper placement, viewport clamping, z-index and surface. */
function LayerTTooltipPopper({
  tooltipId,
  anchorEl,
  placement,
  density,
  canInteract,
  snackbar,
  title,
  slotProps,
  componentsProps,
  onLeave,
}: {
  tooltipId: string;
  anchorEl: Element | null;
  placement: TooltipProps["placement"];
  density: TooltipDensity;
  canInteract: boolean;
  snackbar: number;
  title: TooltipProps["title"];
  slotProps: LayerTTooltipProps["slotProps"];
  componentsProps: LayerTTooltipProps["componentsProps"];
  onLeave: (event: HoverEvent) => void;
}) {
  const surface = tooltipSurface(density);
  const padding = tooltipViewportPadding();
  const ownerState = {} as never;
  const callerPopper = (
    typeof slotProps?.popper === "function"
      ? slotProps.popper(ownerState)
      : (slotProps?.popper ?? componentsProps?.popper)
  ) as Partial<PopperProps> | undefined;
  const callerTooltip =
    typeof slotProps?.tooltip === "function"
      ? slotProps.tooltip(ownerState)
      : (slotProps?.tooltip ?? componentsProps?.tooltip);
  const resolvedAnchor = callerPopper?.anchorEl ?? anchorEl;
  if (!resolvedAnchor || title === "" || title == null || title === false) return null;
  const {
    sx: callerPopperSx,
    popperOptions: callerPopperOptions,
    anchorEl: _ignoredAnchor,
    open: _ignoredOpen,
    ...restPopper
  } = callerPopper ?? {};
  const { sx: callerTooltipSx, ...restTooltip } = callerTooltip ?? {};
  return (
    <Popper
      open
      id={tooltipId}
      role="tooltip"
      anchorEl={resolvedAnchor}
      placement={placement ?? "bottom"}
      transition
      {...restPopper}
      onMouseLeave={(event) => {
        if (canInteract) onLeave(event);
        (restPopper as { onMouseLeave?: (e: ReactMouseEvent<HTMLDivElement>) => void })
          .onMouseLeave?.(event);
      }}
      sx={[
        { zIndex: tooltipLayerZIndex(snackbar), ...(!canInteract && { pointerEvents: "none" }) },
        ...(Array.isArray(callerPopperSx)
          ? callerPopperSx
          : callerPopperSx
            ? [callerPopperSx]
            : []),
      ]}
      popperOptions={{
        ...callerPopperOptions,
        modifiers: [
          { name: "offset", options: { offset: [0, 6] } },
          ...(callerPopperOptions?.modifiers ?? []),
          ...tooltipViewportModifiers(padding),
        ],
      }}
    >
      {({ TransitionProps }) => (
        <Grow {...TransitionProps} timeout={{ enter: 120, exit: 0 }}>
          <Box
            {...restTooltip}
            data-ui-layer-t=""
            data-ui-tooltip-density={density}
            sx={[
              surface,
              {
                maxWidth: `min(${surface.maxWidth}, calc(100vw - 16px))`,
                maxHeight: `calc(100dvh - ${padding.top + padding.bottom}px)`,
                overflowY: "auto",
                margin: 0,
                ...(canInteract && { userSelect: "text" }),
              },
              ...(Array.isArray(callerTooltipSx)
                ? callerTooltipSx
                : callerTooltipSx
                  ? [callerTooltipSx]
                  : []),
            ]}
          >
            {title}
          </Box>
        </Grow>
      )}
    </Popper>
  );
}

type HoverEvent = ReactMouseEvent<Element> | ReactPointerEvent<Element>;
interface IntentOptions {
  id: string;
  tooltipId: string;
  density: TooltipDensity;
  tooltipGroup?: TooltipGroup | undefined;
  hasInformationGain?: LayerTTooltipProps["hasInformationGain"];
  hasContent: boolean;
  suppressed: boolean;
  canHover: boolean;
  canInteract: boolean;
  requestedOpen?: boolean | undefined;
  leaveDelay: number;
  onOpen?: TooltipProps["onOpen"];
  onClose?: TooltipProps["onClose"];
}

/** One shared timer/observer, no pending React state on swept-over rows.
 * Even explicit open requests (e.g. a lazily mounted dock hint) pass through
 * the admission policy; a dismissed controlled hint needs a new open cycle. */
function useLayerTIntent(options: IntentOptions) {
  const { id, hasContent, suppressed, canHover, requestedOpen } = options;
  const latest = useRef(options);
  latest.current = options;
  const armedRef = useRef(false);
  const anchorRef = useRef<Element | null>(null);
  const [shown, setShown] = useState(false);

  function arm(anchor?: Element, event?: HoverEvent) {
    const opts = latest.current;
    if (!opts.hasContent || opts.suppressed) return;
    if (anchor && (!opts.canHover || contextDockOwnsHint(anchor))) return;
    if (anchor) anchorRef.current = anchor;
    armedRef.current = true;
    tooltipStorm.enter({
      id,
      group: layerTGroup(opts.density, opts.tooltipGroup, anchor),
      containsPointer: anchor
        ? (target) =>
            contains(anchor, target) ||
            (latest.current.canInteract &&
              contains(document.getElementById(latest.current.tooltipId), target))
        : undefined,
      leaveDelay: opts.leaveDelay,
      onShow: () => {
        const current = latest.current;
        if (
          current.suppressed ||
          !current.hasContent ||
          (anchor &&
            (!anchor.isConnected ||
              !current.canHover ||
              current.hasInformationGain?.(anchor) === false))
        ) {
          tooltipStorm.release(id);
          return;
        }
        setShown(true);
        if (event) latest.current.onOpen?.(event);
      },
      onDismiss: (dismissEvent) => {
        armedRef.current = false;
        setShown(false);
        if (latest.current.requestedOpen !== false) latest.current.onClose?.(dismissEvent);
      },
    });
  }

  const observes = hasContent && (canHover || requestedOpen !== undefined);
  useLayoutEffect(() => {
    const releaseLayer = observes
      ? acquireLayerT({ document, window, layers: focusLayerStore })
      : undefined;
    return () => {
      releaseLayer?.();
      if (armedRef.current) {
        armedRef.current = false;
        tooltipStorm.release(id);
      }
    };
  }, [observes, id]);
  useLayoutEffect(() => {
    if (suppressed || !hasContent || (!canHover && requestedOpen !== true)) {
      if (armedRef.current) {
        armedRef.current = false;
        tooltipStorm.cancel(id, new Event("tooltip-suppressed"));
      }
    } else if (requestedOpen === false) {
      if (armedRef.current) {
        armedRef.current = false;
        tooltipStorm.release(id);
      }
      setShown(false);
    } else if (requestedOpen === true) {
      arm();
    }
  }, [id, suppressed, hasContent, canHover, requestedOpen]);

  function enter(event: HoverEvent) {
    // Ignore descendant transitions, which must never re-arm a cancelled hint.
    if (requestedOpen !== true && !contains(event.currentTarget, event.relatedTarget)) {
      arm(event.currentTarget, event);
    }
  }
  function leave(event: HoverEvent) {
    if (armedRef.current) tooltipStorm.leave(id, event.relatedTarget, event.nativeEvent);
  }

  return {
    open: shown && hasContent && !suppressed && requestedOpen !== false,
    anchorRef,
    enter,
    leave,
  };
}

/**
 * MUI supplies placement, accessible descriptions, and the Popper surface.
 * Its global enterNextDelay hysteresis is intentionally disabled: Layer T
 * owns hover admission, scoped delays, pointer rest, and singleton dismissal.
 * Legacy enterDelay/enterNextDelay props remain source-compatible but the
 * group policy supplies the actual delays.
 *
 * At rest (`!intent.open`, 99.9% of instances), standard anchors skip
 * mounting MUI `<Tooltip>` and `<Popper>` altogether so dense lists
 * (Command Palette, Sessions sidebar, toolbars) pay zero Popper/sx overhead.
 */
export function LayerTTooltip({
  density = "compact",
  interactive = false,
  suppressed = false,
  tooltipGroup,
  hasInformationGain,
  title,
  open: requestedOpen,
  id,
  disableInteractive = !interactive,
  leaveDelay = disableInteractive ? 0 : 180,
  disableHoverListener,
  slotProps,
  componentsProps,
  onOpen,
  onClose,
  children,
  ...props
}: LayerTTooltipProps) {
  const generatedId = useId();
  const tooltipId = id ?? generatedId;
  const theme = useTheme();
  const hasContent = title !== "" && title != null && title !== false;
  const canHover = !(
    disableHoverListener ?? theme.components?.MuiTooltip?.defaultProps?.disableHoverListener
  );
  const canInteract = !disableInteractive && !props.followCursor;
  const intent = useLayerTIntent({
    id: generatedId,
    tooltipId,
    density,
    tooltipGroup,
    hasInformationGain,
    hasContent,
    suppressed: useContext(HeldControl) || suppressed,
    canHover,
    canInteract,
    requestedOpen,
    leaveDelay,
    onOpen,
    onClose,
  });
  const child = children as ReactElement<AnchorHandlers>;
  const describeChild = props.describeChild ?? true;
  const groupAttr = tooltipGroup ?? (density === "card" ? "list" : undefined);

  // Follow-cursor, arrow, and custom-slot hints retain MUI Tooltip's wrapper.
  if (props.followCursor || props.arrow || props.slots) {
    return (
      <Tooltip
        {...props}
        id={tooltipId}
        title={resolveLayerTTitle(title, intent.open || Boolean(props.slots))}
        describeChild={describeChild}
        open={intent.open}
        disableHoverListener
        disableFocusListener
        disableTouchListener
        disableInteractive={!canInteract}
        componentsProps={componentsProps}
        slotProps={layerTSlots({
          slotProps,
          componentsProps,
          density,
          canInteract,
          snackbar: theme.zIndex.snackbar,
          open: intent.open,
        })}
      >
        {cloneElement(child, {
          "data-ui-tooltip-group": groupAttr,
          onPointerOver: (event) => {
            if (event.pointerType !== "touch") intent.enter(event);
            child.props.onPointerOver?.(event);
          },
          onMouseOver: (event) => {
            intent.enter(event);
            child.props.onMouseOver?.(event);
          },
          onPointerLeave: (event) => {
            if (event.pointerType !== "touch") intent.leave(event);
            child.props.onPointerLeave?.(event);
          },
          onMouseLeave: (event) => {
            intent.leave(event);
            child.props.onMouseLeave?.(event);
          },
        })}
      </Tooltip>
    );
  }

  const labelFallback =
    !describeChild && typeof title === "string" && title && !child.props["aria-label"]
      ? title
      : undefined;
  const childRef = child.props.ref;
  const mergedRef =
    requestedOpen !== undefined
      ? (node: Element | null) => {
          intent.anchorRef.current = node;
          assignRef(childRef, node);
        }
      : undefined;

  const anchor = cloneElement(child, {
    ...(mergedRef ? { ref: mergedRef } : {}),
    ...(labelFallback ? { "aria-label": labelFallback } : {}),
    ...(intent.open ? { "aria-describedby": tooltipId } : {}),
    "data-ui-tooltip-group": groupAttr,
    // Support both pointer-capable browsers and mouse-only synthetic
    // entries. The coordinator deduplicates the two on the same anchor.
    onPointerOver: (event) => {
      if (event.pointerType !== "touch") intent.enter(event);
      child.props.onPointerOver?.(event);
    },
    onMouseOver: (event) => {
      intent.enter(event);
      child.props.onMouseOver?.(event);
    },
    onPointerLeave: (event) => {
      if (event.pointerType !== "touch") intent.leave(event);
      child.props.onPointerLeave?.(event);
    },
    onMouseLeave: (event) => {
      intent.leave(event);
      child.props.onMouseLeave?.(event);
    },
  });

  return (
    <>
      {anchor}
      {intent.open ? (
        <LayerTTooltipPopper
          tooltipId={tooltipId}
          anchorEl={intent.anchorRef.current}
          placement={props.placement}
          density={density}
          canInteract={canInteract}
          snackbar={theme.zIndex.snackbar}
          title={resolveLayerTTitle(title, true)}
          slotProps={slotProps}
          componentsProps={componentsProps}
          onLeave={intent.leave}
        />
      ) : null}
    </>
  );
}
