import { Prec, type Extension } from "@codemirror/state";
import {
  Decoration,
  type DecorationSet,
  EditorView,
  ViewPlugin,
  type ViewUpdate,
} from "@codemirror/view";
import { getCM, Vim, vim } from "@replit/codemirror-vim";
import { noteCursorTransition } from "../../composer/cursorMissingTelemetry";
import { registerVimSink } from "./vimSinkInput";
import { VimFocusExit } from "./vimFocusExit";
import { clearImeStatus, setImeCommitted, setImeComposing } from "./imeStatusStore";
import { clearVimMacroRecording, setVimMacroRecording } from "./macroStatusStore";
import { vimCommandKey } from "./vimCommandKey";
import { syncVimCursorOwnership, VIM_NATIVE_CARET_CLASS } from "./vimCursorOwnership";
import { connectVimRegisterController } from "./vimRegister";
import { getVimConfigSource, subscribeVimConfigSource } from "../../vimSetting";
import { parseVimConfig } from "./vimConfig";
import { getInsertEscapeConfig, ImeInsertEscapeTracker } from "./imeInsertEscape";
import { isImeKeyEvent } from "../../imeKey";
import { clearNativeCompositionHold } from "../commands/keyIntent";
import { isBrowserChord, syncNativeInsertCaret } from "../commands/desktopKeyOwnership";
import { DESKTOP_EDITOR_INSERT_EVENT } from "../editorInsert";

/** `␣I`: Enter Insert at the addressed editor's caret. */
const editorInsert = ViewPlugin.define((view) => {
  const onInsert = (event: Event): void => {
    const target = event.target;
    if (event.defaultPrevented || !(target instanceof Node)) return;
    if (!target.contains(view.dom)) return;
    event.preventDefault();
    view.plugin(commandSink)?.requestInsert();
  };
  document.addEventListener(DESKTOP_EDITOR_INSERT_EVENT, onInsert);
  return {
    destroy: () => document.removeEventListener(DESKTOP_EDITOR_INSERT_EVENT, onInsert),
  };
});

/** Replace (do not stack) the user's codemirror-vim mappings. */
function applyUserVimConfig(): void {
  const config = parseVimConfig(getVimConfigSource());
  Vim.mapclear();
  for (const mapping of config.mappings) {
    try {
      if (mapping.recursive) Vim.map(mapping.lhs, mapping.rhs, mapping.mode as string);
      else Vim.noremap(mapping.lhs, mapping.rhs, mapping.mode as string);
    } catch {
      // One unusable line must not keep the rest of the config from loading.
    }
  }
  Vim.setOption("insertModeEscKeysTimeout", config.timeoutMs);
}
applyUserVimConfig();
subscribeVimConfigSource(applyUserVimConfig);

// Share the unnamed register across CM6 and native Vim fields without clipboard reads.
connectVimRegisterController({
  read: () => {
    const reg = Vim.getRegisterController().unnamedRegister;
    return { text: reg.toString(), linewise: reg.linewise };
  },
  write: (text, linewise) => {
    Vim.getRegisterController().pushText(null, "yank", text, linewise);
  },
});

// Structural commands may create a line not yet represented in the DOM.
const STRUCTURAL_INSERT_KEYS = new Set(["o", "O", "s", "S", "C"]);

export function vimMacroRegisterFromMessage(message: string | null | undefined): string | null {
  return /^recording @(.+)$/i.exec(message?.trim() ?? "")?.[1] ?? null;
}

function visualSelectionDecorations(
  view: EditorView,
  visual: boolean,
  linewise: boolean,
): DecorationSet {
  if (!visual) return Decoration.none;
  const ranges = view.state.selection.ranges.flatMap((range) => {
    if (range.empty) return [];
    if (!linewise) {
      return [Decoration.mark({ class: "cm-vim-visual-selection" }).range(range.from, range.to)];
    }
    const lines = [];
    let line = view.state.doc.lineAt(range.from);
    const last = view.state.doc.lineAt(Math.max(range.from, range.to - 1));
    while (line.number <= last.number) {
      lines.push(Decoration.line({ class: "cm-vim-visual-line" }).range(line.from));
      if (line.number === last.number) break;
      line = view.state.doc.line(line.number + 1);
    }
    return lines;
  });
  return Decoration.set(ranges, true);
}

let imeStatusOwner: VimCommandSink | null = null;
function setImeStatusOwner(owner: VimCommandSink): void {
  imeStatusOwner = owner;
}
/**
 * Desktop-only focus and composition owner, one instance per CM6 view.
 * The non-editable sink is the only Normal/Visual keyboard target; the
 * contenteditable keeps its identity for the editor's entire lifetime.
 */
export class VimCommandSink {
  readonly sink: HTMLDivElement;
  private cm: ReturnType<typeof getCM> = null;
  private composing = false;
  private nativeInputEpoch = 0;
  private runningCommand = false;
  private destroyed = false;
  private focusFrame: number | null = null;
  private modeHandler: (() => void) | null = null;
  private readonly focusExit: VimFocusExit;
  private originalOpenDialog: NonNullable<ReturnType<typeof getCM>>["openDialog"] | null = null;
  private readonly imeEscape = new ImeInsertEscapeTracker();
  private imeAnchor: { from: number; tailLen: number; replaced: string } | null = null;
  private pendingImeEscape: {
    anchor: { from: number; tailLen: number; replaced: string };
    committedData: string;
    retried: boolean;
    abortTimer: number | null;
    timer: number | null;
  } | null = null;

  constructor(readonly view: EditorView) {
    this.focusExit = new VimFocusExit(
      view,
      () => this.compositionActive,
      (preserveMode) => {
        this.clearOwnedImeStatus();
        this.normalizeVimState(preserveMode);
      },
    );
    this.sink = view.dom.ownerDocument.createElement("div");
    this.sink.tabIndex = 0;
    this.sink.setAttribute("role", "application");
    this.sink.setAttribute("aria-label", "Vim Normal mode command input");
    this.sink.setAttribute("data-vim-command-sink", "");
    this.sink.dataset.vimMode = "normal";
    Object.assign(this.sink.style, {
      height: "1px",
      opacity: "0",
      overflow: "hidden",
      pointerEvents: "none",
      position: "absolute",
      width: "1px",
    });
    registerVimSink(this.sink, () => {
      const input = this.cm?.state?.vim?.inputState as
        | { operator?: unknown; keyBuffer?: unknown; selectedCharacter?: unknown }
        | undefined;
      const buffer = input?.keyBuffer as string | readonly string[] | undefined;
      return Boolean(input?.operator) || (buffer?.length ?? 0) > 0;
    });
    this.sink.addEventListener("focus", this.onSinkFocus);
    this.sink.addEventListener("blur", this.onSinkBlur);
    this.sink.addEventListener("keydown", this.onKeyDown);
    // The first native IME key can precede compositionstart.
    view.contentDOM.addEventListener("keydown", this.onContentKeyDown, true);
    view.contentDOM.addEventListener("beforeinput", this.onBeforeInput, true);
    view.contentDOM.addEventListener("focus", this.onContentFocus);
    view.dom.addEventListener("mousedown", this.onMouseDown);
    view.dom.addEventListener("focusout", this.onFocusOut);
    view.dom.append(this.sink);
    this.connect();
    queueMicrotask(() => this.connect());
  }

  update(): void {
    if (!this.cm) this.connect();
  }

  destroy(): void {
    this.destroyed = true;
    this.focusExit.destroy();
    this.clearOwnedImeStatus();
    if (!this.compositionActive) this.normalizeVimState();
    const pending = this.pendingImeEscape;
    if (pending?.abortTimer != null) globalThis.clearTimeout(pending.abortTimer);
    if (pending?.timer != null) globalThis.clearTimeout(pending.timer);
    this.pendingImeEscape = null;
    if (this.cm && this.modeHandler) {
      this.cm.off?.("vim-mode-change", this.modeHandler);
    }
    if (this.focusFrame !== null) cancelAnimationFrame(this.focusFrame);
    this.sink.removeEventListener("focus", this.onSinkFocus);
    this.sink.removeEventListener("blur", this.onSinkBlur);
    this.sink.removeEventListener("keydown", this.onKeyDown);
    this.view.contentDOM.removeEventListener("keydown", this.onContentKeyDown, true);
    this.view.contentDOM.removeEventListener("beforeinput", this.onBeforeInput, true);
    this.view.contentDOM.removeEventListener("focus", this.onContentFocus);
    this.view.dom.removeEventListener("mousedown", this.onMouseDown);
    this.view.dom.removeEventListener("focusout", this.onFocusOut);
    if (this.cm && this.originalOpenDialog) {
      this.cm.openDialog = this.originalOpenDialog;
    }
    this.view.dom.classList.remove("cm-vim-command-focused");
    syncVimCursorOwnership(this.view.dom, false);
    this.sink.remove();
  }

  private connect(): void {
    if (this.cm || this.destroyed) return;
    this.cm = getCM(this.view);
    if (!this.cm) return;
    this.installMacroStatusBridge();
    this.modeHandler = (): void => this.syncFocusToMode();
    this.cm.on?.("vim-mode-change", this.modeHandler);
    this.publishCursorOwner();
    if (!this.compositionActive) this.syncFocusToMode();
  }

  private installMacroStatusBridge(): void {
    if (!this.cm || this.originalOpenDialog) return;
    const original = this.cm.openDialog.bind(this.cm);
    this.originalOpenDialog = original;
    this.cm.openDialog = (template, callback, options) => {
      const register = vimMacroRegisterFromMessage(template.textContent);
      if (!register) return original(template, callback, options);
      const stop = (): void => {
        Vim.getVimGlobalState_().macroModeState.exitMacroRecordMode();
      };
      setVimMacroRecording(register, stop);
      return (): void => clearVimMacroRecording(register);
    };
  }

  private clearVimInsertKeyBuffer(): void {
    const inputState = this.cm?.state?.vim?.inputState as
      | { keyBuffer?: string[]; changeQueue?: unknown }
      | undefined;
    if (inputState?.keyBuffer) inputState.keyBuffer.length = 0;
    if (inputState && "changeQueue" in inputState) inputState.changeQueue = undefined;
  }

  private normalizeVimState(preserveMode = false): void {
    if (this.compositionActive) return;
    this.imeEscape.reset();
    this.imeAnchor = null;
    const macro = Vim.getVimGlobalState_().macroModeState;
    if (macro.isRecording) macro.exitMacroRecordMode();
    clearVimMacroRecording();
    if (!this.cm?.state?.vim) return;
    const state = this.cm.state.vim;
    const inputState = state.inputState as
      | { operator?: unknown; keyBuffer?: string[]; changeQueue?: unknown }
      | undefined;
    if (preserveMode && state.insertMode) {
      // Preserve Insert, but not a partial jj prefix across region hops.
      this.clearVimInsertKeyBuffer();
      return;
    }
    const partialCommand =
      Boolean(inputState?.operator) || (inputState?.keyBuffer?.length ?? 0) > 0;
    if (partialCommand || (!preserveMode && (state.insertMode || state.visualMode))) {
      Vim.handleKey(this.cm, "<Esc>", "user");
    }
  }

  private get active(): Element | null {
    return this.view.root.activeElement;
  }

  private get insertMode(): boolean {
    return !!this.cm?.state.vim?.insertMode;
  }

  private get compositionActive(): boolean {
    return this.composing || this.view.compositionStarted || this.view.composing;
  }

  private publishCursorOwner(): void {
    const mode = this.insertMode ? "insert" : this.cm?.state.vim?.visualMode ? "visual" : "normal";
    if (mode !== this.sink.dataset.vimMode) noteCursorTransition(this.view, "mode_change");
    this.sink.dataset.vimMode = mode;
    syncVimCursorOwnership(this.view.dom, this.insertMode || this.compositionActive);
  }

  private syncFocusToMode(): void {
    if (!this.composing && !this.pendingImeEscape) {
      this.imeEscape.reset();
      this.imeAnchor = null;
    }
    // Vim signals Insert before its final selection; defer only the focus
    // transfer until the sink command returns in this same keydown.
    this.publishCursorOwner();
    if (this.runningCommand || this.destroyed) return;
    if (this.insertMode) this.focusEditorCaret();
    else {
      this.onNativeInput();
      this.focusSinkIfNormal();
      if (this.compositionActive && this.active === this.sink) {
        this.finishNativeComposition();
        this.publishCursorOwner();
        this.clearNativeSelection();
      }
    }
  }

  private runCommand(run: () => void, structural = false): void {
    this.runningCommand = true;
    try {
      run();
    } finally {
      this.runningCommand = false;
      this.syncFocusToMode();
    }
    if (structural && this.canRepairCaret(this.nativeInputEpoch))
      this.scheduleNativeCaretStabilization();
  }

  requestInsert(): void {
    if (!this.cm) this.connect();
    if (!this.cm || this.focusExit.nativeInputHeld || this.pendingImeEscape) return;
    if (this.insertMode) {
      if (this.active !== this.view.contentDOM) this.view.focus();
      return;
    }
    this.sink.focus({ preventScroll: true });
    this.enterInsert();
  }

  private enterInsert(): void {
    const cm = this.cm;
    if (!cm || this.insertMode) return;
    this.runCommand(() => {
      // Visual/operator-pending would interpret i as part of a command.
      Vim.handleKey(cm, "<Esc>", "user");
      Vim.handleKey(cm, "i", "user");
    });
  }

  private focusEditorCaret(): void {
    this.view.dom.classList.remove("cm-vim-command-focused");
    // Never rewrite native IME Selection or steal focus from another region
    // or Vim's command-line input.
    if (this.compositionActive || this.pendingImeEscape || this.active !== this.sink) return;
    this.view.focus(); // CM6 resolves selection against the current document.
    if (!syncNativeInsertCaret(this.view)) this.scheduleNativeCaretStabilization();
  }

  private canRepairCaret(epoch: number): boolean {
    return (
      !this.destroyed &&
      epoch === this.nativeInputEpoch &&
      this.insertMode &&
      this.active === this.view.contentDOM &&
      !this.focusExit.nativeInputHeld &&
      !this.pendingImeEscape
    );
  }

  private scheduleNativeCaretStabilization(attempt = 0, epoch = this.nativeInputEpoch): void {
    if (this.focusFrame !== null) cancelAnimationFrame(this.focusFrame);
    this.focusFrame = requestAnimationFrame(() => {
      this.focusFrame = null;
      if (!this.canRepairCaret(epoch)) return;
      // A structural command may create a line that isn't represented in the
      // DOM yet. Retry only after layout, and never past another native key,
      // beforeinput, composition, or focus change.
      this.view.requestMeasure({
        read: () => this.view.state.selection.main.head,
        write: (head) => {
          if (!this.canRepairCaret(epoch) || head !== this.view.state.selection.main.head) return;
          if (!syncNativeInsertCaret(this.view) && attempt < 2)
            this.scheduleNativeCaretStabilization(attempt + 1, epoch);
        },
      });
    });
  }

  clearNativeSelection(): void {
    if (this.active !== this.sink || this.compositionActive) return;
    const selection = this.view.dom.ownerDocument.getSelection();
    // macOS can follow a stale editable Selection despite sink focus.
    if (
      selection &&
      (this.view.contentDOM.contains(selection.anchorNode) ||
        this.view.contentDOM.contains(selection.focusNode))
    )
      selection.removeAllRanges();
  }

  private focusSinkIfNormal(): void {
    if (!this.cm || this.insertMode || this.runningCommand || this.destroyed) return;
    if (this.active === this.view.contentDOM) {
      this.sink.focus({ preventScroll: true });
    }
    if (this.active === this.sink) {
      this.view.dom.classList.add("cm-vim-command-focused");
      this.clearNativeSelection();
    }
  }

  private readonly onKeyDown = (event: KeyboardEvent): void => {
    if (event.defaultPrevented) return;
    if (this.pendingImeEscape) this.finalizeImeEscape();
    if (!this.cm) this.connect();
    const cm = this.cm;
    // A non-editable sink can receive Process/229/isComposing from an idle
    // CJK input source. Only the real composition lifecycle suspends commands.
    if (!cm || this.insertMode || this.compositionActive) return;
    const region = this.view.dom.closest<HTMLElement>("[data-desktop-region]");
    if (region && region.dataset.desktopFocused !== "true") return;
    if (isBrowserChord(event, { normal: true })) return;
    const key = vimCommandKey(event);
    if (!key) return;
    event.preventDefault();
    event.stopPropagation();

    const wasVisual = !!cm.state.vim?.visualMode;
    const changing = cm.state.vim?.inputState?.operator === "change";
    // Never pre-focus: the key may be remapped or move the logical caret.
    this.runCommand(
      () => Vim.handleKey(cm, key, "user"),
      STRUCTURAL_INSERT_KEYS.has(key) || wasVisual || changing,
    );
  };

  private readonly onContentFocus = (): void => {
    if (!this.cm) this.connect();
    // Raw CM6 focus reconciles ownership here, never in a microtask or
    // delayed focusChanged notification.
    if (this.compositionActive) {
      this.compositionStart();
    } else if (this.insertMode) {
      if (!this.focusExit.nativeInputHeld && !this.focusExit.awaitingNativeFocus)
        syncNativeInsertCaret(this.view);
    } else {
      this.focusSinkIfNormal();
    }
  };

  private readonly onMouseDown = (event: MouseEvent): void => {
    // CM6's mouse-selection handler can blur the sink it sees immediately
    // after focusing contentDOM. Let its selection run, then finish the
    // handoff in the very same mousedown, without a delayed refocus.
    if (
      !this.insertMode &&
      !this.compositionActive &&
      event.target instanceof Node &&
      this.view.contentDOM.contains(event.target)
    ) {
      if (this.active === this.view.dom.ownerDocument.body)
        this.sink.focus({ preventScroll: true });
      this.focusSinkIfNormal();
    }
  };

  private captureDocAnchor(): { from: number; tailLen: number; replaced: string } {
    const sel = this.view.state.selection.main;
    return {
      from: sel.from,
      tailLen: this.view.state.doc.length - sel.to,
      replaced: this.view.state.sliceDoc(sel.from, sel.to),
    };
  }

  private beginImeEscapeAbort(): void {
    if (this.pendingImeEscape) return;
    const anchor = this.imeAnchor ?? this.captureDocAnchor();
    this.imeAnchor = null;
    // Blur outside SetComposition, or Chromium can refocus during beforeinput/input.
    const pending = {
      anchor,
      committedData: "",
      retried: false,
      abortTimer: null as number | null,
      timer: globalThis.setTimeout(() => this.finalizeImeEscape(), 180),
    };
    this.pendingImeEscape = pending;
    pending.abortTimer = globalThis.setTimeout(() => {
      pending.abortTimer = null;
      if (this.pendingImeEscape !== pending || !this.view.dom.isConnected) return;
      this.focusAbortSink();
      // A real blur commit may have queued CM6's DOM flush. Finish after that
      // microtask, before the next Normal key can see the focused sink.
      queueMicrotask(() => {
        if (this.pendingImeEscape === pending && !this.compositionActive) this.finalizeImeEscape();
      });
    }, 0);
  }

  private scheduleImeEscapeFinalize(): void {
    const pending = this.pendingImeEscape;
    if (!pending) return;
    if (pending.timer !== null) globalThis.clearTimeout(pending.timer);
    pending.timer = globalThis.setTimeout(() => this.finalizeImeEscape(), 0);
  }

  private focusAbortSink(): void {
    const region = this.view.dom.closest<HTMLElement>("[data-desktop-region]");
    // Recover a candidate-window BODY blur only in the still-owned region.
    if (
      this.active === this.view.contentDOM ||
      (this.active === this.view.dom.ownerDocument.body &&
        region?.dataset.desktopFocused === "true")
    )
      this.sink.focus({ preventScroll: true });
  }

  private finishNativeComposition(): void {
    this.focusAbortSink();
    if (this.compositionActive)
      this.view.contentDOM.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true }));
  }

  private finalizeImeEscape(): void {
    const pending = this.pendingImeEscape;
    if (!pending || this.destroyed) return;
    // Finish the native context before restoring the slice or publishing
    // Normal, even if the IME omitted compositionend. Never detach contentDOM.
    this.finishNativeComposition();
    this.clearNativeSelection();
    if (pending.abortTimer !== null) globalThis.clearTimeout(pending.abortTimer);
    if (pending.timer !== null) globalThis.clearTimeout(pending.timer);
    const deleteTo = this.view.state.doc.length - pending.anchor.tailLen;
    if (
      !pending.retried &&
      pending.committedData.length > 0 &&
      deleteTo === pending.anchor.from &&
      pending.anchor.replaced.length === 0
    ) {
      pending.retried = true;
      requestAnimationFrame(() => {
        if (this.pendingImeEscape === pending) this.finalizeImeEscape();
      });
      return;
    }
    this.pendingImeEscape = null;
    this.imeEscape.reset();
    this.imeAnchor = null;
    this.composing = false;
    this.focusExit.abort();
    if (deleteTo >= pending.anchor.from && deleteTo <= this.view.state.doc.length) {
      this.view.dispatch({
        changes: { from: pending.anchor.from, to: deleteTo, insert: pending.anchor.replaced },
        selection: { anchor: pending.anchor.from + pending.anchor.replaced.length },
        userEvent: "input",
      });
    }
    if (!this.cm) this.connect();
    if (this.cm && this.insertMode) Vim.handleKey(this.cm, "<Esc>", "user");
    this.clearOwnedImeStatus();
    clearNativeCompositionHold();
    this.syncFocusToMode();
  }

  private readonly onContentKeyDown = (event: KeyboardEvent): void => {
    this.onNativeInput();
    if (!this.cm) this.connect();
    if (!this.insertMode) {
      if (this.compositionActive) this.compositionStart();
      else {
        // Defensive fence for an already-targeted key on stale editable focus.
        // Route the physical stroke to Vim and keep CM6's text pipeline out.
        this.focusSinkIfNormal();
        this.onKeyDown(event);
        if (vimCommandKey(event) && !isBrowserChord(event, { normal: true }))
          event.preventDefault();
        if (event.defaultPrevented) event.stopImmediatePropagation();
        return;
      }
    }
    if (!this.insertMode || this.pendingImeEscape) return;
    // Clear codemirror-vim's jj prefix across native composition boundaries.
    if (this.composing || isImeKeyEvent(event)) this.clearVimInsertKeyBuffer();
    const { sequences, timeoutMs } = getInsertEscapeConfig();
    const action = this.imeEscape.onKeyDown(event, this.composing, sequences, timeoutMs);
    if (action === "arm") {
      if (!this.composing || !this.imeAnchor) this.imeAnchor = this.captureDocAnchor();
    } else if (action === "escape") {
      event.preventDefault();
      event.stopImmediatePropagation();
      this.beginImeEscapeAbort();
    }
  };

  private readonly onBeforeInput = (event: InputEvent): void => {
    this.onNativeInput();
    if (
      event.isComposing ||
      event.inputType === "insertCompositionText" ||
      event.inputType === "deleteCompositionText"
    ) {
      this.compositionStart();
    } else if (!this.insertMode && event.inputType === "insertText") {
      event.preventDefault();
      this.focusSinkIfNormal();
    }
  };

  private clearOwnedImeStatus(): void {
    if (imeStatusOwner !== this) return;
    imeStatusOwner = null;
    clearImeStatus();
  }

  compositionStart(): void {
    this.onNativeInput();
    if (this.composing) return;
    this.composing = true;
    this.focusExit.compositionStart();
    if (!this.cm) this.connect();
    const autoInsert = !!this.cm && !this.insertMode;
    setImeStatusOwner(this);
    setImeComposing(autoInsert);
    // A composition delivered to this editable is stronger evidence of its
    // owner than data-desktop-focused (which React/region sync can lag).
    // Do not refocus or repair native Selection after the IME has started.
    if (autoInsert) this.enterInsert();
    this.clearVimInsertKeyBuffer();
    if (this.pendingImeEscape) return;
    if (this.imeEscape.onCompositionStart()) {
      if (!this.imeAnchor) this.imeAnchor = this.captureDocAnchor();
    } else {
      this.imeAnchor = null;
    }
  }

  compositionUpdate(data: string): void {
    if (!this.composing) this.compositionStart();
    if (!this.insertMode || this.pendingImeEscape) return;
    const { sequences, timeoutMs } = getInsertEscapeConfig();
    if (this.imeEscape.onCompositionUpdate(data, sequences, timeoutMs) === "escape") {
      this.beginImeEscapeAbort();
    }
  }

  compositionEnd(data: string): void {
    if (!this.composing && !this.pendingImeEscape) {
      if (!this.insertMode && this.active === this.sink) clearNativeCompositionHold();
      return;
    }
    this.composing = false;
    this.clearVimInsertKeyBuffer();
    this.imeEscape.onCompositionEnd();
    if (this.pendingImeEscape) {
      this.pendingImeEscape.committedData = data;
      this.scheduleImeEscapeFinalize();
      return;
    }
    this.imeAnchor = null;
    this.focusExit.compositionEnd();
    if (imeStatusOwner === this) setImeCommitted();
    if (this.insertMode && this.active === this.sink) {
      const epoch = this.nativeInputEpoch;
      queueMicrotask(() => {
        if (epoch === this.nativeInputEpoch && !this.destroyed) this.syncFocusToMode();
      });
    }
  }

  private readonly onNativeInput = (): void => {
    this.nativeInputEpoch++;
    if (this.focusFrame !== null) {
      cancelAnimationFrame(this.focusFrame);
      this.focusFrame = null;
    }
  };

  private readonly onFocusOut = (): void => {
    this.onNativeInput();
    this.focusExit.focusOut();
  };

  private readonly onSinkFocus = (): void => {
    if (!this.cm) this.connect();
    if (this.insertMode) {
      this.focusEditorCaret();
    } else {
      this.focusSinkIfNormal();
    }
  };

  private readonly onSinkBlur = (): void => {
    this.view.dom.classList.remove("cm-vim-command-focused");
  };
}

const commandSink = ViewPlugin.fromClass(VimCommandSink);
// CM6 owns the root class attribute and rewrites it on focus/layout updates.
// Keep the synchronous cursor-owner classes in that attribute computation.
const cursorAttributes = EditorView.editorAttributes.of((view) => ({
  "data-vim-empty": view.state.doc.length === 0 ? "true" : "false",
  class:
    getCM(view)?.state.vim?.insertMode || view.compositionStarted
      ? VIM_NATIVE_CARET_CLASS
      : view.root.activeElement === view.plugin(commandSink)?.sink
        ? "cm-vim-command-focused"
        : "",
}));
const clearPointerSelection = EditorView.updateListener.of((update) => {
  if (update.selectionSet) update.view.plugin(commandSink)?.clearNativeSelection();
});
const autoInsert = Prec.highest(
  EditorView.domEventHandlers({
    compositionstart: (_event, view) => {
      view.plugin(commandSink)?.compositionStart();
      return false;
    },
    compositionupdate: (event, view) => {
      view.plugin(commandSink)?.compositionUpdate(event.data ?? "");
      return false;
    },
    compositionend: (event, view) => {
      view.plugin(commandSink)?.compositionEnd(event.data ?? "");
      return false;
    },
  }),
);

export function createImeAutoInsertVim(): {
  extension: Extension;
  getCM: typeof getCM;
} {
  // Paint Visual ranges without drawSelection(), which breaks the native IME caret.
  const visualSelection = ViewPlugin.fromClass(
    class {
      decorations: DecorationSet;
      private cm: ReturnType<typeof getCM> = null;
      private visual = false;
      private linewise = false;
      private modeHandler: ((event: { mode?: string }) => void) | null = null;

      constructor(readonly view: EditorView) {
        this.decorations = Decoration.none;
        queueMicrotask(() => this.connect());
      }

      update(update: ViewUpdate): void {
        if (!this.cm) this.connect();
        if (update.selectionSet || update.docChanged) {
          this.linewise = !!this.cm?.state?.vim?.visualLine;
          this.decorations = visualSelectionDecorations(update.view, this.visual, this.linewise);
        }
      }

      destroy(): void {
        if (this.cm && this.modeHandler) this.cm.off?.("vim-mode-change", this.modeHandler);
      }

      private connect(): void {
        if (this.cm) return;
        this.cm = getCM(this.view);
        if (!this.cm) return;
        this.visual = !!this.cm.state?.vim?.visualMode;
        this.linewise = !!this.cm.state?.vim?.visualLine;
        this.decorations = visualSelectionDecorations(this.view, this.visual, this.linewise);
        this.modeHandler = (event): void => {
          this.visual = event.mode === "visual";
          this.linewise = !!this.cm?.state?.vim?.visualLine;
          this.decorations = visualSelectionDecorations(this.view, this.visual, this.linewise);
          // The mode can change without a document/selection transaction (plain
          // `v` at a caret). An empty dispatch asks CM6 to read the new plugin
          // decorations without moving focus or native Selection.
          queueMicrotask(() => {
            if (this.view.dom.isConnected) this.view.dispatch({});
          });
        };
        this.cm.on?.("vim-mode-change", this.modeHandler);
      }
    },
    {
      decorations: (plugin) => plugin.decorations,
    },
  );

  return {
    extension: [
      autoInsert,
      vim(),
      commandSink,
      cursorAttributes,
      clearPointerSelection,
      visualSelection,
      editorInsert,
    ],
    getCM,
  };
}
