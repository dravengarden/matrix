import { readFile } from "node:fs/promises";
import { spyOn } from "bun:test";
import { sleep, test } from "../../../../next/gui/fixture/time.ts";
import { EditorState } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { Vim } from "@replit/codemirror-vim";
import { VimCommandSink } from "./imeAutoInsertVim";
import { clearImeStatus } from "./imeStatusStore";
import { clearNativeCompositionHold, desktopCompositionActive } from "../commands/keyIntent";
import { getVimConfigSource, setVimConfigSource } from "../../vimSetting";
import { IME_COMPOSITION_END_HOLD_MS } from "../../imeKey";
import { assertEquals } from "../../../../tools/test-assert.ts";

import { syncVimCursorOwnership, VIM_NATIVE_CARET_CLASS } from "./vimCursorOwnership.ts";

class FakeClassList {
  readonly values = new Set<string>();

  add(token: string) {
    this.values.add(token);
  }
  remove(token: string) {
    this.values.delete(token);
  }

  toggle(token: string, force?: boolean): boolean {
    const enabled = force ?? !this.values.has(token);
    if (enabled) this.values.add(token);
    else this.values.delete(token);
    return enabled;
  }
}

test("Insert owns the native caret independently of browser focus", () => {
  const classList = new FakeClassList();
  const root = { classList };

  syncVimCursorOwnership(root, true);
  assertEquals(classList.values.has(VIM_NATIVE_CARET_CLASS), true);

  syncVimCursorOwnership(root, false);
  assertEquals(classList.values.has(VIM_NATIVE_CARET_CLASS), false);
});

test("the Vim runtime and theme consume the explicit cursor owner", async () => {
  const runtimeSource = await readFile(new URL("./imeAutoInsertVim.ts", import.meta.url), "utf8");
  const themeSource = await readFile(new URL("../../cmTheme.ts", import.meta.url), "utf8");

  assertEquals(runtimeSource.includes("syncVimCursorOwnership("), true);
  assertEquals(themeSource.includes(`&.${VIM_NATIVE_CARET_CLASS}`), true);
  assertEquals(themeSource.includes(".cm-cursorLayer.cm-vimCursorLayer"), true);
  assertEquals(
    themeSource.includes("&.cm-focused .cm-cursorLayer.cm-vimCursorLayer"),
    false,
    "browser focus must not hide Normal mode's Vim cursor",
  );
});

// Exercise the production focus/mode bridge without depending on a browser in
// the Bun gate. CM6's logical doc/selection are real; the DOM double models
// focus events and deliberately leaves a stale native selection by an image.
// Vim's adapter is stubbed only at the command execution boundary (including
// its early mode-change notification, before its final selection transaction).

class TestElement extends EventTarget {
  readonly classList = new FakeClassList();
  readonly dataset: Record<string, string> = {};
  readonly childNodes: TestElement[] = [];
  readonly style = {};
  readonly attrs = new Map<string, string>();
  parentElement: TestElement | null = null;
  isConnected = true;
  tabIndex = -1;
  constructor(
    readonly ownerDocument: TestDocument,
    readonly selector = "",
  ) {
    super();
  }
  setAttribute(name: string, value: string) {
    this.attrs.set(name, value);
  }
  matches(selector: string) {
    return selector === this.selector || this.attrs.has(selector.slice(1, -1));
  }
  closest(selector: string): TestElement | null {
    return this.matches(selector) ? this : (this.parentElement?.closest(selector) ?? null);
  }
  contains(other: TestElement | null): boolean {
    return !!other && (other === this || this.childNodes.some((child) => child.contains(other)));
  }
  append(child: TestElement) {
    child.parentElement = this;
    this.childNodes.push(child);
  }
  remove() {
    this.isConnected = false;
  }
  focus() {
    const previous = this.ownerDocument.activeElement;
    if (previous === this) return;
    this.ownerDocument.activeElement = this;
    previous?.dispatchEvent(new Event("blur"));
    this.dispatchEvent(new Event("focus"));
  }
}

class TestDocument extends EventTarget {
  readonly body = new TestElement(this, "body");
  activeElement: TestElement = this.body;
  readonly selection = {
    anchorNode: null as TestElement | null,
    focusNode: null as TestElement | null,
    focusOffset: 0,
    isCollapsed: true,
    writes: 0,
    collapse(node: TestElement, offset: number) {
      this.anchorNode = this.focusNode = node;
      this.focusOffset = offset;
      this.writes++;
    },
    removeAllRanges() {
      this.anchorNode = this.focusNode = null;
      this.writes++;
    },
  };
  createElement() {
    return new TestElement(this);
  }
  getSelection() {
    return this.selection;
  }
}

function withGlobalDoubles(values: Record<string, unknown>): () => void {
  const saved = Object.entries(values).map(([key, value]) => {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { configurable: true, value });
    return { key, descriptor };
  });
  return () => {
    for (const { key, descriptor } of saved) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else Reflect.deleteProperty(globalThis, key);
    }
  };
}

function stroke(code: string, key = "Process"): Event {
  return Object.assign(new Event("keydown", { cancelable: true }), {
    code,
    key,
    keyCode: 229,
    isComposing: true,
    shiftKey: key === "A" || key === "I" || key === "O",
    ctrlKey: false,
    altKey: false,
    metaKey: false,
    repeat: false,
  });
}

function createSinkFixture() {
  const document = new TestDocument();
  const frames = new Map<number, FrameRequestCallback>();
  let frameId = 0;
  const restore = withGlobalDoubles({
    Element: TestElement,
    Node: TestElement,
    CompositionEvent: class extends Event {},
    requestAnimationFrame: (callback: FrameRequestCallback) => {
      frames.set(++frameId, callback);
      return frameId;
    },
    cancelAnimationFrame: (id: number) => frames.delete(id),
  });
  const region = new TestElement(document, "[data-desktop-region]");
  region.dataset.desktopFocused = "true";
  const root = new TestElement(document, ".cm-editor");
  const content = new TestElement(document, ".cm-content");
  const line = new TestElement(document, ".cm-line");
  const image = new TestElement(document, "[contenteditable='false']");
  const afterImage = new TestElement(document, ".cm-line");
  document.body.append(region);
  region.append(root);
  root.append(content);
  content.append(line);
  content.append(image);
  content.append(afterImage);
  // 01234\n[image]\nxyz ; real text on the first/last lines with a widget
  // replacing the token on the middle line. The initial native caret is stale.
  const original = "01234\n[image]\nxyz";
  const tail = original.indexOf("xyz");
  document.selection.collapse(afterImage, 1);
  const commands: string[] = [];
  const modeListeners = new Set<() => void>();
  const vim = { insertMode: false, visualMode: false, inputState: { keyBuffer: [] as string[] } };
  const cm = {
    state: { vim },
    openDialog() {
      return () => {};
    },
    on(_event: string, handler: () => void) {
      modeListeners.add(handler);
    },
    off(_event: string, handler: () => void) {
      modeListeners.delete(handler);
    },
  };
  const signalMode = () => {
    for (const listener of modeListeners) listener();
  };
  const view = {
    cm,
    dom: root,
    contentDOM: content,
    root: document,
    state: EditorState.create({ doc: original }),
    composing: false,
    compositionStarted: false,
    contentFocuses: 0,
    focus() {
      this.contentFocuses++;
      content.focus();
      // The platform can preserve its old native Selection, despite the
      // view's CM6 selection being at the new Vim position.
      document.selection.collapse(afterImage, 1);
    },
    dispatch(spec: Parameters<EditorState["update"]>[0]) {
      this.state = this.state.update(spec).state;
    },
    domAtPos(head: number) {
      if (head <= 5) return { node: line, offset: head };
      // At a block-widget boundary CM6's direct mapping can be the root.
      if (head === tail) return { node: content, offset: 2 };
      return { node: afterImage, offset: head - tail };
    },
    posAtDOM(node: TestElement, offset: number) {
      return node === line ? offset : node === afterImage ? tail + offset : tail;
    },
    requestMeasure<T>(request: { read: () => T; write: (value: T) => void }) {
      request.write(request.read());
    },
  };
  const setHead = (head: number) => view.dispatch({ selection: { anchor: head } });
  let compositionEnds = 0;
  const keySpy = spyOn(Vim, "handleKey").mockImplementation((_cm, key) => {
    commands.push(key);
    const head = view.state.selection.main.head;
    if (key === "j") setHead(tail);
    else if (key === "k") setHead(2);
    else if (key === "v") {
      vim.visualMode = true;
      signalMode();
    } else if (key === "<Esc>") {
      if (vim.insertMode) {
        assertEquals(view.composing, false, "must finish CM6's composition before entering Normal");
        assertEquals(view.compositionStarted, false);
        // Explicit IME aborts must transfer focus *before* publishing Normal.
        if (compositionEnds) assertEquals(document.activeElement, sink.sink);
      }
      vim.insertMode = vim.visualMode = false;
      signalMode();
    } else if (["i", "a", "A", "I", "o"].includes(key)) {
      if (!desktopCompositionActive()) {
        assertEquals(
          document.activeElement === content,
          false,
          "a Normal command must not pre-focus contentDOM",
        );
      }
      vim.insertMode = true;
      vim.visualMode = false;
      signalMode(); // Real codemirror-vim signals this before selectForInsert.
      if (key === "a") setHead(head + 1);
      else if (key === "A") setHead(5);
      else if (key === "I") setHead(0);
      else if (key === "o") setHead(tail);
    }
    return true;
  });
  const sink = new VimCommandSink(view as unknown as EditorView);
  content.addEventListener("compositionend", () => {
    compositionEnds++;
    view.compositionStarted = view.composing = false; // CM6 observer runs first.
    sink.compositionEnd("");
  });
  const oldConfig = getVimConfigSource();
  setVimConfigSource("inoremap jj <Esc>");
  const close = () => {
    try {
      sink.destroy();
      clearNativeCompositionHold();
      clearImeStatus();
      setVimConfigSource(oldConfig);
    } finally {
      keySpy.mockRestore();
      restore();
    }
  };
  return {
    document,
    view,
    root,
    content,
    line,
    afterImage,
    sink,
    region,
    vim,
    commands,
    close,
    signalMode,
    setHead,
    tail,
    original,
    frames,
    compositionEnds: () => compositionEnds,
  };
}

test("Normal focus redirects synchronously and physical j/k stay on the sink", () => {
  const f = createSinkFixture();
  try {
    f.content.focus();
    assertEquals(f.document.activeElement, f.sink.sink);
    assertEquals(f.document.selection.focusNode, null);
    for (const [code, head] of [
      ["KeyJ", f.tail],
      ["KeyK", 2],
    ] as const) {
      const e = stroke(code);
      f.document.activeElement.dispatchEvent(e);
      assertEquals(e.defaultPrevented, true);
      assertEquals(f.view.state.selection.main.head, head);
      assertEquals(f.document.activeElement, f.sink.sink);
      assertEquals(f.document.selection.anchorNode, null);
    }
    assertEquals(f.commands, ["j", "k"]);
    assertEquals(f.view.state.doc.toString(), f.original);
    assertEquals(f.view.composing, false);
    assertEquals(f.view.contentFocuses, 0);
    // Defense if the key was already targeted at contentDOM: no CM6 text input.
    const stale = stroke("KeyJ");
    f.content.dispatchEvent(stale);
    assertEquals(stale.defaultPrevented, true);
    assertEquals(f.view.state.selection.main.head, f.tail);
    assertEquals(f.document.activeElement, f.sink.sink);
  } finally {
    f.close();
  }
});

test("a Normal-to-Insert handoff maps the final CM6 head, including a block-widget boundary", () => {
  for (const [code, key, head] of [
    ["KeyI", "i", 2],
    ["KeyA", "a", 3],
    ["KeyA", "A", 5],
    ["KeyI", "I", 0],
    ["KeyO", "o", -1],
  ] as const) {
    const f = createSinkFixture();
    try {
      f.setHead(2);
      f.sink.sink.focus();
      f.sink.sink.dispatchEvent(stroke(code, key));
      const expected = head < 0 ? f.tail : head;
      assertEquals(f.view.state.selection.main.head, expected);
      assertEquals(f.document.activeElement, f.content);
      assertEquals(f.view.contentFocuses, 1);
      assertEquals(
        f.view.posAtDOM(f.document.selection.focusNode!, f.document.selection.focusOffset),
        expected,
      );
      assertEquals(f.document.selection.focusNode, head < 0 ? f.afterImage : f.line);
      assertEquals(f.root.classList.values.has(VIM_NATIVE_CARET_CLASS), true);
      // Structural repair must not touch native selection after the next key.
      const writes = f.document.selection.writes;
      f.content.dispatchEvent(stroke("KeyN"));
      for (const frame of f.frames.values()) frame(0);
      assertEquals(f.document.selection.writes, writes);
    } finally {
      f.close();
    }
  }
});

test("a composition on contentDOM reconciles Insert even with a stale focused-region marker", () => {
  for (const signal of ["compositionstart", "beforeinput", "compositionupdate"]) {
    const f = createSinkFixture();
    try {
      f.region.dataset.desktopFocused = "false";
      f.document.activeElement = f.content; // Browser owns the editable already.
      // A marked beforeinput can arrive before CM6 has seen compositionstart.
      f.view.compositionStarted = f.view.composing = signal !== "beforeinput";
      const writes = f.document.selection.writes;
      if (signal === "compositionstart") f.sink.compositionStart();
      else if (signal === "compositionupdate") f.sink.compositionUpdate("ni");
      else
        f.content.dispatchEvent(
          Object.assign(new Event("beforeinput", { cancelable: true }), {
            inputType: "insertCompositionText",
            isComposing: true,
          }),
        );
      assertEquals(f.vim.insertMode, true);
      assertEquals(f.root.classList.values.has(VIM_NATIVE_CARET_CLASS), true);
      assertEquals(f.document.activeElement, f.content);
      assertEquals(f.view.contentFocuses, 0);
      assertEquals(f.document.selection.writes, writes);
      assertEquals(desktopCompositionActive(), true);
    } finally {
      f.close();
    }
  }
});

test("IME jj finalization closes a missing compositionend before publishing Normal", async () => {
  for (const transientBlur of [false, true]) {
    const f = createSinkFixture();
    try {
      f.setHead(2);
      f.sink.sink.focus();
      f.sink.sink.dispatchEvent(stroke("KeyI", "i"));
      f.view.composing = f.view.compositionStarted = true;
      f.sink.compositionStart();
      f.sink.compositionUpdate("j");
      f.view.dispatch({ changes: { from: 2, insert: "j'j" }, selection: { anchor: 5 } });
      if (transientBlur) f.document.activeElement = f.document.body;
      f.sink.compositionUpdate("j'j");
      // This DOM double does not send compositionend when focus moves. The
      // explicit abort fallback must end CM6's still-active composition itself.
      await sleep(220);
      assertEquals(f.compositionEnds(), 1);
      assertEquals(f.vim.insertMode, false);
      assertEquals(f.document.activeElement, f.sink.sink);
      assertEquals(f.view.composing, false);
      assertEquals(f.view.compositionStarted, false);
      assertEquals(f.root.classList.values.has(VIM_NATIVE_CARET_CLASS), false);
      assertEquals(f.document.selection.focusNode, null);
      assertEquals(f.view.state.doc.toString(), f.original);
      assertEquals(desktopCompositionActive(), false);
      f.sink.sink.dispatchEvent(stroke("KeyK"));
      assertEquals(f.commands.at(-1), "k");
    } finally {
      f.close();
    }
  }
});

test("clear to empty and focus restoration preserve the sole cursor owner in both modes", () => {
  const f = createSinkFixture();
  try {
    f.sink.sink.focus();
    f.sink.sink.dispatchEvent(stroke("KeyI", "i"));
    f.view.dispatch({ changes: { from: 0, to: f.view.state.doc.length, insert: "" } });
    assertEquals(f.root.classList.values.has(VIM_NATIVE_CARET_CLASS), true);
    f.vim.insertMode = false;
    f.signalMode();
    assertEquals(f.document.activeElement, f.sink.sink);
    assertEquals(f.root.classList.values.has(VIM_NATIVE_CARET_CLASS), false);
    f.content.focus();
    assertEquals(f.document.activeElement, f.sink.sink);
    assertEquals(f.root.classList.values.has(VIM_NATIVE_CARET_CLASS), false);
  } finally {
    f.close();
  }
});

test("a candidate BODY blur does not normalize Vim or rewrite the native caret before a late commit", async () => {
  for (const endBeforeBlur of [false, true]) {
    const f = createSinkFixture();
    let now = 1000;
    const clock = spyOn(Date, "now").mockImplementation(() => now);
    try {
      f.setHead(2);
      f.sink.sink.focus();
      f.sink.sink.dispatchEvent(stroke("KeyI", "i"));
      f.view.compositionStarted = f.view.composing = true;
      f.sink.compositionStart();
      f.view.dispatch({ changes: { from: 2, insert: "i" }, selection: { anchor: 3 } });
      const end = () => {
        f.view.compositionStarted = f.view.composing = false;
        f.sink.compositionEnd("试");
      };
      if (endBeforeBlur) end();
      f.document.activeElement = f.document.body;
      f.root.dispatchEvent(new Event("focusout"));
      await Promise.resolve();
      if (!endBeforeBlur) end();
      await Promise.resolve();
      f.sink.requestInsert();
      assertEquals(
        f.document.activeElement,
        f.document.body,
        "imperative Insert must not interrupt the pending native commit",
      );
      // The global commit hold is time-bounded, but BODY alone still does
      // not prove a new keyboard owner. No timer may implicitly send Esc.
      now += IME_COMPOSITION_END_HOLD_MS + 1;
      f.document.dispatchEvent(new Event("focusin"));
      await Promise.resolve();
      const writes = f.document.selection.writes;
      const focuses = f.view.contentFocuses;
      f.content.focus();
      f.document.dispatchEvent(new Event("focusin"));
      await Promise.resolve();
      const lateCommit = Object.assign(new Event("beforeinput", { cancelable: true }), {
        inputType: "insertText",
        isComposing: false,
        data: "试",
      });
      f.content.dispatchEvent(lateCommit);
      assertEquals(f.vim.insertMode, true);
      assertEquals(f.commands, ["i"]);
      assertEquals(f.document.activeElement, f.content);
      assertEquals(
        f.document.selection.writes,
        writes,
        "no native selection write on candidate return",
      );
      assertEquals(f.view.contentFocuses, focuses, "no imperative CM6 refocus");
      assertEquals(lateCommit.defaultPrevented, false);
    } finally {
      f.close();
      clock.mockRestore();
    }
  }
});

test("a confirmed focus destination settles only after the per-editor IME commit hold", async () => {
  for (const inWorkspace of [false, true]) {
    const f = createSinkFixture();
    let now = 1000;
    const clock = spyOn(Date, "now").mockImplementation(() => now);
    try {
      f.sink.sink.focus();
      f.sink.sink.dispatchEvent(stroke("KeyI", "i"));
      f.view.compositionStarted = f.view.composing = true;
      f.sink.compositionStart();
      const outside = new TestElement(f.document, inWorkspace ? "[data-desktop-region]" : "button");
      f.document.body.append(outside);
      f.document.activeElement = outside;
      f.root.dispatchEvent(new Event("focusout"));
      await Promise.resolve();
      f.view.compositionStarted = f.view.composing = false;
      f.sink.compositionEnd("字");
      await Promise.resolve();
      assertEquals(f.vim.insertMode, true, "compositionend is not the last native edit");
      now += IME_COMPOSITION_END_HOLD_MS + 1;
      f.document.dispatchEvent(new Event("focusin"));
      await Promise.resolve();
      assertEquals(f.vim.insertMode, inWorkspace);
      assertEquals(f.commands, inWorkspace ? ["i"] : ["i", "<Esc>"]);
      assertEquals(f.document.activeElement, outside, "exit must not steal focus");
    } finally {
      f.close();
      clock.mockRestore();
    }
  }
});

test("a later concrete focus destination resolves the candidate BODY exit without another editor blur", async () => {
  for (const inWorkspace of [false, true]) {
    const f = createSinkFixture();
    let now = 1000;
    const clock = spyOn(Date, "now").mockImplementation(() => now);
    try {
      f.sink.sink.focus();
      f.sink.sink.dispatchEvent(stroke("KeyI", "i"));
      f.view.compositionStarted = f.view.composing = true;
      f.sink.compositionStart();
      f.document.activeElement = f.document.body;
      f.root.dispatchEvent(new Event("focusout"));
      await Promise.resolve();
      f.view.compositionStarted = f.view.composing = false;
      f.sink.compositionEnd("字");
      await Promise.resolve();
      now += IME_COMPOSITION_END_HOLD_MS + 1;
      const outside = new TestElement(f.document, inWorkspace ? "[data-desktop-region]" : "button");
      f.document.body.append(outside);
      f.document.activeElement = outside;
      f.document.dispatchEvent(new Event("focusin"));
      await Promise.resolve();
      assertEquals(f.vim.insertMode, inWorkspace);
      assertEquals(f.document.activeElement, outside);
      // The pending observer is scoped to this exit, not a permanent global
      // listener that can normalize the editor again on later focus changes.
      f.vim.insertMode = true;
      f.document.dispatchEvent(new Event("focusin"));
      await Promise.resolve();
      assertEquals(f.vim.insertMode, true);
    } finally {
      f.close();
      clock.mockRestore();
    }
  }
});
