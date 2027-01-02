import type React from "react";
import type { Attachment } from "../attachments";
import type { ComposerEditorHandle, ComposerEditorSelection } from "../ComposerEditor";
import { mapOffset, textChanges } from "../documents/textMerge";
import { writingHoldsFocus } from "./mobileComposerFocus";
import { normalizeClipboardText } from "./clipboardPastePolicy";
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
  NATIVE_INDENT_UNIT,
} from "./markdownEditingCommands";
import { insertNativeInlineImages } from "./mobileCompactEditorPolicy";
import {
  type NativeTextEdit,
  replaceNativeSelection,
  wrapNativeSelection,
} from "./nativeTextareaEditing";
import type { Trigger } from "./textareaPickerHelpers";

export interface TextareaHandleDeps {
  value: string;
  pickerOpen: boolean;
  inputRef: React.RefObject<HTMLTextAreaElement | null>;
  lastNativeValueRef: React.MutableRefObject<string | null>;
  lastSelectionRef: React.MutableRefObject<ComposerEditorSelection>;
  selectedSlashCommandRef: React.MutableRefObject<string | null>;
  nativeImeOwns: () => boolean;
  runOutsideNativeIme: (then: () => void) => void;
  rememberSelection: (ta: HTMLTextAreaElement) => ComposerEditorSelection;
  rememberedSelection: (ta: HTMLTextAreaElement) => ComposerEditorSelection;
  publishSelection: (ta: HTMLTextAreaElement) => void;
  currentTextSelection: () => { value: string; from: number; to: number };
  writeNativeEdit: (ta: HTMLTextAreaElement, edit: NativeTextEdit) => void;
  writeUndoableNativeEdit: (ta: HTMLTextAreaElement, edit: NativeTextEdit) => void;
  applyTextEdit: (edit: NativeTextEdit, options?: { afterComposition?: boolean }) => void;
  applyMarkdownCommand: (command: MarkdownEditCommand) => void;
  sync: (v: string, caret: number) => void;
  onChange: (next: string) => void;
  setTrigger: (next: Trigger | null) => void;
  onInlineImageInsertion?: ((caret: number, preserveFocus: boolean) => void) | undefined;
}

function buildTextareaImageMethods(
  deps: TextareaHandleDeps,
): Pick<ComposerEditorHandle, "insertImage" | "insertImages" | "refreshImages" | "deleteImage"> {
  const { inputRef, value, onInlineImageInsertion, writeUndoableNativeEdit, onChange } = deps;
  return {
    insertImage: (attachment: Attachment): void => {
      const ta = inputRef.current;
      const current = ta?.value ?? value;
      const at = ta?.selectionStart ?? current.length;
      const to = ta?.selectionEnd ?? at;
      const edit = insertNativeInlineImages(current, at, to, [attachment]);
      onInlineImageInsertion?.(edit.caret, attachment.pending === true);
      if (ta) {
        writeUndoableNativeEdit(ta, {
          value: edit.value,
          from: edit.caret,
          to: edit.caret,
        });
      }
      onChange(edit.value);
    },
    insertImages: (
      attachments: Attachment[],
      capturedSelection?: ComposerEditorSelection,
    ): void => {
      if (attachments.length === 0) return;
      const ta = inputRef.current;
      const current = ta?.value ?? value;
      const anchor = capturedSelection?.anchor ?? ta?.selectionStart ?? current.length;
      const head = capturedSelection?.head ?? ta?.selectionEnd ?? anchor;
      const at = Math.min(anchor, head);
      const to = Math.max(anchor, head);
      const edit = insertNativeInlineImages(current, at, to, attachments);
      onInlineImageInsertion?.(
        edit.caret,
        attachments.some((attachment) => attachment.pending === true),
      );
      if (ta) {
        // A file can be read after the person went on to another field.
        if (!writingHoldsFocus()) ta.focus();
        // The editing command, not a value write: a paste can land while
        // pinyin is still marked, and a value write kills the keyboard.
        writeUndoableNativeEdit(ta, {
          value: edit.value,
          from: edit.caret,
          to: edit.caret,
        });
      }
      onChange(edit.value);
    },
    refreshImages: (): void => undefined,
    deleteImage: (): void => undefined,
  };
}

function buildTextareaFormattingMethods(
  deps: TextareaHandleDeps,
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
  const {
    inputRef,
    lastNativeValueRef,
    currentTextSelection,
    applyTextEdit,
    applyMarkdownCommand,
    onChange,
    publishSelection,
  } = deps;
  return {
    wrap: (before: string, after: string): void => {
      const current = currentTextSelection();
      applyTextEdit(wrapNativeSelection(current.value, current.from, current.to, before, after));
    },
    toggleWrap: (marker: string): void => {
      const command = inlineFormatCommand(marker);
      if (command) applyMarkdownCommand(command);
    },
    indent: (): void =>
      applyMarkdownCommand((doc, selection) => indentLines(doc, selection, NATIVE_INDENT_UNIT)),
    outdent: (): void =>
      applyMarkdownCommand((doc, selection) => outdentLines(doc, selection, NATIVE_INDENT_UNIT, 4)),
    toggleLinePrefix: (prefix: string): void => {
      const command = linePrefixCommand(prefix);
      if (command) applyMarkdownCommand(command);
    },
    cycleHeading: (): void => applyMarkdownCommand(cycleHeading),
    setHeading: (level: number): void =>
      applyMarkdownCommand((doc, selection) => setHeading(doc, selection, level)),
    toggleCheckbox: (): void => applyMarkdownCommand(toggleChecklist),
    insertLink: (): void => applyMarkdownCommand(insertMarkdownLink),
    insertCodeBlock: (): void => applyMarkdownCommand(insertCodeBlock),
    undo: (): void => {
      const ta = inputRef.current;
      if (!ta) return;
      ta.focus();
      document.execCommand("undo");
      lastNativeValueRef.current = ta.value;
      onChange(ta.value);
      publishSelection(ta);
    },
    redo: (): void => {
      const ta = inputRef.current;
      if (!ta) return;
      ta.focus();
      document.execCommand("redo");
      lastNativeValueRef.current = ta.value;
      onChange(ta.value);
      publishSelection(ta);
    },
  };
}

export function buildTextareaEditorHandle(deps: TextareaHandleDeps): ComposerEditorHandle {
  const {
    value,
    pickerOpen,
    inputRef,
    lastNativeValueRef,
    lastSelectionRef,
    selectedSlashCommandRef,
    nativeImeOwns,
    runOutsideNativeIme,
    rememberSelection,
    rememberedSelection,
    publishSelection,
    currentTextSelection,
    writeNativeEdit,
    writeUndoableNativeEdit,
    applyTextEdit,
    sync,
    onChange,
    setTrigger,
  } = deps;

  return {
    focus: (): void => inputRef.current?.focus(),
    hasFocus: (): boolean => {
      const ta = inputRef.current;
      return ta !== null && ta.ownerDocument.activeElement === ta;
    },
    revealSelection: (): void => undefined,
    getValue: (): string => inputRef.current?.value ?? value,
    isComposing: (): boolean => nativeImeOwns(),
    applyRemoteText: (next: string): boolean => {
      const ta = inputRef.current;
      if (!ta) return false;
      if (nativeImeOwns()) return false;
      if (ta.value === next) return true;
      const changes = textChanges(ta.value, next);
      const focused = ta.ownerDocument.activeElement === ta;
      const selection = focused ? rememberSelection(ta) : rememberedSelection(ta);
      const anchor = mapOffset(selection.anchor, changes);
      const head = mapOffset(selection.head, changes);
      ta.value = next;
      lastNativeValueRef.current = next;
      if (focused) {
        ta.setSelectionRange(
          Math.min(anchor, head),
          Math.max(anchor, head),
          anchor > head ? "backward" : "forward",
        );
      }
      lastSelectionRef.current = { anchor, head };
      return true;
    },
    getSelection: (): ComposerEditorSelection => {
      const ta = inputRef.current;
      if (!ta) return lastSelectionRef.current;
      return ta.ownerDocument.activeElement === ta
        ? rememberSelection(ta)
        : rememberedSelection(ta);
    },
    focusSelection: (selection: ComposerEditorSelection): void => {
      const ta = inputRef.current;
      if (!ta) return;
      const clamp = (position: number): number => Math.max(0, Math.min(position, ta.value.length));
      const anchor = clamp(selection.anchor);
      const head = clamp(selection.head);
      ta.focus();
      ta.setSelectionRange(
        Math.min(anchor, head),
        Math.max(anchor, head),
        anchor > head ? "backward" : "forward",
      );
      lastSelectionRef.current = { anchor, head };
      publishSelection(ta);
    },
    escapeBelongsToApp: (): boolean => !pickerOpen,
    focusEnd: (): void => {
      const ta = inputRef.current;
      if (!ta) return;
      ta.focus();
      const end = ta.value.length;
      ta.setSelectionRange(end, end);
      rememberSelection(ta);
    },
    insertTrigger: (ch: string): void => {
      const ta = inputRef.current;
      const current = currentTextSelection();
      const at = current.from;
      const next = current.value.slice(0, at) + ch + current.value.slice(current.to);
      const pos = at + ch.length;
      ta?.focus();
      if (ta) writeNativeEdit(ta, { value: next, from: pos, to: pos });
      onChange(next);
      sync(next, pos);
      if (ta) publishSelection(ta);
    },
    insertText: (text: string, capturedSelection?: ComposerEditorSelection): void => {
      const insert = normalizeClipboardText(text);
      if (insert.length === 0) return;
      const ta = inputRef.current;
      const paste = (): void => {
        const current = ta?.value ?? value;
        const anchor = capturedSelection?.anchor ?? ta?.selectionStart ?? current.length;
        const head = capturedSelection?.head ?? ta?.selectionEnd ?? anchor;
        applyTextEdit(replaceNativeSelection(current, anchor, head, insert), {
          afterComposition: true,
        });
      };
      runOutsideNativeIme(paste);
    },
    clear: (): void => {
      selectedSlashCommandRef.current = null;
      const ta = inputRef.current;
      const doClear = (): void => {
        if (ta && ta.value !== "") {
          writeUndoableNativeEdit(ta, { value: "", from: 0, to: 0 });
        }
        onChange("");
        setTrigger(null);
        if (ta) publishSelection(ta);
      };
      runOutsideNativeIme(doClear);
    },
    consumeSelectedSlashCommand: (): string | null => {
      const command = selectedSlashCommandRef.current;
      selectedSlashCommandRef.current = null;
      return command;
    },
    ...buildTextareaImageMethods(deps),
    ...buildTextareaFormattingMethods(deps),
  };
}
