import { inlineDraftFiles } from "../joinedOffers";
import { interceptBtw } from "../btw/btwActions";
import { createDraftText, draftTextState } from "./draftText";
import { deliveryDiagnostic, sendBlocked, settlementReporter } from "../deliveryUiTelemetry";
import { useAskedState } from "../askedSession";
import { type QueuedMessage, useStoreSelector } from "../store";
import {
  type RefObject,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { flushSync } from "react-dom";
import {
  type Attachment,
  filesToAttachments,
  fileToAttachment,
  imageTokensInText,
  pendingImageAttachment,
  promoteUnplacedImageTokens,
  reconcileDeletedInlineImages,
  settlePendingAttachments,
} from "../attachments";
import {
  getDraft,
  setDraft,
  subscribeDraftAppend,
  subscribeDraftRestore,
} from "../draftStore";
import { handOffSettledAttachments } from "./draftHandOff";
import { finishInlineImageEncoding } from "../inlineImages";
import type {
  ComposerEditorHandle,
  ComposerEditorSelection,
} from "./PlatformComposerEditor";
import {
  currentTurnPrompt,
  frontPrompt,
  submitPrompt,
  wrapUpPrompt,
} from "../store";
import { haptic } from "../haptic";
import {
  type NativeClipboardImagePasteRequest,
  runNativeClipboardImagePaste,
} from "./nativeClipboardImagePaste";
import { prepareUserPrompt } from "./slashCommandIntent";
import {
  clearLoadedRecoveredDraft,
  retireLoadedRecoveredDraft,
} from "../documents/loadRecoveredDraft";
import { recordLastSubmittedPending } from "../desktop/promptBuffer";

function newSubmissionCmid(): string {
  return globalThis.crypto?.randomUUID?.() ??
    `sub-${Date.now()}-${Math.random().toString(36).slice(2)}`;
}

function submitWithRecord(
  sessionId: string,
  kind: "queued" | "draft",
  send: (cmid: string) => Promise<void>,
  cmid = newSubmissionCmid(),
): Promise<void> {
  return send(cmid).then(() => {
    recordLastSubmittedPending(sessionId, { kind, cmid, at: Date.now() });
  });
}

export interface ComposerDraftController {
  text: string;
  setText: (text: string) => void;
  attachments: Attachment[];
  setAttachments: React.Dispatch<React.SetStateAction<Attachment[]>>;
  initialText: React.MutableRefObject<string>;
  sendable: boolean;
  addFiles: (
    files: File[],
    options?: {
      preserveFocus?: boolean;
      selection?: ComposerEditorSelection;
    },
  ) => void;
  pasteClipboardImages: (
    request: NativeClipboardImagePasteRequest,
  ) => Promise<void>;
  removeAttachment: (id: string) => void;
  clear: () => void;
  readAttachments: () => Attachment[];
  readText: () => string;
  watchText: (listener: (text: string) => void) => () => void;
  consumeSentPrefix: (length: number, sent: readonly Attachment[]) => boolean;
  submit: () => boolean;
  submitTracked: () => Promise<void> | null;
  currentTurnTracked: (
    target?: import("../currentTurnDelivery").DeliveryTarget,
    nextCheckpoint?: boolean,
  ) => Promise<void> | null;
  wrapUpTracked: (
    target?: import("../currentTurnDelivery").DeliveryTarget,
  ) => Promise<void> | null;
  jumpToFront: (queueLength: number) => boolean;
  jumpToFrontTracked: (queueLength: number) => Promise<void> | null;
}

export interface ComposerDraftControllerOptions {
  /** Compact touch editors subscribe directly while fullscreen mirrors every edit. */
  mirrorTextInReact?: boolean | "compact";
}

// Owns the local, not-yet-sent prompt. This is product behaviour shared by the
// Desktop and Mobile composer shells: persistence, attachment staging and the
// imperative clear required by the uncontrolled CM6 editor all live here.
function applyDraftAppend(
  editor: ComposerEditorHandle | null,
  fallbackText: string,
  added: string,
  setText: (next: string) => void,
  options?: import("../draftStore").DraftAppendOptions,
): import("../draftStore").DraftAppendStatus {
  if (editor?.isComposing?.()) return "composing";
  const current = editor?.getValue() ?? fallbackText;
  const next = current ? `${current.trimEnd()}\n\n${added}` : added;
  if (options?.checkDurable && !options.checkDurable(next)) return "storage-failed";
  if (editor && !editor.applyRemoteText(next)) {
    options?.rollback?.();
    return "composing";
  }
  setText(next);
  return "ok";
}

function addFilesToDraft(
  sessionId: string,
  editorRef: RefObject<ComposerEditorHandle | null>,
  setAttachments: ComposerDraftController["setAttachments"],
  files: File[],
  options: {
    preserveFocus?: boolean;
    selection?: ComposerEditorSelection;
  } = {},
): void {
  if (files.length === 0) return;
  if (options.preserveFocus) {
    const images = files.filter((file) => (file.type || "").startsWith("image/"));
    const rest = files.filter((file) => !(file.type || "").startsWith("image/"));
    if (images.length > 0) {
      // UIKit only keeps the software keyboard when the focused-control
      // replacement is committed in the Paste gesture itself. Stage a local
      // object-URL preview synchronously; encode its ACP bytes afterward.
      const pending = images.map((file) => pendingImageAttachment(file));
      setAttachments((previous) => [...previous, ...pending]);
      editorRef.current?.insertImages(pending, options.selection);
      void Promise.allSettled(
        images.map((file, index) => fileToAttachment(file, pending[index]!.id)),
      ).then((settled) => {
        const completed = settled.flatMap((result) =>
          result.status === "fulfilled" ? [result.value] : []
        );
        finishInlineImageEncoding(pending, completed);
        const completedById = new Map(completed.map((item) => [item.id, item]));
        const failed = pending.filter((item) => !completedById.has(item.id));
        failed.forEach((item) => editorRef.current?.deleteImage(item.id));
        setAttachments((current) =>
          settlePendingAttachments(current, pending, completed)
        );
        editorRef.current?.refreshImages();
      });
    }
    if (rest.length === 0) return;
    files = rest;
  }
  void filesToAttachments(files).then((added) => {
    if (added.length === 0) return;
    setAttachments((previous) => [...previous, ...added]);
    const inline = inlineDraftFiles(sessionId, added);
    if (inline.length) editorRef.current?.insertImages(inline);
    if (options.preserveFocus) {
      // In compact touch mode, inserting the first image atomically promotes
      // the focused native textarea to CM6. Transfer focus once after React
      // commits that replacement so UIKit keeps the existing keyboard open.
      requestAnimationFrame(() => editorRef.current?.focus());
    }
  });
}

export function attachmentsAfterSentPrefix(
  text: string,
  current: Attachment[],
  sent: readonly Attachment[],
): Attachment[] {
  const remainingIds = new Set(imageTokensInText(text).map((token) => token.id));
  return current.filter((attachment) =>
    !sent.includes(attachment) || remainingIds.has(attachment.id));
}

export function useComposerDraftController(
  sessionId: string,
  editorRef: RefObject<ComposerEditorHandle | null>,
  { mirrorTextInReact = true }: ComposerDraftControllerOptions = {},
): ComposerDraftController {
  const seed = useRef(getDraft(sessionId)).current;
  const seededText = useRef(
    promoteUnplacedImageTokens(seed.text, seed.attachments),
  ).current;
  const [draftText] = useState(() => createDraftText(seededText));
  const initialText = useRef(seededText);
  const [, refreshText] = useState(0);
  const [content, setContent] = useState(() => draftTextState(seededText));
  const attachmentsRef = useRef(seed.attachments);
  // A durability barrier is asynchronous. Track any edit made while it is
  // committing so its eventual acknowledgement cannot clear newer user input.
  const draftRevisionRef = useRef(0);
  // A native editor submit and a toolbar activation can reach this controller
  // in the same browser task. Claim the commit synchronously so one physical
  // action can mint at most one cmid before React applies the cleared state.
  const committingRef = useRef(false);
  // Encoding and durability acknowledgements outlive this composer: switching
  // sessions replaces it while they are still running. Once replaced, its refs
  // are a snapshot of the past and the draft store is the only live copy.
  const mountedRef = useRef(false);
  useLayoutEffect(() => {
    mountedRef.current = true;
    return (): void => {
      mountedRef.current = false;
    };
  }, []);
  const [attachments, setAttachmentsState] = useState<Attachment[]>(seed.attachments);

  // The text is stored on every change, whatever else is still in flight. A
  // pasted image that is still encoding has no bytes to store yet, so it is
  // left out until it settles; its token stays in the text.
  const persistDraft = useCallback((): void => {
    const current = attachmentsRef.current;
    setDraft(sessionId, {
      text: draftText.read(),
      attachments: current.some((attachment) => attachment.pending)
        ? current.filter((attachment) => !attachment.pending)
        : current,
    });
  }, [draftText, sessionId]);

  const setAttachments = useCallback<React.Dispatch<React.SetStateAction<Attachment[]>>>(
    (update): void => {
      const current = attachmentsRef.current;
      const next = typeof update === "function" ? update(current) : update;
      // Keep the imperative editor path authoritative immediately. React may
      // defer the state commit, but a same-gesture paste can emit CM changes
      // before that commit and must reconcile against the new attachments.
      attachmentsRef.current = next;
      if (next !== current) draftRevisionRef.current += 1;
      if (!mountedRef.current) {
        handOffSettledAttachments(sessionId, current, next);
        return;
      }
      persistDraft();
      setAttachmentsState(next);
    },
    [sessionId, persistDraft],
  );

  // Attachment bytes live in IndexedDB and can land after the mount seed.
  // Register them so inline tokens paint, adopt them when nothing newer was
  // staged here, and drop the tokens of images that turned out to be gone.
  useEffect(
    () =>
      subscribeDraftRestore(sessionId, (restored) => {
        const restoredIds = new Set(restored.attachments.map((attachment) => attachment.id));
        const held = new Set(attachmentsRef.current.map((attachment) => attachment.id));
        for (const token of imageTokensInText(draftText.read())) {
          if (!restoredIds.has(token.id) && !held.has(token.id)) {
            editorRef.current?.deleteImage(token.id);
          }
        }
        // Adopt what this composer does not hold yet. It may already hold
        // something newer (an image pasted while the bytes were on their way),
        // which must not make the restored ones unsendable.
        const missing = restored.attachments.filter((attachment) => !held.has(attachment.id));
        if (missing.length > 0) setAttachments((current) => [...current, ...missing]);
        editorRef.current?.refreshImages();
      }),
    [editorRef, sessionId, setAttachments],
  );

  const setText = useCallback((next: string): void => {
    const previous = draftText.read();
    if (next !== previous) draftRevisionRef.current += 1;
    draftText.publish(next);
    const currentAttachments = attachmentsRef.current;
    if (
      currentAttachments.length > 0 ||
      previous.includes("matrix-att:") ||
      previous.includes("cowboy-att:") ||
      next.includes("matrix-att:") ||
      next.includes("cowboy-att:")
    ) {
      const reconciled = reconcileDeletedInlineImages(
        previous,
        next,
        currentAttachments,
        editorRef.current?.getInlineAttachment,
      );
      if (reconciled !== currentAttachments) {
        attachmentsRef.current = reconciled;
        setAttachmentsState(reconciled);
      }
      if (
        imageTokensInText(previous).map((token) => token.id).join("\0") !==
          imageTokensInText(next).map((token) => token.id).join("\0")
      ) {
        // Keep remounts (fullscreen collapse, session shell refresh) from
        // reseeding CM6 with the pre-image draft. That stale seed is what
        // flashes a second pasted thumbnail and then deletes it.
        initialText.current = next;
        if (mirrorTextInReact === "compact") refreshText((revision) => revision + 1);
      }
    }
    setContent(draftTextState(next));
    // Store before anything else can happen to this composer. The store
    // already debounces disk I/O, and a React effect would run only after the
    // next render: on Desktop that render does not come per keystroke, and on
    // every surface a session switch can unmount the composer first.
    persistDraft();
    if (mirrorTextInReact === true) refreshText((revision) => revision + 1);
  }, [draftText, editorRef, mirrorTextInReact, persistDraft]);

  useEffect(() => {
    persistDraft();
  }, [persistDraft, attachments]);

  useEffect(
    () => subscribeDraftAppend(sessionId, (added, options) => applyDraftAppend(editorRef.current, draftText.read(), added, setText, options)),
    [editorRef, sessionId, setText],
  );

  const text = draftText.read();

  const pasteClipboardImages = (
    request: NativeClipboardImagePasteRequest,
  ): Promise<void> =>
    runNativeClipboardImagePaste(request, {
      stage: (pending, selection): void => {
        const editor = editorRef.current;
        flushSync(() => {
          setAttachments((previous) => [...previous, ...pending]);
          editor?.insertImages(pending, selection);
        });
      },
      settle: (pending, completed): void => {
        finishInlineImageEncoding(pending, completed);
        const completedById = new Map(
          completed.map((attachment) => [attachment.id, attachment]),
        );
        const editor = editorRef.current;
        pending.filter((attachment) => !completedById.has(attachment.id))
          .forEach((attachment) => editor?.deleteImage(attachment.id));
        setAttachments((current) =>
          settlePendingAttachments(current, pending, completed)
        );
        editor?.refreshImages();
      },
    });

  const removeAttachment = (id: string): void => {
    setAttachments((previous) =>
      previous.filter((attachment) => attachment.id !== id)
    );
  };

  const clear = (): void => {
    // ComposerEditor is intentionally uncontrolled. Clearing React state alone
    // would leave its document visible and feeding `value` back would break IME.
    editorRef.current?.clear();
    draftRevisionRef.current += 1;
    initialText.current = "";
    draftText.publish("");
    setContent("empty");
    attachmentsRef.current = [];
    setAttachmentsState([]);
    // Persist before Page View can unmount and restore the pre-send draft.
    clearLoadedRecoveredDraft(sessionId);
    setDraft(sessionId, { text: "", attachments: [] });
  };

  const settled = useAskedState(sessionId) === "ready";
  const sendable = settled && (content === "content" || attachments.length > 0) &&
    !attachments.some((attachment) => attachment.pending);
  const commitTracked = (
    action: (cmid?: string) => Promise<void>,
    feedback = true, mode = "send",
  ): Promise<void> | null => {
    deliveryDiagnostic("delivery", sessionId, "send.attempt", { mode }, "breadcrumb"); if (!sendable || committingRef.current) { sendBlocked(sessionId, committingRef.current ? "committing" : attachments.some(attachment => attachment.pending) ? "pending_attachments" : "empty"); return null; }
    if (interceptBtw(sessionId, draftText.read(), attachments.length > 0, clear)) return Promise.resolve();
    committingRef.current = true;
    const submittedRevision = draftRevisionRef.current;
    const submittedText = draftText.read(); const cmid = newSubmissionCmid(); const settle = settlementReporter(sessionId, { text: submittedText, attachments: attachmentsRef.current, ...(cmid ? { cmid } : {}), draftRevision: submittedRevision }, mode);
    try {
      if (feedback) haptic();
      const confirmation = action(cmid);
      return confirmation.then(() => {
        retireLoadedRecoveredDraft(sessionId);
        // The action's promise is a local durability acknowledgement, not merely
        // an optimistic render. Keep the source editor intact until it resolves.
        // If the user changed the buffer during that short transaction, preserve
        // the newer buffer rather than clearing it underneath their caret.
        if (draftRevisionRef.current !== submittedRevision) { settle("skipped_edited", draftText.read().length, attachmentsRef.current.length); return; }
        if (mountedRef.current) {
          clear(); settle("cleared", 0, 0, submittedText.length);
          return;
        }
        // This composer was replaced while the send was committing. Whatever
        // the store holds now belongs to its successor: clear it only if it is
        // still exactly what was sent, never something typed since.
        if (getDraft(sessionId).text === submittedText) {
          setDraft(sessionId, { text: "", attachments: [] }); settle("unmounted_cleared", 0, 0, submittedText.length);
        } else settle("skipped_stale", getDraft(sessionId).text.length, getDraft(sessionId).attachments.length);
      }).catch(error => { deliveryDiagnostic("delivery", sessionId, "anomaly.send_error", { cmid, mode }, "anomaly"); throw error; }).finally(() => {
        committingRef.current = false;
      });
    } catch (error) {
      committingRef.current = false;
      throw error;
    }
  };
  const commit = (action: (cmid?: string) => Promise<void>, feedback = true, mode = "send"): boolean => {
    const confirmation = commitTracked(action, feedback, mode);
    if (confirmation === null) return false;
    // Keyboard/editor submission has no button to own the pending lifecycle.
    // The optimistic row remains visible; keep a rejected acknowledgement from
    // becoming an unhandled promise while the store's timeout marks it failed.
    void confirmation.catch(() => undefined);
    return true;
  };
  const preparedText = (): string =>
    prepareUserPrompt(
      draftText.read().trimEnd(),
      editorRef.current?.consumeSelectedSlashCommand() ?? null,
    );

  return {
    text,
    setText,
    attachments,
    setAttachments,
    initialText,
    sendable,
    addFiles: (files, options) => addFilesToDraft(sessionId, editorRef, setAttachments, files, options),
    pasteClipboardImages,
    removeAttachment,
    clear,
    readAttachments: () => attachmentsRef.current,
    readText: draftText.read,
    watchText: draftText.subscribe,
    consumeSentPrefix: (length, sent) => {
      const editor = editorRef.current;
      if (!editor?.removeLeadingText?.(length)) return false;
      const next = editor.getValue();
      setText(next);
      setAttachments((current) => attachmentsAfterSentPrefix(next, current, sent));
      initialText.current = next;
      return true;
    },
    submit: () =>
      commit((cmid) => submitWithRecord(sessionId, "queued", (id) => submitPrompt(sessionId, preparedText(), attachments, id), cmid)),
    submitTracked: () =>
      commitTracked((cmid) => submitWithRecord(sessionId, "queued", (id) => submitPrompt(sessionId, preparedText(), attachments, id), cmid)),
    currentTurnTracked: (target, nextCheckpoint) =>
      commitTracked((cmid) => currentTurnPrompt(sessionId, preparedText(), attachments, target, nextCheckpoint, undefined, cmid), true, nextCheckpoint ? "tool_boundary" : "steer"),
    wrapUpTracked: (target) =>
      commitTracked((cmid) => wrapUpPrompt(sessionId, preparedText(), attachments, target, cmid), true, "wrap_up"),
    jumpToFront: (queueLength) =>
      queueLength > 0 &&
      commit((cmid) => frontPrompt(sessionId, preparedText(), attachments, cmid), true, "front"),
    jumpToFrontTracked: (queueLength) =>
      queueLength > 0
        ? commitTracked((cmid) => frontPrompt(sessionId, preparedText(), attachments, cmid), true, "front")
        : null,
  };
}

const EMPTY_QUEUED_MESSAGES: QueuedMessage[] = [];

/** Delivery decisions use the entire queue. Panel rendering uses
 *  useVisibleQueueRows instead, so a head in Transcript still counts here. */
export function useComposerQueue(sessionId: string): QueuedMessage[] {
  return useStoreSelector((snapshot) => snapshot.queues.get(sessionId) ?? EMPTY_QUEUED_MESSAGES);
}
