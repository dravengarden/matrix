import { closeCompletion, completionStatus, startCompletion } from "@codemirror/autocomplete";
import { redo, undo } from "@codemirror/commands";
import { indentUnit } from "@codemirror/language";
import { Transaction } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import type { ReactCodeMirrorRef } from "@uiw/react-codemirror";
import type React from "react";
import type { Attachment } from "../attachments";
import { composerEditableFocusTarget } from "../desktop/commands/desktopKeyOwnership";
import { vimEscapeBelongsToApp } from "../desktop/vim/vimEscapeOwnership";
import { textChanges } from "../documents/textMerge";
import {
  getInlineAttachment,
  insertInlineAttachments,
  insertImageToken,
  refreshInlineImages,
  removeImageTokenById,
} from "../inlineImages";
import { inlineImagePasteInsertion } from "../inlineImageSelection";
import { sanitizeUiTraceId } from "../uiTelemetry";
import { normalizeClipboardText } from "./clipboardPastePolicy";
import {
  type ComposerEditorHandle,
  type ComposerEditorSelection,
  completionListVisible,
  revealFocusedSelection,
  type VimApi,
} from "./composerEditorHelpers";
import {
  cycleHeading,
  indentLines,
  insertCodeBlock,
  insertMarkdownLink,
  outdentLines,
  setHeading,
  toggleChecklist,
} from "./markdownEditing";
import {
  inlineFormatCommand,
  linePrefixCommand,
  type MarkdownEditCommand,
} from "./markdownEditingCommands";
import { writingHoldsFocus } from "./mobileComposerFocus";
import { noteCursorTransition } from "./cursorMissingTelemetry";
import { reportRichTextPaste, reportRichTextRemoteSync } from "./richtextTelemetry";

export interface ComposerEditorHandleDeps {
  cmRef: React.RefObject<ReactCodeMirrorRef | null>;
  vimApiRef: React.MutableRefObject<VimApi | null>;
  selectedSlashCommandRef: React.MutableRefObject<string | null>;
  vim?: boolean | undefined;
  sessionId?: string | undefined;
  touchInput: boolean;
  afterTouchComposition: (view: EditorView, run: (deferred: boolean) => void) => void;
  runViewCommand: (command: MarkdownEditCommand, userEvent?: string) => void;
}

function focusComposerView(view: EditorView | undefined): void {
  if (!view) return;
  const sink = view.dom.querySelector<HTMLElement>("[data-vim-command-sink]");
  if (sink && !composerEditableFocusTarget(view.dom, sink)) {
    sink.focus({ preventScroll: true });
  } else if (
    !sink ||
    (!view.compositionStarted && !view.composing && view.root.activeElement !== view.contentDOM)
  ) {
    view.focus();
  }
}

function buildCmImageAndClearMethods(
  deps: ComposerEditorHandleDeps,
): Pick<
  ComposerEditorHandle,
  "insertImage" | "insertImages" | "getInlineAttachment" | "refreshImages" | "deleteImage" | "clear"
> {
  const { cmRef, selectedSlashCommandRef, afterTouchComposition, touchInput } = deps;
  return {
    insertImage: (a: Attachment): void => {
      const view = cmRef.current?.view;
      if (!view) return;
      insertImageToken(view, a);
    },
    insertImages: (
      attachments: Attachment[],
      capturedSelection?: ComposerEditorSelection,
    ): void => {
      const view = cmRef.current?.view;
      if (!view || attachments.length === 0) return;
      afterTouchComposition(view, (deferred) => {
        const selection = deferred
          ? view.state.selection.main
          : (capturedSelection ?? view.state.selection.main);
        const edit = inlineImagePasteInsertion(
          view.state.doc.toString(),
          selection.anchor,
          selection.head,
          attachments,
        );
        view.dispatch({
          changes: { from: edit.from, to: edit.to, insert: edit.insert },
          effects: insertInlineAttachments(attachments),
          selection: { anchor: edit.caret },
          scrollIntoView: true,
          userEvent: "input.paste",
        });
        if (!writingHoldsFocus()) focusComposerView(view);
      });
    },
    getInlineAttachment: (id): Attachment | undefined => {
      const view = cmRef.current?.view;
      return view ? getInlineAttachment(view.state, id) : undefined;
    },
    refreshImages: (): void => {
      cmRef.current?.view?.dispatch({ effects: refreshInlineImages.of(null) });
    },
    deleteImage: (id: string): void => {
      const view = cmRef.current?.view;
      if (!view) return;
      afterTouchComposition(view, () => removeImageTokenById(view, id));
    },
    clear: (): void => {
      selectedSlashCommandRef.current = null;
      const view = cmRef.current?.view;
      if (!view) return;
      afterTouchComposition(view, () => {
        view.dispatch({
          changes: { from: 0, to: view.state.doc.length, insert: "" },
        });
        noteCursorTransition(view, "send");
        // iOS keeps the sent text on screen without a repaint nudge. Desktop
        // must not have one: the layer it adds and drops within a frame holds
        // the placeholder and the empty Normal block, and WebKit can leave
        // both unpainted until the next edit (PITFALLS, 2026-12-20).
        if (!touchInput) return;
        const content = view.contentDOM;
        content.style.opacity = "0.999";
        requestAnimationFrame(() => {
          content.style.opacity = "";
        });
      });
    },
  };
}

function buildCmFormatMethods(
  deps: ComposerEditorHandleDeps,
): Pick<
  ComposerEditorHandle,
  | "wrap"
  | "toggleWrap"
  | "indent"
  | "outdent"
  | "toggleLinePrefix"
  | "cycleHeading"
  | "setHeading"
  | "toggleCheckbox"
  | "insertLink"
  | "insertCodeBlock"
  | "undo"
  | "redo"
> {
  const { cmRef, runViewCommand } = deps;
  return {
    wrap: (before: string, after: string): void => {
      const view = cmRef.current?.view;
      if (!view) return;
      const { from, to } = view.state.selection.main;
      const sel = view.state.sliceDoc(from, to);
      view.dispatch({
        changes: { from, to, insert: before + sel + after },
        selection:
          from === to
            ? { anchor: from + before.length }
            : {
                anchor: from + before.length,
                head: from + before.length + sel.length,
              },
      });
      focusComposerView(view);
    },
    toggleWrap: (marker: string): void => {
      const command = inlineFormatCommand(marker);
      if (command) runViewCommand(command);
    },
    indent: (): void => {
      const view = cmRef.current?.view;
      if (!view) return;
      runViewCommand(
        (doc, selection) => indentLines(doc, selection, view.state.facet(indentUnit)),
        "input.indent",
      );
    },
    outdent: (): void => {
      const view = cmRef.current?.view;
      if (!view) return;
      runViewCommand(
        (doc, selection) =>
          outdentLines(doc, selection, view.state.facet(indentUnit), view.state.tabSize),
        "delete.dedent",
      );
    },
    toggleLinePrefix: (prefix: string): void => {
      const command = linePrefixCommand(prefix);
      if (command) runViewCommand(command);
    },
    cycleHeading: (): void => runViewCommand(cycleHeading),
    setHeading: (level: number): void =>
      runViewCommand((doc, selection) => setHeading(doc, selection, level)),
    toggleCheckbox: (): void => runViewCommand(toggleChecklist),
    insertLink: (): void => runViewCommand(insertMarkdownLink),
    insertCodeBlock: (): void => runViewCommand(insertCodeBlock),
    undo: (): void => {
      const view = cmRef.current?.view;
      if (view) {
        undo(view);
        focusComposerView(view);
      }
    },
    redo: (): void => {
      const view = cmRef.current?.view;
      if (view) {
        redo(view);
        focusComposerView(view);
      }
    },
  };
}

function removeLeadingText(view: EditorView | undefined, length: number): boolean {
  if (!view || view.composing || view.compositionStarted || length > view.state.doc.length) return false;
  view.dispatch({
    changes: { from: 0, to: length, insert: "" },
    annotations: [Transaction.addToHistory.of(false), Transaction.remote.of(true)],
  });
  return true;
}

export function buildComposerEditorHandle(deps: ComposerEditorHandleDeps): ComposerEditorHandle {
  const {
    cmRef,
    vimApiRef,
    selectedSlashCommandRef,
    vim,
    sessionId,
    touchInput,
    afterTouchComposition,
  } = deps;
  return {
    focus: (): void => focusComposerView(cmRef.current?.view),
    hasFocus: (): boolean => cmRef.current?.view?.hasFocus ?? false,
    revealSelection: (): void => {
      const view = cmRef.current?.view;
      if (view) revealFocusedSelection(view);
    },
    getValue: (): string => cmRef.current?.view?.state.doc.toString() ?? "",
    isComposing: (): boolean =>
      Boolean(cmRef.current?.view?.composing || cmRef.current?.view?.compositionStarted),
    editorIdentity: () => cmRef.current?.view,
    removeLeadingText: (length) => removeLeadingText(cmRef.current?.view, length),
    applyRemoteText: (next: string): boolean => {
      const view = cmRef.current?.view;
      if (!view) return false;
      const len0 = view.state.doc.length;
      const head0 = view.state.selection.main.head;
      const traceId = sanitizeUiTraceId("ed", sessionId);
      const surface = touchInput ? "mobile" : "desktop";
      if (view.composing || view.compositionStarted) {
        reportRichTextRemoteSync({
          traceId,
          surface,
          outcome: "deferred_ime",
          docLenBefore: len0,
          docLenAfter: len0,
          headBefore: head0,
          headAfter: head0,
        });
        return false;
      }
      const changes = textChanges(view.state.doc.toString(), next);
      if (changes.length) {
        view.dispatch({
          changes,
          annotations: [Transaction.addToHistory.of(false), Transaction.remote.of(true)],
        });
        reportRichTextRemoteSync({
          traceId,
          surface,
          outcome: "applied",
          docLenBefore: len0,
          docLenAfter: view.state.doc.length,
          headBefore: head0,
          headAfter: view.state.selection.main.head,
        });
      }
      return true;
    },
    getSelection: (): ComposerEditorSelection => {
      const selection = cmRef.current?.view?.state.selection.main;
      return selection
        ? { anchor: selection.anchor, head: selection.head }
        : { anchor: 0, head: 0 };
    },
    focusSelection: (selection: ComposerEditorSelection): void => {
      const view = cmRef.current?.view;
      if (!view) return;
      const clamp = (position: number): number =>
        Math.max(0, Math.min(position, view.state.doc.length));
      view.dispatch({
        selection: { anchor: clamp(selection.anchor), head: clamp(selection.head) },
        scrollIntoView: true,
      });
      focusComposerView(view);
    },
    escapeBelongsToApp: (): boolean => {
      const view = cmRef.current?.view;
      if (view && completionListVisible(view)) return false;
      if (view && completionStatus(view.state) !== null) closeCompletion(view);
      const state = view ? vimApiRef.current?.getCM(view)?.state?.vim : undefined;
      return vimEscapeBelongsToApp(vim ?? false, state);
    },
    focusEnd: (): void => {
      const view = cmRef.current?.view;
      if (!view) return;
      const end = view.state.doc.length;
      view.dispatch({ selection: { anchor: end } });
      focusComposerView(view);
    },
    insertTrigger: (ch: string): void => {
      const view = cmRef.current?.view;
      if (!view) return;
      const pos = view.state.selection.main.head;
      view.dispatch({
        changes: { from: pos, insert: ch },
        selection: { anchor: pos + ch.length },
      });
      focusComposerView(view);
      startCompletion(view);
    },
    insertText: (text: string, capturedSelection?: ComposerEditorSelection): void => {
      const view = cmRef.current?.view;
      const insert = normalizeClipboardText(text);
      if (!view || insert.length === 0) return;
      afterTouchComposition(view, (deferred) => {
        const selection = deferred
          ? view.state.selection.main
          : (capturedSelection ?? view.state.selection.main);
        const clamp = (position: number): number =>
          Math.max(0, Math.min(position, view.state.doc.length));
        const from = Math.min(clamp(selection.anchor), clamp(selection.head));
        const to = Math.max(clamp(selection.anchor), clamp(selection.head));
        const caret = from + insert.length;
        const head0 = view.state.selection.main.head;
        view.dispatch({
          changes: { from, to, insert },
          selection: { anchor: caret },
          scrollIntoView: true,
          userEvent: "input.paste",
        });
        reportRichTextPaste({
          traceId: sanitizeUiTraceId("ed", sessionId),
          surface: touchInput ? "mobile" : "desktop",
          kind: deferred ? "native_deferred" : "text",
          insertedLen: insert.length,
          deferredByIme: deferred,
          headBefore: head0,
          headAfter: view.state.selection.main.head,
          docLenAfter: view.state.doc.length,
        });
        focusComposerView(view);
      });
    },
    consumeSelectedSlashCommand: (): string | null => {
      const command = selectedSlashCommandRef.current;
      selectedSlashCommandRef.current = null;
      return command;
    },
    ...buildCmImageAndClearMethods(deps),
    ...buildCmFormatMethods(deps),
  };
}
