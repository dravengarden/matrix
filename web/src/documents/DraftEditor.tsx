import { desktopImeOwnsKey } from "../desktop/commands/imeShortcut";
import { Box, Button, Chip, Stack, Typography } from "@mui/material";
import { observeDraftViewport } from "./draftViewport";
import { lazy, type MutableRefObject, Suspense, useEffect, useRef, useState } from "react";
import {
  type ComposerEditorHandle,
  type ComposerEditorSelection,
  PlatformComposerEditor,
} from "../composer/PlatformComposerEditor";
import { COMPOSER_COMMANDS_BY_ID } from "../composerCommands";
import { useComposerToolbar } from "../composerToolbarConfig";
import { type Attachment, imageTokensInText, reconcileDeletedInlineImages } from "../attachments";
import { useVimSetting } from "../vimSetting";
import { useSurfaceProfile } from "../surface/SurfaceProfile";
import { imeOwnsEditable } from "../imeKey";
import { claimActiveVimOwner, getVimMode, setBufferVimMode } from "../vimModeStore";
import { vimSinkAwaitsInput } from "../desktop/vim/vimSinkInput";
import { enterInputNormal, inputVimField, useInputVimMode } from "../desktop/vim/inputVim";
import { useBootReady } from "../useBootReady";
import { draftRepository, useDraftDocument } from "./store";
import { documentNotice } from "./DocumentNotifications";
import {
  type DraftContent,
  draftContent,
  type DraftDocument,
  mergeDraftContent,
  sameDraftContent,
} from "./model";
import { DraftMergeError } from "./repository";
import { DraftEditorHeader, DraftTitleField } from "./DraftEditorHeader";
import { DraftFocusToolbar, DraftStandardToolbar } from "./DraftEditorToolbars";
import { attachDraftFiles } from "./draftAttachments";
import { DraftHistorySheet, exportDraft, useDraftHistory } from "./DraftHistorySheet";

const DesktopDraftToolbar = lazy(() => import("../desktop/DesktopDraftToolbar"));

// Group adjacent commands only: the user's configured order stays intact.
const positions = new Map<string, ComposerEditorSelection>();
export type DraftFlush = () => Promise<void>;

/** Mobile focus-on-writing chrome (Obsidian): the page owns its Sessions and
 *  actions controls at the top, and formatting rests at the bottom and rides
 *  above the keyboard. Create and Settings live in the Sessions drawer. */
export interface DraftMobileChrome {
  onOpenSessions: () => void;
  onMenu: () => void;
}

export function DraftEditor({
  id,
  beforeLeave,
  mobileChrome,
}: {
  id: string;
  beforeLeave: MutableRefObject<DraftFlush>;
  mobileChrome?: DraftMobileChrome | undefined;
}): React.JSX.Element {
  const snapshot = useDraftDocument(id);
  const [epoch, setEpoch] = useState(0);
  useBootReady(snapshot.phase !== "loading");
  if (!snapshot.document) {
    return (
      <Box sx={{ p: 3 }}>
        <Typography>
          {snapshot.phase === "loading"
            ? "Opening draft…"
            : (snapshot.error ?? "Draft unavailable")}
        </Typography>
        {snapshot.phase !== "loading" && (
          <Button onClick={() => void draftRepository().document(id).refresh()}>Retry</Button>
        )}
      </Box>
    );
  }
  return (
    <DraftEditingSession
      key={`${id}:${epoch}`}
      initial={snapshot.document}
      current={snapshot.document}
      phase={snapshot.phase}
      syncError={snapshot.error}
      beforeLeave={beforeLeave}
      mobileChrome={mobileChrome}
      onReload={() => setEpoch((n) => n + 1)}
    />
  );
}

function DraftEditingSession({
  initial,
  current,
  phase,
  syncError,
  beforeLeave,
  mobileChrome,
  onReload,
}: {
  initial: DraftDocument;
  current: DraftDocument;
  phase: string;
  syncError: string | null;
  beforeLeave: MutableRefObject<DraftFlush>;
  mobileChrome?: DraftMobileChrome | undefined;
  onReload: () => void;
}): React.JSX.Element {
  const editor = useRef<ComposerEditorHandle | null>(null);
  const canvas = useRef<HTMLDivElement | null>(null);
  const documentScroll = useRef<HTMLDivElement | null>(null);
  const titleInput = useRef<HTMLInputElement | null>(null);
  const mountSeed = useRef(initial.body);
  const owner = draftRepository().document(initial.id);
  const [text, setText] = useState(initial.body);
  const textRef = useRef(initial.body);
  const [attachments, setAttachments] = useState<readonly Attachment[]>(initial.attachments);
  const attachmentsRef = useRef(attachments);
  const [title, setTitle] = useState(initial.title);
  const titleRef = useRef(initial.title);
  const savedTitle = useRef(initial.title);
  // The document content this editor's text was last in sync with. Writes
  // name it as their merge ancestor, and newer content (another device, or a
  // server-side merge) is merged into the live text against it.
  const shadow = useRef<DraftContent>(draftContent(initial));
  const writing = useRef(false);
  const reconcileTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const titleRevision = useRef(initial.metadata_revision);
  const [dirty, setDirty] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => claimActiveVimOwner(`document:${initial.id}`), [initial.id]);
  const [readableWidth, setReadableWidth] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const dirtyRef = useRef(false);
  const saving = useRef<Promise<void>>(Promise.resolve());
  const encoding = useRef(new Set<Promise<void>>());
  const filePicker = useRef<HTMLInputElement>(null);
  const mounted = useRef(true);
  const composing = useRef(false);
  const compositionEndedAt = useRef(0);
  const desktop = useSurfaceProfile().kind === "desktop";
  const focusLayout = !desktop && mobileChrome !== undefined;
  useEffect(() => {
    const viewport = focusLayout ? documentScroll.current : canvas.current;
    if (!viewport) return;
    return observeDraftViewport(viewport, () => {
      if (
        !imeOwnsEditable(composing.current, compositionEndedAt.current, Date.now()) &&
        editor.current?.hasFocus()
      ) {
        editor.current.revealSelection();
      }
    });
  }, [focusLayout]);
  const vim = useVimSetting();
  const toolbar = useComposerToolbar();
  // The title is the document's first line (Obsidian inline title): `␣R`
  // or a Vim Normal `k` on the body's first line puts the cursor on its end
  // in Normal; `↑` in Insert enters it typing. `Enter`/`↓`/`Tab` (and `j`
  // in Normal) return to the body start, `Esc` to where the body caret was
  // (FOCUS.md "Draft document"). With Vim on the title is a Vim field.
  const titleMode = useInputVimMode(titleInput);
  const focusTitle = (mode: "normal" | "insert"): void => {
    const input = titleInput.current;
    if (!input) return;
    input.focus({ preventScroll: true });
    const end = input.value.length;
    if (mode === "normal" && inputVimField(input)) enterInputNormal(input, end);
    else input.setSelectionRange(end, end);
  };
  const bodyCaretOnFirstLine = (): boolean => {
    const handle = editor.current;
    if (!handle) return false;
    const { head } = handle.getSelection();
    return !handle.getValue().slice(0, head).includes("\n");
  };
  const localContent = (): DraftContent => {
    const body = textRef.current;
    const referenced = new Set(imageTokensInText(body).map((t) => t.id));
    return {
      body,
      attachments: attachmentsRef.current.filter(
        (a) => !a.pending && (!a.isImage || referenced.has(a.id)),
      ),
    };
  };
  const retryReconcile = (): void => {
    clearTimeout(reconcileTimer.current);
    if (mounted.current) {
      reconcileTimer.current = setTimeout(() => reconcileRef.current(), 250);
    }
  };
  /** Fold newer document content into the open editor (Obsidian Sync style):
   * adopt it when nothing is typed since the shadow, otherwise merge both
   * three-way and let autosave write the result. */
  const reconcile = (): void => {
    if (writing.current) return;
    const document = owner.get().document;
    if (!document || document.kind !== "document") return;
    const remote = draftContent(document);
    if (sameDraftContent(remote, shadow.current)) return;
    if (encoding.current.size) {
      retryReconcile();
      return;
    }
    const kept = localContent();
    const merged = sameDraftContent(kept, shadow.current)
      ? remote
      : mergeDraftContent(
          shadow.current,
          { body: textRef.current, attachments: attachmentsRef.current },
          remote,
        );
    const next = merged ?? remote;
    if (next.body !== textRef.current) {
      const previous = textRef.current;
      textRef.current = next.body;
      if (!editor.current?.applyRemoteText(next.body)) {
        // An IME composition owns the editor; never write under it.
        textRef.current = previous;
        retryReconcile();
        return;
      }
      setText(next.body);
    }
    if (!merged) {
      // Too divergent to merge: keep this text as its own draft and show the
      // newer document here. Nothing is lost and nothing blocks typing.
      void draftRepository()
        .create(
          `${titleRef.current.trim() || "Untitled"} (conflicted copy)`,
          document.parent_id,
          "document",
          kept.body,
          kept.attachments,
        )
        .then(() => documentNotice("Edited on two devices. Your version was kept as a copy."))
        .catch((e: Error) => documentNotice(e.message));
    }
    if (JSON.stringify(next.attachments) !== JSON.stringify(attachmentsRef.current)) {
      attachmentsRef.current = next.attachments;
      setAttachments(next.attachments);
      editor.current?.refreshImages();
    }
    shadow.current = remote;
    if (!sameDraftContent(localContent(), remote)) schedule();
  };
  const reconcileRef = useRef(reconcile);
  reconcileRef.current = reconcile;
  const flush = async (): Promise<void> => {
    clearTimeout(timer.current);
    if (!dirtyRef.current && encoding.current.size === 0) return saving.current;
    await Promise.all(encoding.current);
    const nextTitle = titleRef.current.trim() || "Untitled";
    let body = "";
    const task = saving.current
      .catch(() => undefined)
      .then(async () => {
        const saved = owner.get().document;
        if (!saved) throw new Error("Draft is unavailable");
        reconcile();
        const written = localContent();
        body = written.body;
        if (!sameDraftContent(written, shadow.current)) {
          writing.current = true;
          try {
            await owner.change({ type: "write", ...written }, undefined, shadow.current);
            shadow.current = written;
          } catch (cause) {
            if (!(cause instanceof DraftMergeError)) throw cause;
            // A closing editor cannot fold the newer document in first. Keep
            // this text as its own draft instead of dropping it.
            await draftRepository().create(
              `${nextTitle} (conflicted copy)`,
              saved.parent_id,
              "document",
              written.body,
              written.attachments,
            );
            documentNotice("Edited on two devices. Your version was kept as a copy.");
            shadow.current = written;
          } finally {
            writing.current = false;
          }
          reconcile();
        }
        if (savedTitle.current !== nextTitle) {
          await owner.change({ type: "rename", title: nextTitle }, titleRevision.current);
          titleRevision.current++;
          savedTitle.current = nextTitle;
        }
        if (body === textRef.current && nextTitle === (titleRef.current.trim() || "Untitled")) {
          dirtyRef.current = false;
          if (mounted.current) {
            setDirty(false);
            setError(null);
          }
        }
      });
    saving.current = task;
    await task;
  };
  const flushRef = useRef(flush);
  flushRef.current = flush;
  beforeLeave.current = flush;
  const schedule = (): void => {
    dirtyRef.current = true;
    setDirty(true);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => {
      void flushRef.current().catch((e: Error) => {
        if (mounted.current) setError(e.message);
      });
    }, 400);
  };
  useEffect(() => {
    mounted.current = true;
    const unload = (event: BeforeUnloadEvent): void => {
      if (dirtyRef.current || encoding.current.size) {
        event.preventDefault();
        event.returnValue = "";
      }
    };
    const pagehide = (): void => {
      void flushRef.current().catch(() => undefined);
    };
    globalThis.addEventListener("beforeunload", unload);
    globalThis.addEventListener("pagehide", pagehide);
    return () => {
      mounted.current = false;
      clearTimeout(timer.current);
      clearTimeout(reconcileTimer.current);
      if (editor.current) {
        positions.set(initial.id, editor.current.getSelection());
      }
      void flushRef.current().catch((e: Error) => documentNotice(e.message));
      globalThis.removeEventListener("beforeunload", unload);
      globalThis.removeEventListener("pagehide", pagehide);
    };
  }, [initial.id]);
  useEffect(() => {
    if (phase !== "saved") return;
    if (
      titleRef.current === savedTitle.current &&
      current.metadata_revision > titleRevision.current
    ) {
      titleRevision.current = current.metadata_revision;
      savedTitle.current = current.title;
      titleRef.current = current.title;
      setTitle(current.title);
    }
  }, [current.metadata_revision, current.title, phase]);
  useEffect(() => {
    reconcileRef.current();
  }, [current]);
  const attach = (files: File[], selection?: ComposerEditorSelection): void => {
    attachDraftFiles({
      files,
      selection,
      deleted: current.deleted,
      attachmentsRef,
      setAttachments,
      editor,
      mounted,
      setError,
      encoding,
      schedule,
    });
  };
  const { history, historyLoading, historyPreview, openHistory, closeHistory, previewVersion } =
    useDraftHistory({
      documentId: initial.id,
      flush,
      onError: setError,
    });
  const recoverCopy = async (): Promise<void> => {
    const copy = await draftRepository().create(
      `${titleRef.current} (recovered)`,
      // Beside the original, in its folder.
      current.parent_id,
      "document",
      textRef.current,
      attachmentsRef.current.filter((a) => !a.pending),
    );
    await owner.useRemote();
    dirtyRef.current = false;
    documentNotice("Your local version was preserved as a separate draft.");
    globalThis.location.hash = `drafts/${copy}`;
  };
  const saveStatus = dirty
    ? "Saving…"
    : phase === "saved"
      ? "Synced"
      : phase === "conflict"
        ? "Conflict · local copy kept"
        : phase === "error"
          ? "Needs attention"
          : "Saved on this device";
  const titleField = (
    <DraftTitleField
      title={title}
      focusLayout={focusLayout}
      desktop={desktop}
      deleted={current.deleted}
      titleInput={titleInput}
      composing={composing}
      compositionEndedAt={compositionEndedAt}
      editor={editor}
      onChange={(nextTitle) => {
        setTitle(nextTitle);
        titleRef.current = nextTitle;
        schedule();
      }}
      onBlur={() => void flush().catch((e: Error) => setError(e.message))}
    />
  );
  const standardToolbar = (
    <DraftStandardToolbar
      desktop={desktop}
      toolbar={toolbar}
      deleted={current.deleted}
      readableWidth={readableWidth}
      dirty={dirty}
      phase={phase}
      editor={editor}
      filePicker={filePicker}
      onToggleReadableWidth={() => setReadableWidth((v) => !v)}
    />
  );
  return (
    <Stack
      sx={{
        flex: 1,
        minHeight: 0,
        minWidth: 0,
        ...(desktop
          ? { containerType: "inline-size", containerName: "draft-editor", overflow: "hidden" }
          : {}),
        ...(focusLayout && { position: "relative" }),
      }}
      data-draft-editor={initial.id}
      data-desktop-region={desktop ? "prompt.composer" : undefined}
      onCompositionStartCapture={() => {
        composing.current = true;
        compositionEndedAt.current = 0;
      }}
      onCompositionEndCapture={() => {
        composing.current = false;
        compositionEndedAt.current = Date.now();
      }}
    >
      <DraftEditorHeader
        focusLayout={focusLayout}
        desktop={desktop}
        mobileChrome={mobileChrome}
        titleField={titleField}
        titleMode={titleMode}
        historyLoading={historyLoading}
        deleted={current.deleted}
        error={error}
        syncError={syncError}
        phase={phase}
        onOpenHistory={() => void openHistory()}
        onExport={() => exportDraft(title, textRef.current, attachmentsRef.current, !desktop)}
        onMenu={() => {
          void flush().catch((e: Error) => setError(e.message));
          mobileChrome?.onMenu();
        }}
        onRestore={() =>
          void owner.change({ type: "restore" }).catch((e: Error) => setError(e.message))
        }
        onRecoverCopy={() => void recoverCopy().catch((e: Error) => setError(e.message))}
        onRetry={() =>
          void owner
            .retry()
            .then(flush)
            .catch((e: Error) => setError(e.message))
        }
      />
      <Box
        ref={documentScroll}
        data-draft-document-scroll={focusLayout ? "true" : undefined}
        sx={
          focusLayout
            ? {
                flex: 1,
                minHeight: 0,
                minWidth: 0,
                // Keep WebKit's native text paint beneath the sibling chrome.
                // A stacking context suffices; never promote the caret with a
                // transform or -webkit-overflow-scrolling workaround.
                position: "relative",
                zIndex: 0,
                overflowY: "auto",
                overflowX: "hidden",
                overscrollBehaviorY: "contain",
                touchAction: "pan-y pinch-zoom",
                // Native focus reveal clears the floating controls. The space
                // between them stays part of the visible, touchable document.
                scrollPaddingTop: "68px",
                scrollPaddingBottom: "12px",
              }
            : { display: "contents" }
        }
      >
        <Stack
          sx={
            focusLayout
              ? {
                  minHeight: "100%",
                  minWidth: 0,
                  pt: current.deleted || error || syncError ? 0 : "56px",
                }
              : { display: "contents" }
          }
        >
          {focusLayout && (
            <Box data-draft-inline-title sx={{ px: "18px", pt: 2, flexShrink: 0 }}>
              {titleField}
              <Typography variant="caption" color="text.disabled" role="status">
                {saveStatus}
              </Typography>
            </Box>
          )}
          <Box
            sx={{
              display: "flex",
              flex: focusLayout ? "1 0 auto" : 1,
              minHeight: focusLayout ? "auto" : 0,
              minWidth: 0,
              px: desktop ? 1.5 : 0.5,
              // An empty page hints quietly (Obsidian): both engines use the
              // disabled tone, including the touch textarea before CM6 mounts.
              "& textarea::placeholder, & .cm-placeholder": {
                color: "text.disabled",
                opacity: 1,
              },
            }}
            data-draft-body
            data-mobile-drawer-idle-swipe={focusLayout ? "true" : undefined}
            onKeyDownCapture={(e) => {
              // ↑ in Insert, or a plain Vim Normal `k`, on the first line moves
              // into the title. A pending Vim command (`dk`, `ck`) keeps its key.
              if (!desktop || desktopImeOwnsKey(e.nativeEvent)) return;
              if (e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
              const sink =
                e.target instanceof Element && e.target.matches("[data-vim-command-sink]");
              const up =
                e.key === "ArrowUp" ||
                (sink &&
                  e.code === "KeyK" &&
                  getVimMode() === "normal" &&
                  !vimSinkAwaitsInput(e.target));
              if (!up || !bodyCaretOnFirstLine()) return;
              e.preventDefault();
              e.stopPropagation();
              focusTitle(e.key === "ArrowUp" ? "insert" : "normal");
            }}
          >
            <Box
              ref={canvas}
              sx={{
                display: "flex",
                flexDirection: focusLayout ? "column" : undefined,
                flex: focusLayout ? "1 0 auto" : 1,
                minHeight: focusLayout ? "auto" : 0,
                minWidth: 0,
                width: "100%",
                "& [data-mobile-native-editor]": {
                  flex: focusLayout ? "1 0 auto" : 1,
                  display: "flex",
                  flexDirection: "column",
                  height: focusLayout ? "auto" : "100%",
                  maxHeight: "none",
                },
                "& textarea[data-mobile-native-textarea]": {
                  flex: focusLayout ? "1 0 auto" : 1,
                  ...(focusLayout ? { overflowY: "hidden" } : { height: "100% !important" }),
                  maxHeight: "none !important",
                },
                ...(focusLayout && {
                  // A Draft is a document, rather than a bounded chat input. One
                  // ancestor scrolls its inline title and body. CM6 can virtualize
                  // against that ancestor; native prose uses its existing fitter.
                  "& > [data-mobile-pager-ignore], & .cm-theme-none, & .cm-editor": {
                    flex: "1 0 auto",
                    display: "flex",
                    flexDirection: "column",
                    maxHeight: "none !important",
                    height: "auto !important",
                  },
                  "& .cm-scroller": {
                    flex: "1 0 auto",
                    maxHeight: "none !important",
                    overflow: "visible !important",
                  },
                }),
                maxWidth: readableWidth ? "85ch" : "none",
                mx: "auto",
              }}
            >
              <PlatformComposerEditor
                ref={editor}
                documentId={initial.id}
                value={mountSeed.current}
                inlineAttachments={attachments}
                nativeValue={text}
                onChange={(value) => {
                  // A merged remote update already set textRef; it is not typing.
                  const previous = textRef.current;
                  const typed = value !== previous;
                  textRef.current = value;
                  if (
                    typed &&
                    (previous.includes("matrix-att:") ||
                      previous.includes("cowboy-att:") ||
                      value.includes("matrix-att:") ||
                      value.includes("cowboy-att:"))
                  ) {
                    const current = attachmentsRef.current;
                    const next = reconcileDeletedInlineImages(previous, value, current, editor.current?.getInlineAttachment);
                    if (next !== current) {
                      attachmentsRef.current = next;
                      setAttachments(next);
                    }
                  }
                  setText(value);
                  if (typed) schedule();
                }}
                {...(positions.has(initial.id)
                  ? { initialSelection: positions.get(initial.id)!.head }
                  : {})}
                onPasteFiles={attach}
                // Trash refuses writes; avoid refused-save copies.
                disabled={current.deleted}
                placeholder="Start writing…"
                borderless
                fill={!focusLayout}
                flushRightScrollbar={desktop}
                vim={vim}
                onVimMode={(m) => setBufferVimMode(`document:${initial.id}`, m)}
              />
            </Box>
          </Box>
          {attachments.some((a) => !a.isImage) && (
            <Stack direction="row" sx={{ px: 1, gap: 0.5, flexWrap: "wrap" }}>
              {attachments
                .filter((a) => !a.isImage)
                .map((a) => (
                  <Chip
                    key={a.id}
                    label={a.name}
                    onDelete={
                      current.deleted
                        ? undefined
                        : () => {
                            attachmentsRef.current = attachmentsRef.current.filter(
                              (item) => item.id !== a.id,
                            );
                            setAttachments(attachmentsRef.current);
                            schedule();
                          }
                    }
                  />
                ))}
            </Stack>
          )}
        </Stack>
      </Box>
      {desktop ? (
        <Suspense fallback={standardToolbar}>
          <DesktopDraftToolbar
            fallback={standardToolbar}
            toolbar={toolbar}
            status={saveStatus}
            writable={!current.deleted && phase !== "conflict"}
            historyLoading={historyLoading}
            readableWidth={readableWidth}
            onReadableWidth={() => setReadableWidth((v) => !v)}
            onFormat={(id) => {
              if (!composing.current && editor.current) {
                COMPOSER_COMMANDS_BY_ID[id]?.run({
                  editor: editor.current,
                  attach: () => filePicker.current?.click(),
                });
              }
            }}
            onSave={() => void flush().catch((e: Error) => setError(e.message))}
            onAttach={() => filePicker.current?.click()}
            onHistory={() => void openHistory()}
            onExport={() => exportDraft(title, textRef.current, attachmentsRef.current, !desktop)}
            onTitle={() => focusTitle("normal")}
          />
        </Suspense>
      ) : focusLayout ? (
        <DraftFocusToolbar
          toolbar={toolbar}
          deleted={current.deleted}
          editor={editor}
          filePicker={filePicker}
        />
      ) : (
        standardToolbar
      )}
      <input
        ref={filePicker}
        type="file"
        multiple
        hidden
        onChange={(e) => {
          attach([...(e.target.files ?? [])]);
          e.target.value = "";
        }}
      />
      {history && (
        <DraftHistorySheet
          history={history}
          historyPreview={historyPreview}
          onClose={closeHistory}
          onPreviewVersion={previewVersion}
          onRestoreVersion={(version) => {
            void owner
              .change({
                type: "write",
                body: version.body,
                attachments: version.attachments,
              })
              .then(() => {
                dirtyRef.current = false;
                closeHistory();
                onReload();
              })
              .catch((e: Error) => setError(e.message));
          }}
        />
      )}
    </Stack>
  );
}
