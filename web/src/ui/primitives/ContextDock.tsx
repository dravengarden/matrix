import { Box, ButtonBase, useTheme } from "@mui/material";
import { type ReactNode, type RefObject, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { registerContextDock } from "./layerT/contextDockHosts";
import { acquireLayerT } from "./layerT/layerT";
import {
  type ContextDockPlacement,
  type DockRect,
  CONTEXT_DOCK_GAP,
  intersectDockBounds,
  placeContextDock,
} from "./layerT/contextDockPlacement";
import type { ContextDockPhase } from "./layerT/tooltipStorm";
import { tooltipLayerZIndex, tooltipViewportPadding } from "./layerT/tooltipSurface";
import {
  UI_FONT_FAMILY,
  UI_ICON,
  UI_MOTION,
  UI_RADIUS,
  UI_TYPE,
  UI_WEIGHT,
  uiSize,
  uiHitSlop,
} from "../tokens/designTokens";
import { DropdownCaret } from "./DropdownCaret";
import { uiHoverGhost } from "./hoverStyles";
import { Keycap } from "./Keycap";
import { focusLayerStore, KeyScope, useKeyScope } from "./KeyScope";
import { uiFocusControlChromeSx, uiFocusSurfaceBoxShadow } from "./focusStyles";
import { useUiTokens } from "./useUiTokens";

export type { ContextDockPlacement } from "./layerT/contextDockPlacement";

export interface ContextDockAction {
  /** A real item-scoped command, including its case (e.g. y vs Y). */
  key: string;
  label: string;
  icon: ReactNode;
  disabled?: boolean | undefined;
  /** Why the action is held in its place: shown, reachable, never run. */
  held?: string | undefined;
  active?: boolean | undefined;
  dropdown?: boolean | "open" | undefined;
  /** Optional shorter caption; accessible name always uses the full label. */
  caption?: string | undefined;
  onInvoke: (anchor: HTMLElement) => void;
}

export interface ContextDockProps {
  label: string;
  actions: readonly ContextDockAction[];
  /** Render as a child of the persistent item. A selector permits an inner
   * message/card to bind its outer transcript row instead of its wrapper. */
  anchorSelector?: string | undefined;
  anchorRef?: RefObject<HTMLElement | null> | undefined;
  /** Limit placement to a pane/list, intersected with the Layer T viewport. */
  boundarySelector?: string | undefined;
  /** `"vertical"` clips top/bottom to the scrollport while letting side-rail
   * docks open horizontally into the viewport margin (e.g. Sidebar right-start). */
  boundaryAxis?: "both" | "vertical" | undefined;
  /** Optional floating chrome at the bottom of the boundary (outside the scroller). */
  bottomObstacleSelector?: string | undefined;
  placement?: ContextDockPlacement | undefined;
  enabled?: boolean | undefined;
  /** Also keep the full tooltip info visible while keyboard-focused (`phase === "focus"`). */
  fuseOnFocus?: boolean | undefined;
  tooltipContent?: ReactNode | (() => ReactNode);
  hasInformationGain?: ((anchor: HTMLElement) => boolean) | undefined;
}

const DEFAULT_ANCHOR = "[data-desktop-item]";
const CAPTION_HEIGHT = uiSize(18);

function contains(element: HTMLElement | null, target: EventTarget | null): boolean {
  return target instanceof Node && element?.contains(target) === true;
}

function actionCaption(action: ContextDockAction) {
  return `${action.caption ?? action.label} · ${action.key}`;
}

/** Shared v4 chrome geometry, with one perimeter on the entire dock. Tab
 * traversal stays with the durable row and its real registered shortcuts;
 * these transient pointer targets never become an independent focus plane. */
export function ContextDockActionStrip({
  actions,
  focused,
  header = false,
  onCaption,
  onInvoke,
}: {
  actions: readonly ContextDockAction[];
  focused: boolean;
  header?: boolean | undefined;
  onCaption?: ((key: string | null) => void) | undefined;
  onInvoke: (key: string) => void;
}) {
  const tokens = useUiTokens();
  const topRadius = `calc(${uiSize(UI_RADIUS.control)} - 1px)`;
  return (
    <Box
      data-ui-context-dock-actions=""
      role="group"
      sx={{
        display: "flex",
        alignItems: "stretch",
        justifyContent: "var(--context-dock-action-align, flex-end)",
        flexWrap: "wrap",
        minHeight: `calc(${uiSize(24)} - 2px)`,
        gap: 0,
        pointerEvents: "auto",
        ...(header && {
          bgcolor: tokens.surface.panel,
          borderTopLeftRadius: topRadius,
          borderTopRightRadius: topRadius,
        }),
        "& > * + *": { borderLeft: `1px solid ${tokens.border.subtle}` },
      }}
    >
      {actions.map((action) => (
        <Box
          key={action.key}
          component="span"
          sx={{ display: "inline-flex" }}
          onPointerEnter={(event) => {
            if (event.pointerType !== "touch") onCaption?.(action.key);
          }}
          onPointerLeave={() => onCaption?.(null)}
        >
          <ButtonBase
            data-ui-context-dock-action={action.key}
            aria-label={`${action.label} (${action.key})`}
            aria-pressed={action.active}
            aria-haspopup={action.dropdown ? "menu" : undefined}
            aria-expanded={action.dropdown ? action.dropdown === "open" : undefined}
            disabled={action.disabled}
            data-service-later={action.held}
            aria-disabled={action.held ? true : undefined}
            aria-description={action.held}
            disableRipple
            tabIndex={-1}
            onClick={() => onInvoke(action.key)}
            sx={{
              display: "inline-flex",
              alignItems: "center",
              justifyContent: "center",
              gap: uiSize(3),
              height: `calc(${uiSize(24)} - 2px)`,
              ...uiHitSlop(22, "block"),
              px: uiSize(4),
              borderRadius: uiSize(UI_RADIUS.inset),
              color: action.active ? tokens.accent.fg : tokens.text.secondary,
              bgcolor: action.active ? tokens.accent.softBg : "transparent",
              "& svg": { width: UI_ICON.sm, height: UI_ICON.sm, fontSize: UI_ICON.sm },
              ...uiHoverGhost(tokens, action.active),
              ...uiFocusControlChromeSx(),
            }}
          >
            {action.icon}
            {action.dropdown && <DropdownCaret open={action.dropdown === "open"} />}
            <Keycap
              keys={action.key}
              size="xs"
              state={
                !focused || action.disabled || action.held ? "inactive" : action.active ? "active" : "available"
              }
              sx={{ px: uiSize(2) }}
            />
          </ButtonBase>
        </Box>
      ))}
    </Box>
  );
}

function viewportBounds(): DockRect {
  const padding = tooltipViewportPadding();
  return {
    left: padding.left,
    top: padding.top,
    right: window.innerWidth - padding.right,
    bottom: window.innerHeight - padding.bottom,
  };
}

function dockBounds(
  anchor: HTMLElement,
  selector: string | undefined,
  obstacle: string | undefined,
  axis: "both" | "vertical" = "both",
): { bounds: DockRect; railLeft?: number; railRight?: number } {
  const boundary = selector ? anchor.closest<HTMLElement>(selector) : null;
  const viewport = viewportBounds();
  if (!boundary) return { bounds: viewport };
  const rect = boundary.getBoundingClientRect();
  // Keep the dock out of the scrollbar, split handle and pane border.
  const left = rect.left + boundary.clientLeft;
  const top = rect.top + boundary.clientTop;
  const bounds = intersectDockBounds(viewport, {
    left: axis === "vertical" ? viewport.left : left,
    top,
    right: axis === "vertical" ? viewport.right : left + boundary.clientWidth,
    bottom: top + boundary.clientHeight,
  });
  const bottomObstacle = obstacle ? boundary.parentElement?.querySelector(obstacle) : null;
  if (bottomObstacle)
    bounds.bottom = Math.min(
      bounds.bottom,
      bottomObstacle.getBoundingClientRect().top - CONTEXT_DOCK_GAP,
    );
  return axis === "vertical" ? { bounds, railLeft: rect.left, railRight: rect.right } : { bounds };
}

function placementHost(
  host: DOMRect,
  railLeft: number | undefined,
  railRight: number | undefined,
): DockRect {
  return {
    left: railLeft !== undefined ? Math.min(host.left, railLeft) : host.left,
    top: host.top,
    right: railRight !== undefined ? Math.max(host.right, railRight) : host.right,
    bottom: host.bottom,
  };
}

function safeBridge(
  placement: ContextDockPlacement,
  extra: number,
  sideSpan?: { width: number; height: number },
) {
  const side = placement.split("-")[0];
  if (side === "top")
    return {
      top: `calc(100% + ${extra}px)`,
      left: 0,
      width: "100%",
      height: `${CONTEXT_DOCK_GAP + 1}px`,
    };
  if (side === "bottom")
    return { bottom: "100%", left: 0, width: "100%", height: `${CONTEXT_DOCK_GAP + 1}px` };
  return {
    [side === "left" ? "left" : "right"]: "100%",
    top: 0,
    width: `${Math.max(CONTEXT_DOCK_GAP + 1, sideSpan?.width ?? 0)}px`,
    height: sideSpan ? `${sideSpan.height}px` : "100%",
  };
}

/** Only the currently visible surface is measured/observed. The hidden
 * caption reserves its footprint for top/side placements: revealing the
 * footer cannot move a button away from a pointing user. Its transparent
 * reservation is hit-safe, and a separate 5px bridge meets the anchor. */
export function observeDockPosition(
  surface: HTMLElement | null,
  anchor: HTMLElement,
  preferred: ContextDockPlacement,
  boundarySelector: string | undefined,
  bottomObstacleSelector: string | undefined,
  events: { window: EventTarget; document: EventTarget } = { window, document },
  scheduleRef?: { current: (() => void) | null },
  boundaryAxis: "both" | "vertical" = "both",
) {
  if (!surface) return;
  let frame: number | null = null;
  let excludedInfo: { width: number; height: number } | null = null;
  let excludedNode: HTMLElement | null = null;
  let bridgeKey = "";
  let appliedWidth = "";
  let measuredSize: { width: number; height: number } | null = null;
  const schedule = () => {
    if (frame !== null) return;
    frame = requestAnimationFrame(() => {
      frame = null;
      update();
    });
  };
  const update = () => {
    if (!surface.isConnected || !anchor.isConnected) return;
    // Read geometry before touching any layout-affecting styles.
    const { bounds, railLeft, railRight } = dockBounds(
      anchor,
      boundarySelector,
      bottomObstacleSelector,
      boundaryAxis,
    );
    const rawHost = anchor.getBoundingClientRect();
    const host = placementHost(rawHost, railLeft, railRight);
    const info = surface.querySelector<HTMLElement>("[data-ui-context-dock-info]");
    const caption = surface.querySelector<HTMLElement>("[data-ui-context-dock-caption]");
    const bridge = surface.querySelector<HTMLElement>("[data-ui-context-dock-bridge]")!;
    const reserve = surface.querySelector<HTMLElement>("[data-ui-context-dock-caption-reserve]")!;
    const extra = caption ? 0 : reserve.getBoundingClientRect().height;
    const rect = surface.getBoundingClientRect();
    measuredSize = rect;
    const width = `min(${uiSize(340)}, ${Math.floor(Math.max(0, bounds.right - bounds.left))}px)`;
    if (appliedWidth !== width) {
      appliedWidth = width;
      surface.style.maxWidth = width;
      if (info) info.style.display = "";
      excludedInfo = null;
      schedule();
      return;
    }
    if (excludedNode !== info) excludedInfo = null;
    const place = (size: { width: number; height: number }) =>
      placeContextDock(host, { width: size.width, height: size.height + extra }, bounds, preferred);
    if (
      info &&
      info.style.display === "none" &&
      (!excludedInfo || placeContextDock(host, excludedInfo, bounds, preferred))
    ) {
      info.style.display = "";
      schedule();
      return;
    }
    const result = place(rect);
    if (!result && info && info.style.display !== "none") {
      excludedInfo = { width: rect.width, height: rect.height + extra };
      excludedNode = info;
      info.style.display = "none";
      schedule();
      return;
    }
    if (!result) {
      if (surface.style.visibility !== "hidden") surface.style.visibility = "hidden";
      return;
    }
    const left = `${result.left}px`;
    const top = `${result.top}px`;
    const align =
      result.placement.endsWith("-end") || result.placement === "left-start"
        ? "flex-end"
        : "flex-start";
    if (surface.style.left !== left) surface.style.left = left;
    if (surface.style.top !== top) surface.style.top = top;
    if (surface.style.getPropertyValue("--context-dock-action-align") !== align)
      surface.style.setProperty("--context-dock-action-align", align);
    if (surface.dataset.uiContextDockPlacement !== result.placement)
      surface.dataset.uiContextDockPlacement = result.placement;
    const side = result.placement.split("-")[0];
    const sideGap =
      side === "right"
        ? Math.ceil(result.left - rawHost.right + 2)
        : side === "left"
          ? Math.ceil(rawHost.left - (result.left + rect.width) + 2)
          : 0;
    const sideHeight = Math.round(Math.min(rect.height, Math.max(24, rawHost.height)));
    const nextBridge = `${result.placement}:${extra}:${sideGap}:${sideHeight}`;
    if (bridgeKey !== nextBridge) {
      bridgeKey = nextBridge;
      bridge.removeAttribute("style");
      Object.assign(
        bridge.style,
        safeBridge(
          result.placement,
          extra,
          side === "right" || side === "left" ? { width: sideGap, height: sideHeight } : undefined,
        ),
      );
    }
    const pointer = result.placement.startsWith("top") && !caption ? "auto" : "none";
    if (reserve.style.pointerEvents !== pointer) reserve.style.pointerEvents = pointer;
    if (surface.style.visibility !== "visible") surface.style.visibility = "visible";
  };
  if (scheduleRef) scheduleRef.current = schedule;
  schedule();
  const observer = new ResizeObserver((entries) => {
    if (
      entries.some((entry) => {
        const size = entry.borderBoxSize?.[0];
        return (
          entry.target !== surface ||
          !size ||
          !measuredSize ||
          Math.abs(size.inlineSize - measuredSize.width) > 0.5 ||
          Math.abs(size.blockSize - measuredSize.height) > 0.5
        );
      })
    )
      schedule();
  });
  observer.observe(surface, { box: "border-box" });
  observer.observe(anchor);
  const boundary = boundarySelector ? anchor.closest(boundarySelector) : null;
  if (boundary) observer.observe(boundary);
  events.window.addEventListener("resize", schedule);
  events.document.addEventListener("scroll", schedule, true);
  return () => {
    if (scheduleRef) scheduleRef.current = null;
    if (frame !== null) cancelAnimationFrame(frame);
    observer.disconnect();
    events.window.removeEventListener("resize", schedule);
    events.document.removeEventListener("scroll", schedule, true);
  };
}

function DockCaption({ action }: { action: ContextDockAction }) {
  const tokens = useUiTokens();
  return (
    <Box
      data-ui-context-dock-caption=""
      sx={{
        height: CAPTION_HEIGHT,
        boxSizing: "border-box",
        px: uiSize(5),
        borderTop: `1px solid ${tokens.border.subtle}`,
        color: tokens.text.secondary,
        fontWeight: UI_WEIGHT.medium,
        lineHeight: `calc(${CAPTION_HEIGHT} - 1px)`,
        whiteSpace: "nowrap",
        overflow: "hidden",
        textOverflow: "ellipsis",
        pointerEvents: "auto",
      }}
    >
      {actionCaption(action)}
    </Box>
  );
}

function dockSurfaceSx(
  tokens: ReturnType<typeof useUiTokens>,
  zIndex: string | number,
  focused: boolean,
  animateEnter: boolean,
) {
  return {
    position: "fixed",
    visibility: "hidden",
    width: "max-content",
    maxWidth: uiSize(340),
    boxSizing: "border-box",
    // The compact action strip, caption, safe bridge and explicit info
    // actions (copy path) opt into pointer events. Everything else passes
    // through so moving diagonally to the adjacent pane is never trapped.
    pointerEvents: "none",
    zIndex,
    bgcolor: tokens.surface.elevated,
    color: tokens.text.primary,
    border: `1px solid ${tokens.border.default}`,
    borderRadius: uiSize(UI_RADIUS.control),
    boxShadow: focused ? uiFocusSurfaceBoxShadow(tokens.shadow.overlay) : tokens.shadow.overlay,
    ...(focused && { borderColor: tokens.border.focus }),
    "@media (forced-colors: active)": {
      borderColor: focused ? "Highlight" : undefined,
      boxShadow: "none",
    },
    fontFamily: UI_FONT_FAMILY.ui,
    fontSize: UI_TYPE.xs,
    lineHeight: 1.35,
    "--context-dock-action-align": "flex-end",
    "@keyframes contextDockEnter": { from: { opacity: 0 }, to: { opacity: 1 } },
    ...(animateEnter && { animation: `contextDockEnter ${UI_MOTION.instant}` }),
    "@media (prefers-reduced-motion: reduce)": { animation: "none" },
  } as const;
}

function DockSurface({
  dockId,
  phase,
  anchor,
  surface,
  label,
  actions,
  placement,
  boundarySelector,
  boundaryAxis,
  bottomObstacleSelector,
  fuseOnFocus,
  hasInformationGain,
  tooltipContent,
  invoke,
}: {
  dockId: string;
  phase: ContextDockPhase;
  anchor: HTMLElement;
  surface: RefObject<HTMLDivElement | null>;
  label: string;
  actions: readonly ContextDockAction[];
  placement: ContextDockPlacement;
  boundarySelector?: string | undefined;
  boundaryAxis?: "both" | "vertical" | undefined;
  bottomObstacleSelector?: string | undefined;
  fuseOnFocus?: boolean | undefined;
  hasInformationGain?: ((anchor: HTMLElement) => boolean) | undefined;
  tooltipContent?: ReactNode | (() => ReactNode);
  invoke: (key: string) => void;
}) {
  const tokens = useUiTokens();
  const theme = useTheme();
  const [captionKey, setCaptionKey] = useState<string | null>(null);
  const caption = actions.find((action) => action.key === captionKey);
  const parentScope = useKeyScope();
  const focused =
    (phase === "focus" || anchor.contains(document.activeElement)) &&
    parentScope?.focused !== false;
  // Do not restart an entrance when a pure keyboard dock gains a hover dwell.
  const enteredFromHover = useRef(phase !== "focus");
  if (phase === "focus") enteredFromHover.current = false;
  const scheduleRef = useRef<(() => void) | null>(null);
  useLayoutEffect(
    () =>
      observeDockPosition(
        surface.current,
        anchor,
        placement,
        boundarySelector,
        bottomObstacleSelector,
        undefined,
        scheduleRef,
        boundaryAxis,
      ),
    [anchor, surface, placement, boundarySelector, boundaryAxis, bottomObstacleSelector],
  );
  const showInfo =
    tooltipContent != null &&
    (phase === "fused" || (phase === "focus" && Boolean(fuseOnFocus))) &&
    hasInformationGain?.(anchor) !== false;
  useLayoutEffect(() => {
    scheduleRef.current?.();
  }, [captionKey, phase, actions.length, showInfo]);
  return createPortal(
    <Box
      ref={surface}
      role="toolbar"
      aria-label={label}
      data-ui-layer-t=""
      data-ui-context-dock={phase}
      data-ui-context-dock-id={dockId}
      onPointerDown={(event) => {
        // The persistent row owns focus and modal restoration. React portal
        // events must not activate the row, start a drag or steal its focus.
        event.preventDefault();
        event.stopPropagation();
      }}
      onClick={(event) => event.stopPropagation()}
      sx={dockSurfaceSx(
        tokens,
        tooltipLayerZIndex(theme.zIndex.snackbar),
        focused,
        enteredFromHover.current && phase !== "focus",
      )}
    >
      {/* All possible captions determine intrinsic width without adding
          height. The live footer only swaps text, never an action target. */}
      <Box
        aria-hidden
        sx={{ height: 0, visibility: "hidden", overflow: "hidden", whiteSpace: "nowrap" }}
      >
        {actions.map((action) => (
          <Box key={action.key} sx={{ px: uiSize(5) }}>
            {actionCaption(action)}
          </Box>
        ))}
      </Box>
      <KeyScope focused={focused}>
        <ContextDockActionStrip
          actions={actions}
          focused={focused}
          header={showInfo}
          onCaption={setCaptionKey}
          onInvoke={invoke}
        />
        {showInfo && (
          <Box
            data-ui-context-dock-info=""
            sx={{ borderTop: `1px solid ${tokens.border.subtle}`, pointerEvents: "none" }}
          >
            {typeof tooltipContent === "function" ? tooltipContent() : tooltipContent}
          </Box>
        )}
      </KeyScope>
      {caption && <DockCaption action={caption} />}
      <Box
        data-ui-context-dock-caption-reserve=""
        aria-hidden
        sx={{
          position: "absolute",
          top: "100%",
          left: 0,
          height: CAPTION_HEIGHT,
          width: "100%",
          pointerEvents: "none",
        }}
      />
      <Box
        data-ui-context-dock-bridge=""
        aria-hidden
        sx={{ position: "absolute", pointerEvents: "auto" }}
      />
    </Box>,
    document.body,
  );
}

/** Layer T-Action. Only a marker occupies the DOM of an idle item. Hover
 * and focus use the same viewport singleton as ordinary Layer T hints. */
export function ContextDock(props: ContextDockProps) {
  const {
    enabled = true,
    anchorRef,
    anchorSelector = DEFAULT_ANCHOR,
    placement = "bottom-end",
    actions,
  } = props;
  const id = useId();
  const marker = useRef<HTMLSpanElement>(null);
  const surface = useRef<HTMLDivElement>(null);
  const latest = useRef(props);
  latest.current = props;
  const [view, setView] = useState<{ anchor: HTMLElement; phase: ContextDockPhase } | null>(null);
  const available = enabled && actions.length > 0;

  useLayoutEffect(() => {
    if (!available) {
      setView(null);
      return;
    }
    const anchor =
      anchorRef?.current ??
      marker.current?.closest<HTMLElement>(anchorSelector) ??
      marker.current?.parentElement;
    if (!anchor) return;
    const stopWatching = acquireLayerT({ document, window, layers: focusLayerStore });
    const onPhase = (phase: ContextDockPhase) => setView({ anchor, phase });
    const unregister = registerContextDock({
      anchor,
      intent: {
        id,
        group: "list",
        leaveDelay: 90,
        containsPointer: (target) => contains(anchor, target) || contains(surface.current, target),
        onShow: () => onPhase("hover"),
        onDismiss: () => setView(null),
        dock: {
          onPhase,
          canFuse: (target) =>
            !contains(surface.current, target) &&
            latest.current.tooltipContent != null &&
            latest.current.hasInformationGain?.(anchor) !== false,
          containsSurface: (target) => contains(surface.current, target),
          containsAction: (target) =>
            contains(surface.current, target) &&
            target instanceof Element &&
            target.closest("[data-ui-context-dock-action], [data-ui-context-dock-info-action]") !== null,
          containsFocus: (target) => {
            // Central keyboard routing can move native focus in window
            // capture, before Layer T sees the original keydown target
            // (which may still be the previous contenteditable editor).
            const active = document.activeElement;
            const owner = contains(anchor, active)
              ? active
              : contains(anchor, target)
                ? target
                : null;
            return (
              owner !== null &&
              !(
                owner instanceof Element &&
                owner.closest(
                  "input, textarea, select, [contenteditable]:not([contenteditable='false'])",
                )
              )
            );
          },
        },
      },
      hasAction: (key) =>
        latest.current.actions.some((action) => action.key === key && !action.disabled),
      invoke: (key) => {
        const action = latest.current.actions.find(
          (action) => action.key === key && !action.disabled,
        );
        if (!action) return false;
        if (!action.held) action.onInvoke(anchor);
        return true;
      },
    });
    return () => {
      unregister();
      stopWatching();
    };
  }, [available, anchorRef, anchorSelector, id]);

  return (
    <>
      <span
        ref={marker}
        hidden
        data-ui-context-dock-anchor=""
        data-ui-context-dock-id={id}
        data-ui-context-dock-keys={
          available
            ? actions
                .filter((action) => !action.disabled)
                .map((action) => action.key)
                .join(" ")
            : undefined
        }
      />
      {available && view && (
        <DockSurface
          dockId={id}
          phase={view.phase}
          anchor={view.anchor}
          surface={surface}
          label={props.label}
          actions={actions}
          placement={placement}
          boundarySelector={props.boundarySelector}
          boundaryAxis={props.boundaryAxis}
          bottomObstacleSelector={props.bottomObstacleSelector}
          fuseOnFocus={props.fuseOnFocus}
          hasInformationGain={props.hasInformationGain}
          tooltipContent={props.tooltipContent}
          invoke={(key) => {
            const action = actions.find(
              (candidate) => candidate.key === key && !candidate.disabled,
            );
            action?.onInvoke(view.anchor);
          }}
        />
      )}
    </>
  );
}

/** A short-lived editor already owns focus and its local key claims. Keep the
 * same exterior dock beside that persistent item for the edit's lifetime;
 * the ordinary hover/Normal-mode host must not steal the text field's keys. */
export function FocusedContextDock({
  anchor,
  ...props
}: Omit<ContextDockProps, "anchorRef" | "anchorSelector" | "enabled"> & { anchor: HTMLElement }) {
  const id = useId();
  const surface = useRef<HTMLDivElement>(null);
  return (
    <DockSurface
      {...props}
      dockId={id}
      phase="focus"
      anchor={anchor}
      surface={surface}
      placement={props.placement ?? "bottom-end"}
      fuseOnFocus
      invoke={(key) => props.actions.find((action) => action.key === key && !action.disabled)?.onInvoke(anchor)}
    />
  );
}
