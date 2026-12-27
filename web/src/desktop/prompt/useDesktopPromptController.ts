import { joinedSession } from "../../joinedSession";
import { sessionCommands, useSessionMeta } from "../../service/sessionOffers";
import { btwCommands } from "../../composerCompletions";
import { useBtwCaps } from "../../btw/useBtwSession";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef } from "react";
import type { ComposerEditorHandle } from "../../ComposerEditor";
import {
  useComposerQueue,
  useComposerDraftController,
} from "../../composer/useComposerDraftController";
import { useComposerStoreSlices } from "../../composer/useComposerStoreSlices";
import { useComposerFileDrop } from "../../composer/composerFileDrop";
import { attachmentTrayForSurface } from "../../composer/attachmentPresentation";
import { getDraft } from "../../draftStore";
import { mergeMatrixSkillCommands } from "../../integration/cowboySkillExpansion";
import { prefetchDeliveryOptions } from "../../deliveryPolicy";
import { isCurrentContextReady, pendingAgentSwitch } from "../../sessionContext";
import { useAnnouncedSessionContext } from "../../SessionContextCue";
import {
  COMPOSER_FOCUS_EVENT,
  sessionSettingsEventMatches,
} from "../../sessionSettingsOpen";
import { useVimSetting } from "../../vimSetting";
import type { Status } from "../../protocol";
import { createStageStore } from "../stage/deviceLocalStore";
import type { PromptTargetStore } from "./promptSendCapture";
import { usePromptSendController } from "./usePromptSendController";
import type { V4NewPromptCallbacks } from "./usePromptBufferActions";
import { usePromptBinding } from "./usePromptBinding";
import { requestPromptStop } from "./usePromptSessionActions";
import { useDesktopWorkspaceActions } from "../DesktopWorkspaceController";
import { handoffToNewPrompt } from "../editorInsert";

const EMPTY_TRAY: ReturnType<typeof attachmentTrayForSurface> = [];

function usePromptFocusRequest(
  sessionId: string,
  editorRef: React.RefObject<ComposerEditorHandle | null>,
) {
  const { focusRegion } = useDesktopWorkspaceActions();
  useEffect(() => {
    const focus = (event: Event): void => {
      if (!sessionSettingsEventMatches(event, sessionId)) return;
      if (handoffToNewPrompt(focusRegion) === "focused")
        requestAnimationFrame(() => editorRef.current?.focusEnd());
    };
    document.addEventListener(COMPOSER_FOCUS_EVENT, focus);
    return () => document.removeEventListener(COMPOSER_FOCUS_EVENT, focus);
  }, [editorRef, focusRegion, sessionId]);
}

// Keep the shared plan/draft/approval subscriptions, but forward only
// fields the desktop editor consumes. Usage ticks belong to the dock.
export function useDesktopPromptSelection(sessionId: string) {
  const {
    sessionState, draftList, supportsCurrentTurn, timelineState, callApproval,
    approvalDocked, dismissPlan, showPlan, handedOff, predictedPrompt, serverConnected,
  } = useComposerStoreSlices(sessionId);
  const { provider, providerVersion, providerDigest, wrapUpSteering, paused } = sessionState;
  return useMemo(() => ({
    sessionState: { provider, providerVersion, providerDigest, wrapUpSteering, paused },
    draftList, supportsCurrentTurn, timelineState, callApproval, approvalDocked, dismissPlan,
    showPlan, handedOff, predictedPrompt, serverConnected,
    plan: timelineState.plan,
    pendingPermission: timelineState.pendingPermission,
  }), [
    provider, providerVersion, providerDigest, wrapUpSteering, paused, draftList,
    supportsCurrentTurn, timelineState, callApproval, approvalDocked, dismissPlan,
    showPlan, handedOff, predictedPrompt, serverConnected,
  ]);
}

// The shared draft hook renders on empty/blank/content transitions. Keep that
// state above the memo boundary and publish only committed readiness changes.
// Attachment changes still replace the snapshot for the tray and editor.
export function useDesktopDraft(
  sessionId: string,
  editorRef: React.RefObject<ComposerEditorHandle | null>,
) {
  const draft = useComposerDraftController(sessionId, editorRef, { mirrorTextInReact: false });
  const snapshot = useMemo(() => {
    const ready = createStageStore(draft.sendable);
    return {
      ...draft,
      get text() {
        return draft.readText();
      },
      get sendable() {
        return ready.get();
      },
      readiness: ready,
    };
  }, [draft.attachments, draft.setText]);
  useLayoutEffect(() => {
    snapshot.readiness.update(() => draft.sendable);
  }, [snapshot, draft.sendable]);
  return snapshot;
}

export function useDesktopPromptController(
  sessionId: string,
  status: Status,
  selection: ReturnType<typeof useDesktopPromptSelection>,
  editorRef: React.RefObject<ComposerEditorHandle | null>,
  draft: ReturnType<typeof useDesktopDraft>,
  targetStore?: PromptTargetStore,
) {
  const sendButtonRef = useRef<HTMLButtonElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const queue = useComposerQueue(sessionId);
  const binding = usePromptBinding(sessionId, editorRef, draft.attachments, targetStore);
  const send = usePromptSendController(sessionId, editorRef, draft, binding.store, binding.binding);
  const context = useAnnouncedSessionContext(sessionId);
  const nextAgentContext = pendingAgentSwitch(context);
  const contextReady = isCurrentContextReady(context);
  const vim = useVimSetting();
  usePromptFocusRequest(sessionId, editorRef);
  const fileDrop = useComposerFileDrop(true, (files) =>
    draft.addFiles(files, { preserveFocus: true }),
  );
  const { serverConnected, sessionState, supportsCurrentTurn, timelineState } = selection;
  const busy = status === "busy";
  const currentTurnAvailable = serverConnected && busy && supportsCurrentTurn && contextReady;
  const wrapUpAvailable =
    serverConnected &&
    busy &&
    !supportsCurrentTurn &&
    sessionState.wrapUpSteering &&
    !sessionState.paused &&
    contextReady;
  useEffect(() => {
    if (currentTurnAvailable || wrapUpAvailable) prefetchDeliveryOptions(sessionId);
  }, [currentTurnAvailable, wrapUpAvailable, sessionId]);
  const btwSupported = useBtwCaps(sessionId)?.supported;
  const row = useSessionMeta(sessionId);
  const commands = useMemo(
    () => joinedSession(sessionId)
      ? sessionCommands(sessionId, row)
      : btwCommands(mergeMatrixSkillCommands(timelineState.availableCommands), btwSupported),
    [timelineState.availableCommands, btwSupported, sessionId, row],
  );
  const commandReader = useCallback(() => commands, [commands]);
  const preparing = status === "starting";
  const dead = status === "exited" || status === "crashed" || status === "interrupted";
  const newPrompt: V4NewPromptCallbacks = {
    subscribeReadiness: draft.readiness.subscribe,
    get sendable() { return draft.sendable && binding.binding !== null; },
    canInsert: !dead && binding.binding !== null,
    canJumpFront: queue.some((row) => !row.currentTurn),
    get canForce() { return draft.sendable && binding.binding !== null && !send.pending; },
    get hasUnsentPrompt() { return draft.sendable || draft.attachments.length > 0; },
    canCurrentTurn: currentTurnAvailable,
    pending: send.pending,
    progress: send.pending,
    sendLabel:
      busy || queue.length > 0 || sessionState.paused || preparing || !serverConnected
        ? "Queue"
        : nextAgentContext
          ? "Send & switch"
          : "Send",
    sendDescription: nextAgentContext
      ? "Send message and switch to the selected agent"
      : !serverConnected
        ? "Queue until Matrix is reachable"
        : busy || queue.length > 0
          ? "Queue message for the next turn"
          : sessionState.paused
            ? "Queue until resumed"
            : dead
              ? "Send to resume session"
              : "Send message",
    unavailableReason: draft.attachments.some((attachment) => attachment.pending)
      ? "Wait for attachments to finish preparing"
      : "Write a message or attach a file first",
    onAttach: () => fileInputRef.current?.click(),
    onJumpFront: () => {
      send.send({ mode: "front" });
    },
    onForce: () => undefined, // Workbench owns the delivery picker.
    onCurrentTurn: () => {
      send.send({ mode: "steer" });
    },
    onSubmit: () => {
      send.send({ mode: "send" });
    },
    onDeliver: send.send,
    getDraftVersion: () => getDraft(sessionId),
    onCompositionStart: binding.onCompositionStart,
    onCompositionEnd: binding.onCompositionEnd,
    getText: () => editorRef.current?.getValue() ?? draft.text,
  };
  return {
    selection,
    draft,
    queue,
    editorRef,
    sendButtonRef,
    fileInputRef,
    vim,
    fileDrop,
    binding,
    nextAgentContext,
    contextReady,
    currentTurnAvailable,
    wrapUpAvailable,
    commands: commandReader,
    newPrompt,
    trayAttachments: draft.attachments.length === 0 ? EMPTY_TRAY : attachmentTrayForSurface(draft.attachments, draft.text),
    offeredPrompt:
      !busy && !preparing && draft.attachments.length === 0 ? selection.predictedPrompt : null,
    placeholder: preparing
      ? "You can start typing while this session prepares…"
      : nextAgentContext
        ? "Message the new agent…"
        : "Message the agent…",
    onStop: () => requestPromptStop(sessionId),
  };
}
