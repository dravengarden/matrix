import { Box } from "@mui/material";
import type React from "react";
import { lazy, Suspense } from "react";
import { answerKeyboardStackSx } from "../answerKeyboardFocus";
import { CallApprovalOverlay } from "../CallApprovalOverlay";
import type { useCallApproval } from "../callApproval";
import type { InstallRequest } from "../installRequest";
import { InstallRequestOverlay } from "../InstallRequestOverlay";
import { DelegatedInputsStrip } from "../delegation/DelegatedInputsStrip";
import { mobileComposerKeyboardGap, mobileComposerStackGap } from "../mobileComposerPrimitives";
import { PendingPanel } from "../PendingPanel";
import { useRecoverOutgoingQueueEdit } from "../pending/usePendingPanelController";
import { PermissionOverlay } from "../PermissionOverlay";
import { PlanDock } from "../PlanDock";
import type { AvailableCommand, PlanEntry, Status } from "../protocol";
import { ProviderQuotaStatus } from "../ProviderQuotaStatus";
import { SessionSupervisorNotice } from "../supervisor/SessionSupervisorNotice";
import type { SessionContext } from "../sessionContext";
import type { QueuedMessage } from "../store/types";
import { TurnStatusOverlay } from "../TurnStatusOverlay";
import { useVisibleQueueRows } from "../useOutgoingQueue";
import type { ComposerEditorHandle } from "./PlatformComposerEditor";

const DesktopApprovalCommands = lazy(async () => {
  const module = await import("../desktop/DesktopApprovalCommands");
  return { default: module.DesktopApprovalCommands };
});
const DesktopApprovalKeycap = lazy(async () => {
  const module = await import("../desktop/DesktopApprovalCommands");
  return { default: module.DesktopApprovalKeycap };
});
const DESKTOP_APPROVAL_SLOTS = {
  commands: (
    choices: { label: string; run: () => void }[],
    available: boolean,
  ): React.JSX.Element => (
    <Suspense fallback={null}>
      <DesktopApprovalCommands choices={choices} available={available} />
    </Suspense>
  ),
  keycap: (index: number, available: boolean): React.JSX.Element => (
    <Suspense fallback={null}>
      <DesktopApprovalKeycap index={index} available={available} />
    </Suspense>
  ),
};

export function buildComposerWorkspaceSx({
  desktop,
  column,
  navbarAtBottom,
  padding,
}: {
  desktop: boolean;
  column: boolean;
  navbarAtBottom: boolean;
  padding: number;
}): Record<string, unknown> {
  return {
    // Side gutter = the reading `padding` (so the composer lines up with the
    // transcript content above), but floored at the device safe-area inset:
    // in landscape the non-zero left/right insets push the action row's
    // far-edge buttons (slash / send) clear of the notch + rounded corner.
    // Bottom: reserve the FULL home-indicator inset so the action row's
    // far-edge buttons (slash / send) sit ABOVE the indicator and stay easy to
    // tap — an earlier `inset − 20px` let them reach into the indicator /
    // rounded-corner zone, which read as "hard to tap" on iPad. Floored to 10px
    // off-device.
    // Mobile owns vertical rhythm across the whole composer stack. Keep the
    // same small gap below the transcript hairline as between mounted Plan,
    // Pending, and Composer children so the first surface never fuses with
    // the transcript boundary.
    "--mobile-composer-stack-gap": `${mobileComposerStackGap}px`,
    "--mobile-composer-boundary-gap": `${mobileComposerStackGap}px`,
    pt: desktop ? 0 : "var(--mobile-composer-boundary-gap)",
    display: "flex",
    flexDirection: "column",
    alignItems: "stretch",
    rowGap: desktop ? 0 : "var(--mobile-composer-stack-gap)",
    width: "100%",
    minWidth: 0,
    boxSizing: "border-box",
    // Bottom inset only when the composer is the bottom-most element. With
    // the navbar at the bottom it sits below us and owns the home-indicator
    // inset, so we drop to a plain (tight) gap.
    pb:
      desktop && column
        ? 0
        : navbarAtBottom
          ? `${mobileComposerKeyboardGap}px`
          : { xs: "max(env(safe-area-inset-bottom), 10px)", sm: 1.5 },
    pl: desktop && column ? 0 : `max(env(safe-area-inset-left), ${padding}px)`,
    pr: desktop && column ? 0 : `max(env(safe-area-inset-right), ${padding}px)`,
    borderColor: "divider",
    // TRANSPARENT in BOTH modes. The composer floats over ONE frosted slab
    // rendered behind it in App.tsx (the bottom slab); it therefore adds no own
    // tint / backdrop-filter / up-shadow / top border — doing so would double the
    // blur. The transcript is the full-height background and scrolls UNDER it.
    // (Top mode used to self-frost back when it sat in normal flow with nothing
    // scrolling under it; the overlay layout now puts the transcript behind it,
    // so the slab owns the glass — same as mobile.)
    bgcolor: "transparent",
    borderTop: 0,
    position: "relative", // anchor for Popper portal placement
    ...(!desktop && {
      minHeight: 0,
      maxHeight: "100%",
      // Every visible slot shares one horizontal contract. Explicitly zero
      // the flex minimum so a long pending row, CodeMirror canvas, or
      // container-query child cannot shrink or widen the whole bottom stack.
      "& > *": {
        width: "100%",
        minWidth: 0,
        maxWidth: "100%",
        boxSizing: "border-box",
      },
      "&:has(> [data-mobile-primary-composer='true'][data-mobile-keyboard-open='true'] [data-mobile-editor-area]:focus-within)":
        {
          flex: "0 1 auto",
          overflow: "hidden",
        },
      // Keyboard Focus Mode is a single floating writing surface. Keep the
      // auxiliary state mounted so Plan/Queue/Draft disclosure and edit
      // ownership survive, but remove it from presentation while the main
      // Composer owns the visible software keyboard.
      "&:has(> [data-mobile-primary-composer='true'][data-mobile-keyboard-open='true'] [data-mobile-editor-area]:focus-within) > [data-composer-stack-slot]:not([data-composer-stack-slot='primary'])":
        {
          display: "none",
        },
      // A Queue/Draft edit follows the same focus model. Its containing
      // scrollport must stay mounted because it owns the transaction, so
      // hide Plan and the inactive sibling panel instead of the scrollport.
      "&:has([data-mobile-pending-editor='true'][data-mobile-keyboard-open='true']:focus-within) > [data-composer-stack-slot]:not([data-composer-stack-slot='pending'])":
        {
          display: "none",
        },
      "&:has([data-mobile-pending-editor='true'][data-mobile-keyboard-open='true']:focus-within) [data-mobile-pending-panel]:not([data-mobile-floating-edit='true'])":
        {
          display: "none",
        },
      // A question's text answer on the keyboard owns the stack too.
      ...answerKeyboardStackSx,
    }),
    // Column mode: a fill-height flex column (queued/drafts on top, the editor
    // card flex:1 below) instead of a bottom-floating stack. No safe-area
    // bottom inset (the AppStatusBar footer owns the column's bottom edge) and
    // overflow hidden so each region scrolls internally, never the column.
    ...(desktop &&
      column && {
        height: "100%",
        minHeight: 0,
        display: "flex",
        flexDirection: "column",
        overflow: "hidden",
        p: 0,
      }),
    ...(desktop && {
      // Desktop is a focus-driven workspace, not the Mobile stacked touch
      // scroller. Keep auxiliary headers visible, but release inactive list
      // height while any Prompt workspace owns focus. Composer therefore
      // opens as a real writing canvas; Plan/Queue/Drafts expand on demand.
      "&:has([data-desktop-region='prompt.plan'][data-desktop-focused='true'], [data-desktop-region='prompt.queued'][data-desktop-focused='true'], [data-desktop-region='prompt.draft'][data-desktop-focused='true'], [data-desktop-region='prompt.composer'][data-desktop-focused='true']) [data-desktop-aux-list]":
        {
          maxHeight: 0,
          paddingTop: 0,
          paddingBottom: 0,
        },
      "& [data-desktop-region][data-desktop-focused='true'] [data-desktop-aux-list]": {
        maxHeight: "min(52vh, 640px)",
      },
      "& [data-desktop-region='prompt.plan'][data-desktop-focused='true'] [data-desktop-aux-list]":
        {
          maxHeight: "min(46vh, 560px)",
          paddingBottom: "4px",
        },
      "& [data-desktop-region='prompt.queued'][data-desktop-focused='true'] [data-desktop-aux-list], & [data-desktop-region='prompt.draft'][data-desktop-focused='true'] [data-desktop-aux-list]":
        {
          paddingBottom: "4px",
        },
    }),
  };
}

export interface ComposerLeadingSlotsProps {
  sessionId: string;
  desktop: boolean;
  column: boolean;
  status: Status;
  paused: boolean;
  turnWorking: boolean;
  provider: string;
  providerVersion: string | undefined;
  providerDigest: string | undefined;
  pendingPermission: Parameters<typeof PermissionOverlay>[0]["item"] | null;
  pendingPermissionCount: number;
  callApproval: ReturnType<typeof useCallApproval>;
  installRequest: InstallRequest | null;
  approvalDocked: boolean;
  showPlan: boolean;
  plan: { key: string; entries: PlanEntry[] } | null;
  dismissPlan: () => void;
  queue: QueuedMessage[];
  draftList: QueuedMessage[];
  mobileKeyboardPresentationOpen: boolean;
  nextAgentContext: SessionContext | undefined;
  availableCommands: AvailableCommand[];
  onMobileQueuedEditingChange: (editing: boolean) => void;
  onMobileDraftEditingChange: (editing: boolean) => void;
  resumeMobileKeyboardSurface: () => void;
  editorRef: React.RefObject<ComposerEditorHandle | null>;
}

function ComposerStatusAndApprovals(props: ComposerLeadingSlotsProps): React.JSX.Element {
  const {
    sessionId,
    desktop,
    column,
    status,
    paused,
    turnWorking,
    provider,
    providerVersion,
    providerDigest,
    pendingPermission,
    pendingPermissionCount,
    callApproval,
    installRequest,
    approvalDocked,
    showPlan,
    plan,
    dismissPlan,
    editorRef,
  } = props;
  const sessionState = { paused };
  const timelineState = { pendingPermissionCount };
  return (
    <>
      {/* Account quota is independent of ACP turn completion. Claude can keep
          a prompt open while its native retry loop waits for a reset, so surface
          the known exhausted window even though no transcript error exists. */}
      <ProviderQuotaStatus
        sessionId={sessionId}
        provider={provider}
        {...(providerVersion === undefined ? {} : { providerVersion })}
        {...(providerDigest === undefined ? {} : { providerDigest })}
        status={status}
        desktop={desktop}
      />
      <SessionSupervisorNotice sessionId={sessionId} desktop={desktop} />
      {/* Turn status remains an ordinary stack slot, not a second absolute
          layer. A pending tool-permission outranks the turn-status pill (a
          blocking decision beats a status), and the two remain mutually
          exclusive. */}
      {pendingPermission && !approvalDocked ? (
        <PermissionOverlay
          item={pendingPermission}
          waiting={timelineState.pendingPermissionCount}
          sessionId={sessionId}
          {...(desktop ? { desktop: DESKTOP_APPROVAL_SLOTS } : {})}
        />
      ) : callApproval && !approvalDocked ? (
        <CallApprovalOverlay
          approval={callApproval}
          sessionId={sessionId}
          {...(desktop ? { desktop: DESKTOP_APPROVAL_SLOTS } : {})}
        />
      ) : installRequest && !approvalDocked ? (
        <InstallRequestOverlay
          card={installRequest}
          {...(desktop ? { desktop: DESKTOP_APPROVAL_SLOTS } : {})}
        />
      ) : !column ? (
        <TurnStatusOverlay
          sessionId={sessionId}
          status={status}
          working={turnWorking}
          paused={sessionState.paused}
          onFocusComposer={(): void => editorRef.current?.focus()}
        />
      ) : null}
      {/* Delegated executors waiting on the owner (design D11.3). Desktop
          draws its strip above the prompt canvas instead. */}
      {!desktop && <DelegatedInputsStrip sessionId={sessionId} desktop={false} />}
      {/* Agent plan: a pinned, collapsible progress summary above Pending and
          Composer. Hidden when there is no plan, when dismissed, or when a
          finished plan has been superseded by a new turn (see showPlan). */}
      {showPlan && plan && !desktop && (
        <Box data-composer-stack-slot="plan" data-mobile-input-context="plan">
          <PlanDock entries={plan.entries} onDismiss={dismissPlan} desktop={false} />
        </Box>
      )}
    </>
  );
}

function ComposerMobilePending(props: ComposerLeadingSlotsProps): React.JSX.Element {
  const {
    sessionId,
    status,
    queue,
    draftList,
    mobileKeyboardPresentationOpen,
    nextAgentContext,
    availableCommands,
    onMobileQueuedEditingChange,
    onMobileDraftEditingChange,
    resumeMobileKeyboardSurface,
  } = props;
  const visibleQueue = useVisibleQueueRows(sessionId, queue);
  useRecoverOutgoingQueueEdit(sessionId, queue, visibleQueue);
  return (
    <>
      {/* Queue and drafts stay a stacked pair of headers. Exclusive
          disclosure means only one body is open, so each panel can own its
          own inner scroller instead of a shared outer scrollbar. */}
      {(visibleQueue.length > 0 || draftList.length > 0) && (
        <Box
          data-composer-stack-slot="pending"
          data-mobile-input-context="pending"
          sx={{
            minHeight: 0,
            flexShrink: 0,
            display: "block",
            "& > * + *": {
              mt: "var(--mobile-composer-stack-gap)",
            },
            m: 0,
            p: 0,
          }}
        >
          {/* The outgoing head has its only home in Transcript. Follow-ups
              and rows held for the owner's decision stay in this panel. */}
          {visibleQueue.length > 0 && (
            <PendingPanel
              desktop={false}
              keyboardOpen={mobileKeyboardPresentationOpen}
              kind="queued"
              sessionId={sessionId}
              items={visibleQueue}
              status={status}
              nextAgentContext={nextAgentContext}
              commands={(): AvailableCommand[] => availableCommands}
              onEditingChange={onMobileQueuedEditingChange}
              onResumeKeyboardSurface={resumeMobileKeyboardSurface}
            />
          )}
          {/* Drafts: legacy parked messages; available for recovery. */}
          {draftList.length > 0 && (
            <PendingPanel
              desktop={false}
              keyboardOpen={mobileKeyboardPresentationOpen}
              kind="draft"
              sessionId={sessionId}
              items={draftList}
              status={status}
              commands={(): AvailableCommand[] => availableCommands}
              onEditingChange={onMobileDraftEditingChange}
              onResumeKeyboardSurface={resumeMobileKeyboardSurface}
            />
          )}
        </Box>
      )}
    </>
  );
}

export function ComposerLeadingSlots(props: ComposerLeadingSlotsProps): React.JSX.Element {
  return (
    <>
      <ComposerStatusAndApprovals {...props} />
      {!props.desktop && <ComposerMobilePending {...props} />}
    </>
  );
}
