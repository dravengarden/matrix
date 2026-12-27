import { joinedSession } from "./joinedSession";
import { heldDelivery, heldMark } from "./service/serviceFunctions";
import {
  type KeyboardEvent as ReactKeyboardEvent,
  createContext,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import {
  Box,
  ListItemIcon,
  ListItemText,
  Menu,
  MenuItem,
  type PopoverActions,
} from "@mui/material";
import {
  AltRoute,
  ArrowForward,
  FirstPage,
  PauseCircleOutline,
  SaveOutlined,
  SkipNext,
  Stop,
} from "@mui/icons-material";
import type { DeliveryTarget } from "./currentTurnDelivery";
import {
  cachedDeliveryOptions,
  type DeliveryOptions,
  readDeliveryOptionsRetrying,
} from "./deliveryPolicy";
import {
  desktopIdleDeliveryMenu,
  desktopLifecycleRows,
  deliveryPickerLayer,
  type DeliveryRow,
  type DeliveryRowId,
  handleDeliveryPickerKey,
  registerDeliveryPickerCommands,
} from "./deliveryPickerCommands";
import { DesktopShortcut, desktopShortcutCaps } from "./desktop/commands/DesktopKeycap";
import { desktopCompositionActive } from "./desktop/commands/keyIntent";
import {
  DESKTOP_FOCUS_LAYER_ATTRIBUTE,
  useDesktopFocusLayer,
} from "./desktop/desktopLayerFocusStore";
import {
  Keycap,
  KeyLayerGate,
  KeyScope,
  UI_FOCUS_ITEM_GUTTER,
  UI_RADIUS,
  uiFocusItemSx,
  uiFocusSurfaceSx,
  uiSize,
  useFocusLayerTop,
  useUiTokens,
} from "./ui";
import { resolveDeliveryPickerState, type DeliveryPickerState } from "./wrapUpDelivery";
import { useSurfaceProfile } from "./surface/SurfaceProfile";

// The worker names a cycle the agent runs on its own (for example Claude's
// follow-up to a finished background task) with this prefix. Steering joins
// that cycle instead of waiting for it to end.
const NATIVE_CYCLE_PREFIX = "native-";

export interface DeliveryPickerProps {
  sessionId: string;
  anchor: HTMLElement | null;
  busy: boolean;
  paused: boolean;
  queueCount: number;
  onClose: () => void;
  onNextTurn: () => void;
  onQueueFront: () => void;
  /** `target` is the live turn this opening read; absent when the read has
   *  not returned yet, in which case the delivery captures it on submit. */
  onSteer: (target: DeliveryTarget | undefined, nextCheckpoint?: boolean) => void;
  onSendAndPause: () => void;
  onStop: () => void;
  /** Desktop New Prompt can park its captured buffer instead of delivering. */
  onSaveDraft?: (() => void) | undefined;
  /** Use the Cockpit's Draft ↔ Queue lifecycle vocabulary. */
  desktopLifecycle?: boolean | undefined;
  /** A pre-existing draft, not a fresh Owner-authored prompt (both surfaces). */
  stagedDraft?: boolean | undefined;
  /** A message already in the Queue: it can Steer into the current turn or
   *  move to the front; "Next turn" (it is queued) and "Send & pause" do not
   *  apply. `queueCount` is then the number of messages ahead of it. */
  queued?: boolean;
  /** Desktop's held queue editor can save and deliver its existing row.
   * Unlike the list's push-forward action, it needs a Send/Next turn choice. */
  queuedEditor?: boolean;
  /** Preparing, disconnected or awaiting-input sessions still need the
   * full delivery menu even when they are not executing an active turn. */
  idleReady?: boolean;
  /** The client's live view (connected, busy, current-turn capable). Steer is
   *  offered from it at once instead of waiting for the options read. */
  steerReady?: boolean;
  /** Live readiness for Antigravity wrap-up steering. */
  wrapUpReady?: boolean;
  /** Whether the session's current agent context has no pending/unresolved switch. */
  contextReady?: boolean;
  /** True when the message is Owner-authored (false for Peer/Automation/legacy rows). */
  ownerAuthored?: boolean;
  /** Row id held for editing by this very editor so self-editing does not block wrap-up. */
  editingRowId?: string | null;
  /** Confirmed edit-hold lease token matching `editingRowId`. */
  editingToken?: string | null;
  /** Antigravity wrap-up action (front-queue + target-fenced wrap-up hint). */
  onWrapUp?: (target: DeliveryTarget | undefined) => void;
  /** Disable Steer/checkpoint regardless of legacy Controller capability flags. */
  disallowSteer?: boolean;
  /** Preferred horizontal anchor alignment on Desktop (`right` for Composer Send, `left` for left-aligned card actions). */
  align?: "left" | "right" | undefined;
  /** Optional pre-resolved delivery policy (skips live network fetch in pure views/stories). */
  deliveryOptions?: DeliveryOptions;
}

/** The workbench provides these capabilities at its canvas/dialog seam.
 * Other shared picker callers (in particular Mobile) need not know about them. */
export const DesktopPromptDeliveryContext = createContext<
  Pick<DeliveryPickerProps, "onSaveDraft" | "desktopLifecycle" | "stagedDraft">
>({});

export function DeliveryPicker(props: DeliveryPickerProps): React.JSX.Element | null {
  const desktop = useSurfaceProfile().kind === "desktop";
  const context = useContext(DesktopPromptDeliveryContext);
  const nextOnly = joinedSession(props.sessionId);
  const held = (id: string | undefined) => heldDelivery(id, props.sessionId);
  const onSaveDraft = desktop ? (props.onSaveDraft ?? context.onSaveDraft) : undefined;
  const stagedDraft = Boolean(props.stagedDraft ?? (desktop && context.stagedDraft));
  const lifecycle =
    desktop &&
    (props.desktopLifecycle ?? context.desktopLifecycle ?? Boolean(onSaveDraft || stagedDraft));
  const layerId = `delivery-picker:${useId()}`;
  const tokens = useUiTokens();
  const visibleRoutes = useRef(new Set<DeliveryRowId>());
  const opening = useRef(0);
  const wasOpen = useRef(false);
  const [loaded, setLoaded] = useState<{ key: string; options: DeliveryOptions } | null>(null);
  const [errorState, setErrorState] = useState<{ key: string; message: string } | null>(null);
  const list = useRef<HTMLUListElement>(null);
  const position = useRef<PopoverActions>(null);
  const interacted = useRef(false);
  const initializedFocus = useRef(false);
  // Options are fetched for each opening. The picker stays mounted while
  // closed, so the previous opening's options are still in state on reopen;
  // only a reply for this opening may choose the initial row.
  const optionsCurrent = useRef(false);
  const idleOpening = useRef(false);
  const open = props.anchor !== null;
  const idleReady = desktopIdleDeliveryMenu({ desktop, ...props });
  const queueFirst = lifecycle && props.busy && !props.queued && props.queueCount > 0;
  useDesktopFocusLayer(
    deliveryPickerLayer(layerId, lifecycle && Boolean(onSaveDraft), props.busy),
    desktop && open,
  );
  const live = useFocusLayerTop(layerId, desktop && open);
  if (open && !wasOpen.current) {
    opening.current += 1;
    interacted.current = false;
    initializedFocus.current = false;
    idleOpening.current = idleReady;
    visibleRoutes.current.clear();
  }
  // A busy opening must never lose a focused Steer/Queue-first row just
  // because the turn ended or the queue drained while the menu was open.
  if (!idleReady) idleOpening.current = false;
  const compactIdle = idleOpening.current && idleReady;
  wasOpen.current = open;
  const openingKey = open ? `${props.sessionId}:${opening.current}` : "";
  const fresh = Boolean((desktop && props.deliveryOptions) || (open && loaded?.key === openingKey));
  const options =
    props.deliveryOptions ??
    (fresh ? loaded!.options : open ? cachedDeliveryOptions(props.sessionId) : null);
  const error = errorState?.key === openingKey ? errorState.message : null;
  const { virtualAnchor, placement } = useDeliveryAnchor(props.anchor, desktop, position, props.align);
  useEffect(() => {
    if (!open || props.deliveryOptions || nextOnly) return;
    let live = true;
    // The default row comes from the best-known policy immediately; nothing
    // waits for the network to show or move.
    optionsCurrent.current = true;
    const key = openingKey;
    void readDeliveryOptionsRetrying(props.sessionId)
      .then((value) => {
        if (!live) return;
        setLoaded({ key, options: value });
      })
      .catch((reason: unknown) => {
        if (live) setErrorState({ key, message: String(reason) });
      });
    return () => {
      live = false;
      optionsCurrent.current = false;
      initializedFocus.current = false;
    };
  }, [open, openingKey, props.deliveryOptions, props.sessionId, nextOnly]);
  const policy = resolveDeliveryPickerState({
    busy: props.busy,
    paused: props.paused,
    queued: Boolean(props.queued),
    stagedDraft,
    queueCount: props.queueCount,
    steerReady: Boolean(props.steerReady),
    wrapUpReady: Boolean(props.wrapUpReady),
    contextReady: props.contextReady ?? true,
    ownerAuthored: props.ownerAuthored ?? true,
    editingRowId: props.editingRowId ?? null,
    editingToken: props.editingToken ?? null,
    disallowSteer: Boolean(props.disallowSteer),
    fresh,
    error,
    options,
  });
  const { target, steer, checkpoint, showWrapUp, wrapUp, preferred: policyPreferred } = policy;
  if (props.busy && (nextOnly || steer || (!fresh && props.steerReady))) visibleRoutes.current.add("steer");
  if (props.busy && (checkpoint || options?.controls.next_checkpoint))
    visibleRoutes.current.add("checkpoint");
  if (props.busy && showWrapUp) visibleRoutes.current.add("wrap_up");
  if (props.busy) visibleRoutes.current.add("stop");
  const lifecycleRows = lifecycle
    ? desktopLifecycleRows({
        compactIdle,
        busy: props.busy,
        paused: props.paused,
        queued: Boolean(props.queued),
        queuedEditor: Boolean(props.queuedEditor),
        queueCount: props.queueCount,
        saveDraft: Boolean(onSaveDraft),
        contextReady: props.contextReady ?? true,
        visibleRoutes: visibleRoutes.current,
        policy,
      })
    : null;
  const policyDefault =
    nextOnly || compactIdle ||
    (props.queuedEditor &&
      ((policyPreferred === "front" && props.queueCount === 0) || (!props.busy && !props.paused)))
      ? "next"
      : policyPreferred;
  const preferred =
    lifecycleRows &&
    !lifecycleRows.some(
      (row) =>
        row.id === policyDefault && (!row.disabled || (!fresh && policyDefault === "wrap_up")),
    )
      ? (lifecycleRows.find((row) => row.id === "next" && !row.disabled)?.id ??
        lifecycleRows.find((row) => !row.disabled && row.id !== "stop")?.id ??
        lifecycleRows[0]?.id)
      : policyDefault;
  const preferredRef = useRef(preferred);
  preferredRef.current = preferred;
  // The list mounts a frame after `open` (MUI portals on its own effect), and
  // the options reply may land before or after it. Whichever comes second
  // focuses the preferred row; until then the list itself holds focus so the
  // Vim keys already move. Only an actually focused row completes this.
  const focusInitial = (): void => {
    const root = list.current;
    if (!root || initializedFocus.current || interacted.current) return;
    const row =
      nextOnly || compactIdle || lifecycle || props.deliveryOptions || optionsCurrent.current
        ? root.querySelector<HTMLElement>(`[data-delivery-command="${preferredRef.current}"]`)
        : null;
    if (row) {
      initializedFocus.current = true;
      row.focus();
      if (desktop) row.scrollIntoView({ block: "nearest" });
    } else if (!root.contains(document.activeElement)) {
      root.focus();
    }
  };
  useEffect(() => {
    if (open && (compactIdle || options)) focusInitial();
  }, [open, options, preferred, compactIdle, fresh]);
  // Keep a disabled row focusable after live invalidation. Activation must not
  // advance to a different action just because the original turn has ended.
  const choose = (id: string | undefined): void => {
    if (held(id)) return;
    if (desktop && desktopCompositionActive()) return;
    if (lifecycleRows && !lifecycleRows.some((row) => row.id === id && !row.disabled)) return;
    if (id === "save_draft") onSaveDraft?.();
    else if (id === "stop") props.onStop();
    else if (id === "wrap_up" && wrapUp) props.onWrapUp?.(target);
    else if (id === "steer" && steer) props.onSteer(target);
    else if (id === "checkpoint" && checkpoint) props.onSteer(target, true);
    else if (id === "next") props.onNextTurn();
    else if (id === "front" && (props.queueCount > 0 || (lifecycle && !props.queued)))
      props.onQueueFront();
    else if (id === "pause" && (!stagedDraft || props.contextReady !== false))
      props.onSendAndPause();
  };
  const commands = useRef({
    interact: (): void => {
      interacted.current = true;
    },
    activate: choose,
    close: props.onClose,
    stop: () => {
      if (props.busy || !lifecycle) props.onStop();
    },
    keys: { desktop, saveDraft: lifecycle && Boolean(onSaveDraft), queueFirst },
  });
  commands.current = {
    interact: (): void => {
      interacted.current = true;
    },
    activate: choose,
    close: props.onClose,
    stop: () => {
      if (props.busy || !lifecycle) props.onStop();
    },
    keys: { desktop, saveDraft: lifecycle && Boolean(onSaveDraft), queueFirst },
  };
  if (!open) return null;
  const menu = (
    <Menu
      open
      action={position}
      {...(desktop ? { [DESKTOP_FOCUS_LAYER_ATTRIBUTE]: layerId } : {})}
      marginThreshold={desktop ? DELIVERY_STATUS_MARGIN : 16}
      anchorEl={virtualAnchor.current}
      onClose={props.onClose}
      disableRestoreFocus
      autoFocus={false}
      disableAutoFocusItem
      anchorOrigin={{
        vertical: desktop && placement.side === "below" ? "bottom" : "top",
        horizontal: desktop ? placement.horizontal : "right",
      }}
      transformOrigin={{
        vertical: desktop && placement.side === "below" ? "top" : "bottom",
        horizontal: desktop ? placement.horizontal : "right",
      }}
      slotProps={{
        paper: {
          sx: {
            width: "max-content",
            minWidth: "max(200px, 14rem)",
            maxWidth: "calc(100vw - 24px)",
            mt: desktop && placement.side === "below" ? 0.5 : 0,
            mb: desktop && placement.side === "below" ? 0 : 1,
            borderRadius: "0.875rem",
            "& .MuiMenuItem-root": {
              minHeight: 40,
              px: 1.25,
              py: 0.75,
              gap: 1,
              fontSize: "0.875rem",
              borderRadius: "0.5rem",
              "&.Mui-disabled": {
                color: "text.disabled",
                bgcolor: "transparent",
                opacity: 1,
              },
            },
            // Desktop is a keyboard list: the cursor row is always visible,
            // including after a pointer opened the picker. It must outrank the
            // global touch rule that clears latched focus fills, which also
            // matches a touchscreen laptop (any-pointer: coarse).
            ...(desktop && {
              maxWidth: "calc(100vw - 88px)",
              minWidth: "min(200px, calc(100vw - 88px))",
              maxHeight: `min(${placement.maxHeight}px, 62dvh)`,
              overflowY: "auto",
              borderRadius: `${UI_RADIUS.panel}px`,
              bgcolor: tokens.surface.panel,
              ...uiFocusSurfaceSx(live),
              "& .MuiMenuItem-root": {
                minHeight: uiSize(28),
                px: uiSize(8),
                py: uiSize(4),
                gap: uiSize(5),
                fontSize: uiSize(12),
                borderRadius: `${UI_RADIUS.control}px`,
                border: "1px solid transparent",
                whiteSpace: "normal",
                position: "relative",
                ...uiFocusItemSx(false, false),
                "&.Mui-disabled": { color: tokens.text.muted, bgcolor: "transparent", opacity: 1 },
                ...(live && {
                  "&:focus": {
                    ...uiFocusItemSx(),
                    backgroundColor: `${tokens.accent.softBg} !important`,
                    zIndex: 1,
                  },
                }),
              },
            }),
            "& .MuiListItemText-root": { my: 0 },
            "& .MuiListItemIcon-root": { minWidth: "1.5rem", color: "inherit" },
            "& .MuiSvgIcon-root": { fontSize: "1.125rem" },
            "& .MuiListItemText-primary": { fontSize: "inherit" },
            "& .MuiListItemText-secondary": {
              color: "inherit",
              fontSize: "0.75rem",
              lineHeight: 1.4,
              whiteSpace: "normal",
            },
          },
        },
        list: {
          sx: { p: desktop ? UI_FOCUS_ITEM_GUTTER : 0.5 },
          onPointerDown: () => {
            if (desktop) interacted.current = true;
          },
          ref: (element: HTMLUListElement | null): void => {
            list.current = element;
            if (element) {
              element.dataset.deliveryPicker = "true";
              registerDeliveryPickerCommands(element, () => commands.current);
            }
            if (element) focusInitial();
          },
          tabIndex: -1,
          "aria-label": "Choose delivery",
          "aria-busy": !nextOnly && !compactIdle && !fresh && !error,
          disabledItemsFocusable: true,
          onKeyDownCapture: (event: ReactKeyboardEvent<HTMLUListElement>): void => {
            // Desktop handles this at capture in its central dispatcher;
            // mobile hardware keyboards use the same scoped registry here.
            if (event.nativeEvent.defaultPrevented) return;
            if (handleDeliveryPickerKey(event.nativeEvent)) {
              event.stopPropagation();
            }
          },
        },
      }}
    >
      {lifecycleRows
        ? lifecycleDeliveryRows(lifecycleRows, choose, held)
        : legacyDeliveryRows(props, compactIdle, policy, options, choose, held)}
      {desktop && <DeliveryPickerHints />}
    </Menu>
  );
  return desktop ? (
    <KeyLayerGate layerId={layerId} live>
      <KeyScope focused>{menu}</KeyScope>
    </KeyLayerGate>
  ) : (
    menu
  );
}

const DELIVERY_STATUS_MARGIN = 44;
const DELIVERY_HORIZONTAL_MIN = 260;
export function desktopDeliveryPlacement(
  rect: Pick<DOMRect, "top" | "bottom"> & Partial<Pick<DOMRect, "left" | "right">> | null,
  height: number,
  width = globalThis.window?.innerWidth ?? 1280,
  preferredAlign: "left" | "right" = "right",
) {
  // MUI also clamps to this inset; a scrollable paper cannot cross the
  // persistent Desktop Status Bar, even when an anchor sits near the edge.
  const above = Math.max(0, (rect?.top ?? height) - DELIVERY_STATUS_MARGIN - 4);
  const below = Math.max(0, height - (rect?.bottom ?? height) - DELIVERY_STATUS_MARGIN - 4);
  const side = above >= below ? "above" : "below";
  const rightSpace = rect?.left !== undefined ? Math.max(0, width - rect.left - 16) : width;
  const leftSpace = rect?.right !== undefined ? Math.max(0, rect.right - 16) : width;
  const horizontal: "left" | "right" =
    preferredAlign === "left"
      ? rightSpace >= DELIVERY_HORIZONTAL_MIN || rightSpace >= leftSpace
        ? "left"
        : "right"
      : leftSpace >= DELIVERY_HORIZONTAL_MIN || leftSpace >= rightSpace
        ? "right"
        : "left";
  return {
    side,
    horizontal,
    maxHeight: Math.max(1, Math.floor(side === "above" ? above : below)),
  } as const;
}

function useDeliveryAnchor(
  anchor: HTMLElement | null,
  desktop: boolean,
  position: React.RefObject<PopoverActions | null>,
  preferredAlign: "left" | "right" = "right",
) {
  const open = anchor !== null;
  const anchorRect = useRef<DOMRect | null>(null);
  // Keyboard dismissal and busy/idle transitions can replace the real button.
  // Retain the last visible rect instead of letting Popover fall back to body.
  if (anchor?.isConnected) {
    const rect = anchor.getBoundingClientRect();
    if (rect.width > 0 && rect.height > 0) anchorRect.current = rect;
  }
  const virtualAnchor = useRef({
    nodeType: 1 as const,
    getBoundingClientRect: (): DOMRect => anchorRect.current ?? new DOMRect(),
  });
  const [placement, setPlacement] = useState(() =>
    desktopDeliveryPlacement(
      anchorRect.current,
      globalThis.window?.innerHeight ?? 800,
      globalThis.window?.innerWidth ?? 1280,
      preferredAlign,
    ),
  );
  const refreshPlacement = (): void => {
    const next = desktopDeliveryPlacement(
      anchorRect.current,
      window.innerHeight,
      window.innerWidth,
      preferredAlign,
    );
    setPlacement((prev) =>
      prev.side === next.side &&
      prev.horizontal === next.horizontal &&
      prev.maxHeight === next.maxHeight
        ? prev
        : next,
    );
  };
  useLayoutEffect(() => {
    if (desktop && open) refreshPlacement();
  }, [desktop, open, anchor, preferredAlign]);
  useEffect(() => {
    if (!open) return;
    const viewport = window.visualViewport;
    if (!desktop && !viewport) return;
    let frame = 0;
    const reposition = (): void => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        if (anchor?.isConnected) {
          const rect = anchor.getBoundingClientRect();
          if (rect.width > 0 && rect.height > 0) anchorRect.current = rect;
        }
        if (desktop) refreshPlacement();
        position.current?.updatePosition();
      });
    };
    // iOS can animate the visual viewport without a window resize while the
    // software keyboard closes. Follow the send anchor without moving focus.
    viewport?.addEventListener("resize", reposition);
    viewport?.addEventListener("scroll", reposition);
    if (desktop) window.addEventListener("resize", reposition);
    return () => {
      cancelAnimationFrame(frame);
      viewport?.removeEventListener("resize", reposition);
      viewport?.removeEventListener("scroll", reposition);
      if (desktop) window.removeEventListener("resize", reposition);
    };
  }, [open, anchor, desktop]);
  return { virtualAnchor, placement };
}

type HeldRow = (id: string) => string | undefined;

function lifecycleDeliveryRows(
  rows: readonly DeliveryRow[],
  onChoose: (id: DeliveryRowId) => void,
  held: HeldRow,
): React.ReactNode[] {
  const icons = {
    steer: AltRoute,
    wrap_up: AltRoute,
    next: ArrowForward,
    front: FirstPage,
    checkpoint: SkipNext,
    pause: PauseCircleOutline,
    save_draft: SaveOutlined,
    stop: Stop,
  };
  return rows.map((row) => {
    const Icon = icons[row.id];
    return (
      <MenuItem
        key={row.id}
        data-delivery-command={row.id}
        disabled={(row.disabled ?? false) && !held(row.id)}
        {...heldMark(held(row.id))}
        onClick={() => onChoose(row.id)}
      >
        <ListItemIcon>
          <Icon {...(row.id === "front" ? { sx: { transform: "rotate(90deg)" } } : {})} />
        </ListItemIcon>
        <ListItemText primary={row.title} secondary={row.detail} />
        {row.shortcut && <Keycap keys={desktopShortcutCaps(row.shortcut).join(" ")} size="xs" />}
        {row.shortcut === "Enter" && (
          <Keycap keys={desktopShortcutCaps("Mod+Enter").join(" ")} size="xs" />
        )}
        {row.id === "save_draft" && <Keycap keys="D" size="xs" />}
      </MenuItem>
    );
  });
}

// Keep the Mobile rows as direct Menu children (not another focus or layout
// wrapper). Shared callers which use the legacy vocabulary keep their policy.
function legacyDeliveryRows(
  props: DeliveryPickerProps,
  compactIdle: boolean,
  policy: DeliveryPickerState,
  options: DeliveryOptions | null,
  choose: (id: DeliveryRowId) => void,
  held: HeldRow,
): React.ReactNode[] {
  return [
    !compactIdle && (
      <PrimaryDeliveryRow
        key="primary"
        showWrapUp={policy.showWrapUp}
        wrapUp={policy.wrapUp}
        wrapUpUnavailable={policy.wrapUpUnavailable}
        steer={policy.steer}
        unavailable={policy.unavailable}
        paused={props.paused}
        nativeCycle={Boolean(policy.target?.turn_id.startsWith(NATIVE_CYCLE_PREFIX))}
        onChoose={choose}
        held={held("steer")}
      />
    ),
    (!props.queued || props.queuedEditor) && (
      <MenuItem key="next" data-delivery-command="next" onClick={() => choose("next")}>
        <ListItemIcon>
          <ArrowForward />
        </ListItemIcon>
        <ListItemText
          primary={compactIdle ? "Send" : "Next turn"}
          secondary={props.paused ? "Queue stays paused" : undefined}
        />
      </MenuItem>
    ),
    !compactIdle && (
      <MenuItem
        key="front"
        data-delivery-command="front"
        disabled={props.queueCount === 0 && !held("front")}
        {...heldMark(held("front"))}
        onClick={() => choose("front")}
      >
        <ListItemIcon>
          <FirstPage sx={{ transform: "rotate(90deg)" }} />
        </ListItemIcon>
        <ListItemText
          primary="Queue first"
          secondary={
            props.queueCount === 0
              ? props.queued
                ? "Already first"
                : "No queued messages"
              : props.queued && !props.paused
                ? "Runs when the current turn ends"
                : props.paused
                  ? "Queue stays paused"
                  : undefined
          }
        />
      </MenuItem>
    ),
    !compactIdle &&
      (options?.controls.next_checkpoint || options?.policy.mode === "tool_boundary") && (
        <MenuItem
          key="checkpoint"
          data-delivery-command="checkpoint"
          disabled={!policy.checkpoint && !held("checkpoint")}
          {...heldMark(held("checkpoint"))}
          onClick={() => choose("checkpoint")}
        >
          <ListItemIcon>
            <SkipNext />
          </ListItemIcon>
          <ListItemText
            primary={props.paused ? "Next checkpoint · once" : "Next checkpoint"}
            secondary={
              !policy.checkpoint
                ? policy.steer
                  ? "Not available on this worker"
                  : policy.unavailable
                : props.paused
                  ? "Queue stays paused"
                  : undefined
            }
          />
        </MenuItem>
      ),
    !props.queued && (
      <MenuItem
        key="pause"
        data-delivery-command="pause"
        disabled={props.stagedDraft && props.contextReady === false}
        {...heldMark(held("pause"))}
        onClick={() => choose("pause")}
      >
        <ListItemIcon>
          <PauseCircleOutline />
        </ListItemIcon>
        <ListItemText
          primary="Send & pause"
          secondary={
            props.stagedDraft && props.contextReady === false
              ? "Resolve the pending agent context first"
              : compactIdle
                ? "Enqueue · queue stays paused"
                : "Enqueue · current turn continues"
          }
        />
      </MenuItem>
    ),
  ];
}

function DeliveryPickerHints(): React.JSX.Element {
  return (
    <Box
      component="li"
      role="presentation"
      data-delivery-picker-hints
      sx={{
        display: "flex",
        alignItems: "center",
        gap: 0.75,
        mt: 0.5,
        px: 1.25,
        pt: 0.75,
        pb: 0.25,
        typography: "caption",
        color: "text.secondary",
        fontSize: "0.6875rem",
        whiteSpace: "nowrap",
      }}
    >
      <DesktopShortcut shortcut="J/K" quiet />
      Move
      <DesktopShortcut shortcut="Enter" quiet />
      Choose
      <DesktopShortcut shortcut="Esc" quiet />
      Close
    </Box>
  );
}

function PrimaryDeliveryRow(props: {
  showWrapUp: boolean;
  wrapUp: boolean;
  wrapUpUnavailable: string;
  steer: boolean;
  unavailable: string;
  paused: boolean;
  nativeCycle: boolean;
  onChoose: (id: DeliveryRowId) => void;
  held: string | undefined;
}): React.JSX.Element {
  if (props.showWrapUp && !props.held) {
    return (
      <MenuItem
        data-delivery-command="wrap_up"
        disabled={!props.wrapUp}
        onClick={() => props.onChoose("wrap_up")}
      >
        <ListItemIcon>
          <AltRoute />
        </ListItemIcon>
        <ListItemText
          primary="Wrap up & send next"
          secondary={
            props.wrapUp
              ? "Asks agent to finish current step, then sends next"
              : props.wrapUpUnavailable
          }
        />
      </MenuItem>
    );
  }
  return (
    <MenuItem
      data-delivery-command="steer"
      disabled={!props.steer && !props.held}
      {...heldMark(props.held)}
      onClick={() => props.onChoose("steer")}
    >
      <ListItemIcon>
        <AltRoute />
      </ListItemIcon>
      <ListItemText
        primary={props.paused ? "Steer once" : "Steer"}
        secondary={
          !props.steer
            ? props.unavailable
            : props.paused
              ? "Queue stays paused"
              : props.nativeCycle
                ? "Joins the agent's follow-up now"
                : undefined
        }
      />
    </MenuItem>
  );
}
