import { interceptBtw } from "../../btw/btwActions";
import { deliveryDiagnostic, sendBlocked, settlementReporter } from "../../deliveryUiTelemetry";
import { type RefObject, useLayoutEffect, useRef, useState } from "react";
import type { ComposerDraftController } from "../../composer/useComposerDraftController";
import type { ComposerEditorHandle } from "../../ComposerEditor";
import { getDraft, setDraft } from "../../draftStore";
import { imageTokensInText, type Attachment } from "../../attachments";
import { prepareUserPrompt } from "../../composer/slashCommandIntent";
import type { SessionMeta } from "../../protocol";
import type { DeliveryTarget } from "../../currentTurnDelivery";
import {
  cachedDeliveryOptions,
  readDeliveryOptionsRetrying,
  sameDeliveryTarget,
} from "../../deliveryPolicy";
import {
  addDraft,
  currentTurnPrompt,
  frontPrompt,
  notify,
  pauseQueueConfirmed,
  submitPrompt,
  wrapUpPrompt,
} from "../../store";
import { readSteerOptions, runAuthoredNext } from "../../store/currentTurnSend";
import { rt } from "../../store/state";
import { newPromptSubmissionCmid, recordLastSubmittedPending } from "../promptBuffer";
import type { EditorBinding, PromptSendCapture } from "../stage/promptTargetStore";
import {
  captureDesktopPrompt,
  finishDesktopPrompt,
  type PromptTargetStore,
  waitForPromptComposition,
  trackSentPrefix,
  settleMountedDesktopPrompt,
} from "./promptSendCapture";
import { desktopCompositionActive } from "../commands/keyIntent";
import { deliveryCaption, requestPromptDelivery, usePromptDestination } from "./nonMainSend";
import { promptDraft, sameAttachmentList } from "../stage/promptTargetStore";
import { retireLoadedRecoveredDraft } from "../../documents/loadRecoveredDraft";

export type NewPromptDelivery =
  | "send"
  | "front"
  | "steer"
  | "tool_boundary"
  | "wrap_up"
  | "send_and_pause"
  | "save_draft";
export interface PromptDeliveryRequest {
  mode: NewPromptDelivery;
  target?: DeliveryTarget | undefined;
}

/** Save raw editor content (including attachments) at the same durability
 * boundary as Send. In particular, parking a slash-command draft must not
 * expand or consume the selected slash command. */
export async function saveCapturedDraft(
  capture: PromptSendCapture,
  {
    persist = addDraft,
    record = recordLastSubmittedPending,
    announce = notify,
  }: {
    persist?: typeof addDraft;
    record?: typeof recordLastSubmittedPending;
    announce?: typeof notify;
  } = {},
): Promise<void> {
  const { sessionId, cmid } = capture;
  await persist(sessionId, capture.text, [...capture.attachments], cmid);
  record(sessionId, { kind: "draft", cmid, at: Date.now() });
  announce("Saved to Drafts", "info");
}

async function deliverCaptured(
  capture: PromptSendCapture,
  text: string,
  request: PromptDeliveryRequest,
  lastTarget: DeliveryTarget | undefined,
): Promise<void> {
  const { sessionId, cmid, attachments } = capture;
  const atts = [...attachments];
  switch (request.mode) {
    case "save_draft":
      await saveCapturedDraft(capture);
      return;
    case "front":
      // Front and back are identical in an empty paused queue. Keep the
      // ordinary paused-queue admission instead of presenting a Send now.
      if (rt.state.sessionsById.get(sessionId)?.paused && !rt.state.queues.get(sessionId)?.length) {
        await submitPrompt(sessionId, text, atts, cmid);
      } else await frontPrompt(sessionId, text, atts, cmid);
      return;
    case "steer":
    case "tool_boundary":
    case "wrap_up": {
      // Read the live admission policy for the captured session. Never replace
      // a target known at activation with a newer worker/turn after an await.
      const options =
        request.mode === "wrap_up"
          ? await readDeliveryOptionsRetrying(sessionId)
          : // A failed read proves nothing about the turn, and nothing was sent.
            await readSteerOptions(sessionId);
      const target = request.target ?? lastTarget ?? options?.target;
      if (!target || !options?.target || !sameDeliveryTarget(target, options.target)) {
        if (request.mode === "wrap_up")
          throw new Error("The active turn changed. Send to the queue instead.");
        // The chosen turn ended first. Never steer a newer one: run it next.
        return runAuthoredNext(sessionId, text, atts, cmid);
      }
      if (request.mode === "wrap_up") {
        if (!options.wrap_up_steering || options.paused || options.editing) {
          throw new Error("Wrap up is no longer available.");
        }
        await wrapUpPrompt(sessionId, text, atts, target, cmid);
      } else {
        if (
          !options.steer ||
          (request.mode === "tool_boundary" && !options.controls.next_checkpoint)
        ) {
          return runAuthoredNext(sessionId, text, atts, cmid);
        }
        await currentTurnPrompt(
          sessionId,
          text,
          atts,
          target,
          request.mode === "tool_boundary",
          undefined,
          cmid,
        );
      }
      return;
    }
    case "send_and_pause":
      await pauseQueueConfirmed(sessionId);
      break;
    default:
      break;
  }
  await submitPrompt(sessionId, text, atts, cmid);
  recordLastSubmittedPending(sessionId, { kind: "queued", cmid, at: Date.now() });
}

interface PromptSettlement {
  sessionId: string;
  store: PromptTargetStore;
  binding: EditorBinding | null;
  capture: PromptSendCapture;
  repositoryRevision: ReturnType<typeof getDraft>;
  prefix: ReturnType<typeof trackSentPrefix>;
  atts: readonly Attachment[];
  mounted: RefObject<boolean>;
  latest: RefObject<ComposerDraftController>;
  editorRef: RefObject<ComposerEditorHandle | null>;
  cancelSettlement: RefObject<(() => void) | null>;
  sameEditor: () => boolean;
  settle: ReturnType<typeof settlementReporter>;
}

/** One durable settlement for both Send and Save to Draft: preserve later
 * text, attachments, target changes and native composition. */
async function settleCapturedPrompt({
  sessionId,
  store,
  binding,
  capture,
  repositoryRevision,
  prefix,
  atts,
  mounted,
  latest,
  editorRef,
  cancelSettlement,
  sameEditor,
  settle,
}: PromptSettlement): Promise<void> {
  if (!mounted.current) {
    const cleared = finishDesktopPrompt(
      store,
      capture,
      () => prefix.intact() && !prefix.edited() && getDraft(sessionId) === repositoryRevision,
      () => setDraft(sessionId, { text: "", attachments: [] }),
    );
    settle(
      cleared ? "unmounted_cleared" : "skipped_stale",
      getDraft(sessionId).text.length,
      getDraft(sessionId).attachments.length,
      cleared ? capture.text.length : 0,
    );
    return;
  }
  if (!sameEditor() || !prefix.intact()) {
    settle(
      !sameEditor() ? "skipped_stale" : "skipped_edited",
      getDraft(sessionId).text.length,
      getDraft(sessionId).attachments.length,
    );
    return;
  }
  if (desktopCompositionActive() || editorRef.current?.isComposing?.())
    settle(
      "deferred_ime",
      editorRef.current?.getValue().length ?? 0,
      latest.current.readAttachments().length,
    );
  const wait = waitForPromptComposition(
    () => desktopCompositionActive() || Boolean(editorRef.current?.isComposing?.()),
    sameEditor,
  );
  cancelSettlement.current = wait.cancel;
  if (!(await wait.ready) || !sameEditor() || !prefix.intact() || !binding) {
    settle(
      !sameEditor() || !binding
        ? "skipped_stale"
        : !prefix.intact()
          ? "skipped_edited"
          : "skipped_composing",
      getDraft(sessionId).text.length,
      getDraft(sessionId).attachments.length,
    );
    return;
  }
  const current = editorRef.current!;
  const settled = settleMountedDesktopPrompt(
    store,
    binding,
    capture,
    prefix,
    atts,
    () => ({
      text: current.getValue(),
      attachments: latest.current.readAttachments(),
      caret: current.getSelection(),
      composing: desktopCompositionActive() || Boolean(current.isComposing?.()),
    }),
    () => getDraft(sessionId) === repositoryRevision,
    () => latest.current.clear(),
    (length) => latest.current.consumeSentPrefix(length, atts),
  );
  settle(
    settled ? (current.getValue().length === 0 ? "cleared" : "prefix_stripped") : "consume_failed",
    current.getValue().length,
    latest.current.readAttachments().length,
    settled ? capture.text.length : 0,
  );
}

// One commit per session even across a remount/tab switch. Retrying a durable
// mutation is the queue controller's responsibility, not a second editor send.
const committing = new Set<string>();

interface CommitArgs extends Omit<PromptSettlement, "prefix" | "sameEditor" | "settle"> {
  editor: ComposerEditorHandle;
  live: ComposerDraftController;
  request: PromptDeliveryRequest;
  sourceTarget: DeliveryTarget | undefined;
  mainTarget: DeliveryTarget | undefined;
  setPending: (pending: boolean) => void;
  retargetMain?: (() => void) | undefined;
}

function prepareCommit({
  sessionId,
  store,
  binding,
  capture,
  repositoryRevision,
  atts,
  mounted,
  latest,
  editorRef,
  cancelSettlement,
  editor,
  live,
  request,
  sourceTarget,
  mainTarget,
  setPending,
  retargetMain,
}: CommitArgs) {
  return (recipient = sessionId) => {
    if (committing.has(recipient)) {
      notify("This session is already submitting a message. Your prompt is unchanged.", "info");
      return;
    }
    const lastTarget = recipient === sessionId ? sourceTarget : mainTarget;
    const deliveryRequest = recipient === sessionId ? request : { ...request, target: mainTarget };
    const prepared =
      request.mode === "save_draft"
        ? capture.text
        : prepareUserPrompt(capture.text.trimEnd(), editor.consumeSelectedSlashCommand());
    const settle = settlementReporter(sessionId, capture);
    committing.add(sessionId);
    committing.add(recipient);
    setPending(true);
    const identity = editor.editorIdentity?.() ?? editor;
    const prefix = trackSentPrefix(capture.text);
    const unwatch = live.watchText(prefix.observe);
    const sameEditor = () => {
      const current = editorRef.current;
      const state = store.get();
      return (
        mounted.current &&
        state.bindingRevision === binding?.bindingRevision &&
        state.target?.sessionId === sessionId &&
        current != null &&
        (current.editorIdentity?.() ?? current) === identity
      );
    };
    void deliverCaptured(
      { ...capture, sessionId: recipient },
      prepared,
      deliveryRequest,
      lastTarget,
    )
      .then(() => {
        if (request.mode !== "save_draft") retireLoadedRecoveredDraft(sessionId);
        return settleCapturedPrompt({
          sessionId,
          store,
          binding,
          capture,
          repositoryRevision,
          prefix,
          atts,
          mounted,
          latest,
          editorRef,
          cancelSettlement,
          sameEditor,
          settle,
        });
      })
      .then(() => {
        if (recipient !== sessionId && sameEditor()) retargetMain?.();
      })
      .catch((error: unknown) => {
        deliveryDiagnostic(
          "delivery",
          sessionId,
          "anomaly.send_error",
          { cmid: capture.cmid },
          "anomaly",
        );
        notify(error instanceof Error ? error.message : "Delivery failed.", "error");
      })
      .finally(() => {
        unwatch();
        cancelSettlement.current = null;
        committing.delete(sessionId);
        committing.delete(recipient);
        if (mounted.current) setPending(false);
      });
  };
}

function promptDeliveryCaption(session: SessionMeta, mode: NewPromptDelivery) {
  if (mode !== "send") return deliveryCaption(mode);
  return session.status === "busy" ||
    session.status === "starting" ||
    session.paused ||
    !rt.state.connected ||
    (rt.state.queues.get(session.id)?.length ?? 0) > 0
    ? "Queue at end"
    : "Send now";
}

export function usePromptSendController(
  sessionId: string,
  editorRef: RefObject<ComposerEditorHandle | null>,
  draft: ComposerDraftController,
  store: PromptTargetStore,
  binding: EditorBinding | null,
) {
  const destination = usePromptDestination();
  const mounted = useRef(false);
  const latest = useRef(draft);
  const cancelSettlement = useRef<(() => void) | null>(null);
  const [pending, setPending] = useState(false);
  useLayoutEffect(() => {
    latest.current = draft;
  }, [draft]);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      cancelSettlement.current?.();
    };
  }, []);
  const send = (request: PromptDeliveryRequest): boolean => {
    deliveryDiagnostic("delivery", sessionId, "send.attempt", { mode: request.mode }, "breadcrumb");
    const live = latest.current;
    const editor = editorRef.current;
    if (
      !mounted.current ||
      !editor ||
      committing.has(sessionId) ||
      !live.sendable ||
      desktopCompositionActive() ||
      editor.isComposing?.()
    ) {
      sendBlocked(
        sessionId,
        !mounted.current || !editor
          ? "unmounted"
          : committing.has(sessionId)
            ? "committing"
            : !live.sendable
              ? live.readAttachments().some((attachment) => attachment.pending)
                ? "pending_attachments"
                : "not_sendable"
              : "composing",
      );
      return false;
    }
    const session = rt.state.sessionsById.get(sessionId);
    if (!session || session.system) {
      sendBlocked(sessionId, "system_session");
      return false;
    }
    const repositoryRevision = getDraft(sessionId);
    const text = editor.getValue();
    const atts = live.readAttachments();
    if (request.mode !== "save_draft" && interceptBtw(sessionId, text, atts.length > 0, live.clear)) return true;
    // Restored image tokens are not sendable until all their bytes arrive.
    if (
      (text.includes("matrix-att:") || text.includes("cowboy-att:")) &&
      imageTokensInText(text).some(
        (token) => !atts.some((att) => att.id === token.id && !att.pending),
      )
    ) {
      sendBlocked(sessionId, "pending_attachments");
      notify("Wait for attachments to finish restoring.", "info");
      return false;
    }
    const caret = editor.getSelection();
    const capture = captureDesktopPrompt(
      store,
      binding,
      {
        text,
        attachments: atts,
        caret: caret ?? { anchor: text.length, head: text.length },
        composing: false,
      },
      request.mode === "wrap_up" || request.mode === "save_draft" ? "send" : request.mode,
      newPromptSubmissionCmid(),
    );
    if (!capture) {
      sendBlocked(sessionId, binding ? "capture_failed" : "no_binding");
      return false;
    }
    deliveryDiagnostic("delivery", sessionId, "send.captured", {
      cmid: capture.cmid,
      mode: request.mode,
      doc_len: capture.text.length,
      attachment_count: capture.attachments.length,
      draft_rev: capture.draftRevision,
      binding_rev: binding?.bindingRevision,
    });
    const sourceTarget = request.target ?? cachedDeliveryOptions(sessionId)?.target ?? undefined;
    const mainTarget =
      (destination && cachedDeliveryOptions(destination.main.id)?.target) || undefined;
    const commit = prepareCommit({
      sessionId,
      store,
      binding,
      capture,
      repositoryRevision,
      atts,
      mounted,
      latest,
      editorRef,
      cancelSettlement,
      editor,
      live,
      request,
      sourceTarget,
      mainTarget,
      setPending,
      retargetMain: destination?.retargetMain,
    });
    if (request.mode === "save_draft") {
      commit();
      return true;
    }
    return requestPromptDelivery(destination, {
      sessionId,
      text: capture.text,
      attachmentCount: capture.attachments.length,
      mode: promptDeliveryCaption(session, request.mode),
      valid: () =>
        mounted.current &&
        !committing.has(sessionId) &&
        store.get().bindingRevision === binding?.bindingRevision &&
        store.get().target?.sessionId === sessionId &&
        promptDraft(store.get(), sessionId).draftRevision === capture.draftRevision &&
        editorRef.current === editor &&
        editor.getValue() === capture.text &&
        sameAttachmentList(latest.current.readAttachments(), capture.attachments) &&
        !desktopCompositionActive() &&
        !editor.isComposing?.(),
      send: () => commit(),
      sendMain: commit,
      cancel: () =>
        requestAnimationFrame(() => {
          if (mounted.current && editorRef.current === editor) {
            const selection = caret;
            if (selection) editor.focusSelection(selection);
            else editor.focus();
          }
        }),
    });
  };
  return { send, pending };
}
