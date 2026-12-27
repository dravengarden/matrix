import {
  forwardRef,
  memo,
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
} from "react";
import { Box, useTheme } from "@mui/material";
import CodeMirror, { type ReactCodeMirrorRef } from "@uiw/react-codemirror";
import { EditorView, keymap, ViewPlugin, type ViewUpdate } from "@codemirror/view";
import { type Extension, Prec } from "@codemirror/state";
import {
  acceptCompletion,
  closeCompletion,
  completionStatus,
  autocompletion,
  completionKeymap,
  moveCompletionSelection,
} from "@codemirror/autocomplete";
import { history, historyKeymap } from "@codemirror/commands";
import { markComposerTypingActivity, setComposerComposing } from "./transcriptRenderPacing";
import { composerDefaultKeymap } from "./composer/composerKeymap";
import { cmTheme } from "./cmTheme";
import { livePreviewExtensions } from "./composerExtensions";
import { useComposerSourceMode } from "./composerSourceMode";
import { hasDraftMod, hasSendMod } from "./platform";
import {
  tokenChipPlugin,
} from "./fileTokenWidget";
import {
  ensureTrailingImageLine,
  inlineImageField,
  inlineImageTheme,
  inlineImageTrailingLine,
} from "./inlineImages";
import { vimImageMode, vimImageModeSync } from "./inlineImageSourceReveal";
import { type Attachment, clipboardFiles } from "./attachments";
import { useInlineAttachmentSeed } from "./composer/useInlineAttachmentSeed";
import { dataTransferCarriesFiles } from "./composer/composerFileDrop";
import {
  completionClass,
  fileCompletionSource,
  slashCompletionSource,
} from "./composerCompletions";
import type { AvailableCommand } from "./protocol";
import { moveCaretOffImageLine } from "./composer/inlineImageCaretPolicy";
import { mobileEmptyLineCaretRepair } from "./composer/mobileEmptyLineCaret";
import { mobileLineBreakCaretTelemetry } from "./composer/mobileLineBreakCaretTelemetry";
import { composerInputDebugExtension } from "./composer/composerInputDebug";
import { createDynamicPlaceholderController } from "./composer/dynamicPlaceholder";
import { handleComposerPasteEvent } from "./composer/composerPasteHandler";
import { reportMobileNativePasteEvent } from "./composer/mobileNativePasteTelemetry";
import { pastedTextBeatsFiles } from "./composer/clipboardPastePolicy";
import {
  reportRichTextCommand,
  reportRichTextVimMode,
  richtextTelemetryExtension,
} from "./composer/richtextTelemetry";
import { sanitizeUiTraceId } from "./uiTelemetry";
import { iosLineStartDashRepair } from "./composer/obsidianAutoPair";
import { isAppleTouchDevice } from "./keyboardGeometry";
import { withoutNativeComposition } from "./composer/nativeComposition";
import {
  acceptPromptSuggestion,
  promptSuggestionExtension,
  setPromptSuggestion,
} from "./composer/promptSuggestionExtension";
import { type MarkdownEditCommand, runMarkdownEdit } from "./composer/markdownEditingCommands";

import { vimEscapeBelongsToApp } from "./desktop/vim/vimEscapeOwnership";
import { buildComposerEditorHandle } from "./composer/composerEditorHandle";
import {
  backspaceChain,
  buildComposerEditorBoxSx,
  buildComposerNotchSx,
  COMPLETION_ACCEPT_DELAY_MS,
  type ComposerEditorHandle,
  type ComposerEditorSelection,
  completionListVisible,
  initialComposerSelection,
  revealFocusedSelection,
  useVimExtension,
  type VimApi,
  type VimModeEvent,
} from "./composer/composerEditorHelpers";

export type { ComposerEditorHandle, ComposerEditorSelection };

// Observe native input without consuming events or changing the IME state.
const composerPacing = ViewPlugin.fromClass(
  class {
    update(u: ViewUpdate): void {
      if (u.docChanged) markComposerTypingActivity();
    }
    destroy(): void {
      setComposerComposing(false, this);
    }
  },
  {
    eventObservers: {
      compositionstart() {
        setComposerComposing(true, this);
      },
      compositionend() {
        setComposerComposing(false, this);
      },
    },
  },
);

// CodeMirror-6 composer input, styled as a MUI outlined field. Replaces the
// `<textarea>` (which forced the iOS keyboard Form Assistant bar) and folds the
// old Popper `@`/`/` pickers into CM autocomplete. (Plan Steps 5-9, 11.)
export const ComposerEditor = memo(forwardRef<
  ComposerEditorHandle,
  {
    value: string;
    inlineAttachments?: readonly Attachment[] | undefined;
    onChange: (value: string) => void;
    onSubmit?: (() => void) | undefined;
    // ⌃⏎ (mac) / Alt+⏎ — park the current text as a draft instead of sending.
    onSaveDraft?: () => void;
    // Fired when the send chord (⌘⏎) is HELD past the long-press threshold while
    // `holdToForce` is set (i.e. the session is busy) — the keyboard analog of
    // holding the Queue button. Opens the force-push confirm.
    onForceHold?: () => void;
    // When true (session busy/starting) the send chord distinguishes a tap
    // (queue, fired on keyup) from a hold (force, fired by the timer). When false
    // (idle) the send chord fires onSubmit instantly on keydown — zero latency on
    // the hot path, no hold semantics.
    holdToForce?: boolean;
    sessionId?: string | undefined;
    commands?: (() => AvailableCommand[]) | undefined;
    placeholder?: string;
    disabled?: boolean;
    autoFocus?: boolean;
    /** Initial caret for the one native-textarea -> CM6 promotion mount. */
    initialSelection?: number;
    /** Touch CM6 exists only for inline-image widgets; enables iOS caret repair. */
    touchInput?: boolean;
    vim?: boolean;
    /// Called when the vim mode changes (normal / insert / visual). Drives the
    /// NORMAL/INSERT hint in the composer card. Only wired when vim is on.
    onVimMode?: (mode: string) => void;
    // Called on Escape when it should act on the app, not the editor: Vim off,
    // or Vim on in plain Normal mode. Insert, Visual, operator-pending, and
    // partial prefixes normalize through Vim first, so a later plain-Normal
    // Escape may unwind an active surrounding edit/layer. Returns true when consumed.
    onEscape?: () => boolean;
    // Called with image / file blobs found on a clipboard paste (a screenshot,
    // a copied image). When it handles them the editor swallows the paste so
    // no stray base64 / filename text lands in the document.
    onPasteFiles?: (files: File[]) => void;
    /// Fired on every selection/doc change with whether a non-empty range is
    /// selected — drives the fullscreen keyboard toolbar's insert↔wrap action swap.
    onSelectionChange?: (hasSelection: boolean) => void;
    /// Right padding (px) reserved on the editor content so text never runs under
    /// the action buttons the composer overlays at the input's bottom-right.
    endInset?: number;
    /// Drop the editor's own notched-outline border + hover/focus ring. Used when
    /// the editor sits INSIDE the composer's outlined Paper card (the card owns the
    /// box) — without this the card border + the editor border would double up.
    borderless?: boolean;
    /// Expanded mode: a tall fixed editing area (~50vh) instead of the compact
    /// auto-grow (≤40vh). The Zed-style ↗ toggle in the card drives this.
    expanded?: boolean;
    /// Drag-resized expanded height (px). 0 → the 48vh default. Only honoured when
    /// `expanded`; the top-edge resize handle writes it (composerExpand store).
    heightPx?: number;
    /// Fill mode (two-column desktop layout): the editor stretches to fill its
    /// flex parent's height instead of the vh-bounded compact/expanded sizes. The
    /// column height IS the size, so there's no compact↔expand toggle here.
    /// Overrides `expanded`/`heightPx`.
    fill?: boolean;
    /// Desktop column layout: keep CodeMirror's vertical scrollbar flush with
    /// the card edge while reserving the overlaid action gutter on content only.
    /// Touch surfaces deliberately retain their established inset scroller.
    flushRightScrollbar?: boolean;
    /// The agent's predicted next prompt, drawn as ghost text while the
    /// document is empty; Tab copies it in without sending. Null hides it.
    promptSuggestion?: string | null;
    /// The editor moved past the suggestion (typed or accepted it).
    onPromptSuggestionDismiss?: () => void;
  }
>(function ComposerEditor(
  {
    value,
    inlineAttachments,
    onChange,
    onSubmit,
    onSaveDraft,
    onForceHold,
    holdToForce,
    sessionId,
    commands = () => [],
    placeholder,
    disabled,
    autoFocus = false,
    initialSelection,
    touchInput = false,
    vim,
    onVimMode,
    onEscape,
    onPasteFiles,
    onSelectionChange,
    endInset = 0,
    borderless = false,
    expanded = false,
    heightPx = 0,
    fill = false,
    flushRightScrollbar = false,
    promptSuggestion = null,
    onPromptSuggestionDismiss,
  },
  ref,
): React.JSX.Element {
  const theme = useTheme();
  // The fixed expanded height: the drag-resized px if set, else the 48vh default.
  // Clamp via CSS so a px persisted on a taller viewport can't overflow a short one.
  const expandedHeight = heightPx > 0 ? `min(${String(heightPx)}px, 82vh)` : "48vh";
  const cmRef = useRef<ReactCodeMirrorRef>(null);
  const imageAttachments = useInlineAttachmentSeed(inlineAttachments);
  const selectedSlashCommandRef = useRef<string | null>(null);
  const acceptCompletionWhenReadyRef = useRef(false);
  // Keep latest callbacks/data in refs so the (memoized) extensions never go
  // stale without rebuilding the editor state on every keystroke.
  const onSubmitRef = useRef(onSubmit);
  onSubmitRef.current = onSubmit;
  const onSaveDraftRef = useRef(onSaveDraft);
  onSaveDraftRef.current = onSaveDraft;
  const onForceHoldRef = useRef(onForceHold);
  onForceHoldRef.current = onForceHold;
  const holdToForceRef = useRef(holdToForce);
  holdToForceRef.current = holdToForce;
  const onSelectionChangeRef = useRef(onSelectionChange);
  onSelectionChangeRef.current = onSelectionChange;
  // @uiw/react-codemirror includes `onChange` in the dependency list of the
  // effect that dispatches StateEffect.reconfigure. Parent composer state can
  // legitimately produce a new callback during typing, but passing that
  // identity through would reconfigure the whole CM6 state after every input
  // transaction — including in the middle of native IME marked text. Keep one
  // bridge for the editor lifetime and route the latest product callback
  // through a ref, just like every other callback captured by `extensions`.
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;
  const handleChange = useCallback((next: string): void => {
    onChangeRef.current(next);
  }, []);
  // Long-press-send timing. `holdTimer` is armed on the first send-chord keydown
  // while busy; if it survives to the threshold it opens the force confirm
  // (`forceFired` guards against the keyup then also queuing). 450ms matches the
  // Queue button's hold.
  const holdTimer = useRef<number | undefined>(undefined);
  const forceFired = useRef(false);
  const commandsRef = useRef(commands);
  commandsRef.current = commands;
  const onEscapeRef = useRef(onEscape);
  onEscapeRef.current = onEscape;
  const onPasteFilesRef = useRef(onPasteFiles);
  onPasteFilesRef.current = onPasteFiles;
  const onPromptSuggestionDismissRef = useRef(onPromptSuggestionDismiss);
  onPromptSuggestionDismissRef.current = onPromptSuggestionDismiss;
  // Set synchronously by useVimExtension on the first interactive Desktop
  // mount; read by the Escape keymap to tell insert from normal/visual mode.
  const vimApiRef = useRef<VimApi | null>(null);

  const vimExt = useVimExtension(vim ?? false, vimApiRef);

  // Source mode is read here, not prop-drilled: the compact composer, the
  // fullscreen editor and the queue/draft editors are separate mounts of THIS
  // component, and they must never disagree about how the same markdown is
  // presented. A flip changes the memo below, which @uiw/react-codemirror
  // applies as a StateEffect.reconfigure — the document, selection and undo
  // history are CM6 state, not configuration, so they all survive.
  const sourceMode = useComposerSourceMode();

  // Surface the live vim mode to the card's NORMAL/INSERT hint. Once Vim is
  // present (vimExt truthy → vimApiRef populated), subscribe to the
  // CM5-compat `vim-mode-change` event and emit the initial mode. No-op when vim
  // is off or not yet loaded; cleans up on toggle/unmount.
  const onVimModeRef = useRef(onVimMode);
  onVimModeRef.current = onVimMode;
  useEffect(() => {
    if (!(vim ?? false) || !vimExt) return undefined;
    const view = cmRef.current?.view;
    const cm = view ? vimApiRef.current?.getCM(view) : null;
    if (!cm?.on) return undefined;
    const handler = (e: VimModeEvent): void => {
      const mode = e.mode ?? "normal";
      onVimModeRef.current?.(mode);
      reportRichTextVimMode({ traceId: sanitizeUiTraceId("ed", sessionId), mode, subMode: e.subMode });
    };
    cm.on("vim-mode-change", handler);
    onVimModeRef.current?.(cm.state?.vim?.insertMode ? "insert" : "normal");
    return (): void => cm.off?.("vim-mode-change", handler);
  }, [vim, vimExt]);

  // Hand the predicted prompt to the editor as a state effect: unlike a
  // placeholder change it never reconfigures CM6. An IME composition already
  // owns a non-empty document, where the ghost would not show anyway.
  useEffect(() => {
    const view = cmRef.current?.view;
    if (!view || view.composing) return;
    view.dispatch({ effects: setPromptSuggestion.of(promptSuggestion) });
  }, [promptSuggestion]);

  // Keep placeholder in its own Compartment so session-ready or agent-switch
  // placeholder changes never trigger a full CM6 reconfigure mid-composition.
  const placeholderRef = useRef(placeholder ?? "");
  placeholderRef.current = placeholder ?? "";
  const placeholderController = useMemo(
    () => createDynamicPlaceholderController(),
    [],
  );
  useEffect(() => {
    placeholderController.sync(cmRef.current?.view, placeholder ?? "");
  }, [placeholder, placeholderController]);

  // A held send-chord that unmounts mid-press must not leave its timer running.
  useEffect(() => (): void => {
    if (holdTimer.current !== undefined) {
      globalThis.clearTimeout(holdTimer.current);
    }
  }, []);

  // On touch devices the composer is pinned to the bottom edge and the on-screen
  // keyboard overlays the layout viewport WITHOUT shrinking it. CM measures space
  // against the layout viewport, so it sees room "below" the cursor (the area the
  // keyboard now covers) and renders the `@`/`/` picker downward — hidden behind
  // the keyboard. Forcing `aboveCursor` flips the picker up, where there's always
  // room (the composer is at the bottom). Desktop keeps CM's default auto-flip.
  const aboveCursor = useMemo(
    () =>
      typeof window !== "undefined" &&
      window.matchMedia("(pointer: coarse)").matches,
    [],
  );

  // iOS WebKit cannot survive a CM6 document rewrite under live marked text:
  // the re-rendered content node strands the keyboard's composition and every
  // later key is swallowed until the field is refocused (iOS 26 Simulator).
  // Explicit actions that arrive mid-composition — Send/Clear all, dock Paste,
  // image delete — therefore commit the composition first and run after its
  // compositionend (composer/nativeComposition.ts). Typing and toolbar
  // commands never reach this: the accessory buttons keep focus and
  // Obsidian-style commands are ignored while composing.
  const afterTouchComposition = useCallback((
    view: EditorView,
    then: (deferred: boolean) => void,
  ): void => {
    withoutNativeComposition(
      view.contentDOM,
      touchInput && view.compositionStarted,
      (deferred) => {
        // The editor may have been unmounted or swapped (image-token demotion)
        // during the wait; a destroyed view swallows dispatches silently.
        if (deferred && cmRef.current?.view !== view) return;
        then(deferred);
      },
    );
  }, [touchInput]);

  const runViewCommand = useCallback((
    command: MarkdownEditCommand,
    userEvent?: string,
  ): void => {
    const view = cmRef.current?.view;
    if (!view) return;
    // An explicit toolbar command commits live touch marked text first.
    afterTouchComposition(view, () => {
      const len0 = view.state.doc.length, lines0 = view.state.doc.lines, head0 = view.state.selection.main.head;
      runMarkdownEdit(view, command, userEvent);
      reportRichTextCommand({
        traceId: sanitizeUiTraceId("ed", sessionId),
        surface: touchInput ? "mobile" : "desktop",
        command: userEvent ?? (command.name || "markdown_edit"),
        docLenBefore: len0, docLenAfter: view.state.doc.length,
        headBefore: head0, headAfter: view.state.selection.main.head,
        linesBefore: lines0, linesAfter: view.state.doc.lines, composing: view.composing,
      });
      view.focus();
    });
  }, [afterTouchComposition, sessionId, touchInput]);

  useImperativeHandle(ref, () =>
    buildComposerEditorHandle({
      cmRef,
      vimApiRef,
      selectedSlashCommandRef,
      vim,
      sessionId,
      touchInput,
      afterTouchComposition,
      runViewCommand,
    }),
    [vim, sessionId, touchInput, afterTouchComposition, runViewCommand],
  );

  const extensions = useMemo<Extension[]>(
    () => [
      // Do NOT add a pointerdown handler that places the caret at the doc end on an
      // empty-area press: dispatching a selection change at pointerdown CANCELS iOS's
      // in-progress long-press recognizer, so the empty-area Paste menu never opens
      // (it then only worked when long-pressing directly ON the placeholder/text).
      // Fill mode instead resolves the full height chain to `.cm-content`, making
      // the visible blank canvas the native contenteditable hit target. Do not use
      // `scrollPastEnd()` here: its viewport-sized padding looks editable but is an
      // unreliable UIKit menu anchor away from real lines.
      EditorView.lineWrapping,
      composerPacing,
      // Publish selection-empty state to the fullscreen keyboard toolbar.
      EditorView.updateListener.of((u): void => {
        if (u.docChanged && selectedSlashCommandRef.current) {
          const command = selectedSlashCommandRef.current;
          const text = u.state.doc.toString();
          const rest = text.slice(command.length + 1);
          if (!text.startsWith(`/${command}`) || (rest !== "" && !/^\s/u.test(rest))) {
            selectedSlashCommandRef.current = null;
          }
        }
        if (u.selectionSet || u.docChanged) {
          onSelectionChangeRef.current?.(!u.state.selection.main.empty);
        }
        if (acceptCompletionWhenReadyRef.current) {
          const status = completionStatus(u.state);
          if (u.docChanged || u.selectionSet || status === null) {
            acceptCompletionWhenReadyRef.current = false;
          } else if (status === "active") {
            acceptCompletionWhenReadyRef.current = false;
            // Outside the update cycle, after CM6's interaction delay for a
            // freshly opened list.
            const view = u.view;
            globalThis.setTimeout(() => {
              if (completionStatus(view.state) === "active") {
                acceptCompletion(view);
              }
            }, COMPLETION_ACCEPT_DELAY_MS);
          }
        }
      }),
      // Clipboard paste of image / file blobs (a screenshot, a copied image)
      // is lifted out to the composer as attachments; only a files-bearing
      // paste is swallowed, so plain-text paste keeps CodeMirror's behaviour.
      EditorView.domEventHandlers({
        click: (_event, view): boolean => {
          if (!touchInput || !view.hasFocus) return false;
          // The keyboard may already be open, so the outer false->true keyboard
          // transition cannot reveal a newly tapped caret. Wait until WebKit and
          // CM6 have committed the native click selection, then scroll only the
          // editor viewport. This does not prevent the click, rewrite selection,
          // or observe pointerdown, so UIKit keeps long-press and IME ownership.
          globalThis.requestAnimationFrame(() => revealFocusedSelection(view));
          return false;
        },
        paste: (event, view): boolean => {
          const cb = event.clipboardData;
          if (touchInput && cb) {
            const files = pastedTextBeatsFiles(cb) ? [] : clipboardFiles(cb);
            reportMobileNativePasteEvent({ surface: "cm6", clipboard: cb, fileCount: files.length, consumed: files.length > 0 && !!onPasteFilesRef.current });
          }
          return handleComposerPasteEvent(event, view, { touchInput, sessionId, onPasteFiles: onPasteFilesRef.current });
        },
        // Desktop file drop takes the paste path at the drop point. CM6's
        // default would read every dropped file as text into the document.
        // Preventing the default tells a surrounding card drop target that
        // the drop is already attached.
        drop: (event, view): boolean => {
          if (
            touchInput || !onPasteFilesRef.current ||
            !dataTransferCarriesFiles(event.dataTransfer)
          ) return false;
          event.preventDefault();
          const files = clipboardFiles(event.dataTransfer!);
          if (files.length === 0) return true;
          const pos = view.posAtCoords({ x: event.clientX, y: event.clientY });
          if (pos !== null) view.dispatch({ selection: { anchor: pos } });
          view.focus();
          onPasteFilesRef.current(files);
          return true;
        },
        // NOTE: the iOS IME composition "dance" (drop the .cm-scroller translateZ
        // layer on compositionstart, opacity-nudge on update/end, self-heal on
        // blur) lived here ONLY to serve the PWA's translateZ repaint hack — which
        // existed only because the PWA locked the body position:fixed. The native
        // shell runs in normal flow, so there is no repaint bug, no translateZ
        // layer, and nothing to fight: native IME / caret / paste work directly.
        // Removed at the root (PWA mobile path retired). Do NOT re-add.
      }),
      history(),
      placeholderController.extension(placeholderRef.current),
      promptSuggestionExtension(() => onPromptSuggestionDismissRef.current?.()),
      // Monospace + the Zed block-cursor styling only when vim is active (the
      // "code editor" mode); normal chat keeps the prose font. vimExt is already
      // a dep of this memo, so toggling vim rebuilds the theme.
      cmTheme(theme, !!vimExt),
      tokenChipPlugin,
      // Obsidian-style images: token stays on a real `.cm-line`; thumbnail
      // hangs below it. See inlineImages.ts.
      inlineImageField,
      imageAttachments.extension,
      vimImageMode,
      // An image token under the Vim cursor shows its source text.
      ...(vimExt
        ? [vimImageModeSync((view) => vimApiRef.current?.getCM(view) ?? null)]
        : []),
      inlineImageTheme,
      inlineImageTrailingLine,
      ...(touchInput
        ? [mobileEmptyLineCaretRepair, mobileLineBreakCaretTelemetry]
        : []),
      composerInputDebugExtension(touchInput ? "mobile" : "desktop"),
      richtextTelemetryExtension(touchInput ? "mobile" : "desktop", sessionId, sourceMode),
      // CM6 defaults the editable to spellcheck/autocorrect/autocapitalize
      // off. Obsidian turns all three on, and the touch composer's native
      // textarea has them on by default, so promoting a message to CM6 used to
      // silently drop QuickType, autocapitalization and double-space period
      // mid-message. Constant for the editor lifetime: changing attributes
      // later is a reconfigure, which must never span native composition.
      // Desktop keeps OS autocorrect off (WKWebView honors it, unlike
      // Obsidian's Electron) so paths and commands are never rewritten.
      EditorView.contentAttributes.of(
        touchInput
          ? { spellcheck: "true", autocorrect: "on", autocapitalize: "on" }
          : { spellcheck: "true" },
      ),
      ...(touchInput && isAppleTouchDevice(globalThis.navigator ?? {})
        ? [iosLineStartDashRepair]
        : []),
      // Obsidian's EditorSuggest owns Enter/Tab/arrows for as long as its list
      // is on screen. CM6 keeps a stale list visible but disabled while an
      // async `@file` query refreshes, and completionKeymap then lets Enter
      // fall through to a newline (or ArrowDown move the caret). Tab accepts,
      // as it does in Obsidian's link suggest, instead of leaving the editor.
      Prec.highest(keymap.of([
        {
          // Obsidian's Enter picks the highlighted suggestion even while its
          // list refreshes. CM6 cannot accept a disabled list, so accept as
          // soon as the refreshed list arrives (see the update listener).
          key: "Enter",
          run: (view: EditorView): boolean => {
            if (
              completionStatus(view.state) !== "pending" ||
              !completionListVisible(view)
            ) return false;
            acceptCompletionWhenReadyRef.current = true;
            return true;
          },
        },
        ...["ArrowUp", "ArrowDown"].map((key) => ({
          key,
          run: (view: EditorView): boolean =>
            completionStatus(view.state) === "pending" &&
            completionListVisible(view),
        })),
        // Vim Insert completion: Ctrl-n / Ctrl-p walk a visible list. Without
        // a list the chord stays the editor's (macOS next/previous line).
        ...([["Ctrl-n", true], ["Ctrl-p", false]] as const).map(([key, forward]) => ({
          key,
          run: (view: EditorView): boolean =>
            completionListVisible(view) &&
            (moveCompletionSelection(forward)(view) ||
              completionStatus(view.state) === "pending"),
        })),
        {
          // An open suggest list owns Tab; otherwise Tab takes the agent's
          // predicted prompt in an empty editor (never sends it).
          key: "Tab",
          run: (view: EditorView): boolean =>
            acceptCompletion(view) ||
            (completionStatus(view.state) === "pending" &&
              completionListVisible(view)) ||
            acceptPromptSuggestion(view),
        },
        {
          // Escape closes a visible list only. A pending or fully filtered
          // query has nothing on screen, so close it silently and let the
          // same Escape reach Matrix's surface (collapse, discard, stop).
          key: "Escape",
          run: (view: EditorView): boolean => {
            if (completionStatus(view.state) === null) return false;
            const visible = completionListVisible(view);
            closeCompletion(view);
            return visible;
          },
        },
      ])),
      autocompletion({
        override: [
          ...(sessionId ? [fileCompletionSource(sessionId)] : []),
          slashCompletionSource(
            () => commandsRef.current(),
            (command) => {
              selectedSlashCommandRef.current = command;
            },
          ),
        ],
        activateOnTyping: true,
        icons: false,
        aboveCursor,
        optionClass: completionClass,
      }),
      // Modified-Enter chords. Handled as raw DOM events (not a CM keymap) so we
      // get keyUP + the OS auto-repeat flag — needed to tell a send TAP from a
      // long-press FORCE. Plain Enter is untouched here, so the completion picker
      // and newline behaviour fall through to the keymaps below.
      //   ⌘⏎ (send chord): idle → submit instantly on keydown; busy → start a
      //     hold timer, fire force at the threshold, else queue on keyup.
      //   ⌃⏎ / Alt+⏎ (draft chord): save the current text as a draft.
      Prec.highest(
        EditorView.domEventHandlers({
          keydown: (e, view): boolean => {
            // CM6 already withholds key events during composition (and for
            // Safari's post-compositionend Enter), so like Obsidian this
            // handler only checks the live composition state. An idle macOS
            // CJK input source still labels a physical ⌘⏎ as keyCode 229 /
            // `Process` (pitfall #96); that is a chord, not IME input, and
            // treating it as IME fell through to defaultKeymap's Mod-Enter
            // blank line instead of sending.
            const enter = e.key === "Enter" ||
              ((e.key === "Process" || e.keyCode === 229) &&
                (e.code === "Enter" || e.code === "NumpadEnter") &&
                (hasDraftMod(e) || hasSendMod(e)));
            if (
              !enter || e.shiftKey || e.isComposing || view.composing
            ) return false;
            if (hasDraftMod(e) && onSaveDraftRef.current) {
              e.preventDefault();
              onSaveDraftRef.current?.();
              return true;
            }
            if (!hasSendMod(e) || !onSubmitRef.current) return false;
            e.preventDefault();
            if (!holdToForceRef.current) {
              // Idle: instant send. Ignore auto-repeats from a held key.
              if (!e.repeat) onSubmitRef.current?.();
              return true;
            }
            // Busy: the first press arms the long-press timer; repeats are ignored
            // (the timer, not the repeat, decides). Tap vs hold resolves on keyup.
            if (e.repeat) return true;
            forceFired.current = false;
            if (holdTimer.current !== undefined) {
              globalThis.clearTimeout(holdTimer.current);
            }
            holdTimer.current = globalThis.setTimeout(() => {
              holdTimer.current = undefined;
              forceFired.current = true;
              onForceHoldRef.current?.();
            }, 450);
            return true;
          },
          keyup: (e): boolean => {
            // Releasing the chord before the threshold is a TAP → queue. We watch
            // the MODIFIER keyup (Meta/Control), not just Enter: macOS suppresses a
            // key's keyup while ⌘ is held, so the Enter keyup may never arrive — but
            // the ⌘ (Meta) keyup always does. Without this every ⌘⏎ tap would sit
            // until the timer fired and wrongly open the force confirm.
            if (e.key !== "Enter" && e.key !== "Meta" && e.key !== "Control") {
              return false;
            }
            if (holdTimer.current !== undefined) {
              globalThis.clearTimeout(holdTimer.current);
              holdTimer.current = undefined;
              if (!forceFired.current) onSubmitRef.current?.();
            }
            return false;
          },
        }),
      ),
      // Physical-keyboard path: a real `keydown` drives the chain via the keymap.
      Prec.high(keymap.of([
        {
          key: "Backspace",
          run: (view): boolean => view.composing ? false : backspaceChain(view),
        },
        ...(touchInput
          ? [{ key: "Enter", run: moveCaretOffImageLine }]
          : []),
      ])),
      // No `beforeinput` Backspace channel, like Obsidian. CM6 already routes a
      // soft-keyboard Backspace/Enter to keymaps: iOS fires a real keydown that
      // CM6 parks as `pendingIOSKey` and replays into the keymap once the
      // native edit mutates the DOM (Android Chrome: `delayAndroidKey` from
      // beforeinput). Consuming the beforeinput here left that parked key
      // alive, and CM6's 250ms fallback replayed it as a second Backspace:
      // one soft-keyboard press deleted an @-token plus the character before
      // it, and skipped the image ring confirmation (PITFALLS #12, #109).
      // Escape belongs to Vim until it reaches plain Normal mode: Insert exits
      // to Normal, Visual clears its selection, and pending operators/prefixes
      // cancel. Only a later Normal-mode Escape may reach Matrix's active
      // surrounding transaction. With Vim off, Matrix keeps its direct Escape behavior.
      // High precedence keeps the ownership decision ahead of defaultKeymap's
      // clear-selection Escape.
      Prec.high(
        keymap.of([
          {
            key: "Escape",
            run: (view): boolean => {
              const state = vimApiRef.current?.getCM(view)?.state?.vim;
              if (!vimEscapeBelongsToApp(vim ?? false, state)) return false;
              return onEscapeRef.current?.() ?? false;
            },
          },
        ]),
      ),
      // completionKeymap first so Enter/Tab/arrows drive the picker when it's
      // open, falling through to newline/normal editing when it's closed.
      keymap.of([...completionKeymap, ...historyKeymap, ...composerDefaultKeymap]),
      // Markdown live-preview engine (mdlive). Placed AFTER the ⌘⏎/⌃⏎ chord
      // handler (Prec.highest, earlier in this array) so the send/draft chords
      // keep precedence; the engine's own Prec.highest Enter then drives tight-
      // list continuation on a PLAIN Enter. Markdown stays the literal value.
      ...livePreviewExtensions({ sourceMode }),
      ...(vimExt ? [vimExt] : []),
    ],
    [
      theme,
      sessionId,
      placeholderController,
      vim,
      vimExt,
      aboveCursor,
      touchInput,
      sourceMode,
      imageAttachments.extension,
    ],
  );

  const boxSx = useMemo(() => buildComposerEditorBoxSx({
    theme, fill, endInset, flushRightScrollbar, disabled: Boolean(disabled), borderless,
  }), [theme, fill, endInset, flushRightScrollbar, disabled, borderless]);
  const notchSx = useMemo(() => buildComposerNotchSx(theme, Boolean(disabled)), [theme, disabled]);

  // Pixel-exact MUI `OutlinedInput` (no-label, size="small"), replicated rather
  // than wrapped: the editable is a CM `contenteditable`, not an <input>, so we
  // can't hand it to MUI's InputBase. Instead the chrome is an absolutely-
  // positioned `<fieldset>` (MUI's "notched outline" technique) using MUI's own
  // tokens — rest rgba(…,.23), hover text.primary, focus primary.main at 2px —
  // so the 1px→2px focus transition costs no reflow, identical to MUI.
  return (
    <Box
      data-mobile-pager-ignore
      data-mobile-drawer-ignore
      onMouseDown={(e): void => {
        if (e.target === e.currentTarget) {
          e.preventDefault();
          cmRef.current?.view?.focus();
        }
      }}
      sx={boxSx}
    >
      {!borderless && (
        <Box
          component="fieldset"
          aria-hidden="true"
          className="composer-notch"
          sx={notchSx}
        />
      )}
      <CodeMirror
        ref={cmRef}
        onCreateEditor={imageAttachments.onCreateEditor}
        value={ensureTrailingImageLine(value)}
        {...initialComposerSelection(value, initialSelection)}
        onChange={handleChange}
        editable={!disabled}
        autoFocus={autoFocus}
        // `none` disables @uiw's built-in light theme (which paints the editor
        // white); our cmTheme keeps it transparent so it inherits the lavender
        // composer surface — no white box.
        theme="none"
        basicSetup={false}
        extensions={extensions}
        // Fill: height:100% so the editor stretches to the (flex:1) wrapper above,
        // which itself fills the column — the `style` flex:1/minHeight:0 makes the
        // ReactCodeMirror wrapper div participate so .cm-editor's 100% resolves.
        {...(fill
          ? { height: "100%", minHeight: "0" }
          : {
            minHeight: expanded ? expandedHeight : "24px",
            maxHeight: expanded ? expandedHeight : "40vh",
          })}
        style={fill ? { flex: 1, minHeight: 0 } : undefined}
        indentWithTab={false}
      />
    </Box>
  );
}));
