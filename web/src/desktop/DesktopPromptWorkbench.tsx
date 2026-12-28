import { savedDrafts } from "../service/savedDrafts";
import { joinedSession } from "../joinedSession";
import { JoinedQueue } from "../JoinedQueue";
import { JoinedQueueCommands } from "./JoinedQueueCommands";
import { type ComponentProps, type ReactNode, type RefObject, useSyncExternalStore } from "react";
import type { ComposerEditorHandle } from "../ComposerEditor";
import type { AvailableCommand, Status } from "../protocol";
import type { SessionContext } from "../sessionContext";
import type { QueuedMessage } from "../store/types";
import { useVisibleQueueRows } from "../useOutgoingQueue";
import { DesktopPromptDeliveryContext } from "../DeliveryPicker";
import { DesktopWorkbenchCanvas, DesktopWorkbenchDialogs } from "./DesktopPromptWorkbenchHelpers";
import { DesktopPromptCompanionLayout } from "./DesktopPromptCompanionRail";
import { getLastSubmittedPending, resolveLastSubmittedRow } from "./promptBuffer";
import { handoffToNewPrompt } from "./editorInsert";
import type { V4NewPromptCallbacks } from "./prompt/usePromptBufferActions";
import { useDesktopWorkbenchController } from "./prompt/useDesktopWorkbenchController";
import { PromptPendingList } from "./prompt/PromptPendingList";
import { InlineImageActions } from "../composerImageSelection";
import { PromptConfirmModal } from "./prompt/PromptConfirmModal";
import { REPEAT_DISCARD } from "./prompt/usePromptConfirmKeys";
export interface DesktopPromptWorkbenchProps {
  sessionId: string;
  status: Status;
  paused: boolean;
  serverConnected: boolean;
  currentTurnAvailable: boolean;
  wrapUpAvailable?: boolean;
  contextReady?: boolean;
  disallowSteer?: boolean;
  queue: readonly QueuedMessage[];
  drafts: readonly QueuedMessage[];
  nextAgentContext?: SessionContext | undefined;
  commands: () => AvailableCommand[];
  handedOff: boolean;
  overlayOpen: boolean;
  newPromptEditorRef: RefObject<ComposerEditorHandle | null>;
  sendButtonRef: RefObject<HTMLButtonElement | null>;
  newPrompt: V4NewPromptCallbacks;
  planCount?: string | undefined;
  planSlot?: ReactNode;
  beforeCanvas: ReactNode;
  newPromptCanvas: ReactNode;
  onOpenStop: () => void;
}

function PendingCompanionContents({
  props,
  ctrl,
  visibleQueue,
}: {
  props: DesktopPromptWorkbenchProps;
  ctrl: ReturnType<typeof useDesktopWorkbenchController>;
  visibleQueue: readonly QueuedMessage[];
}) {
  const {
    sessionId,
    status,
    paused,
    queue,
    drafts,
    nextAgentContext,
    currentTurnAvailable,
    wrapUpAvailable = false,
    contextReady = true,
    disallowSteer = false,
  } = props;
  const { workspace, companion, state, onEditRow } = ctrl;
  const recent = resolveLastSubmittedRow(getLastSubmittedPending(sessionId), visibleQueue, drafts);
  return (
    <>
      <PromptPendingList
        kind="queued"
        sessionId={sessionId}
        status={status}
        paused={paused}
        items={visibleQueue}
        queueHeadOffset={queue.length - visibleQueue.length}
        preferredId={recent?.kind === "queued" ? recent.row.id : null}
        open={state.activeBuffer.kind === "new" && companion.tab === "queued"}
        activeEditId={
          state.activeBuffer.kind === "queued"
            ? (state.resolved?.row.id ?? state.activeBuffer.id)
            : null
        }
        nextAgentContext={nextAgentContext}
        canSteer={currentTurnAvailable && !disallowSteer}
        wrapUpAvailable={wrapUpAvailable}
        contextReady={contextReady}
        onEdit={(row, mode) => onEditRow("queued", row, mode)}
        onFocusPrompt={() => handoffToNewPrompt(workspace.focusRegion)}
      />
      <PromptPendingList
        kind="draft"
        sessionId={sessionId}
        status={status}
        paused={paused}
        items={drafts}
        queueCount={queue.filter((row) => !row.currentTurn).length}
        open={state.activeBuffer.kind === "new" && companion.tab === "draft"}
        activeEditId={
          state.activeBuffer.kind === "draft"
            ? (state.resolved?.row.id ?? state.activeBuffer.id)
            : null
        }
        nextAgentContext={nextAgentContext}
        canSteer={currentTurnAvailable && !disallowSteer}
        wrapUpAvailable={wrapUpAvailable}
        contextReady={contextReady}
        onEdit={(row, mode) => onEditRow("draft", row, mode)}
        onFocusPrompt={() => handoffToNewPrompt(workspace.focusRegion)}
      />
    </>
  );
}

export function DesktopPromptWorkbench(props: DesktopPromptWorkbenchProps): React.JSX.Element {
  const {
    sessionId,
    status,
    paused,
    serverConnected,
    currentTurnAvailable,
    wrapUpAvailable = false,
    contextReady = true,
    disallowSteer = false,
    queue,
    drafts,
    commands,
    handedOff,
    overlayOpen,
    sendButtonRef,
    newPrompt,
    planSlot,
    beforeCanvas,
    newPromptCanvas,
    planCount,
  } = props;

  const visibleQueue = useVisibleQueueRows(sessionId, queue);
  // Buffer navigation, recovery and delivery still use the complete queue.
  const ctrl = useDesktopWorkbenchController(props);
  const {
    workspace,
    companion,
    pendingRef,
    composerPaperRef,
    workbenchRef,
    state,
    actions,
    activeEditorProxy,
    images,
    onCanvasKeyDownCapture,
    bufferKey,
    closeDelivery,
    deliverBuffer,
  } = ctrl;
  const pendingSlot = <PendingCompanionContents props={props} ctrl={ctrl} visibleQueue={visibleQueue} />;
  const editing = state.activeBuffer.kind !== "new";
  const browsing = !editing && companion.tab !== null;
  return (
    <>
      {beforeCanvas}
      {joinedSession(sessionId) && <><JoinedQueueCommands session={sessionId} /><JoinedQueue session={sessionId} retained items={drafts} /></>}
      <PromptLayout
        prompt={browsing ? newPrompt : undefined}
        sessionId={sessionId}
        containerRef={workbenchRef}
        planSlot={planSlot}
        pendingSlot={pendingSlot}
        tab={companion.tab}
        toggle={(kind) => {
          if (!editing) companion.toggle(kind);
        }}
        editing={editing}
        onReturnToCompose={companion.returnToCompose}
        planCount={planCount}
        paused={paused}
        queueCount={visibleQueue.length}
        draftCount={savedDrafts(sessionId, drafts).length}
        onFocusPrompt={(): "focused" | "deferred" => handoffToNewPrompt(workspace.focusRegion)}
      >
        <DesktopPromptDeliveryContext.Provider
          value={{
            onSaveDraft: ctrl.saveNewPrompt,
            stagedDraft: state.activeBuffer.kind === "draft",
          }}
        >
          <DesktopWorkbenchCanvas
            composerPaperRef={composerPaperRef}
            pendingRef={pendingRef}
            activeEditorProxy={activeEditorProxy}
            sendButtonRef={sendButtonRef}
            sessionId={sessionId}
            status={status}
            handedOff={handedOff}
            browsing={browsing}
            overlayOpen={overlayOpen}
            currentTurnAvailable={currentTurnAvailable}
            commands={commands}
            activeBuffer={state.activeBuffer}
            bufferKey={bufferKey}
            resolved={state.resolved}
            setBufferMeta={state.setBufferMeta}
            setActiveBuffer={state.setActiveBuffer}
            closeBuffer={state.closeBuffer}
            newPrompt={newPrompt}
            newPromptCanvas={newPromptCanvas}
            actions={actions}
            onCanvasKeyDownCapture={onCanvasKeyDownCapture}
          />
        </DesktopPromptDeliveryContext.Provider>
      </PromptLayout>
      <InlineImageActions {...images} />
      {actions.discardOpen && (
        <PromptConfirmModal
          title="Discard pending edit?"
          label="Discard"
          danger
          repeat={REPEAT_DISCARD}
          lost={["Unsaved changes to this edit."]}
          keeps={["The original message and other drafts and queued messages."]}
          onConfirm={actions.confirmDiscard}
          onCancel={actions.closeDiscard}
        />
      )}
      <DesktopPromptDeliveryContext.Provider
        value={{
          desktopLifecycle: true,
          stagedDraft: state.activeBuffer.kind === "draft",
          onSaveDraft: ctrl.saveDeliveryDraft,
        }}
      >
        <DesktopWorkbenchDialogs
          sessionId={sessionId}
          status={status}
          paused={paused}
          serverConnected={serverConnected}
          currentTurnAvailable={currentTurnAvailable}
          wrapUpAvailable={wrapUpAvailable}
          contextReady={contextReady}
          disallowSteer={disallowSteer}
          resolvedRow={state.resolved?.row ?? null}
          pinnedDeliverySource={actions.pinnedDeliverySource}
          queuedAhead={
            state.activeBuffer.kind === "queued" && state.resolved
              ? queue
                  .filter((row) => !row.currentTurn)
                  .findIndex((row) => row.id === state.resolved?.row.id)
              : queue.filter((row) => !row.currentTurn).length
          }
          activeBuffer={state.activeBuffer}
          deliveryAnchor={actions.deliveryAnchor}
          onCloseDelivery={closeDelivery}
          onDeliverBuffer={deliverBuffer}
          onStop={actions.onStop}
          pendingSwitch={state.pendingSwitch?.buffer ?? null}
          onCloseSwitch={() => state.setPendingSwitch(null)}
          onConfirmSwitch={state.confirmSwitch}
        />
      </DesktopPromptDeliveryContext.Provider>
    </>
  );
}

const idleSubscribe = () => () => {};

// The canvas and pending slot remain the same React elements when the
// browsing indicator changes. Compose mode has no readiness subscription.
function PromptLayout({ prompt, ...props }: Omit<
  ComponentProps<typeof DesktopPromptCompanionLayout>, "hasUnsentPrompt"
> & { prompt: V4NewPromptCallbacks | undefined }) {
  const read = () => !!prompt &&
    (prompt.hasUnsentPrompt ?? (prompt.sendable || prompt.getText().trim().length > 0));
  const unsent = useSyncExternalStore(prompt?.subscribeReadiness ?? idleSubscribe, read, read);
  return <DesktopPromptCompanionLayout {...props} hasUnsentPrompt={unsent} />;
}
