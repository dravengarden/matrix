import { readDesktopCommandProviderSource } from "../appSource.test.ts";
import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { EditorState } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import {
  buildComposerEditorHandle,
  type ComposerEditorHandleDeps,
} from "../composer/composerEditorHandle";
import { focusElement } from "./DesktopWorkspaceController";
import { assertEquals } from "../../../tools/test-assert.ts";
import {
  desktopComposerOwnsWorkspace,
  desktopDefaultRegionForPane,
  desktopShouldBlockStaleVimSink,
  desktopVimSinkShouldHandleKeys,
} from "./desktopComposerOwnership.ts";

test("a Vim sink owns keys only while its containing region is focused", () => {
  assertEquals(desktopComposerOwnsWorkspace("prompt.composer"), true);
  assertEquals(desktopComposerOwnsWorkspace("conversation.transcript"), false);
  assertEquals(
    desktopVimSinkShouldHandleKeys({
      targetIsVimSink: true,
      targetRegionFocused: false,
    }),
    false,
  );
  assertEquals(
    desktopVimSinkShouldHandleKeys({
      targetIsVimSink: true,
      targetRegionFocused: true,
    }),
    true,
  );
  assertEquals(
    desktopVimSinkShouldHandleKeys({
      targetIsVimSink: false,
      targetRegionFocused: true,
    }),
    false,
  );
  assertEquals(
    desktopVimSinkShouldHandleKeys({
      targetIsVimSink: true,
      targetRegionFocused: true,
    }),
    true,
  );
  assertEquals(
    desktopVimSinkShouldHandleKeys({
      targetIsVimSink: true,
      targetRegionFocused: true,
    }),
    true,
  );
  assertEquals(
    desktopShouldBlockStaleVimSink({
      targetIsVimSink: true,
      targetRegionFocused: false,
    }),
    true,
  );
  assertEquals(
    desktopShouldBlockStaleVimSink({
      targetIsVimSink: false,
      targetRegionFocused: false,
    }),
    false,
  );
});

test("workspace capture blocks a stale Prompt sink after Conversation is highlighted", async () => {
  const provider = await readDesktopCommandProviderSource();
  const controller = await readFile(
    new URL("./DesktopWorkspaceController.tsx", import.meta.url),
    "utf8",
  );
  const vim = await readFile(new URL("./vim/imeAutoInsertVim.ts", import.meta.url), "utf8");
  assertEquals(provider.includes("desktopShouldBlockStaleVimSink("), true);
  assertEquals(provider.includes("!textEditorOwnsKey && !event.metaKey && !event.altKey"), true);
  assertEquals(controller.includes("desktopRegionFromPointerTarget("), true);
  assertEquals(controller.includes("desktopPointerLeftComposer("), true);
  assertEquals(controller.includes("desktopPointerLeftRegion("), true);
  assertEquals(vim.includes('dataset.desktopFocused !== "true"'), true);
  assertEquals(vim.includes("if (!this.cm) this.connect();"), true);
  assertEquals(vim.includes("this.active === this.view.contentDOM"), true);
});

test("pointerdown on a Conversation tab leaves the Sessions region", async () => {
  const ownership = await readFile(
    new URL("./desktopComposerOwnership.ts", import.meta.url),
    "utf8",
  );
  assertEquals(ownership.includes("export function desktopPointerLeftRegion("), true);
  assertEquals(ownership.includes('active.closest("[data-desktop-region]")'), true);
  assertEquals(ownership.includes("return !owned.contains(target);"), true);
});

test("Conversation chrome without a nested region still owns the transcript", () => {
  assertEquals(desktopDefaultRegionForPane("conversation"), "conversation.transcript");
  assertEquals(desktopDefaultRegionForPane("sessions"), "sessions.list");
  assertEquals(desktopDefaultRegionForPane("prompt"), "prompt.composer");
  assertEquals(desktopDefaultRegionForPane("unknown"), null);
});

/** Exercise both region restoration and the imperative composer handle. No
 * global mode is consulted: a hidden buffer can be Insert while the active
 * one is Normal, and CM6 can already have rewritten its root CSS classes. */
function focusFixture(mode: "normal" | "visual" | "insert" | null) {
  const focused: string[] = [];
  const active = { element: null as object | null };
  const root = {
    querySelector: (selector: string) =>
      selector === "[data-vim-command-sink]" && mode !== null
        ? sink
        : selector.startsWith(".cm-content")
          ? content
          : null,
  };
  const sink = {
    dataset: { vimMode: mode },
    closest: (selector: string) => (selector === ".cm-editor" ? root : null),
    focus: () => {
      focused.push("sink");
      active.element = sink;
    },
  };
  const content = {
    focus: () => {
      focused.push("content");
      active.element = content;
    },
  };
  const region = {
    dataset: { desktopRegion: "prompt.composer" },
    querySelector: (selector: string) => {
      if (selector === "[data-desktop-active-editor='true']") return root;
      // The inactive buffer is irrelevant even if its native edit is present.
      if (selector.startsWith(".cm-content")) throw Error("must use active editor scope");
      return null;
    },
    scrollIntoView() {},
  };
  const view = {
    state: EditorState.create({ doc: "some text" }),
    dom: root,
    contentDOM: content,
    root: {
      get activeElement() {
        return active.element;
      },
    },
    composing: false,
    compositionStarted: false,
    dispatch(spec: Parameters<EditorState["update"]>[0]) {
      this.state = this.state.update(spec).state;
    },
    focus: () => content.focus(),
  };
  const handle = buildComposerEditorHandle({
    cmRef: { current: { view: view as unknown as EditorView } },
    vimApiRef: { current: null },
    selectedSlashCommandRef: { current: null },
    vim: mode !== null,
    touchInput: false,
    afterTouchComposition: (_view, run) => run(false),
    runViewCommand: () => {},
  } as ComposerEditorHandleDeps);
  return { active, focused, sink, content, region, handle, view };
}

test("workspace focuses the active buffer's Normal/Visual sink without touching contentDOM", () => {
  for (const mode of ["normal", "visual", "insert", null] as const) {
    const f = focusFixture(mode);
    focusElement(f.region as unknown as HTMLElement);
    const native = mode === "insert" || mode === null;
    assertEquals(f.focused, [native ? "content" : "sink"]);
    assertEquals(f.active.element, native ? f.content : f.sink);
  }
});

test("imperative composer focus, focusEnd and focusSelection obey the mounted Vim mode", () => {
  for (const mode of ["normal", "visual", "insert", null] as const) {
    const f = focusFixture(mode);
    const native = mode === "insert" || mode === null;
    for (const focus of [
      f.handle.focus,
      f.handle.focusEnd,
      () => f.handle.focusSelection({ anchor: 3, head: 3 }),
    ]) {
      f.active.element = null;
      focus();
      assertEquals(f.active.element, native ? f.content : f.sink);
    }
    assertEquals(f.focused, Array(3).fill(native ? "content" : "sink"));
    assertEquals(f.view.state.selection.main.head, 3);
  }
});

test("imperative focus does not refocus an Insert editor with native composition ownership", () => {
  const f = focusFixture("insert");
  f.active.element = f.content;
  f.view.compositionStarted = true;
  f.handle.focus();
  assertEquals(f.focused, []);
  assertEquals(f.active.element, f.content);
});

test("clearing the Desktop composer never moves its content onto a transient layer", () => {
  for (const touchInput of [false, true]) {
    const opacity: string[] = [];
    const style = {
      set opacity(value: string) {
        opacity.push(value);
      },
    };
    const frame = globalThis.requestAnimationFrame;
    globalThis.requestAnimationFrame = (run) => {
      run(0);
      return 0;
    };
    try {
      let state = EditorState.create({ doc: "sent" });
      const view = {
        get state() {
          return state;
        },
        contentDOM: { style },
        dispatch: (spec: Parameters<EditorState["update"]>[0]) => {
          state = state.update(spec).state;
        },
      };
      buildComposerEditorHandle({
        cmRef: { current: { view: view as unknown as EditorView } },
        vimApiRef: { current: null },
        selectedSlashCommandRef: { current: null },
        touchInput,
        afterTouchComposition: (_view, run) => run(false),
        runViewCommand: () => {},
      } as ComposerEditorHandleDeps).clear();
      assertEquals(state.doc.length, 0);
      assertEquals(opacity, touchInput ? ["0.999", ""] : []);
    } finally {
      globalThis.requestAnimationFrame = frame;
    }
  }
});
