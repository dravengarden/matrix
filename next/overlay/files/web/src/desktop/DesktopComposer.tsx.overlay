import { memo, useCallback, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { closeCompletion } from "@codemirror/autocomplete";
import { historyField } from "@codemirror/commands";
import { Compartment, EditorState, StateEffect, Transaction } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { ensureTrailingImageLine } from "../inlineImages";
import { createStageStore, type StageStore } from "./stage/deviceLocalStore";
import { promptDraft, type PromptCaret } from "./stage/promptTargetStore";
import { Box } from "@mui/material";
import type { ComposerEditorHandle } from "../ComposerEditor";
import type { ComposerWorkspaceProps } from "../composer/contracts";
import { ManagedChildNotice } from "../managedCalls/ManagedChildNotice";
import { useDesktopManagedChildParent } from "./useDesktopStoreControllers";
import { useDesktopDraft, useDesktopPromptController, useDesktopPromptSelection } from "./prompt/useDesktopPromptController";
import type { PromptTargetStore } from "./prompt/promptSendCapture";
import { DesktopPromptWorkbench } from "./DesktopPromptWorkbench";
import { NewPromptCanvas } from "./prompt/NewPromptCanvas";
import { PromptPlan } from "./prompt/PromptPlan";
import { DelegatedInputsStrip } from "../delegation/DelegatedInputsStrip";
import { SessionContextCue, SessionHandedOffDock } from "../SessionContextCue";
import { ProviderQuotaStatus } from "../ProviderQuotaStatus";
import { SessionSupervisorNotice } from "../supervisor/SessionSupervisorNotice";
import { PermissionOverlay } from "../PermissionOverlay";
import { CallApprovalOverlay } from "../CallApprovalOverlay";
import { InstallRequestOverlay } from "../InstallRequestOverlay";
import { DesktopApprovalCommands, DesktopApprovalKeycap } from "./DesktopApprovalCommands";

export interface DesktopComposerProps extends ComposerWorkspaceProps {
  /** Tiling stage supplies the live store before mounting the bound session.
   * The legacy single-session shell uses an explicit one-target store. */
  targetStore?: PromptTargetStore | undefined;
}

export function DesktopComposer(props: DesktopComposerProps): React.JSX.Element {
  const parent = useDesktopManagedChildParent(props.sessionId);
  if (parent !== null) return <ManagedChildNotice parent={parent} child={props.sessionId} />;
  return <DesktopPromptSelection {...props} />;
}

type PromptController = ReturnType<typeof useDesktopPromptController>;
type Binding = DesktopComposerProps & { ctrl: PromptController };
type BindingStore = StageStore<Binding | null>;

function DesktopPromptSelection(props: DesktopComposerProps) {
  const [binding] = useState(() => createStageStore<Binding | null>(null));
  const selection = useDesktopPromptSelection(props.sessionId);
  return (
    <>
      <SessionController key={props.sessionId} {...props} selection={selection} binding={binding} />
      <BoundDesktopComposer binding={binding} />
    </>
  );
}

type SessionProps = DesktopComposerProps & {
  selection: ReturnType<typeof useDesktopPromptSelection>;
  binding: BindingStore;
};

const SessionController = memo(function SessionController(props: SessionProps) {
  const editorRef = useRef<ComposerEditorHandle>(null);
  const draft = useDesktopDraft(props.sessionId, editorRef);
  return <PromptPublisher {...props} editorRef={editorRef} draft={draft} />;
});

// Detach the outgoing ref so late async work cannot edit the next document.
const PromptPublisher = memo(function PromptPublisher({
  selection, binding, editorRef, draft, ...props
}: SessionProps & {
  editorRef: React.RefObject<ComposerEditorHandle | null>;
  draft: ReturnType<typeof useDesktopDraft>;
}) {
  const ctrl = useDesktopPromptController(
    props.sessionId, props.status, selection, editorRef, draft, props.targetStore,
  );
  useLayoutEffect(() => {
    binding.update(() => ({ ...props, ctrl }));
  });
  useLayoutEffect(() => () => { ctrl.editorRef.current = null; }, [ctrl.editorRef]);
  return null;
});

const sessionHistory = new Compartment();
const emptyHistory = EditorState.create({ extensions: historyField }).field(historyField);

export function rebindPromptDocument(view: EditorView, text: string, caret: PromptCaret) {
  closeCompletion(view);
  const doc = ensureTrailingImageLine(text);
  // Reinitialize history even for identical drafts. Reconfiguring extensions
  // alone retains existing fields, including the outgoing undo/redo stacks.
  const reset = historyField.init(() => emptyHistory);
  view.dispatch({
    changes: { from: 0, to: view.state.doc.length, insert: doc },
    selection: { anchor: Math.min(caret.anchor, doc.length), head: Math.min(caret.head, doc.length) },
    effects: sessionHistory.get(view.state)
      ? sessionHistory.reconfigure(reset)
      : StateEffect.appendConfig.of(sessionHistory.of(reset)),
    annotations: Transaction.addToHistory.of(false),
    filter: false,
  });
}

function PersistentCanvas({ sessionId, ctrl, autoFocus = false }: Binding) {
  const editorRef = useRef<PromptController["editorRef"]["current"]>(null);
  const owner = useRef(ctrl.editorRef);
  const switching = useRef(false);
  useLayoutEffect(() => {
    const editor = editorRef.current;
    ctrl.editorRef.current = editor;
    if (owner.current === ctrl.editorRef || !editor) return;
    owner.current = ctrl.editorRef;
    const view = editor.editorIdentity?.();
    if (!(view instanceof EditorView)) return;
    const caret = promptDraft(ctrl.binding.store.get(), sessionId).caret;
    editor.consumeSelectedSlashCommand();
    switching.current = true;
    try {
      rebindPromptDocument(view, ctrl.draft.readText(), caret);
    } finally {
      switching.current = false;
    }
    if (editor.hasFocus()) ctrl.binding.onFocus();
  }, [ctrl.editorRef, sessionId]);
  const setTextRef = useRef(ctrl.draft.setText);
  setTextRef.current = ctrl.draft.setText;
  const setText = useCallback((text: string) => {
    if (!switching.current) setTextRef.current(text);
  }, []);
  // Let the platform gateway refresh its remount seed without treating the
  // incoming document as user input or reconciling the previous images.
  const stableCtrl = useMemo(
    () => ({ ...ctrl, draft: { ...ctrl.draft, setText }, editorRef }),
    [ctrl, setText],
  );
  return <NewPromptCanvas sessionId={sessionId} ctrl={stableCtrl} autoFocus={autoFocus} />;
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
  const {
    sessionState,
    pendingPermission,
    callApproval,
    installRequest,
    approvalDocked,
    timelineState,
  } = ctrl.selection;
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
      <SessionSupervisorNotice sessionId={sessionId} desktop />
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
      {!approvalDocked && !pendingPermission && !callApproval && installRequest && (
        <InstallRequestOverlay card={installRequest} desktop={APPROVAL_SLOTS} />
      )}
      <DelegatedInputsStrip sessionId={sessionId} desktop />
      <SessionContextCue sessionId={sessionId} desktop />
      {ctrl.selection.handedOff && <SessionHandedOffDock sessionId={sessionId} desktop />}
    </>
  );
}

const BoundDesktopComposer = memo(function BoundDesktopComposer({ binding }: { binding: BindingStore }) {
  const current = useSyncExternalStore(binding.subscribe, binding.get, binding.get);
  if (!current) return null;
  const { sessionId, status, ctrl } = current;
  const { selection } = ctrl;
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
        beforeCanvas={<PromptLeadingSlots key={sessionId} sessionId={sessionId} status={status} ctrl={ctrl} />}
        newPromptCanvas={
          <PersistentCanvas {...current} />
        }
        onOpenStop={ctrl.onStop}
      />
    </Box>
  );
});
