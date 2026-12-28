import { serviceMark } from "../service/serviceFunctions";
import { cssTint, tokenVar } from "../ui/themes/variables";
import { Compress, Stop, Tune, VerticalAlignBottom } from "@mui/icons-material";
import {
  Badge,
  Box,
  Button,
  CircularProgress,
  DialogContentText,
  IconButton,
  Tooltip,
} from "@mui/material";
import type React from "react";
import { useEffect, useMemo, useState } from "react";
import { createPortal } from "react-dom";
import { resolveSessionAction, type SessionAction } from "../agentCommands";
import type { SessionActionOwner } from "../sessionActionWait";
import { notifyLineageChanged } from "../ancestorHistory";
import { ComposerSheet } from "../ComposerSheet";
import { useTouchComposer } from "../ComposerTextarea";
import { type TranscriptProjection, useExploreAtTail } from "../explore/exploreStore";
import { haptic, importantHaptic } from "../haptic";
import { Kbd, useConfirmEnter } from "../Kbd";
import { ENTER_LABEL, MOD_LABEL } from "../platform";
import type { Status } from "../protocol";
import {
  providerConfigOptionOrder,
  providerConfigOptionPresentations,
  providerConfigOptions,
} from "../providerConfigOptions";
import { sessionProviderUpdate } from "../providerUpdateOffer";
import {
  CLOSE_SESSION_SETTINGS_EVENT,
  OPEN_SESSION_SETTINGS_EVENT,
  pendingSessionSettings,
  type SessionSettingsFocus,
  sessionSettingsEventMatches,
  sessionSettingsFocusFromEvent,
} from "../sessionSettingsOpen";
import { ConfirmSheet } from "../Sheet";
import { requestStickToBottom, setSticky, useSticky } from "../stickyStore";
import { desktopSize, glyphSize } from "../surface/desktopSize";
import {
  autoScrollToggleAction,
  transcriptScrollerDistanceFromLatest,
} from "../transcriptScrollAnchor";
import { useReliableTouchTap } from "../useReliableTouchTap";
import { releaseMobileComposerFocus } from "./mobileComposerFocus";
import {
  cancelTurn,
  resetSession,
  send,
  setSessionConfigOptions,
  submitPrompt,
  useComposerSessionStoreSlice,
} from "./useComposerStoreController";


function CompactReading({
  value,
  muted = false,
}: {
  value: number | "—";
  muted?: boolean;
}): React.JSX.Element {
  const fontSize = value === "—" || value < 10 ? 10.5 : value < 100 ? 9.5 : 8.25;
  return (
    <Box
      component="svg"
      viewBox="0 0 26 26"
      aria-hidden="true"
      sx={{
        width: "100%",
        height: "100%",
        color: muted ? "text.disabled" : "text.secondary",
      }}
    >
      <text
        x="13"
        y="13.25"
        textAnchor="middle"
        dominantBaseline="central"
        fill="currentColor"
        fontFamily="system-ui, -apple-system, BlinkMacSystemFont, sans-serif"
        fontSize={fontSize}
        fontWeight="600"
        letterSpacing={value === 100 ? -0.2 : 0}
        style={{ fontVariantNumeric: "tabular-nums" }}
      >
        {value}
      </text>
    </Box>
  );
}

// A thin ring has less visual mass than a filled toolbar glyph, so give it a
// small optical-size correction while keeping it rem-based. It still follows
// the same global font/icon scaling as its neighbours.
const COMPACT_GAUGE_SIZE = "min(1.75rem, 32px)";

// Context-window fullness (agent-reported over ACP `usage_update`, used/size
// tokens) drawn as a Zed-style ring around an integer 0–100 reading — so ONE
// button both shows exactly how full the window is and compacts it. Colour still
// warns at a glance (amber ≥70%, red ≥90% — the auto-compaction zone), while the
// token counts live in the Compact tooltip. Before the agent reports a size it's
// just the bare Compress icon.
export function CompactIcon({
  used,
  size,
  active,
  stale = false,
}: {
  used: number;
  size: number;
  active: boolean;
  /** A completed compaction left the reading as history: draw the empty
   *  ring around a dimmed "—" instead of the old percentage. */
  stale?: boolean;
}): React.JSX.Element {
  const hasSize = size > 0 && !stale;
  const pct = hasSize
    ? used > 0
      ? Math.max(1, Math.round(Math.min(100, (used / size) * 100)))
      : 0
    : 0;
  // Compaction running right now → an indeterminate terracotta (Claude accent,
  // matching the transcript's CompactingWidget) spinner around a dimmed reading, in
  // the same icon footprint so the toolbar doesn't shift. The button is disabled
  // in this state, so the ring reads as "working", not an affordance.
  if (active) {
    return (
      <Box
        sx={{
          position: "relative",
          width: COMPACT_GAUGE_SIZE,
          height: COMPACT_GAUGE_SIZE,
          flexShrink: 0,
          display: "inline-flex",
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <CircularProgress
          size={COMPACT_GAUGE_SIZE}
          thickness={3}
          sx={{ color: "var(--cb-accent-fg)", position: "absolute", top: 0, left: 0 }}
        />
        {hasSize ? (
          <CompactReading value={pct} muted />
        ) : (
          <Compress sx={{ fontSize: "1.05rem", color: "text.disabled" }} />
        )}
      </Box>
    );
  }
  if (!hasSize && !stale) return <Compress fontSize="small" />;
  const color = pct >= 90 ? "error.main" : pct >= 70 ? "warning.main" : "success.main";
  return (
    <Box
      sx={{
        position: "relative",
        width: COMPACT_GAUGE_SIZE,
        height: COMPACT_GAUGE_SIZE,
        flexShrink: 0,
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <Box
        component="svg"
        viewBox="0 0 26 26"
        aria-hidden="true"
        sx={(_theme) => ({
          position: "absolute",
          inset: 0,
          width: "100%",
          height: "100%",
          color,
          overflow: "visible",
          "& .compact-gauge-track": {
            stroke: cssTint(tokenVar("text.secondary"), 0.38),
          },
        })}
      >
        <circle
          className="compact-gauge-track"
          cx="13"
          cy="13"
          r="11"
          fill="none"
          strokeWidth="2"
        />
        {pct > 0 && (
          <circle
            cx="13"
            cy="13"
            r="11"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap={pct < 100 ? "round" : undefined}
            pathLength="100"
            strokeDasharray={pct < 100 ? `${pct} ${100 - pct}` : undefined}
            transform="rotate(-90 13 13)"
          />
        )}
      </Box>
      <CompactReading value={stale ? "—" : pct} muted={stale} />
    </Box>
  );
}

// Confirm before stopping a running turn — the in-flight turn ends, so a single
// click/Esc must not trigger it. Shared by the navbar's Stop button (SessionControls)
// and the composer editor's Esc-to-stop; each owns its own `open` state, the markup
// is one component. Command/Ctrl+Enter confirms; Esc dismisses (Dialog default).
export function StopConfirmDialog({
  open,
  onClose,
  onConfirm,
}: {
  open: boolean;
  onClose: () => void;
  onConfirm: () => void;
}): React.JSX.Element {
  useConfirmEnter(open, onConfirm);
  return (
    <ConfirmSheet
      open={open}
      onClose={onClose}
      title="Stop the running turn?"
      actions={
        <>
          <Button color="inherit" onClick={onClose} sx={{ textTransform: "none" }}>
            Keep running
            <Kbd keys="Esc" />
          </Button>
          <Button
            color="error"
            variant="contained"
            onClick={onConfirm}
            sx={{ textTransform: "none" }}
          >
            Stop
            <Kbd keys={`${MOD_LABEL}${ENTER_LABEL}`} />
          </Button>
        </>
      }
    >
      <DialogContentText>
        The agent is still working. Stopping ends the current turn; whatever it produced so far
        stays in the transcript.
      </DialogContentText>
    </ConfirmSheet>
  );
}

const TOUCH_HOVER_LATCH_SX = {
  "&[data-touch-activated='true']:hover, &[data-touch-activated='true'].Mui-focusVisible": {
    bgcolor: "transparent",
  },
  "&[data-touch-activated='true']:active": {
    bgcolor: "action.selected",
  },
};

function latchTouchHover(event: React.PointerEvent<HTMLElement>): void {
  if (event.pointerType === "touch") event.currentTarget.dataset.touchActivated = "true";
  else if (event.pointerType === "mouse") delete event.currentTarget.dataset.touchActivated;
}

function clearTouchHoverOnMouse(event: React.PointerEvent<HTMLElement>): void {
  if (event.pointerType === "mouse") delete event.currentTarget.dataset.touchActivated;
}

function clearTouchHoverOnKey(event: React.KeyboardEvent<HTMLElement>): void {
  delete event.currentTarget.dataset.touchActivated;
}

// Mobile keeps the combined auto-scroll + Stop controls. Desktop moves Following
// into the Conversation header and Stop into the Prompt's delivery row.
export function AutoScrollAndStop({
  sessionId,
  status,
  projection = "history",
  dense = false,
}: {
  sessionId: string;
  status: Status;
  projection?: TranscriptProjection | undefined;
  dense?: boolean;
}): React.JSX.Element {
  const sticky = useSticky(sessionId);
  const exploreAtTail = useExploreAtTail(sessionId);
  const [cancelOpen, setCancelOpen] = useState(false);
  const busy = status === "busy";
  const following = projection === "history" ? sticky : sticky && exploreAtTail && busy;
  const size = dense ? "small" : "medium";
  // Commit stationary touch taps on pointerup: iOS WebKit frequently drops the
  // synthetic click when a tap arrests transcript momentum or rolls a few px.
  const followTap = useReliableTouchTap<HTMLButtonElement>((): void => {
    haptic();
    const action = autoScrollToggleAction({
      projection,
      sticky,
      fromBottom: transcriptScrollerDistanceFromLatest(sessionId),
    });
    if (action === "explore_page_bottom") {
      globalThis.dispatchEvent(
        new CustomEvent("cowboy:explore-current-page-bottom", {
          detail: { sessionId },
        }),
      );
      return;
    }
    if (action === "pause_follow") setSticky(sessionId, false);
    else requestStickToBottom(sessionId);
  });
  const stopTap = useReliableTouchTap<HTMLButtonElement>((): void => {
    if (busy) setCancelOpen(true);
  });
  return (
    <>
      {/* Auto-scroll / follow toggle. Default ON (primary = following the latest);
          tap while inactive (or drifted away from latest) → scroll to bottom +
          follow again; tap while active at bottom → stop following. Hover-only
          tooltip so a tap doesn't pop the bubble. */}
      <Tooltip
        title={
          following
            ? "Auto-scroll: on"
            : projection === "explore"
              ? "Scroll to page bottom"
              : "Auto-scroll: off — tap to follow"
        }
        disableFocusListener
        disableTouchListener
      >
        <IconButton
          size={size}
          aria-label={
            following
              ? "auto-scroll on"
              : projection === "explore"
                ? "scroll to page bottom"
                : "auto-scroll off"
          }
          color={following ? "primary" : "default"}
          onPointerDown={(event): void => {
            latchTouchHover(event);
            followTap.onPointerDown(event);
          }}
          onPointerEnter={clearTouchHoverOnMouse}
          onKeyDown={clearTouchHoverOnKey}
          onPointerMove={followTap.onPointerMove}
          onPointerUp={followTap.onPointerUp}
          onPointerCancel={followTap.onPointerCancel}
          onClick={followTap.onClick}
          sx={
            dense
              ? {
                  width: desktopSize(32),
                  height: desktopSize(32),
                  "& .MuiSvgIcon-root": { fontSize: glyphSize(18) },
                }
              : TOUCH_HOVER_LATCH_SX
          }
        >
          <VerticalAlignBottom fontSize={size} />
        </IconButton>
      </Tooltip>
      {/* Stop is ALWAYS shown so the row doesn't reflow when a turn starts/ends —
          just disabled (greyed) when there's no running turn. <span> lets the
          Tooltip attach over the disabled button. */}
      <Tooltip title="Stop">
        <span>
          <IconButton
            size={size}
            color="error"
            aria-label="cancel"
            disabled={!busy}
            onPointerDown={stopTap.onPointerDown}
            onPointerMove={stopTap.onPointerMove}
            onPointerUp={stopTap.onPointerUp}
            onPointerCancel={stopTap.onPointerCancel}
            onClick={stopTap.onClick}
            sx={
              dense
                ? {
                    width: desktopSize(32),
                    height: desktopSize(32),
                    "& .MuiSvgIcon-root": { fontSize: glyphSize(18) },
                  }
                : undefined
            }
          >
            <Stop fontSize={size} />
          </IconButton>
        </span>
      </Tooltip>
      <StopConfirmDialog
        open={cancelOpen}
        onClose={(): void => setCancelOpen(false)}
        onConfirm={(): void => {
          importantHaptic();
          cancelTurn(sessionId);
          setCancelOpen(false);
        }}
      />
    </>
  );
}

// The SESSION-level controls in the navbar: the agent-config ⊟ (options sheet),
// plus — ON MOBILE — the auto-scroll + Stop pair. On desktop those two live in the
// bottom status bar instead (AppStatusBar), so here they're gated to touch.
// Store-driven, so the navbar renders it from just the active session's id + status.
function useSessionControlsModel({ sessionId, status }: { sessionId: string; status: Status }) {
  const { configOptions, session, timelineState } = useComposerSessionStoreSlice(sessionId);
  const touchInput = useTouchComposer();
  const [sheetOpen, setSheetOpen] = useState(false);
  const [sheetFocus, setSheetFocus] = useState<SessionSettingsFocus>("session");
  useEffect(() => {
    const onOpen = (event: Event): void => {
      if (!sessionSettingsEventMatches(event, sessionId)) return;
      if (touchInput) releaseMobileComposerFocus();
      setSheetFocus(sessionSettingsFocusFromEvent(event));
      setSheetOpen(true);
    };
    const onClose = (event: Event): void => {
      if (sessionSettingsEventMatches(event, sessionId)) setSheetOpen(false);
    };
    // A request made from another session's menu arrives before this mounts.
    const pending = pendingSessionSettings(sessionId);
    if (pending) {
      setSheetFocus(pending);
      setSheetOpen(true);
    }
    document.addEventListener(OPEN_SESSION_SETTINGS_EVENT, onOpen);
    document.addEventListener(CLOSE_SESSION_SETTINGS_EVENT, onClose);
    return () => {
      document.removeEventListener(OPEN_SESSION_SETTINGS_EVENT, onOpen);
      document.removeEventListener(CLOSE_SESSION_SETTINGS_EVENT, onClose);
    };
  }, [touchInput, sessionId]);
  const dead = status === "exited" || status === "crashed" || status === "interrupted";
  const providerUpdate = sessionProviderUpdate(session);
  const optionPresentations = useMemo(
    () =>
      providerConfigOptionPresentations(
        session?.provider,
        session?.provider_version,
        session?.provider_generation_digest,
      ),
    [session?.provider, session?.provider_generation_digest, session?.provider_version],
  );
  // Same fixed display order as the old inline chip row, so the sheet's selectors
  // never reshuffle between config_option_update notifications.
  const options = useMemo(() => {
    return providerConfigOptions(session?.provider, configOptions).sort((a, b) => {
      const ai = providerConfigOptionOrder(a, optionPresentations.get(a.id));
      const bi = providerConfigOptionOrder(b, optionPresentations.get(b.id));
      if (ai === bi) return a.id.localeCompare(b.id);
      return ai - bi;
    });
  }, [configOptions, optionPresentations, session?.provider]);
  const showSkeleton =
    !dead && options.length === 0 && (status === "starting" || status === "running");
  const compactAction = useMemo(
    () =>
      resolveSessionAction(
        "compact",
        session?.provider ?? "",
        timelineState.availableCommands,
        session?.provider_version,
        session?.provider_generation_digest,
        session?.next_compact,
      ),
    [
      session?.provider,
      session?.provider_version,
      session?.provider_generation_digest,
      session?.next_compact,
      timelineState.availableCommands,
    ],
  );
  const clearAction = useMemo(
    () =>
      resolveSessionAction(
        "clear",
        session?.provider ?? "",
        timelineState.availableCommands,
        session?.provider_version,
        session?.provider_generation_digest,
      ),
    [
      session?.provider,
      session?.provider_version,
      session?.provider_generation_digest,
      timelineState.availableCommands,
    ],
  );
  const runSessionAction = (action: SessionAction, owner?: SessionActionOwner): Promise<void> => {
    haptic();
    if (action.kind === "reset")
      return resetSession(sessionId, owner).then(() => {
        notifyLineageChanged(sessionId);
      });
    if (action.command !== undefined) {
      return submitPrompt(sessionId, action.command, []);
    }
    return Promise.resolve();
  };
  return {
    session,
    timelineState,
    touchInput,
    sheetOpen,
    setSheetOpen,
    sheetFocus,
    setSheetFocus,
    providerUpdate,
    options,
    showSkeleton,
    compactAction,
    clearAction,
    runSessionAction,
  };
}

export function SessionControls({
  sessionId,
  status,
  projection,
  onProjectionChange,
}: {
  sessionId: string;
  status: Status;
  projection?: TranscriptProjection | undefined;
  onProjectionChange?: ((projection: TranscriptProjection) => void) | undefined;
}): React.JSX.Element {
  const {
    session,
    timelineState,
    touchInput,
    sheetOpen,
    setSheetOpen,
    sheetFocus,
    setSheetFocus,
    providerUpdate,
    options,
    showSkeleton,
    compactAction,
    clearAction,
    runSessionAction,
  } = useSessionControlsModel({ sessionId, status });
  return (
    <>
      {session && (
        <Tooltip
          title={
            providerUpdate ? `Options · ${providerUpdate.version} update available` : "Options"
          }
        >
          <IconButton
            aria-label={providerUpdate ? "options, Provider update available" : "options"}
            {...serviceMark("session.settings", sessionId, session ?? undefined)}
            onPointerDown={(event): void => {
              // Session settings lives in the navbar, outside the Composer's
              // focus region. Release the active Mobile editor while the
              // pointer gesture still owns it; by click time WebKit may have
              // focused this button and hidden the keyboard without clearing
              // the Composer's :focus-within geometry.
              if (event.pointerType === "touch") {
                event.currentTarget.dataset.touchActivated = "true";
              } else if (event.pointerType === "mouse") {
                delete event.currentTarget.dataset.touchActivated;
              }
              if (touchInput) releaseMobileComposerFocus();
            }}
            onPointerEnter={(event): void => {
              if (event.pointerType === "mouse") {
                delete event.currentTarget.dataset.touchActivated;
              }
            }}
            onKeyDown={(event): void => {
              delete event.currentTarget.dataset.touchActivated;
            }}
            onClick={(event): void => {
              // Keyboard navigation does not emit pointerdown. Keep the same
              // transition boundary for accessibility and hardware keyboards.
              if (touchInput) releaseMobileComposerFocus();
              setSheetFocus("session");
              setSheetOpen(true);
              // The sheet's footer dismiss mounts under this tap. Blur so
              // WebKit cannot leave :hover/:focus paint on the trigger or
              // retarget it onto the new close control at the bottom.
              if (touchInput) event.currentTarget.blur();
            }}
            sx={{
              // Same latch as the hamburger / Code buttons: iOS synthesizes
              // :hover after a finger tap and leaves this navbar control
              // looking selected, which then reads as a highlighted bottom
              // chrome once the session sheet covers it.
              "&[data-touch-activated='true']:hover, &[data-touch-activated='true'].Mui-focusVisible":
                {
                  bgcolor: "transparent",
                },
              "&[data-touch-activated='true']:active": {
                bgcolor: "action.selected",
              },
            }}
          >
            <Badge
              variant="dot"
              color="primary"
              overlap="circular"
              invisible={providerUpdate === null}
              data-provider-update-badge={providerUpdate !== null || undefined}
            >
              <Tune />
            </Badge>
          </IconButton>
        </Tooltip>
      )}
      {/* Auto-scroll + Stop ride the navbar on MOBILE; desktop puts them in the
          bottom status bar instead (see AppStatusBar), so gate them to touch here. */}
      {touchInput && (
        <AutoScrollAndStop sessionId={sessionId} status={status} projection={projection} />
      )}
      {/* Portal to <body>: SessionControls lives inside the navbar (a low z-index
          stacking context), but the mobile config sheet is a NON-portaled DetentSheet
          (position:fixed + zIndex.modal, rendered inline). Mounted in the navbar it
          would be trapped BELOW the floating composer (its own higher stacking
          context), which then bleeds through the open sheet. Portaling lifts it to the
          top stacking context so it covers everything, like every other app sheet. */}
      {createPortal(
        <ComposerSheet
          open={sheetOpen}
          focus={sheetFocus}
          onClose={(): void => {
            setSheetOpen(false);
            setSheetFocus("session");
          }}
          session={session}
          options={options}
          loading={showSkeleton}
          status={status}
          compacting={status === "busy" && timelineState.compactingTail}
          compactAction={compactAction}
          clearAction={clearAction}
          onSessionAction={runSessionAction}
          projection={projection}
          onProjectionChange={onProjectionChange}
          onApplyPreset={(changes): Promise<void> => setSessionConfigOptions(sessionId, changes)}
          onSelectOption={(configId, value): boolean =>
            send({
              type: "set_config_option",
              session_id: sessionId,
              config_id: configId,
              value,
            })
          }
        />,
        document.body,
      )}
    </>
  );
}
