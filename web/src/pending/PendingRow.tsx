import { loadRecoveredDraft } from "../documents/loadRecoveredDraft";
import { usePendingRowLifecycleEffects } from "./usePendingRowLifecycle";
import {
  Close,
  EditOutlined,
  Undo,
} from "@mui/icons-material";
import { memo, Suspense, useRef, useState, useSyncExternalStore } from "react";
import { flushSync } from "react-dom";
import {
  type Attachment,
  promoteUnplacedImageTokens,
  reconcileDeletedInlineImages,
} from "../attachments";
import { pendingCallNotice } from "../CallNoticeLine";
import { attachmentTrayForSurface } from "../composer/attachmentPresentation";
import { beginMobileEditorFocusTransfer } from "../composer/mobileComposerFocus";
import type { ComposerEditorHandle } from "../composer/PlatformComposerEditor";
import { useTouchComposer } from "../ComposerTextarea";
import { useComposerToolbar } from "../composerToolbarConfig";
import { documentNotice } from "../documents/DocumentNotifications";
import { trashSessionDraft } from "../documents/sessionDraftTrash";
import { importantHaptic } from "../haptic";
import { useConfirmEnter } from "../Kbd";
import { NetworkButton } from "../NetworkActionFeedback";
import { pendingEditLiveText, pendingRowVisibleText } from "../pendingEditLifecycle";
import {
  clearPendingEdit,
  getPendingEdit,
  onPendingEditEncodesSettled,
  pendingEditAwaitingBytes,
  pendingEditEncoding,
  setPendingEdit,
} from "../pendingEditStore";
import { ENTER_LABEL, MOD_LABEL } from "../platform";
import type { AvailableCommand, Status } from "../protocol";
import { QueuedDeliveryAction } from "../QueuedDeliveryAction";
import { type SessionContext, stagedNextAgent } from "../sessionContext";
import { isConfirmedQueuedMessage, sendStagedQueuePrompt } from "../stagedQueuePrompt";
import type { QueuedMessage } from "../store/types";
import {
  editDraft,
  editQueued,
  queuedToDraft,
  removeQueued,
  useCanLoadForNextAgent,
} from "./usePendingRowStore";
import { useReliableTouchTap } from "../useReliableTouchTap";
import { useVimSetting } from "../vimSetting";
import { DesktopContextShortcut } from "./PendingComposeBar";
import { DraftDeliveryAction } from "./DraftDeliveryAction";
import { PendingRowEditView } from "./PendingRowEditView";
import { PendingRowReadView, type PendingRowSecondaryAction } from "./PendingRowReadView";
import { type PendingEditController, pendingContentCleared } from "./pendingRowHelpers";

export interface PendingRowProps {
  desktop: boolean;
  kind: "queued" | "draft";
  sessionId: string;
  message: QueuedMessage;
  status: Status;
  nextAgentContext?: SessionContext | undefined;
  onlyQueuedMessage?: boolean;
  commands: () => AvailableCommand[];
  editing: boolean;
  desktopEditing?: boolean | undefined;
  /** Panel-owned software-keyboard state, shared by every row. */
  keyboardOpen: boolean;
  onResumeKeyboardSurface?: (() => void) | undefined;
  onEdit: () => void;
  onEditDone: () => void;
  onEditController: (controller: PendingEditController | null) => void;
}

// A row only re-renders when its own inputs change. The panel passes id-taking
// callbacks with a stable identity; the per-row closures are built here.
export const PendingPanelRow = memo(function PendingPanelRow({
  onEditRow,
  onEditRowDone,
  ...row
}: Omit<PendingRowProps, "onEdit" | "onEditDone"> & {
  onEditRow: (id: string) => void;
  onEditRowDone: (id: string) => void;
}): React.JSX.Element {
  const id = row.message.id;
  return (
    <PendingRow
      {...row}
      onEdit={(): void => onEditRow(id)}
      onEditDone={(): void => onEditRowDone(id)}
    />
  );
});

function buildPendingRowPrimaryAndSecondary({
  props,
  dispatchable,
  canLoadForNextAgent,
  beginEdit,
  setConfirmRemove,
}: {
  props: PendingRowProps;
  dispatchable: boolean;
  canLoadForNextAgent: boolean;
  beginEdit: () => void;
  setConfirmRemove: (open: boolean) => void;
}): { primary: React.JSX.Element | null; secondary: PendingRowSecondaryAction[] } {
  const { desktop, kind, sessionId, message, status, nextAgentContext } = props;

  if (message.schedule) {
    return {
      primary: null,
      secondary: [
        {
          key: "remove",
          label: "Remove",
          icon: <Close fontSize="small" />,
          onClick: () => setConfirmRemove(true),
        },
      ],
    };
  }
  const secondary: PendingRowSecondaryAction[] =
    kind === "draft"
      ? [
          {
            key: "edit",
            label: "Edit",
            icon: <EditOutlined fontSize="small" />,
            onClick: beginEdit,
          },
          {
            key: "copy",
            label: "Copy to composer",
            icon: <Undo fontSize="small" />,
            onClick: () => loadRecoveredDraft(sessionId, message),
          },
          {
            key: "remove",
            label: "Remove",
            icon: <Close fontSize="small" />,
            onClick: (): void => {
              if (desktop) {
                void trashSessionDraft(sessionId, message).catch((error: unknown) => {
                  documentNotice(
                    error instanceof Error ? error.message : "Could not move draft to Trash.",
                  );
                });
                return;
              }
              setConfirmRemove(true);
            },
          },
        ]
      : [
          {
            key: "return",
            label: "Cancel and keep in Drafts",
            icon: <Undo fontSize="small" />,
            onClick: (): void => {
              void queuedToDraft(sessionId, message.id).catch(() => undefined);
            },
          },
          {
            key: "edit",
            label: "Edit",
            icon: <EditOutlined fontSize="small" />,
            onClick: beginEdit,
          },
          {
            key: "remove",
            label: "Remove",
            icon: <Close fontSize="small" />,
            onClick: (): void => setConfirmRemove(true),
          },
        ];

  let primary: React.JSX.Element | null = null;
  if (kind === "draft") {
    primary = (
      <DraftDeliveryAction
        desktop={desktop}
        dispatchable={dispatchable}
        sessionId={sessionId}
        message={message}
        status={status}
      />
    );
  } else if (nextAgentContext) {
    if (canLoadForNextAgent && stagedNextAgent(nextAgentContext)) {
      primary = (
        <NetworkButton
          data-desktop-item-action="default"
          size="small"
          reliableTouch={!desktop}
          networkAction={() => sendStagedQueuePrompt(sessionId, nextAgentContext.revision, message)}
          sx={{ textTransform: "none", whiteSpace: "nowrap", ...(!desktop && { minHeight: 44 }) }}
        >
          Send to new agent
        </NetworkButton>
      );
    }
  } else {
    primary = (
      <QueuedDeliveryAction
        desktop={desktop}
        dispatchable={dispatchable}
        sessionId={sessionId}
        message={message}
        status={status}
      />
    );
  }

  if (desktop && primary) {
    const primaryControl = primary;
    primary = (
      <Suspense fallback={primaryControl}>
        <DesktopContextShortcut badge={`${MOD_LABEL}${ENTER_LABEL}`} itemScoped placement="corner">
          {primaryControl}
        </DesktopContextShortcut>
      </Suspense>
    );
  }

  return { primary, secondary };
}

function usePendingRowEditRefs() {
  return {
    editorRef: useRef<ComposerEditorHandle>(null),
    overlayEditorRef: useRef<ComposerEditorHandle>(null),
    editFileInputRef: useRef<HTMLInputElement>(null),
    rowRef: useRef<HTMLDivElement>(null),
    suppressEditTapUntilRef: useRef(0),
  };
}

function usePendingRowEditModel(props: PendingRowProps) {
  const { kind, sessionId, message, onEdit, onEditDone, onResumeKeyboardSurface } =
    props;
  const recoveredEdit = useRef(getPendingEdit(sessionId, kind, message.id)).current;
  const initialEditText = useRef(
    recoveredEdit?.text ?? promoteUnplacedImageTokens(message.text, message.attachments),
  ).current;
  const [draft, setDraft] = useState(initialEditText);
  const editTextRef = useRef(initialEditText);
  const [committedText, setCommittedText] = useState<string | null>(null);
  const [committedAttachments, setCommittedAttachments] = useState<Attachment[] | null>(null);
  const seedText = pendingRowVisibleText(message.text, committedText);
  const seedAttachments = committedAttachments ?? message.attachments;
  const [editAttachments, setEditAttachments] = useState<Attachment[]>(recoveredEdit?.attachments ?? message.attachments);
  // After a reload the recovered text is there before its images are read back
  // from IndexedDB. Saving in between would store the row without them.
  const awaitingBytes = useSyncExternalStore(
    onPendingEditEncodesSettled,
    () => pendingEditAwaitingBytes(sessionId, kind, message.id),
  );
  const editAttachmentsPending = awaitingBytes || editAttachments.some((attachment) => attachment.pending);
  const [overlayOpen, setOverlayOpen] = useState(false);
  const [confirmDiscardEdit, setConfirmDiscardEdit] = useState(false);
  const { editorRef, overlayEditorRef, editFileInputRef, rowRef, suppressEditTapUntilRef } =
    usePendingRowEditRefs();
  const touchInput = useTouchComposer();

  const suppressPendingEditTap = (): void => {
    suppressEditTapUntilRef.current = performance.now() + 480;
  };
  const updateEditDraft = (next: string): void => {
    const previous = editTextRef.current;
    editTextRef.current = next;
    setEditAttachments((current) =>
      reconcileDeletedInlineImages(previous, next, current, (overlayEditorRef.current ?? editorRef.current)?.getInlineAttachment),
    );
    setDraft(next);
  };
  const beginEdit = (): void => {
    if (message.schedule || performance.now() < suppressEditTapUntilRef.current) return;
    const recovery = getPendingEdit(sessionId, kind, message.id);
    const nextText = recovery?.text ?? seedText;
    const nextAttachments = recovery?.attachments ?? seedAttachments;
    setPendingEdit({
      sessionId,
      kind,
      id: message.id,
      text: nextText,
      attachments: nextAttachments,
      baseText: message.text,
      baseAttachments: message.attachments,
    });
    if (touchInput) {
      beginMobileEditorFocusTransfer();
      onResumeKeyboardSurface?.();
      flushSync(() => {
        setDraft(nextText);
        editTextRef.current = nextText;
        setEditAttachments(nextAttachments);
        onEdit();
      });
      editorRef.current?.focusEnd();
      return;
    }
    setDraft(nextText);
    editTextRef.current = nextText;
    setEditAttachments(nextAttachments);
    onEdit();
  };
  const discardEdit = (): void => {
    clearPendingEdit(sessionId, kind, message.id);
    setConfirmDiscardEdit(false);
    setDraft(seedText);
    editTextRef.current = seedText;
    setEditAttachments(seedAttachments);
    setOverlayOpen(false);
    onEditDone();
  };
  const persistEdit = async (): Promise<boolean> => {
    if (
      message.schedule || editAttachmentsPending ||
      pendingEditEncoding(sessionId, kind, message.id) ||
      pendingEditAwaitingBytes(sessionId, kind, message.id)
    ) return false;
    const text = pendingEditLiveText(
      overlayEditorRef.current?.getValue() ?? editorRef.current?.getValue(),
      editTextRef.current,
    );
    editTextRef.current = text;
    setDraft(text);
    if (pendingContentCleared(text, editAttachments)) {
      if (kind === "draft") await trashSessionDraft(sessionId, message);
      else await removeQueued(sessionId, message.id);
      clearPendingEdit(sessionId, kind, message.id);
      setOverlayOpen(false);
      onEditDone();
      return false;
    }
    if (kind === "draft") await editDraft(sessionId, message.id, text, editAttachments);
    else await editQueued(sessionId, message.id, text, editAttachments);
    clearPendingEdit(sessionId, kind, message.id);
    setCommittedText(text);
    setCommittedAttachments(editAttachments);
    return true;
  };
  const saveEdit = async (): Promise<void> => {
    if (!(await persistEdit())) return;
    setOverlayOpen(false);
    onEditDone();
  };
  return {
    draft,
    editTextRef,
    seedText,
    seedAttachments,
    editAttachments,
    setEditAttachments,
    editAttachmentsPending,
    overlayOpen,
    setOverlayOpen,
    confirmDiscardEdit,
    setConfirmDiscardEdit,
    editorRef,
    overlayEditorRef,
    editFileInputRef,
    rowRef,
    touchInput,
    suppressPendingEditTap,
    updateEditDraft,
    beginEdit,
    discardEdit,
    persistEdit,
    saveEdit,
  };
}

export function PendingRow(props: PendingRowProps): React.JSX.Element {
  const { desktop, kind, sessionId, message, status, nextAgentContext, onlyQueuedMessage } = props;
  const edit = usePendingRowEditModel(props);
  const { seedText, seedAttachments } = edit;
  const seedTray = attachmentTrayForSurface(seedAttachments, seedText);
  const callNotice = pendingCallNotice(message);
  const [menuPos, setMenuPos] = useState<{ top: number; left: number } | null>(null);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [mobileToolbarSettingsOpen, setMobileToolbarSettingsOpen] = useState(false);
  const [hasEditSelection, setHasEditSelection] = useState(false);
  const vim = useVimSetting();
  const mobileToolbarIds = useComposerToolbar();
  const canLoadForNextAgent = useCanLoadForNextAgent(nextAgentContext, onlyQueuedMessage, () => isConfirmedQueuedMessage(sessionId, message));
  const doRemove = (): void => {
    importantHaptic();
    const removal =
      kind === "draft"
        ? trashSessionDraft(sessionId, message)
        : removeQueued(sessionId, message.id);
    void removal.catch((error: unknown) => {
      documentNotice(error instanceof Error ? error.message : "Could not move draft to Trash.");
    });
    setConfirmRemove(false);
  };
  useConfirmEnter(confirmRemove, doRemove);
  const dispatchable =
    status === "running" || status === "exited" || status === "crashed" || status === "interrupted";
  const pendingEditTap = useReliableTouchTap<HTMLDivElement>(() => edit.beginEdit());
  const editDirty =
    edit.draft !== edit.seedText ||
    edit.editAttachments.length !== edit.seedAttachments.length ||
    edit.editAttachments.some(
      (attachment, index) => attachment.id !== edit.seedAttachments[index]?.id,
    );

  const { finishMobileEdit, latestEditTransactionRef } = usePendingRowLifecycleEffects({
    props,
    touchInput: edit.touchInput,
    draft: edit.draft,
    editAttachments: edit.editAttachments,
    editAttachmentsPending: edit.editAttachmentsPending,
    editDirty,
    overlayOpen: edit.overlayOpen,
    rowRef: edit.rowRef,
    editorRef: edit.editorRef,
    overlayEditorRef: edit.overlayEditorRef,
    editTextRef: edit.editTextRef,
    setEditAttachments: edit.setEditAttachments,
    setOverlayOpen: edit.setOverlayOpen,
    persistEdit: edit.persistEdit,
    saveEdit: edit.saveEdit,
    discardEdit: edit.discardEdit,
  });

  const requestDiscardEdit = (): void => {
    if (!latestEditTransactionRef.current?.dirty) {
      edit.discardEdit();
      return;
    }
    globalThis.requestAnimationFrame(() => edit.setConfirmDiscardEdit(true));
  };
  useConfirmEnter(edit.confirmDiscardEdit, edit.discardEdit);

  const { editing } = props;
  const keyboardBoundEditing = editing && !message.schedule;
  if (keyboardBoundEditing) {
    return (
      <PendingRowEditView
        desktop={desktop}
        touchInput={edit.touchInput}
        keyboardOpen={props.keyboardOpen}
        kind={kind}
        sessionId={sessionId}
        message={message}
        commands={props.commands}
        draft={edit.draft}
        editAttachments={edit.editAttachments}
        editAttachmentsPending={edit.editAttachmentsPending}
        vim={vim}
        overlayOpen={edit.overlayOpen}
        mobileToolbarSettingsOpen={mobileToolbarSettingsOpen}
        hasEditSelection={hasEditSelection}
        mobileToolbarIds={mobileToolbarIds}
        confirmDiscardEdit={edit.confirmDiscardEdit}
        rowRef={edit.rowRef}
        editorRef={edit.editorRef}
        overlayEditorRef={edit.overlayEditorRef}
        editFileInputRef={edit.editFileInputRef}
        onResumeKeyboardSurface={props.onResumeKeyboardSurface}
        setEditAttachments={edit.setEditAttachments}
        setOverlayOpen={edit.setOverlayOpen}
        setMobileToolbarSettingsOpen={setMobileToolbarSettingsOpen}
        setHasEditSelection={setHasEditSelection}
        setConfirmDiscardEdit={edit.setConfirmDiscardEdit}
        updateEditDraft={edit.updateEditDraft}
        persistEdit={edit.persistEdit}
        saveEdit={edit.saveEdit}
        requestSaveEdit={(): void => void edit.saveEdit().catch(() => undefined)}
        requestDiscardEdit={requestDiscardEdit}
        discardEdit={edit.discardEdit}
        hideMobileEditKeyboard={finishMobileEdit}
      />
    );
  }

  const { primary, secondary } = buildPendingRowPrimaryAndSecondary({
    props,
    dispatchable,
    canLoadForNextAgent,
    beginEdit: edit.beginEdit,
    setConfirmRemove,
  });

  return (
    <PendingRowReadView
      desktop={desktop}
      touchInput={edit.touchInput}
      kind={kind}
      sessionId={sessionId}
      message={message}
      seedText={edit.seedText}
      seedAttachments={edit.seedAttachments}
      seedTray={seedTray}
      callNotice={callNotice}
      desktopEditing={props.desktopEditing}
      pendingEditTap={pendingEditTap}
      primary={primary}
      secondary={secondary}
      menuPos={menuPos}
      setMenuPos={setMenuPos}
      suppressPendingEditTap={edit.suppressPendingEditTap}
      confirmRemove={confirmRemove}
      setConfirmRemove={setConfirmRemove}
      doRemove={doRemove}
    />
  );
}
