import { type RefObject, useEffect, useLayoutEffect, useMemo, useRef } from "react";
import type { ComposerEditorHandle, ComposerEditorSelection } from "../../ComposerEditor";
import type { QueuedMessage } from "../../store/types";
import { useQueueEditHoldStatus } from "../../queueEditingHold";
import { getVimMode } from "../../vimModeStore";
import type { DesktopPendingBufferHandle } from "../DesktopPendingBufferEditor";
import { createPromptChordTracker } from "../DesktopPromptVimShortcuts";
import { useDesktopWorkspace } from "../DesktopWorkspaceController";
import { requestDesktopEditorInsert } from "../editorInsert";
import type { DesktopPromptWorkbenchProps } from "../DesktopPromptWorkbench";
import { usePromptBufferActions } from "./usePromptBufferActions";
import {
  useWorkbenchBufferState,
  useWorkbenchCanvasKeys,
  useWorkbenchEvents,
  useWorkbenchStatusSync,
} from "./useWorkbenchBufferState";
import { usePromptCompanion } from "./usePromptCompanion";
import { requestPromptStop } from "./usePromptSessionActions";
import { desktopOverlayLayerActive } from "../desktopLayerFocusStore";
import { usePromptImageActions } from "./usePromptImageActions";

function useDeliveryRestore(
  bufferKey: string,
  activeEditorProxy: RefObject<ComposerEditorHandle | null>,
  actions: ReturnType<typeof usePromptBufferActions>,
) {
  const bufferKeyRef = useRef(bufferKey);
  bufferKeyRef.current = bufferKey;
  const deliveryRestoreRef = useRef<{
    bufferKey: string;
    vimMode: string;
    selection: ComposerEditorSelection | undefined;
  } | null>(null);
  const prevDeliveryAnchorRef = useRef<HTMLElement | null>(null);
  const generation = useRef(0);
  useLayoutEffect(() => {
    if (actions.deliveryAnchor && !prevDeliveryAnchorRef.current) {
      generation.current += 1;
      deliveryRestoreRef.current = {
        bufferKey: bufferKeyRef.current,
        vimMode: getVimMode(),
        selection: activeEditorProxy.current?.getSelection(),
      };
    }
    prevDeliveryAnchorRef.current = actions.deliveryAnchor;
  }, [actions.deliveryAnchor, activeEditorProxy]);

  const restoreFocus = (selection: boolean): void => {
    const snap = deliveryRestoreRef.current;
    deliveryRestoreRef.current = null;
    const mark = generation.current;
    requestAnimationFrame(() => {
      if (
        desktopOverlayLayerActive() ||
        !snap ||
        generation.current !== mark ||
        prevDeliveryAnchorRef.current ||
        bufferKeyRef.current !== snap.bufferKey
      )
        return;
      const editor = activeEditorProxy.current;
      if (selection && snap.selection) editor?.focusSelection(snap.selection);
      else editor?.focus();
      if (snap.vimMode === "insert") requestDesktopEditorInsert();
    });
  };
  return {
    closeDelivery: () => {
      actions.closeDelivery();
      restoreFocus(true);
    },
    deliverBuffer: (...args: Parameters<typeof actions.deliverBuffer>) => {
      actions.deliverBuffer(...args);
      restoreFocus(false);
    },
  };
}

export function useDesktopWorkbenchController({
  sessionId,
  queue,
  drafts,
  status,
  paused,
  serverConnected,
  planSlot,
  newPromptEditorRef,
  sendButtonRef,
  newPrompt,
}: DesktopPromptWorkbenchProps) {
  const workspace = useDesktopWorkspace();
  const holdStatus = useQueueEditHoldStatus(sessionId);
  const pendingRef = useRef<DesktopPendingBufferHandle | null>(null);
  const closingRef = useRef(false);
  const chordTrackerRef = useRef(createPromptChordTracker());
  const composerPaperRef = useRef<HTMLDivElement | null>(null);
  const workbenchRef = useRef<HTMLDivElement | null>(null);
  const companion = usePromptCompanion(workspace, workbenchRef, !!planSlot, queue, drafts);

  const state = useWorkbenchBufferState({
    sessionId,
    queue,
    drafts,
    pendingRef,
    workspace,
    closingRef,
    companion,
  });

  useWorkbenchEvents({
    sessionId,
    queue,
    drafts,
    activeBuffer: state.activeBuffer,
    workbenchRef,
    companion,
    chordTrackerRef,
    setActiveBuffer: state.setActiveBuffer,
    openBuffer: state.openBuffer,
    workspace,
  });

  const actions = usePromptBufferActions({
    sessionId,
    status,
    paused,
    serverConnected,
    queue,
    activeBuffer: state.activeBuffer,
    resolvedRow: state.resolved?.row ?? null,
    pendingRef,
    sendButtonRef,
    bufferMeta: state.bufferMeta,
    newPrompt,
    onCloseBuffer: state.closeBuffer,
    onOpenStop: () => requestPromptStop(sessionId),
    closingRef,
  });

  useWorkbenchStatusSync({
    livePrompt: state.activeBuffer.kind === "new" ? newPrompt : undefined,
    activeBuffer: state.activeBuffer,
    resolved: state.resolved,
    bufferMeta: state.bufferMeta,
    holdStatus,
    toolbarPresentation: actions.toolbarPresentation,
  });

  const activeEditorProxy = useMemo<RefObject<ComposerEditorHandle | null>>(
    () => ({
      get current(): ComposerEditorHandle | null {
        return state.activeBuffer.kind === "new"
          ? newPromptEditorRef.current
          : (pendingRef.current?.editor() ?? null);
      },
    }),
    [newPromptEditorRef, state.activeBuffer.kind],
  );

  const images = usePromptImageActions(activeEditorProxy);

  const onCanvasKeyDownCapture = useWorkbenchCanvasKeys({
    sessionId,
    queue,
    drafts,
    activeBuffer: state.activeBuffer,
    newPrompt,
    chordTrackerRef,
    openBuffer: state.openBuffer,
    onSaveAndClose: actions.handleSaveAndClose,
    onDiscard: actions.handleDiscard,
  });

  const bufferKey =
    state.activeBuffer.kind === "new"
      ? "new"
      : `${state.activeBuffer.kind}:${state.activeBuffer.cmid ?? state.activeBuffer.id}`;
  const delivery = useDeliveryRestore(bufferKey, activeEditorProxy, actions);
  useEffect(() => {
    images.closeImgSel();
  }, [bufferKey, companion.tab, images.closeImgSel]);
  const onEditRow = (
    kind: "queued" | "draft",
    msg: QueuedMessage,
    entryMode: "normal" | "insert",
  ): void => {
    if (
      state.openBuffer({
        kind,
        id: msg.id,
        ...(msg.cmid ? { cmid: msg.cmid } : {}),
        origin: "list",
        entryMode,
      })
    )
      companion.rememberEdit(kind, msg);
  };
  return {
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
    onEditRow,
    // Both save entry points converge on the same New Prompt capture; the
    // popup version additionally verifies the opening's pinned draft.
    saveNewPrompt:
      state.activeBuffer.kind === "new" && newPrompt.onDeliver ? actions.handleSave : undefined,
    saveDeliveryDraft:
      state.activeBuffer.kind === "new" && newPrompt.onDeliver
        ? () => delivery.deliverBuffer("save_draft")
        : undefined,
    ...delivery,
  };
}
