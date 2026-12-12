// Vim for every native Desktop text field (FOCUS.md "Vim in text fields"),
// when the Vim setting is on. CodeMirror editors run the full Vim; titles,
// names, searches and other `<input>`/`<textarea>` fields get this compact
// one from the same physical keys:
//
//   Insert  the field types; `Esc`/`Ctrl-[` enters Normal (cursor steps left).
//   Normal  the field is read-only, so an input method cannot start marked
//           text, and its one-character selection is the block cursor.
//           Motions h l 0 ^ $ w b e W B E f F t T ; , (j k gg G in a
//           textarea); edits x X D C s S r ~ p P, operators d c y with a
//           motion or doubled (dd cc yy), u / Ctrl-R; i a I A insert.
//
// Keys a single-line field cannot use (j, k, Space, Enter, Tab, Esc, and
// digits, `[`, `]`, `g`, `G` inside a dialog) pass through untouched, so the
// surrounding surface keeps its grammar: the dialog moves rows, the leader
// arms, the Draft title returns to its body.

import { useEffect, useState } from "react";
import { getVimSetting } from "../../vimSetting";
import { InsertEscapeMatcher } from "./vimConfig";
import {
  getInsertEscapeConfig,
  ImeInsertEscapeTracker,
} from "./imeInsertEscape";
import { clearNativeCompositionHold } from "../commands/keyIntent";
import { workspaceCommandKey } from "../commands/workspaceCommandKey";
import { readVimRegister, writeVimRegister } from "./vimRegister";
import {
  findChar,
  firstNonBlank,
  graphemeStart,
  nextGrapheme,
  previousGrapheme,
  lineEnd,
  lineRange,
  lineStart,
  normalClamp,
  operatorRange,
  removeRange,
  verticalMove,
  type VimRange,
  type VimText,
  wordBackward,
  wordEnd,
  wordForward,
} from "./inputVimEdit";

type Field = HTMLInputElement | HTMLTextAreaElement;

const MODE = "data-vim-input-mode";
/** This layer, not the app, made the field read-only. */
const OWNED_READONLY = "data-vim-readonly";
const TEXT_TYPES = new Set(["", "text", "search", "url", "email", "tel"]);

interface FieldState {
  undo: VimText[];
  redo: VimText[];
  insertStart: VimText | null;
  /** A started command: `d`, `c`, `y`, `f`, `dt`, `r`, `g`, … */
  pending: string;
  lastFind: { kind: "f" | "F" | "t" | "T"; char: string } | null;
}

interface FieldImeAnchor {
  readonly value: string;
  readonly from: number;
}
interface PendingFieldImeEscape {
  readonly anchor: FieldImeAnchor;
  abortTimer: number | null;
  timer: number | null;
}

const states = new WeakMap<Field, FieldState>();
const escapeMatchers = new WeakMap<Field, InsertEscapeMatcher>();
const imeTrackers = new WeakMap<Field, ImeInsertEscapeTracker>();
const imeAnchors = new WeakMap<Field, FieldImeAnchor>();
const pendingImeEscapes = new WeakMap<Field, PendingFieldImeEscape>();
const composingFields = new WeakSet<Field>();
let suppressBlurField: Field | null = null;
const modeListeners = new Set<() => void>();

function notifyInputVimMode(): void {
  for (const listener of modeListeners) listener();
}

/** Notify UI hints when any inputVim field transitions between Insert and Normal. */
export function subscribeInputVimMode(listener: () => void): () => void {
  modeListeners.add(listener);
  return () => modeListeners.delete(listener);
}

function imeTracker(field: Field): ImeInsertEscapeTracker {
  let tracker = imeTrackers.get(field);
  if (!tracker) {
    tracker = new ImeInsertEscapeTracker();
    imeTrackers.set(field, tracker);
  }
  return tracker;
}

function finalizeFieldImeEscape(field: Field): void {
  const pending = pendingImeEscapes.get(field);
  if (!pending) return;
  const abortPending = pending.abortTimer !== null;
  if (pending.abortTimer !== null) globalThis.clearTimeout(pending.abortTimer);
  if (pending.timer !== null) globalThis.clearTimeout(pending.timer);
  pendingImeEscapes.delete(field);
  imeAnchors.delete(field);
  imeTrackers.get(field)?.reset();
  composingFields.delete(field);
  if (!field.isConnected) return;
  const ownsFocus = document.activeElement === field || document.activeElement === document.body;
  if (abortPending && ownsFocus) {
    suppressBlurField = field;
    if (!field.readOnly) {
      field.setAttribute(OWNED_READONLY, "");
      field.readOnly = true;
    }
    field.blur();
    field.focus({ preventScroll: true });
    suppressBlurField = null;
  }
  setValue(field, pending.anchor.value);
  const at = pending.anchor.from;
  enterInputNormal(
    field,
    at > lineStart(pending.anchor.value, at) ? at - 1 : at,
  );
  clearNativeCompositionHold();
  if (ownsFocus && document.activeElement !== field) {
    field.focus({ preventScroll: true });
  }
}

function abortFieldImeForEscape(field: Field): void {
  if (pendingImeEscapes.has(field)) return;
  const anchor = imeAnchors.get(field) ?? {
    value: field.value,
    from: field.selectionStart ?? 0,
  };
  imeAnchors.delete(field);
  const pending: PendingFieldImeEscape = {
    anchor,
    abortTimer: null,
    timer: globalThis.setTimeout(() => finalizeFieldImeEscape(field), 180),
  };
  pendingImeEscapes.set(field, pending);
  pending.abortTimer = globalThis.setTimeout(() => {
    pending.abortTimer = null;
    if (pendingImeEscapes.get(field) !== pending || !field.isConnected) return;
    suppressBlurField = field;
    if (!field.readOnly) {
      field.setAttribute(OWNED_READONLY, "");
      field.readOnly = true;
    }
    field.blur();
    field.focus({ preventScroll: true });
    suppressBlurField = null;
  }, 0);
}

function escapeMatcher(field: Field): InsertEscapeMatcher {
  let matcher = escapeMatchers.get(field);
  if (!matcher) {
    matcher = new InsertEscapeMatcher();
    escapeMatchers.set(field, matcher);
  }
  return matcher;
}

/** A printable key the field is about to insert itself (no IME, no chord). */
function typedCharacter(event: KeyboardEvent): string | null {
  if (event.isComposing || event.keyCode === 229) return null;
  if (event.ctrlKey || event.metaKey || event.altKey) return null;
  return event.key.length === 1 ? event.key : null;
}

function state(field: Field): FieldState {
  let current = states.get(field);
  if (!current) {
    current = { undo: [], redo: [], insertStart: null, pending: "", lastFind: null };
    states.set(field, current);
  }
  return current;
}

/** A field this layer drives: a plain text input or textarea, Vim on. */
export function inputVimField(target: EventTarget | null): Field | null {
  if (!getVimSetting()) return null;
  const field = target instanceof HTMLInputElement
    ? (TEXT_TYPES.has(target.getAttribute("type") ?? "") ? target : null)
    : target instanceof HTMLTextAreaElement
    ? target
    : null;
  if (!field || field.disabled) return null;
  if (field.readOnly && !field.hasAttribute(OWNED_READONLY)) return null;
  if (field.closest(".cm-editor, [data-desktop-vim='off']")) return null;
  return field;
}

export function isInputVimNormal(target: EventTarget | null): boolean {
  return target instanceof Element && target.getAttribute(MODE) === "normal";
}

function snapshot(field: Field): VimText {
  return { value: field.value, cursor: field.selectionStart ?? 0 };
}

function setValue(field: Field, value: string): void {
  if (field.value === value) return;
  const setter = Object.getOwnPropertyDescriptor(
    Object.getPrototypeOf(field) as object,
    "value",
  )?.set;
  setter?.call(field, value);
  // React's onChange listens for `input`; the prototype setter keeps its
  // value tracker from swallowing the change.
  field.dispatchEvent(new Event("input", { bubbles: true }));
}

function place(field: Field, cursor: number): void {
  const value = field.value;
  const at = value.length === 0 ? 0 : normalClamp(value, cursor);
  const end = value.length === 0 || value[at] === "\n" ? at : nextGrapheme(value, at);
  field.setSelectionRange(at, end, "forward");
}

function cursorOf(field: Field): number {
  return graphemeStart(field.value, field.selectionStart ?? 0);
}

/** Enter Normal on `field`, the cursor on `cursor` (default: where it is). */
export function enterInputNormal(field: Field, cursor?: number): void {
  escapeMatcher(field).reset();
  imeTrackers.get(field)?.reset();
  imeAnchors.delete(field);
  const current = state(field);
  if (
    field.getAttribute(MODE) !== "normal" && current.insertStart &&
    current.insertStart.value !== field.value
  ) {
    current.undo.push(current.insertStart);
    current.redo = [];
  }
  current.insertStart = null;
  current.pending = "";
  if (!field.readOnly) {
    field.setAttribute(OWNED_READONLY, "");
    field.readOnly = true;
  }
  field.setAttribute(MODE, "normal");
  place(field, cursor ?? cursorOf(field));
  notifyInputVimMode();
}

/** Enter Insert with the caret at `at`. */
export function enterInputInsert(field: Field, at: number): void {
  escapeMatcher(field).reset();
  imeTrackers.get(field)?.reset();
  imeAnchors.delete(field);
  const current = state(field);
  current.insertStart = snapshot(field);
  current.pending = "";
  if (field.hasAttribute(OWNED_READONLY)) {
    field.readOnly = false;
    field.removeAttribute(OWNED_READONLY);
  }
  field.setAttribute(MODE, "insert");
  const caret = graphemeStart(field.value, at);
  field.setSelectionRange(caret, caret);
  notifyInputVimMode();
}

function edit(field: Field, value: string, cursor: number): void {
  const current = state(field);
  current.undo.push(snapshot(field));
  current.redo = [];
  setValue(field, value);
  place(field, cursor);
}

function yank(text: string, linewise = false): void {
  writeVimRegister(text, linewise);
  void globalThis.navigator?.clipboard?.writeText(text).catch(() => {});
}

function pasteRegister(
  field: Field,
  key: "p" | "P",
  value: string,
  pos: number,
  multiline: boolean,
): void {
  const reg = readVimRegister();
  if (!reg.text) return;
  if (reg.linewise && multiline) {
    const at = key === "p" ? lineEnd(value, pos) : lineStart(value, pos);
    const text = key === "p" ? `\n${reg.text}` : `${reg.text}\n`;
    edit(field, value.slice(0, at) + text + value.slice(at), key === "p" ? at + 1 : at);
    return;
  }
  const at = key === "p" && value[pos] !== "\n" ? nextGrapheme(value, pos) : pos;
  edit(field, value.slice(0, at) + reg.text + value.slice(at), at + reg.text.length - 1);
}

function motionTarget(
  field: Field,
  pos: number,
  key: string,
): number | null {
  const value = field.value;
  switch (key) {
    case "h":
    case "ArrowLeft":
      return Math.max(lineStart(value, pos), previousGrapheme(value, pos));
    case "l":
    case "ArrowRight":
      return normalClamp(value, Math.min(lineEnd(value, pos), nextGrapheme(value, pos)));
    case "0":
    case "Home":
      return lineStart(value, pos);
    case "^":
      return firstNonBlank(value, pos);
    case "$":
    case "End":
      return normalClamp(value, lineEnd(value, pos));
    case "w":
    case "W":
      return wordForward(value, pos, key === "W");
    case "b":
    case "B":
      return wordBackward(value, pos, key === "B");
    case "e":
    case "E":
      return wordEnd(value, pos, key === "E");
    default:
      return null;
  }
}

/** The character a key types, for `f`/`r` arguments. */
function argument(event: KeyboardEvent): string | null {
  if (event.key && nextGrapheme(event.key, 0) === event.key.length) return event.key;
  const physical = workspaceCommandKey(event);
  if (physical.length === 1) return physical;
  const digit = /^Digit(\d)$/.exec(event.code)?.[1];
  return digit ?? null;
}

const PASS_ALWAYS = new Set(["Escape", "Enter", "Tab", " ", "ArrowUp", "ArrowDown"]);
const PASS_IN_DIALOG = new Set(["1", "2", "3", "4", "5", "6", "7", "8", "9", "[", "]", "g", "G"]);

/**
 * Run one keydown against the focused field. Returns true when consumed.
 * The caller resolves IME ownership first (desktopKeyIntent).
 */
export function handleInputVimKey(event: KeyboardEvent): boolean {
  const field = inputVimField(event.target);
  if (!field || (event.key === "Escape" && field.closest("[data-desktop-escape='close']"))) return false;
  const consume = (): true => {
    event.preventDefault();
    event.stopImmediatePropagation();
    return true;
  };
  if (field.getAttribute(MODE) !== "normal") {
    const escape = (event.key === "Escape" && !event.ctrlKey &&
      !event.metaKey && !event.altKey && !event.shiftKey) ||
      (event.ctrlKey && !event.metaKey && !event.altKey &&
        event.code === "BracketLeft");
    if (!escape) {
      // `inoremap jj <Esc>`: earlier keys of the sequence were typed into the
      // field; the completing key removes them and leaves Insert, as in Vim.
      const { sequences, timeoutMs } = getInsertEscapeConfig();
      const char = sequences.length > 0 ? typedCharacter(event) : null;
      const matcher = escapeMatcher(field);
      if (char === null) {
        matcher.reset();
        return false;
      }
      const hit = matcher.push(char, sequences, timeoutMs);
      if (hit === null) return false;
      const typed = hit.slice(0, -1);
      const at = field.selectionStart ?? 0;
      if (
        field.selectionEnd !== at || at < typed.length ||
        field.value.slice(at - typed.length, at) !== typed
      ) return false;
      const value = field.value.slice(0, at - typed.length) + field.value.slice(at);
      const cursor = at - typed.length;
      setValue(field, value);
      field.setSelectionRange(cursor, cursor);
      enterInputNormal(field, cursor > lineStart(value, cursor) ? cursor - 1 : cursor);
      return consume();
    }
    escapeMatcher(field).reset();
    const at = field.selectionStart ?? 0;
    enterInputNormal(field, at > lineStart(field.value, at) ? at - 1 : at);
    return consume();
  }
  const current = state(field);
  if (event.metaKey || event.altKey) return false;
  if (event.ctrlKey) {
    if (event.code === "KeyR" && !event.shiftKey) {
      const next = current.redo.pop();
      if (!next) return consume();
      current.undo.push(snapshot(field));
      setValue(field, next.value);
      place(field, next.cursor);
      return consume();
    }
    return false;
  }
  if (event.repeat && current.pending) return consume();
  const key = workspaceCommandKey(event);
  const value = field.value;
  const pos = cursorOf(field);
  const multiline = field instanceof HTMLTextAreaElement;
  const pending = current.pending;
  current.pending = "";

  // Arguments: f/F/t/T, an operator's f/t, and r.
  if (/[fFtT]$/.test(pending) && pending.length <= 2) {
    const char = argument(event);
    if (char === null) return consume();
    const kind = pending.at(-1) as "f" | "F" | "t" | "T";
    current.lastFind = { kind, char };
    const target = findChar(value, pos, kind, char);
    if (target === null) return consume();
    const operator = pending.length === 2 ? pending[0] as "d" | "c" | "y" : null;
    if (operator) {
      applyOperator(field, operator, operatorRange(value, pos, kind, target, operator));
    } else place(field, target);
    return consume();
  }
  if (pending === "r") {
    const char = argument(event);
    if (char === null || value.length === 0 || pos >= value.length || value[pos] === "\n") return consume();
    edit(field, value.slice(0, pos) + char + value.slice(nextGrapheme(value, pos)), pos);
    return consume();
  }
  if (pending === "g") {
    if (key === "g" && multiline) place(field, 0);
    return consume();
  }

  const inDialog = field.closest("[role='dialog']") !== null;
  if (!pending) {
    if (PASS_ALWAYS.has(key) && !(multiline && (key === "ArrowUp" || key === "ArrowDown"))) {
      return false;
    }
    if (!multiline && (key === "j" || key === "k")) return false;
    if (inDialog && !multiline && PASS_IN_DIALOG.has(key)) return false;
  }

  // Operators.
  if (pending === "d" || pending === "c" || pending === "y") {
    const operator = pending;
    if (key === operator) {
      applyOperator(field, operator, lineRange(value, pos));
      return consume();
    }
    if (/^[fFtT]$/.test(key)) {
      current.pending = operator + key;
      return consume();
    }
    const target = motionTarget(field, pos, key);
    if (target === null) return consume();
    applyOperator(field, operator, operatorRange(value, pos, key, target, operator));
    return consume();
  }

  if (multiline && (key === "j" || key === "k" || key === "ArrowDown" || key === "ArrowUp")) {
    const target = verticalMove(value, pos, key === "j" || key === "ArrowDown" ? 1 : -1);
    if (target !== null) place(field, target);
    return consume();
  }
  const motion = motionTarget(field, pos, key);
  if (motion !== null) {
    place(field, motion);
    return consume();
  }
  switch (key) {
    case "i":
      enterInputInsert(field, pos);
      return consume();
    case "a":
      enterInputInsert(field, Math.min(nextGrapheme(value, pos), lineEnd(value, pos)));
      return consume();
    case "I":
      enterInputInsert(field, firstNonBlank(value, pos));
      return consume();
    case "A":
      enterInputInsert(field, lineEnd(value, pos));
      return consume();
    case "x":
    case "X":
      deleteCharacter(field, pos, key);
      return consume();
    case "D":
    case "C": {
      applyOperator(field, key === "D" ? "d" : "c", { from: pos, to: lineEnd(value, pos) });
      return consume();
    }
    case "s":
      applyOperator(field, "c", { from: pos, to: Math.min(nextGrapheme(value, pos), lineEnd(value, pos)) });
      return consume();
    case "S":
      applyOperator(field, "c", lineRange(value, pos));
      return consume();
    case "~": {
      const end = nextGrapheme(value, pos);
      const char = value.slice(pos, end);
      if (!char || char === "\n") return consume();
      const swapped = char === char.toUpperCase() ? char.toLowerCase() : char.toUpperCase();
      edit(field, value.slice(0, pos) + swapped + value.slice(end), pos + swapped.length);
      return consume();
    }
    case "p":
    case "P":
      pasteRegister(field, key, value, pos, multiline);
      return consume();
    case "u": {
      const previous = current.undo.pop();
      if (!previous) return consume();
      current.redo.push(snapshot(field));
      setValue(field, previous.value);
      place(field, previous.cursor);
      return consume();
    }
    case ";":
    case ",": {
      const find = current.lastFind;
      if (!find) return consume();
      const reverse = { f: "F", F: "f", t: "T", T: "t" } as const;
      const kind = key === ";" ? find.kind : reverse[find.kind];
      const target = findChar(value, pos, kind, find.char);
      if (target !== null) place(field, target);
      return consume();
    }
    case "G":
      if (multiline) place(field, lineStart(value, value.length));
      return consume();
    case "d":
    case "c":
    case "y":
    case "f":
    case "F":
    case "t":
    case "T":
    case "r":
    case "g":
      current.pending = key;
      return consume();
  }
  // Any other character is not text in Normal.
  return event.key.length === 1 ? consume() : false;
}

function deleteCharacter(field: Field, pos: number, key: "x" | "X"): void {
  const value = field.value;
  if (key === "X" && pos === lineStart(value, pos)) return;
  const from = key === "x" ? pos : previousGrapheme(value, pos);
  if (from >= lineEnd(value, pos)) return;
  applyOperator(field, "d", { from, to: nextGrapheme(value, from) });
}

function applyOperator(
  field: Field,
  operator: "d" | "c" | "y",
  range: VimRange,
): void {
  const value = field.value;
  const text = value.slice(range.from, range.to);
  yank(text, range.linewise === true);
  if (operator === "y") {
    place(field, range.from);
    return;
  }
  const next = operator === "c" && range.linewise
    ? value.slice(0, range.from) + value.slice(range.to)
    : removeRange(value, range);
  const at = operator === "c" || !range.linewise
    ? range.from
    : Math.min(range.from, Math.max(0, next.length - 1));
  edit(field, next, at);
  if (operator === "c") enterInputInsert(field, range.from);
}

function syncCopiedSelectionToVimRegister(event: ClipboardEvent): void {
  if (!getVimSetting()) return;
  const active = document.activeElement;
  if (active instanceof Element && active.closest(".cm-editor")) return;
  let text = "";
  if (
    active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement
  ) {
    const start = active.selectionStart ?? 0;
    const end = active.selectionEnd ?? 0;
    if (end > start) text = active.value.slice(start, end);
  } else {
    text = globalThis.getSelection?.()?.toString() ?? "";
  }
  if (!text) text = event.clipboardData?.getData("text/plain") ?? "";
  if (text.length > 0) writeVimRegister(text, false);
}

/**
 * Keep the mode honest across focus: a field focused by a click or Tab
 * types (Insert); leaving it drops this layer's read-only flag. A click in
 * Normal moves the block cursor there.
 */
export function installInputVim(): () => void {
  const onFocusIn = (event: FocusEvent): void => {
    const field = inputVimField(event.target);
    if (field) {
      imeTrackers.get(field)?.reset();
      imeAnchors.delete(field);
    }
    if (field && field.getAttribute(MODE) === null) {
      field.setAttribute(MODE, "insert");
      state(field).insertStart = snapshot(field);
      notifyInputVimMode();
    }
  };
  const onImeKeyDown = (event: KeyboardEvent): void => {
    const field = inputVimField(event.target);
    if (!field || field.getAttribute(MODE) === "normal") return;
    if (pendingImeEscapes.has(field)) {
      finalizeFieldImeEscape(field);
      return;
    }
    const { sequences, timeoutMs } = getInsertEscapeConfig();
    const composing = composingFields.has(field);
    const action = imeTracker(field).onKeyDown(
      event,
      composing,
      sequences,
      timeoutMs,
    );
    if (action === "arm") {
      if (!composing || !imeAnchors.has(field)) {
        imeAnchors.set(field, { value: field.value, from: field.selectionStart ?? 0 });
      }
    } else if (action === "escape") {
      event.preventDefault();
      event.stopImmediatePropagation();
      abortFieldImeForEscape(field);
    }
  };
  const onCompositionStart = (event: CompositionEvent): void => {
    const field = inputVimField(event.target);
    if (!field || field.getAttribute(MODE) === "normal") return;
    composingFields.add(field);
    if (pendingImeEscapes.has(field)) return;
    if (imeTracker(field).onCompositionStart()) {
      if (!imeAnchors.has(field)) {
        imeAnchors.set(field, { value: field.value, from: field.selectionStart ?? 0 });
      }
    } else {
      imeAnchors.delete(field);
    }
  };
  const onCompositionUpdate = (event: CompositionEvent): void => {
    const field = inputVimField(event.target);
    if (!field || field.getAttribute(MODE) === "normal" || pendingImeEscapes.has(field)) return;
    const { sequences, timeoutMs } = getInsertEscapeConfig();
    if (imeTracker(field).onCompositionUpdate(event.data ?? "", sequences, timeoutMs) === "escape") {
      abortFieldImeForEscape(field);
    }
  };
  const onCompositionEnd = (event: CompositionEvent): void => {
    const field = event.target;
    if (!(field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement)) return;
    composingFields.delete(field);
    imeTrackers.get(field)?.onCompositionEnd();
    const pending = pendingImeEscapes.get(field);
    if (!pending) {
      imeAnchors.delete(field);
      return;
    }
    clearNativeCompositionHold();
    if (pending.timer !== null) globalThis.clearTimeout(pending.timer);
    pending.timer = globalThis.setTimeout(() => finalizeFieldImeEscape(field), 0);
  };
  const onFocusOut = (event: FocusEvent): void => {
    const field = event.target;
    if (!(field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement)) return;
    if (field === suppressBlurField) return;
    const hadMode = field.hasAttribute(MODE);
    if (field.hasAttribute(OWNED_READONLY)) {
      field.readOnly = false;
      field.removeAttribute(OWNED_READONLY);
    }
    field.removeAttribute(MODE);
    const pending = pendingImeEscapes.get(field);
    if (pending) {
      if (pending.abortTimer !== null) globalThis.clearTimeout(pending.abortTimer);
      if (pending.timer !== null) globalThis.clearTimeout(pending.timer);
      pendingImeEscapes.delete(field);
      setValue(field, pending.anchor.value);
    }
    escapeMatchers.get(field)?.reset();
    imeTrackers.get(field)?.reset();
    imeAnchors.delete(field);
    composingFields.delete(field);
    if (hadMode) notifyInputVimMode();
    const current = states.get(field);
    if (current) {
      current.pending = "";
      if (current.insertStart && current.insertStart.value !== field.value) {
        current.undo.push(current.insertStart);
      }
      current.insertStart = null;
    }
  };
  const onMouseUp = (event: MouseEvent): void => {
    const field = event.target;
    if (!(field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement)) return;
    escapeMatchers.get(field)?.reset();
    if (!composingFields.has(field)) {
      imeTrackers.get(field)?.reset();
      imeAnchors.delete(field);
    }
    if (isInputVimNormal(field) && field.selectionStart === field.selectionEnd) {
      place(field, field.selectionStart ?? 0);
    }
  };
  document.addEventListener("focusin", onFocusIn, true);
  document.addEventListener("focusout", onFocusOut, true);
  document.addEventListener("mouseup", onMouseUp, true);
  document.addEventListener("copy", syncCopiedSelectionToVimRegister, true);
  document.addEventListener("keydown", onImeKeyDown, true);
  document.addEventListener("compositionstart", onCompositionStart, true);
  document.addEventListener("compositionupdate", onCompositionUpdate, true);
  document.addEventListener("compositionend", onCompositionEnd, true);
  return () => {
    document.removeEventListener("focusin", onFocusIn, true);
    document.removeEventListener("focusout", onFocusOut, true);
    document.removeEventListener("mouseup", onMouseUp, true);
    document.removeEventListener("copy", syncCopiedSelectionToVimRegister, true);
    document.removeEventListener("keydown", onImeKeyDown, true);
    document.removeEventListener("compositionstart", onCompositionStart, true);
    document.removeEventListener("compositionupdate", onCompositionUpdate, true);
    document.removeEventListener("compositionend", onCompositionEnd, true);
  };
}

/**
 * The Vim mode of one field while it owns focus: `normal`, `insert`, or
 * `plain` (focused, Vim off); null while unfocused. For hints that name the
 * keys of the field's current mode.
 */
export function useInputVimMode(
  ref: { readonly current: HTMLInputElement | HTMLTextAreaElement | null },
): "normal" | "insert" | "plain" | null {
  const [mode, setMode] = useState<"normal" | "insert" | "plain" | null>(null);
  useEffect(() => {
    const field = ref.current;
    if (!field) return undefined;
    const read = (): void => {
      if (document.activeElement !== field) setMode(null);
      else {
        const vim = field.getAttribute(MODE);
        setMode(vim === "normal" ? "normal" : vim === "insert" ? "insert" : "plain");
      }
    };
    const observer = new MutationObserver(read);
    observer.observe(field, { attributes: true, attributeFilter: [MODE] });
    field.addEventListener("focus", read);
    field.addEventListener("blur", read);
    read();
    return () => {
      observer.disconnect();
      field.removeEventListener("focus", read);
      field.removeEventListener("blur", read);
    };
  }, [ref]);
  return mode;
}
