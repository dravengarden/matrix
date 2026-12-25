import { deliveryDiagnostic } from "../../deliveryUiTelemetry";
import { desktopImeOwnsKey } from "../commands/imeShortcut";
import { desktopCompositionActive } from "../commands/keyIntent";
import { type RefObject, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { QueuedMessage } from "../../store/types";
import { confirmedPending, notify, waitForPendingEdit } from "../useDesktopStoreControllers";
import { recoverPendingEditId } from "../../pendingEditStore";
import { useSettledState } from "../../settledState";
import { setActiveVimOwner } from "../../vimModeStore";
import { fireLabel } from "../../scheduleTime";
import type { DesktopPendingBufferHandle } from "../DesktopPendingBufferEditor";
import {
  clearPromptChord,
  type createPromptChordTracker,
  evaluatePromptCanvasKey,
} from "../DesktopPromptVimShortcuts";
import type { useDesktopWorkspace } from "../DesktopWorkspaceController";
import { DESKTOP_FOCUS_NEW_PROMPT_EVENT, requestDesktopEditorInsert } from "../editorInsert";
import {
  adjacentSendOrderBuffer,
  consumePendingOpenSessionDraft,
  DESKTOP_OPEN_SESSION_DRAFT_EVENT,
  type DesktopPromptBuffer,
  getLastSubmittedPending,
  resetDesktopPromptStatus,
  resolveBufferRow,
  resolveLastSubmittedRow,
  setDesktopPromptStatus,
} from "../promptBuffer";
import type { V4NewPromptCallbacks } from "./usePromptBufferActions";
import type { NewPromptCallbacks } from "../useDesktopBufferActions";
import type { usePromptCompanion } from "./usePromptCompanion";

export function useWorkbenchEvents({
  sessionId,
  queue,
  drafts,
  activeBuffer,
  workbenchRef,
  companion,
  chordTrackerRef,
  setActiveBuffer,
  openBuffer,
  workspace,
}: {
  sessionId: string;
  queue: readonly QueuedMessage[];
  drafts: readonly QueuedMessage[];
  activeBuffer: DesktopPromptBuffer;
  workbenchRef: RefObject<HTMLDivElement | null>;
  companion: Pick<ReturnType<typeof usePromptCompanion>, "tab" | "returnToCompose">;
  chordTrackerRef: RefObject<ReturnType<typeof createPromptChordTracker>>;
  setActiveBuffer: React.Dispatch<React.SetStateAction<DesktopPromptBuffer>>;
  openBuffer: (next: DesktopPromptBuffer, opts?: { insertAfter?: boolean }) => boolean;
  workspace: ReturnType<typeof useDesktopWorkspace>;
}): void {
  const recoveredSessionRef = useRef<string | null>(null);
  const userInteractedRef = useRef(false);
  useEffect(() => {
    userInteractedRef.current = false;
    recoveredSessionRef.current = null;
  }, [sessionId]);
  useEffect(() => {
    if (activeBuffer.kind !== "new") {
      userInteractedRef.current = true;
      recoveredSessionRef.current = sessionId;
    }
  }, [activeBuffer.kind, sessionId]);
  useEffect(() => {
    if (
      recoveredSessionRef.current === sessionId ||
      userInteractedRef.current ||
      activeBuffer.kind !== "new"
    )
      return;
    const hydrated =
      confirmedPending(sessionId) !== undefined || queue.length > 0 || drafts.length > 0;
    if (!hydrated) return;
    recoveredSessionRef.current = sessionId;
    const qId = recoverPendingEditId(sessionId, "queued", queue);
    if (qId) {
      const row = queue.find((m) => m.id === qId);
      setActiveBuffer({
        kind: "queued",
        id: qId,
        ...(row?.cmid ? { cmid: row.cmid } : {}),
        origin: "new",
        entryMode: "normal",
      });
      return;
    }
    const dId = recoverPendingEditId(sessionId, "draft", drafts.filter(row => !row.schedule));
    if (dId) {
      const row = drafts.find((m) => m.id === dId);
      setActiveBuffer({
        kind: "draft",
        id: dId,
        ...(row?.cmid ? { cmid: row.cmid } : {}),
        origin: "new",
        entryMode: "normal",
      });
    }
  }, [activeBuffer.kind, drafts, queue, sessionId, setActiveBuffer]);

  useEffect(() => {
    const queuedOpen = consumePendingOpenSessionDraft(sessionId);
    if (queuedOpen && drafts.some(row => (row.id === queuedOpen.id || (queuedOpen.cmid && row.cmid === queuedOpen.cmid)) && !row.schedule)) {
      openBuffer({
        kind: "draft",
        id: queuedOpen.id ?? "",
        ...(queuedOpen.cmid ? { cmid: queuedOpen.cmid } : {}),
        origin: "new",
        entryMode: "normal",
      });
    }
  }, [drafts, openBuffer, sessionId]);

  useEffect(() => {
    // While browsing, the visible Compose affordance is the workspace focus
    // entry. The same explicit handoff event can arrive there or in the
    // mounted editor, so receive it at their stable workbench ancestor.
    const el = workbenchRef.current;
    const onFocusNew = (event: Event): void => {
      if (activeBuffer.kind === "new") {
        if (companion.tab !== null) companion.returnToCompose();
        return;
      }
      const switchedSync = openBuffer({ kind: "new" }, { insertAfter: true });
      if (!switchedSync) event.preventDefault();
    };
    const onOpenSessionDraft = (e: Event): void => {
      const detail = (e as CustomEvent<{ sessionId?: string; id?: string; cmid?: string }>).detail;
      if (!detail || detail.sessionId !== sessionId) return;
      if (!drafts.some(row => (row.id === detail.id || (detail.cmid && row.cmid === detail.cmid)) && !row.schedule)) return;
      openBuffer({
        kind: "draft",
        id: detail.id ?? "",
        ...(detail.cmid ? { cmid: detail.cmid } : {}),
        origin: "new",
        entryMode: "normal",
      });
    };
    el?.addEventListener(DESKTOP_FOCUS_NEW_PROMPT_EVENT, onFocusNew);
    globalThis.addEventListener(DESKTOP_OPEN_SESSION_DRAFT_EVENT, onOpenSessionDraft);
    return () => {
      el?.removeEventListener(DESKTOP_FOCUS_NEW_PROMPT_EVENT, onFocusNew);
      globalThis.removeEventListener(DESKTOP_OPEN_SESSION_DRAFT_EVENT, onOpenSessionDraft);
      clearPromptChord(chordTrackerRef.current);
    };
  }, [
    activeBuffer.kind,
    chordTrackerRef,
    workbenchRef,
    companion.tab,
    companion.returnToCompose,
    drafts,
    openBuffer,
    sessionId,
    setActiveBuffer,
    workspace,
  ]);
}

export function useWorkbenchStatusSync({
  livePrompt,
  activeBuffer,
  resolved,
  bufferMeta,
  holdStatus,
  toolbarPresentation,
}: {
  activeBuffer: DesktopPromptBuffer;
  resolved: { row: QueuedMessage; index: number; total: number } | null;
  bufferMeta: { dirty: boolean; scheduled: boolean };
  holdStatus: import("../../queueEditingHold").QueueEditHoldStatus;
  livePrompt: V4NewPromptCallbacks | undefined;
  toolbarPresentation: { sendLabel: string; canForce: boolean; pending: boolean };
}): void {
  useEffect(() => {
    const kind =
      activeBuffer.kind === "new"
        ? "new"
        : activeBuffer.kind === "queued"
          ? "queued"
          : bufferMeta.scheduled
              ? "scheduled"
              : "draft";
    const scheduleLabel = resolved?.row.schedule
      ? fireLabel(resolved.row.schedule.fire_at_ms)
      : undefined;
    const publish = () => setDesktopPromptStatus({
      kind,
      ...(resolved ? { index: resolved.index, total: resolved.total } : {}),
      dirty: activeBuffer.kind === "new" ? false : bufferMeta.dirty,
      holdStatus: activeBuffer.kind === "queued" ? holdStatus : "none",
      ...(scheduleLabel ? { scheduleLabel } : {}),
      sendLabel: toolbarPresentation.sendLabel,
      canForce: livePrompt?.subscribeReadiness
        ? livePrompt.sendable && !toolbarPresentation.pending
        : toolbarPresentation.canForce,
    });
    publish();
    const unsubscribe = livePrompt?.subscribeReadiness?.(publish);
    return () => {
      unsubscribe?.();
      resetDesktopPromptStatus();
    };
  }, [
    activeBuffer.kind,
    bufferMeta.dirty,
    bufferMeta.scheduled,
    holdStatus,
    resolved,
    livePrompt,
    toolbarPresentation.pending,
    toolbarPresentation.canForce,
    toolbarPresentation.sendLabel,
  ]);
}

export function useWorkbenchCanvasKeys({
  sessionId,
  queue,
  drafts,
  activeBuffer,
  newPrompt,
  chordTrackerRef,
  openBuffer,
  onSaveAndClose,
  onDiscard,
}: {
  sessionId: string;
  queue: readonly QueuedMessage[];
  drafts: readonly QueuedMessage[];
  activeBuffer: DesktopPromptBuffer;
  newPrompt: NewPromptCallbacks;
  chordTrackerRef: RefObject<ReturnType<typeof createPromptChordTracker>>;
  openBuffer: (next: DesktopPromptBuffer) => void;
  onSaveAndClose: () => void;
  onDiscard: () => void;
}): (event: React.KeyboardEvent) => void {
  return useCallback(
    (event: React.KeyboardEvent): void => {
      const native = event.nativeEvent;
      if (desktopImeOwnsKey(native)) {
        clearPromptChord(chordTrackerRef.current);
        return;
      }
      if (
        native.metaKey || native.ctrlKey || native.altKey ||
        (!(native.target as Element | null)?.matches?.("[data-vim-command-sink]") &&
          (native.key !== "ArrowUp" || native.shiftKey))
      ) {
        clearPromptChord(chordTrackerRef.current);
        return;
      }
      const isNew = activeBuffer.kind === "new";
      const isEmpty = isNew && newPrompt.getText().trim() === "" && !newPrompt.sendable;
      const lastMatch = isNew
        ? resolveLastSubmittedRow(getLastSubmittedPending(sessionId), queue, drafts.filter(row => !row.schedule))
        : null;
      const result = evaluatePromptCanvasKey({
        event: event.nativeEvent,
        tracker: chordTrackerRef.current,
        isNewPrompt: isNew,
        isEmpty,
        hasCompletionOpen: document.querySelector(".cm-tooltip-autocomplete") !== null,
        canRecallLast: lastMatch !== null,
        canCycleQueue: queue.some((m) => !m.currentTurn && m.status === undefined),
      });
      if (!result.consumed) return;
      event.preventDefault();
      event.stopPropagation();
      event.nativeEvent.stopImmediatePropagation();
      if (!result.action) return;
      if (result.action.kind === "recall-last-pending" && lastMatch) {
        openBuffer({
          kind: lastMatch.kind,
          id: lastMatch.row.id,
          ...(lastMatch.row.cmid ? { cmid: lastMatch.row.cmid } : {}),
          origin: "new",
          entryMode: "insert",
        });
      } else if (
        result.action.kind === "cycle-send-order-prev" ||
        result.action.kind === "cycle-send-order-next"
      ) {
        const target = adjacentSendOrderBuffer(
          activeBuffer,
          queue,
          result.action.kind === "cycle-send-order-prev" ? -1 : 1,
        );
        if (target) openBuffer(target);
      } else if (result.action.kind === "save-and-close") onSaveAndClose();
      else if (result.action.kind === "discard-and-close") onDiscard();
    },
    [
      activeBuffer,
      chordTrackerRef,
      drafts,
      newPrompt,
      onDiscard,
      onSaveAndClose,
      openBuffer,
      queue,
      sessionId,
    ],
  );
}

function useBufferFocusTransitions(
  sessionId: string,
  workspace: ReturnType<typeof useDesktopWorkspace>,
  companion: Pick<ReturnType<typeof usePromptCompanion>, "returnToCompose" | "returnFromEdit">,
  setActiveBuffer: React.Dispatch<React.SetStateAction<DesktopPromptBuffer>>,
) {
  const { returnToCompose, returnFromEdit } = companion;
  const mounted = useRef(false);
  const transition = useRef(0);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      transition.current += 1;
    };
  }, [sessionId]);
  const applySwitch = useCallback(
    (next: DesktopPromptBuffer, insertAfter = false): void => {
      if (!mounted.current) return;
      const mark = ++transition.current;
      deliveryDiagnostic("draft", sessionId, "buffer.transition", { action: "switch", mode: next.kind }, "breadcrumb");
      setActiveBuffer(next);
      if (next.kind === "new") returnToCompose();
      requestAnimationFrame(() => {
        if (!mounted.current || transition.current !== mark) return;
        workspace.focusRegion("prompt.composer");
        // New Prompt stays mounted during pending edits. Once the switched
        // buffer is visible, focus its current Vim owner and enter Insert in
        // the same handoff, without a later refocus racing the next key.
        if (insertAfter) requestDesktopEditorInsert();
      });
    },
    [workspace, sessionId, returnToCompose],
  );

  const closeBuffer = useCallback((): void => {
    if (!mounted.current) return;
    transition.current += 1;
    setActiveBuffer({ kind: "new" });
    returnFromEdit();
  }, [returnFromEdit]);

  return { mounted, transition, applySwitch, closeBuffer };
}

function useResolvedBuffer(
  sessionId: string,
  activeBuffer: DesktopPromptBuffer,
  queue: readonly QueuedMessage[],
  drafts: readonly QueuedMessage[],
  setActiveBuffer: React.Dispatch<React.SetStateAction<DesktopPromptBuffer>>,
  resetPending: () => void,
) {
  const resolved = useMemo(
    () => resolveBufferRow(activeBuffer, queue, drafts),
    [activeBuffer, drafts, queue],
  );
  useEffect(() => {
    setActiveBuffer((buffer) => (buffer.kind === "new" ? buffer : { kind: "new" }));
    resetPending();
  }, [sessionId]);
  useEffect(() => {
    if (activeBuffer.kind === "new") setActiveVimOwner("default");
  }, [activeBuffer.kind, sessionId]);
  useEffect(() => {
    if (
      resolved &&
      (activeBuffer.kind === "queued" || activeBuffer.kind === "draft") &&
      resolved.row.id !== activeBuffer.id
    )
      { deliveryDiagnostic("draft", sessionId, "buffer.transition", { action: "materialized", row_id: resolved.row.id }); setActiveBuffer({ ...activeBuffer, id: resolved.row.id }); }
  }, [activeBuffer, resolved]);

  return resolved;
}

export function useWorkbenchBufferState({
  sessionId,
  queue,
  drafts,
  pendingRef,
  workspace,
  closingRef,
  companion,
}: {
  sessionId: string;
  queue: readonly QueuedMessage[];
  drafts: readonly QueuedMessage[];
  pendingRef: RefObject<DesktopPendingBufferHandle | null>;
  workspace: ReturnType<typeof useDesktopWorkspace>;
  closingRef: React.RefObject<boolean>;
  companion: Pick<ReturnType<typeof usePromptCompanion>, "returnToCompose" | "returnFromEdit">;
}) {
  const [activeBuffer, setActiveBuffer] = useSettledState<DesktopPromptBuffer>({ kind: "new" });
  const [pendingSwitch, setPendingSwitch] = useSettledState<{
    buffer: DesktopPromptBuffer;
    insertAfter: boolean;
    handle: DesktopPendingBufferHandle;
  } | null>(null);
  const [bufferMeta, setBufferMeta] = useState({
    sendable: false,
    dirty: false,
    saving: false,
    scheduled: false,
    holdStatus: "none" as import("../../queueEditingHold").QueueEditHoldStatus,
  });

  const { mounted, transition, applySwitch, closeBuffer } = useBufferFocusTransitions(
    sessionId,
    workspace,
    companion,
    setActiveBuffer,
  );
  const resolved = useResolvedBuffer(sessionId, activeBuffer, queue, drafts, setActiveBuffer, () =>
    setPendingSwitch(null),
  );

  const openBuffer = useCallback(
    (next: DesktopPromptBuffer, opts?: { insertAfter?: boolean }): boolean => {
      const insertAfter = opts?.insertAfter === true;
      const handle = pendingRef.current;
      if (
        !mounted.current ||
        closingRef.current ||
        desktopCompositionActive() ||
        handle?.editor()?.isComposing?.()
      )
        return false;
      deliveryDiagnostic("draft", sessionId, "buffer.transition", { action: "open", mode: next.kind }, "breadcrumb");
      const mark = ++transition.current;
      if (activeBuffer.kind !== "new" && handle?.isEncoding()) {
        notify("Waiting for attachment to finish encoding…", "info");
        return false;
      }
      const transactionalDirty =
        (activeBuffer.kind === "queued" ||
          (activeBuffer.kind === "draft" && bufferMeta.scheduled)) &&
        handle?.isDirty();
      if (transactionalDirty && handle) {
        setPendingSwitch({ buffer: next, insertAfter, handle });
        return false;
      }
      const needsDraftFlush =
        handle !== null &&
        activeBuffer.kind === "draft" && !bufferMeta.scheduled && handle.isDirty();
      if (needsDraftFlush) {
        void handle
          .save({ silent: true })
          .then((ok) => {
            if (
              ok &&
              mounted.current &&
              pendingRef.current === handle &&
              transition.current === mark
            )
              applySwitch(next, insertAfter);
          })
          .catch((e: Error) => notify(e.message, "error"));
        return false;
      }
      applySwitch(next, insertAfter);
      return true;
    },
    [activeBuffer.kind, applySwitch, bufferMeta.scheduled, pendingRef, closingRef],
  );

  const confirmSwitch = useCallback(
    (resolution: "save" | "discard"): void => {
      const pending = pendingSwitch;
      if (
        !pending ||
        pendingRef.current !== pending.handle ||
        closingRef.current ||
        pending.handle.editor()?.isComposing?.()
      )
        return;
      const mark = ++transition.current;
      setPendingSwitch(null);
      deliveryDiagnostic("draft", sessionId, "buffer.transition", { action: resolution }, "breadcrumb");
      if (resolution === "save") {
        const rowId = resolved?.row.id;
        void (async () => {
          const ok = await pending.handle.save({ silent: true });
          if (!ok) return;
          // Wait for authoritative server acknowledgement before unmounting and
          // releasing a queued or scheduled-draft edit hold.
          if (rowId && !rowId.startsWith("opt-")) {
            await waitForPendingEdit(sessionId, rowId);
          }
          if (
            mounted.current &&
            pendingRef.current === pending.handle &&
            transition.current === mark
          )
            applySwitch(pending.buffer, pending.insertAfter);
        })().catch((e: Error) => notify(e.message, "error"));
      } else {
        pendingRef.current?.discard();
        applySwitch(pending.buffer, pending.insertAfter);
      }
    },
    [applySwitch, pendingRef, pendingSwitch, resolved?.row.id, sessionId, closingRef],
  );

  return {
    activeBuffer,
    setActiveBuffer,
    pendingSwitch,
    setPendingSwitch,
    bufferMeta,
    setBufferMeta,
    resolved,
    closeBuffer,
    openBuffer,
    confirmSwitch,
  };
}
