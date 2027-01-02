import { useEffect, useLayoutEffect, useRef } from "react";
import { type Attachment, imageTokensInText } from "../attachments";
import {
  endMobileWriting,
  mobilePendingKeyboardCloseSettleMs,
} from "../composer/mobileComposerFocus";
import type { ComposerEditorHandle } from "../composer/PlatformComposerEditor";
import { setPendingEdit, subscribePendingEditRestore } from "../pendingEditStore";
import type { PendingEditController } from "./pendingRowHelpers";

function usePendingEditRestoreSync({
  editing,
  sessionId,
  kind,
  messageId,
  draft,
  editAttachments,
  messageText,
  messageAttachments,
  editTextRef,
  editorRef,
  overlayEditorRef,
  setEditAttachments,
}: {
  editing: boolean;
  sessionId: string;
  kind: "queued" | "draft";
  messageId: string;
  draft: string;
  editAttachments: Attachment[];
  messageText: string;
  messageAttachments: Attachment[];
  editTextRef: React.MutableRefObject<string>;
  editorRef: React.RefObject<ComposerEditorHandle | null>;
  overlayEditorRef: React.RefObject<ComposerEditorHandle | null>;
  setEditAttachments: React.Dispatch<React.SetStateAction<Attachment[]>>;
}): void {
  useEffect(() => {
    if (!editing) return undefined;
    return subscribePendingEditRestore(sessionId, kind, messageId, (restored) => {
      const restoredIds = new Set(restored.attachments.map((attachment) => attachment.id));
      for (const token of imageTokensInText(editTextRef.current)) {
        if (restoredIds.has(token.id) || overlayEditorRef.current?.getInlineAttachment?.(token.id) ||
          editorRef.current?.getInlineAttachment?.(token.id)) continue;
        overlayEditorRef.current?.deleteImage(token.id);
        editorRef.current?.deleteImage(token.id);
      }
      setEditAttachments((current) => {
        const held = new Set(current.map((attachment) => attachment.id));
        const missing = restored.attachments.filter((attachment) => !held.has(attachment.id));
        return missing.length === 0 ? current : [...current, ...missing];
      });
      overlayEditorRef.current?.refreshImages();
      editorRef.current?.refreshImages();
    });
  }, [
    editing,
    editorRef,
    editTextRef,
    kind,
    messageId,
    overlayEditorRef,
    sessionId,
    setEditAttachments,
  ]);

  useEffect(() => {
    if (!editing) return;
    setPendingEdit({
      sessionId,
      kind,
      id: messageId,
      text: draft,
      attachments: editAttachments,
      baseText: messageText,
      baseAttachments: messageAttachments,
    });
  }, [
    draft,
    editAttachments,
    editing,
    kind,
    messageAttachments,
    messageId,
    messageText,
    sessionId,
  ]);
}

export function usePendingRowLifecycleEffects({
  props,
  touchInput,
  draft,
  editAttachments,
  editAttachmentsPending,
  editDirty,
  overlayOpen,
  rowRef,
  editorRef,
  overlayEditorRef,
  editTextRef,
  setEditAttachments,
  setOverlayOpen,
  persistEdit,
  saveEdit,
  discardEdit,
}: {
  props: {
    editing: boolean;
    kind: "queued" | "draft";
    message: { id: string; text: string; attachments: Attachment[] };
    sessionId: string;
    keyboardOpen: boolean;
    onEditDone: () => void;
    onEditController: (controller: PendingEditController | null) => void;
  };
  touchInput: boolean;
  draft: string;
  editAttachments: Attachment[];
  editAttachmentsPending: boolean;
  editDirty: boolean;
  overlayOpen: boolean;
  rowRef: React.RefObject<HTMLDivElement | null>;
  editorRef: React.RefObject<ComposerEditorHandle | null>;
  overlayEditorRef: React.RefObject<ComposerEditorHandle | null>;
  editTextRef: React.MutableRefObject<string>;
  setEditAttachments: React.Dispatch<React.SetStateAction<Attachment[]>>;
  setOverlayOpen: (open: boolean) => void;
  persistEdit: () => Promise<boolean>;
  saveEdit: () => Promise<void>;
  discardEdit: () => void;
}): {
  finishMobileEdit: () => void;
  latestEditTransactionRef: React.MutableRefObject<{
    dirty: boolean;
    save: () => Promise<void>;
    discard: () => void;
  } | null>;
} {
  const { editing, kind, message, sessionId, keyboardOpen, onEditDone, onEditController } = props;

  usePendingEditRestoreSync({
    editing,
    sessionId,
    kind,
    messageId: message.id,
    draft,
    editAttachments,
    messageText: message.text,
    messageAttachments: message.attachments,
    editTextRef,
    editorRef,
    overlayEditorRef,
    setEditAttachments,
  });

  const mobileEditSawKeyboardRef = useRef(false);
  const persistEditRef = useRef(persistEdit);
  persistEditRef.current = persistEdit;
  const finishMobileEdit = (): void => {
    if (!touchInput || editAttachmentsPending) return;
    void persistEditRef
      .current()
      .then(() => {
        setOverlayOpen(false);
        onEditDone();
        endMobileWriting();
      })
      .catch(() => undefined);
  };
  const finishMobileEditRef = useRef(finishMobileEdit);
  finishMobileEditRef.current = finishMobileEdit;

  useEffect(() => {
    if (!touchInput || !editing) {
      mobileEditSawKeyboardRef.current = false;
      return undefined;
    }
    if (keyboardOpen) {
      mobileEditSawKeyboardRef.current = true;
      return undefined;
    }
    if (editAttachmentsPending) return undefined;
    if (!mobileEditSawKeyboardRef.current) {
      const timer = globalThis.setTimeout(() => {
        void persistEditRef.current().catch(() => undefined);
      }, 700);
      return () => globalThis.clearTimeout(timer);
    }
    const timer = globalThis.setTimeout(
      () => finishMobileEditRef.current(),
      mobilePendingKeyboardCloseSettleMs,
    );
    return () => globalThis.clearTimeout(timer);
  }, [editAttachmentsPending, editing, keyboardOpen, touchInput]);

  const latestEditTransactionRef = useRef<{
    dirty: boolean;
    save: () => Promise<void>;
    discard: () => void;
  } | null>(null);
  latestEditTransactionRef.current = { dirty: editDirty, save: saveEdit, discard: discardEdit };

  useLayoutEffect(() => {
    if (!editing) return undefined;
    const controller: PendingEditController = {
      isDirty: () => latestEditTransactionRef.current?.dirty ?? true,
      save: () => latestEditTransactionRef.current?.save() ?? Promise.resolve(),
      discard: () => latestEditTransactionRef.current?.discard(),
    };
    onEditController(controller);
    return () => onEditController(null);
  }, [editing, onEditController]);

  useLayoutEffect(() => {
    if (!overlayOpen || touchInput) return undefined;
    const frame = globalThis.requestAnimationFrame(() => overlayEditorRef.current?.focusEnd());
    return () => globalThis.cancelAnimationFrame(frame);
  }, [overlayEditorRef, overlayOpen, touchInput]);

  useLayoutEffect(() => {
    if (!editing) return undefined;
    if (touchInput) {
      rowRef.current?.scrollIntoView({ block: "center", behavior: "auto" });
      return undefined;
    }
    const frame = globalThis.requestAnimationFrame(() => {
      rowRef.current?.scrollIntoView({ block: "center", behavior: "auto" });
    });
    return () => globalThis.cancelAnimationFrame(frame);
  }, [editing, rowRef, touchInput]);

  return { finishMobileEdit, latestEditTransactionRef };
}
