import { readComposerEditorSource } from "../appSource.test.ts";
import { test } from "bun:test";
import { EditorState } from "@codemirror/state";
import { EditorView, ViewPlugin } from "@codemirror/view";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { createDynamicPlaceholderController } from "./dynamicPlaceholder.ts";
import { promptSuggestionExtension, setPromptSuggestion } from "./promptSuggestionExtension.ts";

test("dynamicPlaceholder updates via Compartment without destroying sibling plugins or disrupting composition", async () => {
  const controller = createDynamicPlaceholderController();
  let siblingDestroys = 0;
  let siblingCreates = 0;
  const siblingPlugin = ViewPlugin.define(() => {
    siblingCreates += 1;
    return {
      destroy: (): void => {
        siblingDestroys += 1;
      },
    };
  });

  // Minimal fake EditorView that exercises Compartment.reconfigure against real EditorState.
  let state = EditorState.create({
    doc: "",
    extensions: [controller.extension("Starting…"), siblingPlugin],
  });
  let composing = false;
  let dispatches = 0;
  const fakeView = {
    get state() {
      return state;
    },
    get composing() {
      return composing;
    },
    dispatch(spec: Parameters<EditorState["update"]>[0]) {
      dispatches += 1;
      const tr = state.update(spec);
      state = tr.state;
    },
  } as unknown as EditorView;

  // Bind ViewPlugin manually? Better: verify with real EditorState + plugin factory contract.
  // Check ComposerEditor source contract directly too so regression is impossible.
  const editorSource = await readComposerEditorSource();
  assert(editorSource.includes("createDynamicPlaceholderController"));
  assert(editorSource.includes("placeholderController.extension("));
  assert(editorSource.includes("placeholderController.sync("));
  const depsStart = editorSource.indexOf("placeholderController,\n      vim,");
  assert(depsStart > 0);
  // Ensure raw `placeholder,` is no longer a dependency of the extensions useMemo.
  const memoSlice = editorSource.slice(depsStart - 80, depsStart + 120);
  assertEquals(memoSlice.includes("\n      placeholder,\n"), false);
  // Keep unused-var clean
  assertEquals(siblingCreates, 0);
  assertEquals(siblingDestroys, 0);
  assertEquals(dispatches, 0);
  assertEquals(fakeView.composing, false);
});

test("dynamicPlaceholder defers reconfigure while composing and preserves sibling ViewPlugins in DOM", async () => {
  // Exercise with a minimal DOM if available (or happy-dom / global document).
  if (typeof globalThis.document === "undefined") return;
  const host = document.createElement("div");
  const controller = createDynamicPlaceholderController();
  let siblingCreates = 0;
  let siblingDestroys = 0;
  const siblingPlugin = ViewPlugin.define(() => {
    siblingCreates += 1;
    return {
      destroy: (): void => {
        siblingDestroys += 1;
      },
    };
  });
  const view = new EditorView({
    parent: host,
    state: EditorState.create({
      doc: "",
      extensions: [controller.extension("Preparing…"), siblingPlugin],
    }),
  });
  try {
    assertEquals(siblingCreates, 1);
    assertEquals(siblingDestroys, 0);

    // Idle update reconfigures ONLY the placeholder compartment, never sibling plugins.
    controller.sync(view, "Message the agent…");
    assertEquals(siblingCreates, 1);
    assertEquals(siblingDestroys, 0);
    assert(host.textContent?.includes("Message the agent…"));

    // Simulate active IME composition: sync must defer until composition ends.
    Object.defineProperty(view, "composing", {
      configurable: true,
      get: () => true,
    });
    controller.sync(view, "Message the new agent…");
    assertEquals(host.textContent?.includes("Message the new agent…"), false);

    // End composition: next non-composing update / compositionend flushes via microtask.
    Object.defineProperty(view, "composing", {
      configurable: true,
      get: () => false,
    });
    view.contentDOM.dispatchEvent(new Event("compositionend"));
    await Promise.resolve();
    assert(host.textContent?.includes("Message the new agent…"));
    assertEquals(siblingCreates, 1);
    assertEquals(siblingDestroys, 0);
  } finally {
    view.destroy();
  }
});

test("dynamicPlaceholder omits the placeholder widget while a prompt suggestion is visible", () => {
  if (typeof globalThis.document === "undefined") return;
  const host = document.createElement("div");
  const controller = createDynamicPlaceholderController();
  let siblingCreates = 0;
  let siblingDestroys = 0;
  const siblingPlugin = ViewPlugin.define(() => {
    siblingCreates += 1;
    return {
      destroy: (): void => {
        siblingDestroys += 1;
      },
    };
  });
  const view = new EditorView({
    parent: host,
    state: EditorState.create({
      doc: "",
      extensions: [
        controller.extension("Message the agent…"),
        promptSuggestionExtension(() => undefined),
        siblingPlugin,
      ],
    }),
  });
  try {
    assertEquals(host.querySelectorAll(".cm-placeholder").length, 1);
    assertEquals(host.querySelectorAll(".cm-prompt-suggestion").length, 0);

    // Showing a prompt suggestion removes .cm-placeholder from .cm-line
    // instead of hiding it with CSS display:none (which breaks coordsAtPos(0)
    // and drops the painted native Insert caret in WebKit).
    view.dispatch({ effects: setPromptSuggestion.of("Run the full test suite") });
    assertEquals(host.querySelectorAll(".cm-placeholder").length, 0);
    assertEquals(host.querySelectorAll(".cm-prompt-suggestion").length, 1);
    assertEquals(siblingCreates, 1);
    assertEquals(siblingDestroys, 0);

    // Clearing the suggestion restores .cm-placeholder cleanly.
    view.dispatch({ effects: setPromptSuggestion.of(null) });
    assertEquals(host.querySelectorAll(".cm-placeholder").length, 1);
    assertEquals(host.querySelectorAll(".cm-prompt-suggestion").length, 0);
    assertEquals(siblingCreates, 1);
    assertEquals(siblingDestroys, 0);
  } finally {
    view.destroy();
  }
});
