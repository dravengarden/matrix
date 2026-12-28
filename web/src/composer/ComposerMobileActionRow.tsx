import { ServiceGate } from "../service/ServiceGate";
import { type ServiceFunction, serviceMark } from "../service/serviceFunctions";
import { useSessionMeta } from "../service/sessionOffers";
import { JoinedControls } from "../JoinedControls";
import { joinedSession } from "../joinedSession";
import { MobileBtwButton } from "../btw/MobileBtwSheet";
import {
  AlternateEmail,
  AttachFile,
  CleaningServices,
} from "@mui/icons-material";
import { Box, CircularProgress, IconButton, Stack, Tooltip } from "@mui/material";
import type React from "react";
import { ComposerToolbarSettings } from "../ComposerToolbarSettings";
import { compactTooltip } from "../contextUsageRecord";
import { TOOLBAR_ICON_BTN } from "../PendingPanel";
import { ENTER_LABEL, MOD_LABEL } from "../platform";
import { SendDeliveryIcon } from "../SendDeliveryIcon";
import { MobileSessionActivityButton } from "../tasks/MobileSessionActivityButton";
import type { ComposerMobileCardProps } from "./ComposerMobileCard";
import { CompactIcon } from "./ComposerSessionControls";
import {
  dismissMobileSoftwareKeyboard,
  noteMobileKeyboardDismissed,
  releaseMobileComposerFocus,
} from "./mobileComposerFocus";

const AGENT_BOOTING_HINT = "Available once the agent is ready";
// The pre-decomposition send button: a 40px icon target in the toolbar's
// own colour language, never a filled disc that outweighs its row.
const MOBILE_SEND_BTN = {
  ...TOOLBAR_ICON_BTN,
  width: "2.5rem",
  height: "2.5rem",
  minWidth: 40,
  minHeight: 40,
  position: "relative",
  p: 0,
  "& .MuiSvgIcon-root": { fontSize: "1.5rem" },
} as const;
const TOOLBAR_MIN_H = {
  minHeight: 34,
  "@media (pointer: coarse)": { minHeight: 40 },
} as const;

function ClearConversationButton({
  sessionId,
  preparing,
  agentActionsDisabled,
  clearAction,
  surfaces,
}: ComposerMobileCardProps) {
  const held = serviceMark("session.clear", sessionId, useSessionMeta(sessionId));
  if (!clearAction && !held["data-service-later"]) return null;
  return (
    <Tooltip title={preparing ? AGENT_BOOTING_HINT : "Clear conversation"}>
      <span>
        <IconButton
          aria-label="clear conversation"
          disabled={agentActionsDisabled && !held["data-service-later"]}
          {...held}
          sx={TOOLBAR_ICON_BTN}
          onClick={(): void => {
            if (clearAction) surfaces.open({ kind: "context", action: clearAction });
          }}
        >
          <CleaningServices fontSize="small" />
        </IconButton>
      </span>
    </Tooltip>
  );
}

export function ComposerMobileActionRow(props: ComposerMobileCardProps): React.JSX.Element {
  const {
    desktop,
    compact,
    touchInput,
    preparing,
    dead,
    compacting,
    agentActionsDisabled,
    editorRef,
    fileInputRef,
    mobileActionsRef,
    mobileActionEdges,
    mobileActionClickGuard,
    surfaces,
    mobileToolbarSettingsOpen,
    compactAction,
    compactContext,
    contextRecordedAtMs,
  } = props;
  const { sessionId } = props;
  const row = useSessionMeta(sessionId);
  const mark = (fn: ServiceFunction) => serviceMark(fn, sessionId, row);
  const compactHeld = mark("session.compact");
  const attachHeld = mark("composer.attach");
  const sessionState = { contextRecordedAtMs };
  return (
    <>
      <Box
        data-mobile-action-row={touchInput ? "true" : undefined}
        onPointerDownCapture={mobileActionClickGuard.onPointerDownCapture}
        onClickCapture={mobileActionClickGuard.onClickCapture}
        sx={{
          order: touchInput ? 1 : undefined,
          display: "flex",
          alignItems: "center",
          flexShrink: 0,
          minWidth: 0,
          pb: 0.5,
          ...TOOLBAR_MIN_H,
        }}
      >
        <Stack
          ref={mobileActionsRef}
          data-mobile-scrollable-actions={touchInput ? "true" : undefined}
          direction="row"
          alignItems="center"
          spacing={compact ? 0 : 0.5}
          sx={buildMobileActionTrackSx(compact, mobileActionEdges)}
        >
          {/* (Vim mode moved OUT of the toolbar into a Zed-style bottom status bar
            below — see the StatusBar at the card's bottom edge.) */}
          {/* Mobile starts with the useful, state-bearing Compact action instead of
            a one-tap `/` insertion that is easy to hit accidentally. Slash
            completion remains available by typing `/` in the editor. Desktop
            keeps its dedicated slash affordance in the separate toolbar above. */}
          {!desktop && (compactAction || compactHeld["data-service-later"]) && (
            <Tooltip
              title={
                preparing
                  ? AGENT_BOOTING_HINT
                  : compacting
                    ? "Compacting…"
                    : compactContext.refreshing
                      ? "Refreshing context usage…"
                      : compactTooltip(compactContext, sessionState.contextRecordedAtMs)
              }
            >
              <span>
                <IconButton
                  aria-label="compact conversation"
                  disabled={!compactHeld["data-service-later"] && (agentActionsDisabled || compacting)}
                  {...compactHeld}
                  sx={{ ...TOOLBAR_ICON_BTN, p: 0.75 }}
                  onClick={(): void => {
                    if (compactAction) surfaces.open({ kind: "context", action: compactAction });
                  }}
                >
                  <CompactIcon
                    used={compactContext.used}
                    size={compactContext.size}
                    stale={compactContext.stale}
                    active={compacting}
                  />
                </IconButton>
              </span>
            </Tooltip>
          )}
          {/* @ folds out on compact (mobile) — the row is too tight, and typing
            "@" raises the same file picker. Desktop keeps the dedicated button. */}
          {!compact && (
            <Tooltip title={preparing ? AGENT_BOOTING_HINT : "Reference a file (@)"}>
              <span>
                <IconButton
                  aria-label="reference a file"
                  {...mark("composer.mention")}
                  disabled={agentActionsDisabled}
                  sx={TOOLBAR_ICON_BTN}
                  onClick={(): void => editorRef.current?.insertTrigger("@")}
                >
                  <AlternateEmail />
                </IconButton>
              </span>
            </Tooltip>
          )}
          <Tooltip title="Attach image or file">
            <span>
              <IconButton
                aria-label="attach image or file"
                disabled={dead && !attachHeld["data-service-later"]}
                {...attachHeld}
                sx={TOOLBAR_ICON_BTN}
                onClick={(): void => fileInputRef.current?.click()}
              >
                <AttachFile />
              </IconButton>
            </span>
          </Tooltip>
          {/* Session-lifecycle Clear action. Compact is mobile's first button above;
            both actions still require confirmation before they run. */}
          <ClearConversationButton {...props} />
          {joinedSession(sessionId) && <JoinedControls key={sessionId} id={sessionId} />}
          {/* Spacer (desktop only) → pins the send/queue cluster to the right edge
            while the left group (slash / @ / attach) stays left. On compact the row
            is space-evenly instead, so the spacer would defeat the even spread.
            (Stop + config + auto-scroll moved to the navbar — see SessionControls.) */}
          {!compact && <Box sx={{ flex: 1 }} />}
          {/* Send opens delivery choices while busy; startup sends enqueue.
            Long-press opens the same picker and never interrupts directly. */}

          <ComposerMobileSendAndSecondary {...props} />
        </Stack>
      </Box>
      {touchInput && (
        <ComposerMobileToolbarSettings
          open={mobileToolbarSettingsOpen}
          onClose={(): void => surfaces.close("toolbarSettings")}
        />
      )}
    </>
  );
}

function buildMobileActionTrackSx(
  compact: boolean,
  mobileActionEdges: { left: boolean; right: boolean },
): Record<string, unknown> {
  return {
    flex: 1,
    minWidth: 0,
    px: 0.5,
    ...(compact && {
      justifyContent: "flex-start",
      columnGap: "clamp(2px, 1vw, 5px)",
      flexWrap: "nowrap",
      overflowX: "auto",
      overflowY: "hidden",
      overscrollBehaviorX: "contain",
      scrollbarWidth: "none",
      WebkitMaskImage:
        mobileActionEdges.left && mobileActionEdges.right
          ? "linear-gradient(to right, transparent 0, var(--cb-text-primary) 16px, var(--cb-text-primary) calc(100% - 16px), transparent 100%)"
          : mobileActionEdges.left
            ? "linear-gradient(to right, transparent 0, var(--cb-text-primary) 16px)"
            : mobileActionEdges.right
              ? "linear-gradient(to right, var(--cb-text-primary) calc(100% - 16px), transparent 100%)"
              : "none",
      maskImage:
        mobileActionEdges.left && mobileActionEdges.right
          ? "linear-gradient(to right, transparent 0, var(--cb-text-primary) 16px, var(--cb-text-primary) calc(100% - 16px), transparent 100%)"
          : mobileActionEdges.left
            ? "linear-gradient(to right, transparent 0, var(--cb-text-primary) 16px)"
            : mobileActionEdges.right
              ? "linear-gradient(to right, var(--cb-text-primary) calc(100% - 16px), transparent 100%)"
              : "none",
      "&::-webkit-scrollbar": { display: "none" },
      "@media (min-width: 700px)": {
        justifyContent: "flex-start",
        columnGap: 0.5,
      },
    }),
  };
}

function MobileBusySendButton(props: ComposerMobileCardProps): React.JSX.Element {
  const {
    busy,
    queue,
    deliveryAnchor,
    sendable,
    submitFeedback,
    holding,
    queueBtnRef,
    onQueueClick,
    onForcePointerDown,
    onForcePointerMove,
    clearLongPress,
  } = props;
  return (
    <Box
      component="span"
      sx={{
        position: "relative",
        display: "inline-flex",
        flexShrink: 0,
      }}
    >
      <IconButton
        ref={queueBtnRef}
        color="primary"
        aria-label={busy || queue.length > 0 ? "Choose delivery" : "Enqueue message"}
        aria-haspopup={busy || queue.length > 0 ? "menu" : undefined}
        aria-expanded={busy || queue.length > 0 ? deliveryAnchor !== null : undefined}
        disabled={!sendable || submitFeedback.pending}
        aria-busy={submitFeedback.pending || undefined}
        sx={{
          ...MOBILE_SEND_BTN,
          transition: "transform .12s",
          ...(holding && { transform: "scale(1.12)" }),
        }}
        onClick={onQueueClick}
        onPointerDown={onForcePointerDown}
        onPointerMove={onForcePointerMove}
        onPointerUp={clearLongPress}
        onPointerLeave={clearLongPress}
        onPointerCancel={clearLongPress}
      >
        {submitFeedback.progress ? (
          <CircularProgress size="1.125rem" color="inherit" />
        ) : (
          <SendDeliveryIcon />
        )}
      </IconButton>
      {holding && (
        <Box
          component="svg"
          aria-hidden
          viewBox="0 0 40 40"
          sx={{
            position: "absolute",
            inset: 0,
            width: "100%",
            height: "100%",
            pointerEvents: "none",
            transform: "rotate(-90deg)",
          }}
        >
          <Box
            component="circle"
            cx="20"
            cy="20"
            r="18"
            fill="none"
            strokeLinecap="round"
            sx={{
              stroke: "primary.main",
              strokeWidth: 2.5,
              strokeDasharray: 113,
              strokeDashoffset: 113,
              animation: "lpfill 450ms linear forwards",
              "@keyframes lpfill": {
                to: { strokeDashoffset: 0 },
              },
            }}
          />
        </Box>
      )}
    </Box>
  );
}

function ComposerMobileSendAndSecondary(props: ComposerMobileCardProps): React.JSX.Element {
  const {
    sessionId,
    desktop,
    keyboardOpen,
    setMobileKeyboardDismissed,
    busy,
    starting,
    sendable,
    queue,
    queueBtnRef,
    sendTap,
    submitFeedback,
    deliveryAnchor,
  } = props;
  const row = useSessionMeta(sessionId);
  const beforeOpen = (): void => {
    if (!keyboardOpen) return;
    noteMobileKeyboardDismissed();
    setMobileKeyboardDismissed(true);
    dismissMobileSoftwareKeyboard();
    releaseMobileComposerFocus();
  };
  return (
    <>
      {!desktop && (
        <ServiceGate fn="composer.sideQuestion" session={sessionId}>
          <MobileBtwButton id={sessionId} beforeOpen={beforeOpen} />
        </ServiceGate>
      )}
      {busy || starting ? (
        <MobileBusySendButton {...props} />
      ) : (
        <Tooltip
          title={`${queue.length > 0 ? "Choose delivery" : "Send"} (${MOD_LABEL}${ENTER_LABEL})`}
        >
          <span>
            <IconButton
              ref={queueBtnRef}
              color="primary"
              aria-label="send"
              aria-haspopup={queue.length > 0 ? "menu" : undefined}
              aria-expanded={queue.length > 0 ? deliveryAnchor !== null : undefined}
              disabled={!sendable || submitFeedback.pending}
              aria-busy={submitFeedback.pending || undefined}
              sx={MOBILE_SEND_BTN}
              // Keep the native textarea as UIKit's first responder, and
              // commit stationary touch on pointerup when iOS omits the
              // trailing synthetic click after stopping scroll momentum.
              onPointerDown={(event): void => {
                event.preventDefault();
                sendTap.onPointerDown(event);
              }}
              onPointerMove={sendTap.onPointerMove}
              onPointerUp={sendTap.onPointerUp}
              onPointerCancel={sendTap.onPointerCancel}
              onClick={sendTap.onClick}
            >
              {submitFeedback.progress ? (
                <CircularProgress size="1.125rem" color="inherit" />
              ) : (
                <SendDeliveryIcon />
              )}
            </IconButton>
          </span>
        </Tooltip>
      )}
      {!desktop && (
        <ServiceGate fn="composer.activity" session={sessionId} offers={row}>
          <MobileSessionActivityButton sessionId={sessionId} showTasks onBeforeOpen={beforeOpen} />
        </ServiceGate>
      )}
    </>
  );
}

function ComposerMobileToolbarSettings({
  open,
  onClose,
}: {
  open: boolean;
  onClose: () => void;
}): React.JSX.Element {
  return <ComposerToolbarSettings open={open} onClose={onClose} />;
}
