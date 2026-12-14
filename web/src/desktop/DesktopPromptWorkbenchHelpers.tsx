import { type ReactNode, type RefObject, Suspense } from "react";
import { Box, Paper } from "@mui/material";
import { Check, Send } from "@mui/icons-material";
import { UI_ICON } from "../ui/tokens/designTokens";
import type { ComposerEditorHandle } from "../ComposerEditor";
import { DeliveryPicker } from "../DeliveryPicker";
import { DesktopRegionShortcut } from "../PendingPanel";
import type { AvailableCommand, Status } from "../protocol";
import type { QueuedMessage } from "../store/types";
import { useConfirmedQueueEditHold } from "../queueEditingHold";
import { isOwnerAuthoredRow } from "../wrapUpDelivery";
import { useCallApproval } from "../callApproval";
import { sessionAttentionLabel } from "../sessionAttentionModel";
import { useDesktopSessionById } from "./useDesktopStoreControllers";
import { DesktopComposerToolbar } from "./DesktopComposerToolbar";
import {
  DesktopPendingBufferEditor,
  type DesktopPendingBufferHandle,
} from "./DesktopPendingBufferEditor";
import type { DesktopPromptBuffer } from "./promptBuffer";
import type { V4NewPromptCallbacks } from "./prompt/usePromptBufferActions";
import type { usePromptBufferActions } from "./prompt/usePromptBufferActions";
import { DESKTOP_SHORTCUTS } from "./commands/workspaceShortcuts";
import { PromptConfirmModal } from "./prompt/PromptConfirmModal";

export interface DesktopWorkbenchCanvasProps {
  composerPaperRef: RefObject<HTMLDivElement | null>;
  pendingRef: RefObject<DesktopPendingBufferHandle | null>;
  activeEditorProxy: RefObject<ComposerEditorHandle | null>;
  sendButtonRef: RefObject<HTMLButtonElement | null>;
  sessionId: string;
  status: Status;
  handedOff: boolean;
  browsing: boolean;
  overlayOpen: boolean;
  currentTurnAvailable: boolean;
  commands: () => AvailableCommand[];
  activeBuffer: DesktopPromptBuffer;
  bufferKey: string;
  resolved: { row: QueuedMessage; index: number; total: number } | null;
  setBufferMeta: (snapshot: {
    sendable: boolean;
    dirty: boolean;
    saving: boolean;
    scheduled: boolean;
    holdStatus: import("../queueEditingHold").QueueEditHoldStatus;
  }) => void;
  setActiveBuffer: React.Dispatch<React.SetStateAction<DesktopPromptBuffer>>;
  closeBuffer: () => void;
  newPrompt: V4NewPromptCallbacks;
  newPromptCanvas: ReactNode;
  actions: ReturnType<typeof usePromptBufferActions>;
  onCanvasKeyDownCapture: (event: React.KeyboardEvent) => void;
}

function WorkbenchToolbar(props: DesktopWorkbenchCanvasProps) {
  const {
    sessionId,
    status,
    activeEditorProxy,
    sendButtonRef,
    actions,
    newPrompt,
    currentTurnAvailable,
    overlayOpen,
    pendingRef,
    activeBuffer,
  } = props;
  const isNew = activeBuffer.kind === "new";
  return (
    <DesktopComposerToolbar
      sessionId={sessionId}
      status={status}
      editorRef={activeEditorProxy}
      sendButtonRef={sendButtonRef}
      canInsert={newPrompt.canInsert}
      livePrompt={isNew && newPrompt.subscribeReadiness ? newPrompt : undefined}
      sendable={actions.toolbarPresentation.sendable}
      canSave={actions.toolbarPresentation.canSave}
      canJumpFront={actions.toolbarPresentation.canJumpFront}
      canForce={actions.toolbarPresentation.canForce}
      canCurrentTurn={isNew ? newPrompt.canCurrentTurn : activeBuffer.kind === "queued" && currentTurnAvailable}
      onCurrentTurn={actions.handleCurrentTurn}
      pending={actions.toolbarPresentation.pending}
      progress={actions.toolbarPresentation.progress}
      primaryAction={actions.toolbarPresentation.primaryAction}
      sendLabel={actions.toolbarPresentation.sendLabel}
      sendIcon={
        actions.toolbarPresentation.sendIconKind === "check" ? (
          <Check sx={{ fontSize: UI_ICON.sm }} />
        ) : actions.toolbarPresentation.sendIconKind === "send" ? (
          <Send sx={{ fontSize: UI_ICON.sm }} />
        ) : undefined
      }
      sendDescription={actions.toolbarPresentation.sendDescription}
      unavailableReason={newPrompt.unavailableReason}
      deliveryOpen={actions.deliveryAnchor !== null}
      overlayOpen={overlayOpen || actions.deliveryAnchor !== null}
      onAttach={() => {
        if (isNew) newPrompt.onAttach();
        else pendingRef.current?.attach();
      }}
      onSave={isNew ? undefined : actions.handleSave}
      onJumpFront={actions.handleJumpFront}
      onForce={actions.handleForce}
      onSubmit={actions.handleSubmit}
      onDiscard={isNew ? undefined : actions.handleDiscard}
    />
  );
}

export function DesktopWorkbenchCanvas(props: DesktopWorkbenchCanvasProps): React.JSX.Element {
  const {
    composerPaperRef,
    pendingRef,
    sessionId,
    handedOff,
    browsing,
    commands,
    activeBuffer,
    bufferKey,
    resolved,
    setBufferMeta,
    setActiveBuffer,
    closeBuffer,
    newPromptCanvas,
    newPrompt,
    actions,
    onCanvasKeyDownCapture,
  } = props;
  const isNew = activeBuffer.kind === "new";
  return (
    <Paper
      ref={composerPaperRef}
      data-composer-stack-slot="primary"
      data-desktop-region={browsing ? undefined : "prompt.composer"}
      data-desktop-prompt-session={sessionId}
      data-desktop-claims="[ ]"
      data-desktop-focus-default={true}
      tabIndex={-1}
      variant="elevation"
      elevation={0}
      onKeyDownCapture={onCanvasKeyDownCapture}
      onCompositionStartCapture={newPrompt.onCompositionStart}
      onCompositionEndCapture={newPrompt.onCompositionEnd}
      sx={{
        position: "relative",
        display: handedOff ? "none" : "flex",
        flexDirection: "column",
        flex: 1,
        minHeight: 0,
        overflow: "hidden",
        border: 0,
        borderRadius: 0,
        boxShadow: "none",
        "&:focus-visible, &:focus-within": { outline: "none", boxShadow: "none" },
      }}
    >
      <Suspense fallback={null}>
        <DesktopRegionShortcut
          shortcut={DESKTOP_SHORTCUTS.insertPrompt}
          title="Write to the Agent (Insert)"
          showWhenPane="prompt"
          hideWhenRegion="prompt.composer"
          sx={{ position: "absolute", top: 10, right: 10, zIndex: 4 }}
        />
      </Suspense>
      <Box
        data-desktop-active-editor={isNew && !browsing ? "true" : undefined}
        sx={{
          display: isNew ? "flex" : "none",
          flex: 1,
          minHeight: 0,
          flexDirection: "column",
          position: "relative",
        }}
      >
        {newPromptCanvas}
      </Box>
      {!isNew && (
        <DesktopPendingBufferEditor
          key={bufferKey}
          ref={pendingRef}
          sessionId={sessionId}
          kind={activeBuffer.kind}
          row={resolved?.row ?? null}
          draftCmid={
            activeBuffer.kind === "draft"
              ? activeBuffer.cmid
              : undefined
          }
          index={resolved?.index}
          total={resolved?.total}
          entryMode={activeBuffer.entryMode}
          commands={commands}
          onStateChange={setBufferMeta}
          onSourceVanished={(recovered) => {
            if (recovered) {
              setActiveBuffer({
                kind: "draft",
                id: recovered.id ?? "",
                cmid: recovered.cmid,
                origin: activeBuffer.origin,
                entryMode: "normal",
              });
            } else closeBuffer();
          }}
          onEscape={actions.handleEscape}
          onBack={actions.handleEscape}
        />
      )}
      <WorkbenchToolbar {...props} />
    </Paper>
  );
}

export function DesktopWorkbenchDialogs(props: {
  sessionId: string;
  status: Status;
  paused: boolean;
  serverConnected: boolean;
  currentTurnAvailable: boolean;
  wrapUpAvailable: boolean;
  contextReady: boolean;
  disallowSteer: boolean;
  resolvedRow: QueuedMessage | null;
  pinnedDeliverySource: {
    readonly kind: DesktopPromptBuffer["kind"];
    readonly row: QueuedMessage | null;
  } | null;
  queuedAhead: number;
  activeBuffer: DesktopPromptBuffer;
  deliveryAnchor: HTMLElement | null;
  onCloseDelivery: () => void;
  onDeliverBuffer: ReturnType<typeof usePromptBufferActions>["deliverBuffer"];
  onStop: () => void;
  pendingSwitch: DesktopPromptBuffer | null;
  onCloseSwitch: () => void;
  onConfirmSwitch: (resolution: "save" | "discard") => void;
}): React.JSX.Element {
  const {
    sessionId,
    status,
    paused,
    serverConnected,
    currentTurnAvailable,
    wrapUpAvailable,
    contextReady,
    disallowSteer,
    resolvedRow,
    pinnedDeliverySource,
    queuedAhead,
    activeBuffer,
    deliveryAnchor,
    onCloseDelivery,
    onDeliverBuffer,
    onStop,
    pendingSwitch,
    onCloseSwitch,
    onConfirmSwitch,
  } = props;
  const confirmedHold = useConfirmedQueueEditHold(sessionId);
  const session = useDesktopSessionById(sessionId);
  const callApproval = useCallApproval(sessionId) !== null;
  const idleReady = serverConnected && status !== "starting" && !callApproval &&
    (!session || !sessionAttentionLabel(
      session,
      false,
      session.awaiting?.inputs ?? Number(!!session.awaiting?.needs_owner),
    ));
  const srcKind = pinnedDeliverySource?.kind ?? activeBuffer.kind;
  const srcRow =
    pinnedDeliverySource?.row && resolvedRow?.id === pinnedDeliverySource.row.id
        ? resolvedRow
        : null;
  const ownHold = confirmedHold && srcRow?.id === confirmedHold.id ? confirmedHold : null;
  return (
    <>
      {deliveryAnchor && (
        <DeliveryPicker
          sessionId={sessionId}
          anchor={deliveryAnchor}
          busy={status === "busy"}
          steerReady={currentTurnAvailable}
          wrapUpReady={wrapUpAvailable}
          contextReady={contextReady}
          ownerAuthored={
            srcKind === "new"
              ? true
              : srcRow
                ? isOwnerAuthoredRow(srcRow)
                : false
          }
          editingRowId={ownHold?.id ?? null}
          editingToken={ownHold?.token ?? null}
          disallowSteer={disallowSteer}
          paused={paused}
          queueCount={queuedAhead}
          queued={srcKind === "queued"}
          queuedEditor={srcKind === "queued"}
          idleReady={idleReady}
          onClose={onCloseDelivery}
          onNextTurn={() => onDeliverBuffer("back")}
          onQueueFront={() => onDeliverBuffer("front")}
          onSteer={(target, nextCheckpoint) => onDeliverBuffer("steer", target, nextCheckpoint)}
          onWrapUp={(target) => onDeliverBuffer("wrap_up", target)}
          onSendAndPause={() => onDeliverBuffer("pause")}
          onStop={onStop}
        />
      )}
      {pendingSwitch && (
        <PromptConfirmModal
          title="Unsaved changes in current message"
          label="Save & switch"
          summary="Save or discard your edits before opening another message."
          alternative={{
            label: "Discard & switch",
            shortcut: "⇧↵",
            run: () => onConfirmSwitch("discard"),
          }}
          onConfirm={() => onConfirmSwitch("save")}
          onCancel={onCloseSwitch}
        />
      )}
    </>
  );
}
