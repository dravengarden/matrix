import type { EditorView } from "@codemirror/view";
import { CssBaseline } from "@mui/material";
import { createRef } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { BrowserProductTheme } from "../../browserProductTheme";
import type { ComposerEditorHandle } from "../../ComposerEditor";
import { PlatformComposerEditor } from "../../composer/PlatformComposerEditor";
import { setPromptSuggestion } from "../../composer/promptSuggestionExtension";
import { IME_COMPOSITION_END_HOLD_MS } from "../../imeKey";
import type { Attachment } from "../../attachments";
import { SurfaceScope } from "../../surface/SurfaceProfile";
import {
  getVimConfigSource,
  getVimSetting,
  setVimConfigSource,
  setVimSetting,
} from "../../vimSetting";
import { DesktopCommandProvider } from "../commands/DesktopCommandProvider";
import { clearNativeCompositionHold } from "../commands/keyIntent";
import { DesktopWorkspaceProvider } from "../DesktopWorkspaceController";
import { clearImeStatus } from "./imeStatusStore";
import { DEFAULT_VIM_CONFIG_SOURCE } from "./vimConfig";

const IMAGE_ID = "composer-ime-fixture";
const IMAGE_DATA =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+j/uAAAAAASUVORK5CYII=";
const PREFIX = `![image](cowboy-att:${IMAGE_ID})\n前缀`;
const SUFFIX = "后缀";

const pause = (ms = 0) => new Promise<void>((resolve) => setTimeout(resolve, ms));
function check(value: unknown, message: string): asserts value {
  if (!value) throw new Error(`Composer IME: ${message}`);
}

// A physical keystroke after the Normal → Insert handoff arrives in a
// separate task. Let CM6 finish synchronizing the editable DOM and selection
// before mutating that DOM as the native input driver.
function settleInsert(): Promise<void> {
  return new Promise((resolve) =>
    requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
  );
}

async function until(predicate: () => boolean, message: string): Promise<void> {
  for (let i = 0; i < 200 && !predicate(); i++) await pause(10);
  check(predicate(), message);
}

function key(target: Element, code: string, ime = true): boolean {
  return target.dispatchEvent(
    new KeyboardEvent("keydown", {
      key: ime ? "Process" : code === "Escape" ? "Escape" : code.slice(-1).toLowerCase(),
      code,
      keyCode: ime ? 229 : code === "Escape" ? 27 : code.charCodeAt(code.length - 1),
      isComposing: ime,
      bubbles: true,
      cancelable: true,
    }),
  );
}

function composition(
  view: EditorView,
  type: "compositionstart" | "compositionupdate" | "compositionend",
  data = "",
): void {
  view.contentDOM.dispatchEvent(new CompositionEvent(type, { bubbles: true, data }));
}

// Replay the native default edit on the real contenteditable, not a
// view.dispatch that would bypass CM6's DOM observer and Vim input handler.
// The event driver models the host IME's marked range, including an insertText
// commit delivered AFTER compositionend. Synthetic events do not by themselves
// perform the browser's default edit. Do not mutate if a handler cancels it.
async function nativeEdit(
  view: EditorView,
  from: number,
  to: number,
  text: string,
  composing: boolean,
): Promise<boolean> {
  const init = {
    data: text,
    inputType: composing ? "insertCompositionText" : "insertText",
    isComposing: composing,
    bubbles: true,
  };
  if (
    !view.contentDOM.dispatchEvent(new InputEvent("beforeinput", { ...init, cancelable: true }))
  ) {
    return false;
  }
  const expected = view.state.sliceDoc(0, from) + text + view.state.sliceDoc(to);
  const start = view.domAtPos(from);
  const end = view.domAtPos(to);
  check(
    start.node === end.node && start.node instanceof Text,
    "native edit must target the prose text node",
  );
  start.node.replaceData(start.offset, end.offset - start.offset, text);
  if (document.activeElement === view.contentDOM) {
    document.getSelection()!.collapse(start.node, start.offset + text.length);
  }
  view.contentDOM.dispatchEvent(new InputEvent("input", init));
  await until(
    () => view.state.doc.toString() === expected,
    `DOM input did not land: ${JSON.stringify(view.state.doc.toString())}`,
  );
  return true;
}

async function composePinyinJi(view: EditorView, committed: string): Promise<void> {
  const from = view.state.selection.main.head;
  // macOS IMK can deliver the first update ahead of the physical keydown.
  composition(view, "compositionstart");
  composition(view, "compositionupdate", "j");
  check(key(view.contentDOM, "KeyJ"), "the first j belongs to the IME");
  check(await nativeEdit(view, from, from, "j", true), "j preedit");
  check(key(view.contentDOM, "KeyI"), "KeyI/229 belongs to the IME");
  composition(view, "compositionupdate", "ji");
  check(await nativeEdit(view, from, from + 1, "ji", true), "ji preedit");
  composition(view, "compositionupdate", committed);
  check(await nativeEdit(view, from, from + 2, committed, true), "candidate edit");
  composition(view, "compositionend", committed);
}

async function checkCandidateWindow(
  view: EditorView,
  sink: HTMLElement,
  endBeforeBlur: boolean,
): Promise<void> {
  const content = view.contentDOM;
  const from = view.state.selection.main.head;
  const before = view.state.doc.toString();
  // The last marked fragment can be one romanization letter after an
  // earlier inline commit. Never "repair" it by deleting literal i.
  check(key(content, "KeyI"), "pre-composition KeyI/229 is native text");
  composition(view, "compositionstart");
  composition(view, "compositionupdate", "i");
  check(await nativeEdit(view, from, from, "i", true), "last marked fragment");
  if (endBeforeBlur) composition(view, "compositionend", "试");
  content.blur();
  await pause();
  check(
    document.activeElement === document.body,
    "candidate-window blur has no new DOM focus owner",
  );
  if (!endBeforeBlur) composition(view, "compositionend", "试");
  // A candidate window can outlive the ordinary post-composition hold.
  // Let queued focus normalization run before the native focus returns.
  await pause(IME_COMPOSITION_END_HOLD_MS + 10);
  const modeAtCommit = sink.dataset.vimMode;
  const headAtCommit = view.state.selection.main.head;
  content.focus();
  const focusRestored = document.activeElement === content;
  const committed = await nativeEdit(view, from, from + 1, "试", false);
  // A stale editable-targeted key is legal in the host event stream. On the
  // broken runtime, it is interpreted as Normal i and focuses Insert again.
  const keyAllowed = key(content, "KeyI");
  await composePinyinJi(view, "机");
  const expected = before.slice(0, from) + "试机" + before.slice(from);
  check(
    modeAtCommit === "insert" &&
      headAtCommit === from + 1 &&
      focusRestored &&
      committed &&
      keyAllowed &&
      sink.dataset.vimMode === "insert" &&
      view.state.doc.toString() === expected &&
      view.state.selection.main.head === from + 2,
    `late native commit after ${endBeforeBlur ? "end/blur" : "blur/end"}: ${JSON.stringify({
      modeAtCommit,
      headAtCommit,
      focusRestored,
      committed,
      keyAllowed,
      actual: view.state.doc.toString(),
      expected,
    })}`,
  );
}

async function checkEscapeAndTrueExit(
  view: EditorView,
  sink: HTMLElement,
  outside: HTMLButtonElement,
): Promise<void> {
  const content = view.contentDOM;
  const before = view.state.doc.toString();
  const from = view.state.selection.main.head;
  // A real focus destination outside the workspace still normalizes; the
  // final native commit must be absorbed first, even if focus moved before end.
  composition(view, "compositionstart");
  composition(view, "compositionupdate", "i");
  check(await nativeEdit(view, from, from, "i", true), "mark before real exit");
  outside.focus();
  await pause();
  composition(view, "compositionend", "字");
  check(await nativeEdit(view, from, from + 1, "字", false), "late commit on a real focus exit");
  await until(
    () => sink.dataset.vimMode === "normal",
    "real outside focus eventually normalizes to Normal",
  );
  check(document.activeElement === outside, "settlement must not steal outside focus");

  sink.focus();
  check(!key(sink, "KeyI"), "physical i on the actual Normal sink is a command");
  check(
    sink.dataset.vimMode === "insert" && document.activeElement === content,
    "explicit Insert handoff",
  );
  await settleInsert();
  const retained = view.state.doc.toString();
  const jjFrom = view.state.selection.main.head;
  composition(view, "compositionstart");
  composition(view, "compositionupdate", "j");
  check(key(content, "KeyJ"), "first physical j belongs to the fresh IME");
  check(await nativeEdit(view, jjFrom, jjFrom, "j", true), "first j in fresh composition");
  check(!key(content, "KeyJ"), "second physical j is an intentional IME escape");
  await until(() => sink.dataset.vimMode === "normal", "fresh IME jj still escapes");
  check(
    view.state.doc.toString() === retained &&
      retained === before.slice(0, from) + "字" + before.slice(from),
    "jj removes only its own preedit",
  );
  check(
    document.activeElement === sink && !view.compositionStarted,
    "Normal owns the sink after jj",
  );
  check(!key(sink, "KeyI"), "Normal i can immediately re-enter Insert");
  await settleInsert();
  const literalAt = view.state.selection.main.head;
  check(key(content, "KeyI", false), "ordinary literal i remains text-owned");
  check(
    await nativeEdit(view, literalAt, literalAt, "i", false),
    "literal English i is not filtered",
  );
  check(
    view.state.doc.toString() === retained.slice(0, literalAt) + "i" + retained.slice(literalAt),
    "literal i stays in the document",
  );
}

async function checkEmptyComposition(view: EditorView, sink: HTMLElement): Promise<void> {
  view.dispatch({
    changes: { from: 0, to: view.state.doc.length, insert: "\n" },
    selection: { anchor: 1 },
  });
  view.dispatch({
    changes: { from: 0, to: 1 },
    selection: { anchor: 0 },
    userEvent: "delete.backward",
  });
  await settleInsert();
  composition(view, "compositionstart");
  composition(view, "compositionupdate", "ni");
  composition(view, "compositionupdate", "");
  composition(view, "compositionend");
  // CM6 on Safari consumes the first key within 100 ms of compositionend.
  await pause(Math.max(100, IME_COMPOSITION_END_HOLD_MS) + 20);
  await settleInsert();
  const visibleBlock = () => {
    const line = view.contentDOM.querySelector<HTMLElement>(".cm-line")!;
    const style = getComputedStyle(line, "::before");
    return style.content === '""'
      ? parseFloat(style.width) > 0 &&
          parseFloat(style.height) > 0 &&
          style.backgroundColor !== "rgba(0, 0, 0, 0)"
      : false;
  };
  check(!visibleBlock(), "Insert retains its native caret");
  // A missing position during the mode change makes codemirror-vim return
  // no cursor piece. There may be no further selection or layout update.
  const coords = view.coordsAtPos;
  view.coordsAtPos = () => null;
  try {
    key(view.contentDOM, "Escape", false);
    await settleInsert();
    check(
      document.activeElement === sink &&
        sink.dataset.vimMode === "normal" &&
        !view.dom.querySelector(".cm-fat-cursor") &&
        visibleBlock(),
      "empty Normal needs a block even when the Vim layer has no measured piece",
    );
  } finally {
    view.coordsAtPos = coords;
  }
  check(!key(sink, "KeyI"), "Normal i returns to Insert");
  check(!visibleBlock(), "Insert immediately removes the empty block");
  // Prompt suggestion ghost text must replace .cm-placeholder in the DOM so
  // pos 0 remains measurable and WebKit paints the native Insert caret.
  view.dispatch({ effects: setPromptSuggestion.of("Follow up on the root cause") });
  await settleInsert();
  check(
    !view.contentDOM.querySelector(".cm-placeholder") &&
      !!view.contentDOM.querySelector(".cm-prompt-suggestion"),
    "prompt suggestion omits .cm-placeholder instead of hiding it",
  );
  const ghostCoords = view.coordsAtPos(0, 1);
  check(
    ghostCoords && ghostCoords.bottom > ghostCoords.top,
    "empty Insert with prompt suggestion keeps measurable pos-0 coordinates",
  );
  const sinkMode = () => sink.dataset.vimMode;
  key(view.contentDOM, "Escape", false);
  await settleInsert();
  check(
    document.activeElement === sink && sinkMode() === "normal" && visibleBlock(),
    "empty Normal with prompt suggestion keeps its block",
  );
  check(!key(sink, "KeyI"), "Normal i with prompt suggestion returns to Insert");
  await settleInsert();
  const sel = document.getSelection();
  check(
    document.activeElement === view.contentDOM &&
      sinkMode() === "insert" &&
      sel?.isCollapsed &&
      sel.anchorNode &&
      view.contentDOM.contains(sel.anchorNode) &&
      view.posAtDOM(sel.anchorNode, sel.anchorOffset) === 0,
    "Insert with prompt suggestion keeps collapsed native selection at pos 0",
  );
  view.dispatch({ effects: setPromptSuggestion.of(null) });
  await settleInsert();
  check(
    !!view.contentDOM.querySelector(".cm-placeholder"),
    "clearing prompt suggestion restores .cm-placeholder",
  );
  view.dispatch({ changes: { from: 0, insert: "x" } });
  key(view.contentDOM, "Escape", false);
  await until(
    () => !!view.dom.querySelector(".cm-fat-cursor")?.getBoundingClientRect().width,
    "nonempty Normal returns to the measured glyph",
  );
  check(!visibleBlock(), "nonempty Normal has no second block");
}

export async function runComposerImeBrowserConformance(): Promise<string[]> {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const editor = createRef<ComposerEditorHandle>();
  const originalVim = getVimSetting();
  const matchMedia = globalThis.matchMedia;
  // The pinned headless engines expose no fine pointer; ComposerEditor also
  // checks this media query in addition to the Desktop surface profile.
  globalThis.matchMedia = (query) =>
    query === "(pointer: fine) and (hover: hover)"
      ? {
          matches: true,
          media: query,
          onchange: null,
          addListener() {},
          removeListener() {},
          addEventListener() {},
          removeEventListener() {},
          dispatchEvent: () => true,
        }
      : matchMedia.call(globalThis, query);
  const originalConfig = getVimConfigSource();
  setVimSetting(true);
  setVimConfigSource(DEFAULT_VIM_CONFIG_SOURCE);
  const image: Attachment = {
    id: IMAGE_ID,
    name: "image",
    mimeType: "image/png",
    isImage: true,
    previewUrl: `data:image/png;base64,${IMAGE_DATA}`,
    block: { type: "image", data: IMAGE_DATA, mimeType: "image/png" },
  };
  try {
    await pause(IME_COMPOSITION_END_HOLD_MS);
    flushSync(() =>
      root.render(
        <SurfaceScope
          profile={{
            kind: "desktop",
            input: "keyboard-pointer",
            touchCapable: false,
            finePointer: true,
            hover: true,
          }}
        >
          <BrowserProductTheme>
            <CssBaseline />
            <DesktopWorkspaceProvider>
              <DesktopCommandProvider>
                <div
                  data-desktop-pane="prompt"
                  data-desktop-region="prompt.composer"
                  tabIndex={-1}
                  style={{ width: 640, height: 300 }}
                >
                  <PlatformComposerEditor
                    ref={editor}
                    value={PREFIX + SUFFIX}
                    inlineAttachments={[image]}
                    onChange={() => {}}
                    placeholder="Message the agent…"
                    vim
                    borderless
                  />
                </div>
                <button type="button" data-ime-outside>
                  Outside workspace
                </button>
              </DesktopCommandProvider>
            </DesktopWorkspaceProvider>
          </BrowserProductTheme>
        </SurfaceScope>,
      ),
    );
    await until(
      () =>
        !!container.querySelector("[data-vim-command-sink]") &&
        !!editor.current?.editorIdentity?.(),
      "Desktop Vim editor mounted",
    );
    const view = editor.current!.editorIdentity!() as EditorView;
    const sink = container.querySelector<HTMLElement>("[data-vim-command-sink]")!;
    const outside = container.querySelector<HTMLButtonElement>("[data-ime-outside]")!;
    editor.current!.focusSelection({ anchor: PREFIX.length, head: PREFIX.length });
    await until(() => document.activeElement === sink, "Normal owns the command sink");
    check(!key(sink, "KeyI"), "physical Normal i enters Insert despite idle CJK 229");
    check(
      document.activeElement === view.contentDOM && sink.dataset.vimMode === "insert",
      "Insert owns content",
    );
    await settleInsert();
    await composePinyinJi(view, "机");
    check(
      view.state.doc.toString() === PREFIX + "机" + SUFFIX,
      "ordinary pinyin ji commits exactly once",
    );
    await checkCandidateWindow(view, sink, false);
    await checkCandidateWindow(view, sink, true);
    await checkEscapeAndTrueExit(view, sink, outside);
    await checkEmptyComposition(view, sink);
    return [
      "Desktop Vim Composer: Pinyin ji and physical KeyI/229 commit exactly once beside an image",
      "Desktop Vim Composer: BODY candidate blur before or after compositionend keeps Insert and admits late native commits, no stray i",
      "Desktop Vim Composer: real outside focus still normalizes after commit; IME jj and literal i retain their distinct owners; empty Normal survives a missing Vim measurement",
    ];
  } finally {
    root.unmount();
    container.remove();
    globalThis.matchMedia = matchMedia;
    clearImeStatus();
    clearNativeCompositionHold();
    setVimConfigSource(originalConfig);
    setVimSetting(originalVim);
  }
}
