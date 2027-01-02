import { sameShortLine, shortLineCapacity } from "./composer/nativeTextareaFit";
import { TextareaCompletionPopup, useTextareaCompletionPicker } from "./composer/TextareaCompletionPopup";
import { buildTextareaEditorHandle } from "./composer/textareaEditorHandle";
import { computeTrigger, type PickerOption } from "./composer/textareaPickerHelpers";
import {
  forwardRef,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { Box } from "@mui/material";
import type {
  ComposerEditorHandle,
  ComposerEditorSelection,
} from "./ComposerEditor";
import { clipboardFiles } from "./attachments";
import { readWebClipboard } from "./composer/webClipboard";
import { hasNativeClipboardBridge } from "./composer/clipboardPort";
import {
  pastedTextBeatsFiles,
} from "./composer/clipboardPastePolicy";
import { attachComposerInputDebug } from "./composer/composerInputDebug";
import { reportMobileNativePasteEvent } from "./composer/mobileNativePasteTelemetry";
import { textareaImeTelemetry } from "./composer/textareaImeTelemetry";
import { hasDraftMod, hasSendMod } from "./platform";
import {
  IME_COMPOSITION_END_HOLD_MS,
  imeOwnsEditable,
  isImeKeyEvent,
} from "./imeKey";
import { withoutNativeComposition } from "./composer/nativeComposition";
import { isAppleTouchDevice } from "./keyboardGeometry";
import type { AvailableCommand } from "./protocol";
import { useSurfaceProfile } from "./surface/SurfaceProfile";
import {
  mapNativeSelectionThroughValueChange,
  nativeTextareaFittedHeight,
  nativeTextareaNeedsScroll,
  type NativeTextEdit,
} from "./composer/nativeTextareaEditing";
import { applyMarkdownEdit } from "./composer/markdownEditing";
import type { MarkdownEditCommand } from "./composer/markdownEditingCommands";
function useNativeTextareaFit(
  inputRef: React.RefObject<HTMLTextAreaElement | null>,
  value: string,
  expanded: boolean,
  nativeImeOwns: () => boolean,
) {
  const [nativeScrollable, setNativeScrollable] = useState(false);
  const fitNativeTextareaExactly = (ta: HTMLTextAreaElement): void => {
    // Read the natural content height only after releasing the previous inline
    // height. Reading scrollHeight first can return the stale tall box after a
    // long prompt was cleared while focused.
    ta.style.height = "auto";
    const needed = nativeTextareaFittedHeight(ta.scrollHeight);
    ta.style.height = `${String(needed)}px`;
  };

  const syncNativeScrollable = (ta: HTMLTextAreaElement): void => {
    const next = nativeTextareaNeedsScroll(ta.scrollHeight, ta.clientHeight);
    setNativeScrollable((current) => current === next ? current : next);
  };

  const fit = useRef({ value: "", capacity: 0, expanded });
  const measureNativeOverflow = (resize = false): void => {
    const ta = inputRef.current;
    if (!ta || nativeImeOwns()) {
      fit.current.capacity = 0;
      return;
    }
    if (!resize && fit.current.expanded === expanded && ta.ownerDocument.activeElement === ta &&
      sameShortLine(fit.current.value, ta.value, fit.current.capacity)) {
      fit.current.value = ta.value;
      return;
    }
    if (!expanded) {
      const needed = nativeTextareaFittedHeight(ta.scrollHeight);
      // Collapsing to height:auto while focused races UIKit's caret overlay
      // after Return and leaves it painted on the previous line (pitfall #63).
      if (ta.ownerDocument.activeElement === ta) {
        const current = Number.parseFloat(ta.style.height) || ta.clientHeight;
        if (needed > current + 1) ta.style.height = `${String(needed)}px`;
      } else {
        fitNativeTextareaExactly(ta);
      }
    } else {
      ta.style.removeProperty("height");
    }
    syncNativeScrollable(ta);
    fit.current = { value: ta.value, capacity: shortLineCapacity(ta), expanded };
  };

  useLayoutEffect(() => {
    measureNativeOverflow();
  }, [value, expanded]);

  useEffect(() => {
    const ta = inputRef.current;
    if (!ta || typeof ResizeObserver === "undefined") return undefined;
    let measurementFrame = 0;
    const observer = new ResizeObserver(() => {
      // Never mutate the observed textarea during ResizeObserver delivery.
      // WebKit reports an undelivered-notification loop when height fitting
      // changes the same border box synchronously. The next frame preserves the
      // existing caret/IME guards and coalesces a keyboard resize burst.
      if (measurementFrame !== 0) return;
      measurementFrame = globalThis.requestAnimationFrame(() => {
        measurementFrame = 0;
        measureNativeOverflow(true);
      });
    });
    observer.observe(ta);
    return () => {
      observer.disconnect();
      if (measurementFrame !== 0) {
        globalThis.cancelAnimationFrame(measurementFrame);
      }
    };
  }, [expanded]);

  return { fitNativeTextareaExactly, syncNativeScrollable, nativeScrollable };
}

// Compatibility hook for composer call sites. Platform classification is owned
// centrally by SurfaceProvider so every part of the app agrees on the active
// interaction model (especially iPad + trackpad and hybrid devices).
export function useTouchComposer(): boolean {
  return useSurfaceProfile().kind !== "desktop";
}

// Native-<textarea> composer for TOUCH devices, exposing the same
// ComposerEditorHandle as the CodeMirror one so callers swap them transparently.
//
// Why a native textarea: CodeMirror's contenteditable desyncs IME composition on
// iOS Safari (pinyin strands at the line start) — a documented CM6/WebKit limit
// with no upstream fix. A native textarea hands IME to the OS, so CJK input is
// always correct.
//
// The `@`/`/` picker (this file): a filtered list anchored ABOVE the input (Slack
// / iMessage idiom — in context, above the keyboard, not a modal). CRITICAL: the
// option rows are NON-FOCUSABLE plain elements with `preventDefault` on
// mousedown, so tapping one NEVER blurs the textarea — the keyboard stays up
// through the whole pick and there's no deferred refocus (a focusable button +
// rAF refocus previously caused an iOS phantom-keyboard viewport gap; see
// [[ios-file-picker-keyboard-limit]] family). `@` fuzzy-searches files via the
// daemon; `/` lists agent commands. Matches the desktop completion data + token
// format.
function removeTextareaPrefix(
  ta: HTMLTextAreaElement | null,
  composing: () => boolean,
  write: (ta: HTMLTextAreaElement, edit: NativeTextEdit) => void,
  onChange: (next: string) => void,
  length: number,
): boolean {
  if (!ta || composing() || length > ta.value.length) return false;
  const next = ta.value.slice(length);
  write(ta, {
    value: next,
    from: Math.max(0, ta.selectionStart - length),
    to: Math.max(0, ta.selectionEnd - length),
  });
  onChange(next);
  return true;
}

export const ComposerTextarea = forwardRef<
  ComposerEditorHandle,
  {
    value: string;
    onChange: (value: string) => void;
    onSubmit?: (() => void) | undefined;
    // ⌃⏎ (mac) / Alt+⏎ — park as a draft. Optional: the queued-message edit box
    // reuses this textarea and has no draft action, so it omits this.
    onSaveDraft?: () => void;
    sessionId?: string | undefined;
    commands?: (() => AvailableCommand[]) | undefined;
    placeholder?: string;
    disabled?: boolean;
    autoFocus?: boolean;
    /** One-shot CM6 -> native selection restored during the replacement commit. */
    initialSelection?: ComposerEditorSelection;
    onEscape?: () => boolean;
    onPasteFiles?: (files: File[]) => void;
    /** Synchronous native -> CM6 handoff point for an inline-image insert. */
    onInlineImageInsertion?: (caret: number, preserveFocus: boolean) => void;
    onSelectionChange?: (hasSelection: boolean) => void;
    /// Right padding (px) reserved on the text so it never runs under the action
    /// buttons the composer overlays at the input's bottom-right. 0 when none.
    endInset?: number;
    /// Drop the TextField's outlined border so the surrounding composer Paper card
    /// owns the box (no double border). Mirrors ComposerEditor.borderless.
    borderless?: boolean;
    /// Tall editing area (the mobile fullscreen compose / edit sheet): grows from
    /// many rows and caps high so it fills the sheet instead of the compact
    /// auto-grow. Mirrors ComposerEditor.expanded.
    expanded?: boolean;
  }
>(function ComposerTextarea(
  {
    value,
    onChange,
    onSubmit,
    onSaveDraft,
    sessionId,
    commands = () => [],
    placeholder,
    disabled,
    autoFocus = false,
    initialSelection,
    onEscape,
    onPasteFiles,
    onInlineImageInsertion,
    onSelectionChange,
    endInset = 0,
    borderless = false,
    expanded = false,
  },
  ref,
): React.JSX.Element {
  const rootRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const initialSelectionRef = useRef(initialSelection);
  const lastSelectionRef = useRef<ComposerEditorSelection>(
    initialSelection ?? { anchor: value.length, head: value.length },
  );
  const onSelectionChangeRef = useRef(onSelectionChange);
  onSelectionChangeRef.current = onSelectionChange;
  // Keep the live textarea value out of React's controlled reconciliation. On
  // iOS, a long-press changes the native selection first and `onSelect` may
  // re-render the parent before UIKit presents Paste/Select. Rebinding `value`
  // during that render can replace the native selection and dismiss the menu.
  // This ref also protects a just-accepted keystroke while its React mirror is
  // one render behind.
  const lastNativeValueRef = useRef<string | null>(null);
  const composingRef = useRef(false);
  const compositionEndedAtRef = useRef(0);
  const nativeImeOwns = (): boolean =>
    imeOwnsEditable(composingRef.current, compositionEndedAtRef.current, Date.now());
  // The #83/#84 write hold is an iOS UIKit marked-text rule. Android keyboards
  // (Gboard) keep every word in composition, where a held write would make the
  // toolbar and picker dead; Chrome commits the composition on a value write.
  const nativeImeBlocksWrites = (): boolean =>
    isAppleTouchDevice(globalThis.navigator ?? {}) && nativeImeOwns();
  // Explicit actions (Send, Clear all, dock Paste) that arrive under the iOS
  // IME: commit a live composition first (pitfall #110) and write right after
  // its compositionend — that commit is complete, so the leftover-latin hold
  // (#84) does not apply and waiting would let WebKit finish the blur. Only a
  // write requested inside an ordinary post-compositionend hold waits it out.
  const runOutsideNativeIme = (then: () => void): void => {
    const ta = inputRef.current;
    if (!ta || !nativeImeBlocksWrites()) {
      then();
      return;
    }
    if (composingRef.current) {
      withoutNativeComposition(ta, true, then);
      return;
    }
    globalThis.setTimeout(
      () => runOutsideNativeIme(then),
      IME_COMPOSITION_END_HOLD_MS,
    );
  };
  const selectedSlashCommandRef = useRef<string | null>(null);
  const {
    trigger,
    setTrigger,
    options,
    selectedOption,
    setSelectedOption,
    anchorTop,
    caretPlacement,
    pickerOpen,
    sync,
  } = useTextareaCompletionPicker({ inputRef, value, expanded, sessionId, commands });

  useEffect(() => {
    const ta = inputRef.current;
    if (!ta) return undefined;
    return attachComposerInputDebug(ta);
  }, []);

  const rememberSelection = (
    ta: HTMLTextAreaElement,
  ): ComposerEditorSelection => {
    const start = ta.selectionStart ?? 0;
    const end = ta.selectionEnd ?? start;
    const selection = ta.selectionDirection === "backward"
      ? { anchor: end, head: start }
      : { anchor: start, head: end };
    lastSelectionRef.current = selection;
    return selection;
  };

  const rememberedSelection = (
    ta: HTMLTextAreaElement,
  ): ComposerEditorSelection => {
    const clamp = (position: number): number =>
      Math.max(0, Math.min(position, ta.value.length));
    return {
      anchor: clamp(lastSelectionRef.current.anchor),
      head: clamp(lastSelectionRef.current.head),
    };
  };

  const publishSelection = (ta: HTMLTextAreaElement): void => {
    const selection = rememberSelection(ta);
    onSelectionChangeRef.current?.(selection.anchor !== selection.head);
  };

  // Deleting the last inline-image token replaces the focused CM6 editor with
  // this textarea. React's autoFocus transfers the existing UIKit keyboard in
  // the same commit; restore the logical selection without issuing a second
  // focus write. A timer/rAF here runs after the first-responder transaction and
  // lets the software keyboard collapse.
  useLayoutEffect(() => {
    const ta = inputRef.current;
    const selection = initialSelectionRef.current;
    if (!ta || selection === undefined) return;
    const clamp = (position: number): number =>
      Math.max(0, Math.min(position, ta.value.length));
    const anchor = clamp(selection.anchor);
    const head = clamp(selection.head);
    ta.setSelectionRange(
      Math.min(anchor, head),
      Math.max(anchor, head),
      anchor > head ? "backward" : "forward",
    );
    lastSelectionRef.current = { anchor, head };
    onSelectionChangeRef.current?.(anchor !== head);
  }, []);

  const currentTextSelection = (): {
    value: string;
    from: number;
    to: number;
  } => {
    const ta = inputRef.current;
    const current = ta?.value ?? value;
    const selection = ta
      ? (ta.ownerDocument.activeElement === ta
        ? rememberSelection(ta)
        : rememberedSelection(ta))
      : { anchor: current.length, head: current.length };
    const from = Math.min(selection.anchor, selection.head);
    const to = Math.max(selection.anchor, selection.head);
    return { value: current, from, to };
  };

  // React mirrors the draft for submit/persistence, but must not overwrite a
  // native value that was already accepted by the textarea. External changes
  // (clear, loading another draft, or a non-editor state transition) still get
  // applied here, with the old caret preserved as far as the new value allows.
  useLayoutEffect(() => {
    const ta = inputRef.current;
    if (!ta || ta.value === value) {
      if (ta?.value === value) lastNativeValueRef.current = null;
      return;
    }
    // iOS Pinyin backspace updates the DOM without a React `input` event.
    // Candidate-bar resize then re-renders this parent with a stale `value`
    // and would clobber marked text (`u o|sa`). A false compositionend before
    // the leftover-latin compositionstart is the same window: writing value
    // + setSelectionRange parks the caret in front of the leftover (`调|a`).
    // Obsidian/CM6 never write the editable in that hold.
    if (nativeImeOwns()) {
      lastNativeValueRef.current = ta.value;
      return;
    }
    if (lastNativeValueRef.current === ta.value) return;
    const previous = ta.value;
    const from = ta.selectionStart ?? previous.length;
    const to = ta.selectionEnd ?? from;
    const selection = mapNativeSelectionThroughValueChange(
      previous,
      value,
      from,
      to,
    );
    ta.value = value;
    ta.setSelectionRange(selection.from, selection.to);
    rememberSelection(ta);
    lastNativeValueRef.current = null;
  }, [value]);

  const { fitNativeTextareaExactly, syncNativeScrollable, nativeScrollable } = useNativeTextareaFit(inputRef, value, expanded, nativeImeOwns);

  const writeNativeEdit = (
    ta: HTMLTextAreaElement,
    edit: NativeTextEdit,
  ): void => {
    ta.value = edit.value;
    ta.setSelectionRange(edit.from, edit.to);
    rememberSelection(ta);
    lastNativeValueRef.current = edit.value;
  };

  // Assigning `textarea.value` discards the browser's undo stack, so the
  // toolbar Undo could neither revert a formatting tap nor anything typed
  // before it. Obsidian's commands are ordinary undoable edits; do the same by
  // replacing only the changed span through the editing command, in the same
  // gesture, then restore the edit's selection. Fall back to a value write if
  // the engine refuses the command.
  const writeUndoableNativeEdit = (
    ta: HTMLTextAreaElement,
    edit: NativeTextEdit,
  ): void => {
    const previous = ta.value;
    let prefix = 0;
    while (
      prefix < previous.length && prefix < edit.value.length &&
      previous[prefix] === edit.value[prefix]
    ) prefix += 1;
    let suffix = 0;
    while (
      suffix < previous.length - prefix &&
      suffix < edit.value.length - prefix &&
      previous[previous.length - 1 - suffix] ===
        edit.value[edit.value.length - 1 - suffix]
    ) suffix += 1;
    const inserted = edit.value.slice(prefix, edit.value.length - suffix);
    if (previous !== edit.value) {
      lastNativeValueRef.current = edit.value;
      ta.setSelectionRange(prefix, previous.length - suffix);
      const doc = ta.ownerDocument;
      // The command edits whatever field has the focus, so never another one.
      const applied = doc.activeElement === ta && (inserted === ""
        ? doc.execCommand("delete")
        : doc.execCommand("insertText", false, inserted));
      if (!applied || ta.value !== edit.value) ta.value = edit.value;
    }
    ta.setSelectionRange(edit.from, edit.to);
    rememberSelection(ta);
    lastNativeValueRef.current = edit.value;
  };

  // Accessory buttons prevent pointer-down default, so the native textarea is
  // still UIKit's first responder when this runs. Commit literal Markdown and
  // its selection synchronously; a delayed selection write after React paints
  // is enough to reset an iPad keyboard/selection transaction.
  const applyTextEdit = (
    edit: NativeTextEdit,
    { afterComposition = false }: { afterComposition?: boolean } = {},
  ): void => {
    // Never write the textarea while the iOS IME owns it (pitfalls #83/#84).
    // A caller that just committed the composition itself (#110) writes
    // inside the post-compositionend hold, before WebKit can finish the blur.
    if (!afterComposition && nativeImeBlocksWrites()) return;
    const ta = inputRef.current;
    ta?.focus();
    if (ta) writeUndoableNativeEdit(ta, edit);
    onChange(edit.value);
    setTrigger(null);
    if (ta) publishSelection(ta);
  };

  // A toolbar tap is an explicit action like dock Paste: commit live marked
  // text first (or wait out the post-composition hold), then edit. Silently
  // dropping the tap made Bold/Link look dead after iOS Pinyin input.
  const applyMarkdownCommand = (command: MarkdownEditCommand): void =>
    runOutsideNativeIme(() => {
      const ta = inputRef.current;
      const current = ta?.value ?? value;
      const selection = ta
        ? (ta.ownerDocument.activeElement === ta
          ? rememberSelection(ta)
          : rememberedSelection(ta))
        : { anchor: current.length, head: current.length };
      const edit = command(current, selection);
      if (!edit) return;
      const { anchor, head } = edit.selection;
      applyTextEdit({
        value: applyMarkdownEdit(current, edit),
        from: Math.min(anchor, head),
        to: Math.max(anchor, head),
      }, { afterComposition: true });
    });

  // Splice the chosen token in. The option row's mousedown preventDefault keeps
  // the textarea focused, so move the live native caret synchronously and do not
  // schedule a post-render selection write.
  const applyOption = (option: PickerOption): void => {
    if (!trigger || nativeImeBlocksWrites()) return;
    const { apply } = option;
    const current = currentTextSelection();
    const end = trigger.from + 1 + trigger.query.length;
    const next = current.value.slice(0, trigger.from) + apply +
      current.value.slice(end);
    const pos = trigger.from + apply.length;
    const ta = inputRef.current;
    if (ta) writeUndoableNativeEdit(ta, { value: next, from: pos, to: pos });
    onChange(next);
    selectedSlashCommandRef.current = option.slashCommand ?? null;
    setTrigger(null);
    if (ta) publishSelection(ta);
  };

  useImperativeHandle(ref, () => ({
    ...buildTextareaEditorHandle({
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
      applyMarkdownCommand,
      sync,
      onChange,
      setTrigger,
      onInlineImageInsertion,
    }),
    editorIdentity: () => inputRef.current ?? undefined,
    removeLeadingText: (length) => removeTextareaPrefix(inputRef.current, nativeImeOwns, writeNativeEdit, onChange, length),
  }));

  const popup = trigger && options.length > 0 && (
    <TextareaCompletionPopup
      options={options}
      selectedOption={selectedOption}
      anchorTop={anchorTop}
      caretPlacement={caretPlacement}
      onSelect={applyOption}
    />
  );

  return (
    <Box
      ref={rootRef}
      data-mobile-native-editor
      data-mobile-pager-ignore
      data-mobile-drawer-ignore
      sx={{
        position: "relative",
        // `expanded` (fullscreen compose / edit sheet): fill the sheet so the
        // textarea is a full-height writing canvas, not a fixed block with blank
        // space below it.
        ...(expanded &&
          { flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }),
      }}
    >
      {popup}
      <Box
        component="textarea"
        ref={inputRef}
        data-mobile-native-textarea="true"
        aria-label={placeholder ?? "Message the agent"}
        // The native textarea owns its live value/selection on touch surfaces.
        // React still receives every change through onChange, while the layout
        // effect above handles only genuine external value transitions.
        defaultValue={value}
        onChange={(e): void => {
          const command = selectedSlashCommandRef.current;
          if (command) {
            const next = e.target.value;
            const rest = next.slice(command.length + 1);
            if (
              !next.startsWith(`/${command}`) ||
              (rest !== "" && !/^\s/u.test(rest))
            ) {
              selectedSlashCommandRef.current = null;
            }
          }
          lastNativeValueRef.current = e.target.value;
          // iOS fires input(isComposing=false) between compositionend and
          // the leftover-latin compositionstart. Clearing the flag here
          // would let the [value] layout effect move the caret (`调|a`).
          if ((e.nativeEvent as InputEvent).isComposing === true) {
            composingRef.current = true;
          }
          onChange(e.target.value);
          // Like Obsidian's suggest, the query follows composing text too:
          // Android keyboards compose every word.
          sync(
            e.target.value,
            e.target.selectionStart ?? e.target.value.length,
          );
          rememberSelection(e.target as HTMLTextAreaElement);
        }}
        onCompositionStart={(e): void => {
          composingRef.current = true;
          compositionEndedAtRef.current = 0;
          lastNativeValueRef.current = e.currentTarget.value;
          textareaImeTelemetry(e.currentTarget, sessionId).onStart(e.currentTarget);
        }}
        onCompositionUpdate={(e): void => {
          composingRef.current = true;
          lastNativeValueRef.current = e.currentTarget.value;
          textareaImeTelemetry(e.currentTarget, sessionId).onUpdate();
        }}
        onCompositionEnd={(e): void => {
          composingRef.current = false;
          compositionEndedAtRef.current = Date.now();
          lastNativeValueRef.current = e.currentTarget.value;
          textareaImeTelemetry(e.currentTarget, sessionId).onEnd(e.currentTarget);
          onChange(e.currentTarget.value);
          sync(e.currentTarget.value, e.currentTarget.selectionStart ?? e.currentTarget.value.length);
          rememberSelection(e.currentTarget);
        }}
        onSelect={(e): void => {
          const ta = e.target as HTMLTextAreaElement;
          // Like Obsidian, only typing opens the picker. Focus, a tap into an
          // existing `@path`, or a long-press selection must not start a file
          // query while UIKit prepares its edit menu; a moved caret may only
          // narrow or close a picker that is already open.
          if (trigger) {
            const caret = ta.selectionStart ?? ta.value.length;
            setTrigger(
              caret === (ta.selectionEnd ?? caret)
                ? computeTrigger(ta.value, caret)
                : null,
            );
          }
          publishSelection(ta);
        }}
        onKeyDown={(e): void => {
          const native = e.nativeEvent;
          // An idle CJK input source labels modified Enter as 229/Process
          // (pitfall #96). Only a real composition owns those chords.
          const chordEnter = !native.isComposing && !composingRef.current &&
            (hasDraftMod(e) || hasSendMod(e)) &&
            (e.code === "Enter" || e.code === "NumpadEnter");
          if (isImeKeyEvent(native) && !chordEnter) return;
          if (pickerOpen) {
            if (e.key === "ArrowDown" || e.key === "ArrowUp") {
              e.preventDefault();
              const step = e.key === "ArrowDown" ? 1 : -1;
              setSelectedOption((current) =>
                (current + step + options.length) % options.length
              );
              return;
            }
            if (
              (e.key === "Enter" || e.key === "Tab") && !e.shiftKey &&
              !hasDraftMod(e) && !hasSendMod(e)
            ) {
              const option = options[selectedOption] ?? options[0];
              if (option) {
                e.preventDefault();
                applyOption(option);
                return;
              }
            }
          }
          // Escape closes only a visible list; an empty or still-loading query
          // must not swallow the surface's own Escape.
          if (e.key === "Escape" && pickerOpen) {
            e.preventDefault();
            setTrigger(null);
            return;
          }
          if (trigger && e.key === "Escape") setTrigger(null);
          if (chordEnter && hasDraftMod(e) && onSaveDraft) {
            e.preventDefault();
            onSaveDraft();
          } else if (chordEnter && hasSendMod(e) && onSubmit) {
            e.preventDefault();
            onSubmit();
          } else if (e.key === "Enter" && hasDraftMod(e) && onSaveDraft) {
            // ⌃⏎ / Alt+⏎ → draft (e.g. an iPad with an external keyboard).
            e.preventDefault();
            onSaveDraft();
          } else if (e.key === "Enter" && hasSendMod(e) && onSubmit) {
            // ⌘⏎ only — Ctrl+Enter no longer sends (it's the draft chord now).
            e.preventDefault();
            onSubmit();
          } else if (e.key === "Escape" && onEscape?.()) {
            e.preventDefault();
          }
        }}
        onBlur={(e): void => {
          const ta = e.currentTarget as HTMLTextAreaElement;
          rememberSelection(ta);
          setTrigger(null);
          if (!expanded) {
            fitNativeTextareaExactly(ta);
            syncNativeScrollable(ta);
          }
        }}
        onPaste={(e): void => {
          const files = pastedTextBeatsFiles(e.clipboardData)
            ? []
            : clipboardFiles(e.clipboardData);
          reportMobileNativePasteEvent({ surface: "textarea", clipboard: e.clipboardData, fileCount: files.length, consumed: files.length > 0 && !!onPasteFiles });
          textareaImeTelemetry(e.currentTarget, sessionId).onPaste(e.currentTarget, files.length, (e.clipboardData?.getData("text/plain") ?? "").length);
          if (files.length > 0 && onPasteFiles) {
            e.preventDefault();
            onPasteFiles(files);
            return;
          }
          // iOS Safari / PWA often delivers keyboard-shelf photos ("拷贝的
          // 图片") with an empty DataTransfer on a <textarea>. The same
          // user gesture can still read the web clipboard port. Native
          // shell never needs this: its accessory button uses the
          // pasteboard bridge, and UIKit paste already carries files.
          if (!onPasteFiles || hasNativeClipboardBridge()) return;
          // Readable text always pastes natively; never cancel it for a
          // lazily provided image that may not materialize.
          if (e.clipboardData?.getData("text/plain")) return;
          const types = e.clipboardData ? Array.from(e.clipboardData.types) : [];
          const looksLikeImage = types.some((type) =>
            type === "Files" || type.startsWith("image/")
          );
          // Empty types: let the textarea keep ordinary text paste, and
          // speculatively read images on the same gesture.
          if (!looksLikeImage) {
            if (types.length === 0) {
              void readWebClipboard().then((contents) => {
                if (contents.files.length > 0) onPasteFiles(contents.files);
              });
            }
            return;
          }
          e.preventDefault();
          void readWebClipboard().then((contents) => {
            if (contents.files.length > 0) onPasteFiles(contents.files);
          });
        }}
        placeholder={placeholder}
        disabled={disabled}
        autoFocus={autoFocus}
        rows={1}
        sx={{
          // This must remain a literal native textarea. MUI TextareaAutosize's
          // input wrapper calls setSelectionRange after every trailing newline
          // (a Chromium workaround), which races iOS's UIKit-owned caret overlay
          // and leaves it painted on the previous line. Styling through Box is
          // safe: Box does not wrap or replace the textarea's input transaction.
          boxSizing: "border-box",
          display: "block",
          flex: expanded ? 1 : undefined,
          width: "100%",
          minWidth: 0,
          minHeight: expanded ? "100%" : 48,
          height: expanded ? "100%" : "auto",
          maxHeight: "100%",
          m: 0,
          padding: "8.5px 14px",
          ...(endInset > 0 && { paddingRight: `${String(14 + endInset)}px` }),
          resize: "none",
          appearance: "none",
          WebkitAppearance: "none",
          outline: "none",
          border: borderless ? 0 : "1px solid",
          borderColor: borderless ? "transparent" : "divider",
          borderRadius: borderless ? 0 : 1,
          bgcolor: "transparent",
          color: disabled ? "text.disabled" : "text.primary",
          WebkitTextFillColor: disabled ? "text.disabled" : "currentColor",
          fontFamily: "inherit",
          fontSize: "1rem",
          fontWeight: "inherit",
          lineHeight: "var(--matrix-reading-line-height, var(--cowboy-reading-line-height, 1.5))",
          // A tab is Obsidian's list indent; render it like CM6's tabSize.
          tabSize: 4,
          overflowX: "hidden",
          overflowY: nativeScrollable ? "auto" : "hidden",
          caretColor: "primary.main",
          "&::placeholder": { color: "text.secondary", opacity: 1 },
          "&:focus": borderless ? undefined : { borderColor: "primary.main" },
        }}
      />
    </Box>
  );
});
