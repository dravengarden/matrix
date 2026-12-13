import { memo } from "react";
import { Box } from "@mui/material";
import type { ComposerWorkspaceProps } from "../composer/contracts";
import { ManagedChildNotice } from "../managedCalls/ManagedChildNotice";
import { useDesktopManagedChildParent } from "./useDesktopStoreControllers";
import { useDesktopPromptController, useDesktopPromptSelection } from "./prompt/useDesktopPromptController";
import type { PromptTargetStore } from "./prompt/promptSendCapture";
import { DesktopPromptWorkbench } from "./DesktopPromptWorkbench";
import { NewPromptCanvas } from "./prompt/NewPromptCanvas";
import { PromptPlan } from "./prompt/PromptPlan";
import { DelegatedInputsStrip } from "../delegation/DelegatedInputsStrip";
import { SessionContextCue, SessionHandedOffDock } from "../SessionContextCue";
import { ProviderQuotaStatus } from "../ProviderQuotaStatus";
import { PermissionOverlay } from "../PermissionOverlay";
import { CallApprovalOverlay } from "../CallApprovalOverlay";
import { DesktopApprovalCommands, DesktopApprovalKeycap } from "./DesktopApprovalCommands";

export interface DesktopComposerProps extends ComposerWorkspaceProps {
  /** Tiling stage supplies the live store before mounting the bound session.
   * The legacy single-session shell uses an explicit one-target store. */
  targetStore?: PromptTargetStore | undefined;
}

export function DesktopComposer(props: DesktopComposerProps): React.JSX.Element {
  const parent = useDesktopManagedChildParent(props.sessionId);
  if (parent !== null) return <ManagedChildNotice parent={parent} child={props.sessionId} />;
  return <DesktopPromptSelection key={props.sessionId} {...props} />;
}

function DesktopPromptSelection(props: DesktopComposerProps) {
  const selection = useDesktopPromptSelection(props.sessionId);
  return <BoundDesktopComposer {...props} selection={selection} />;
}

const APPROVAL_SLOTS = {
  commands: (choices: { label: string; run: () => void }[], available: boolean) => (
    <DesktopApprovalCommands choices={choices} available={available} />
  ),
  keycap: (index: number, available: boolean) => (
    <DesktopApprovalKeycap index={index} available={available} />
  ),
};

function PromptLeadingSlots({
  sessionId,
  status,
  ctrl,
}: {
  sessionId: string;
  status: DesktopComposerProps["status"];
  ctrl: ReturnType<typeof useDesktopPromptController>;
}) {
  const { sessionState, pendingPermission, callApproval, approvalDocked, timelineState } =
    ctrl.selection;
  return (
    <>
      <ProviderQuotaStatus
        sessionId={sessionId}
        provider={sessionState.provider}
        status={status}
        desktop
        {...(sessionState.providerVersion ? { providerVersion: sessionState.providerVersion } : {})}
        {...(sessionState.providerDigest ? { providerDigest: sessionState.providerDigest } : {})}
      />
      {!approvalDocked && pendingPermission && (
        <PermissionOverlay
          item={pendingPermission}
          waiting={timelineState.pendingPermissionCount}
          sessionId={sessionId}
          desktop={APPROVAL_SLOTS}
        />
      )}
      {!approvalDocked && !pendingPermission && callApproval && (
        <CallApprovalOverlay
          approval={callApproval}
          sessionId={sessionId}
          desktop={APPROVAL_SLOTS}
        />
      )}
      <DelegatedInputsStrip sessionId={sessionId} desktop />
      <SessionContextCue sessionId={sessionId} desktop />
      {ctrl.selection.handedOff && <SessionHandedOffDock sessionId={sessionId} desktop />}
    </>
  );
}

const BoundDesktopComposer = memo(function BoundDesktopComposer({
  selection,
  sessionId,
  status,
  targetStore,
  autoFocus = false,
}: DesktopComposerProps & { selection: ReturnType<typeof useDesktopPromptSelection> }) {
  const ctrl = useDesktopPromptController(sessionId, status, selection, targetStore);
  const plan = selection.showPlan ? selection.plan : null;
  return (
    <Box
      sx={{
        display: "flex",
        flexDirection: "column",
        height: "100%",
        minHeight: 0,
        minWidth: 0,
        overflow: "hidden",
      }}
      data-desktop-prompt-session={sessionId}
    >
      <DesktopPromptWorkbench
        sessionId={sessionId}
        status={status}
        paused={selection.sessionState.paused}
        serverConnected={selection.serverConnected}
        currentTurnAvailable={ctrl.currentTurnAvailable}
        contextReady={ctrl.contextReady}
        wrapUpAvailable={ctrl.wrapUpAvailable}
        disallowSteer={!selection.supportsCurrentTurn}
        queue={ctrl.queue}
        drafts={selection.draftList}
        nextAgentContext={ctrl.nextAgentContext}
        commands={ctrl.commands}
        handedOff={selection.handedOff}
        overlayOpen={false}
        newPromptEditorRef={ctrl.editorRef}
        sendButtonRef={ctrl.sendButtonRef}
        newPrompt={ctrl.newPrompt}
        planCount={
          plan
            ? `${plan.entries.filter((entry) => entry.status === "completed").length}/${plan.entries.length}`
            : undefined
        }
        planSlot={
          plan ? <PromptPlan entries={plan.entries} dismiss={selection.dismissPlan} /> : undefined
        }
        beforeCanvas={<PromptLeadingSlots sessionId={sessionId} status={status} ctrl={ctrl} />}
        newPromptCanvas={
          <NewPromptCanvas sessionId={sessionId} ctrl={ctrl} autoFocus={autoFocus} />
        }
        onOpenStop={ctrl.onStop}
      />
    </Box>
  );
});
