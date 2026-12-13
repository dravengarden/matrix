import { test } from "bun:test";
import { markdown } from "@codemirror/lang-markdown";
import { EditorState } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import {
  INLINE_PREVIEW_FOREGROUND_PARSE_BUDGET_MS,
  inlinePreviewStateKey,
} from "./inline-preview.ts";

function fakeView(state: EditorState, hasFocus: boolean): EditorView {
  return {
    state,
    hasFocus,
    root: { activeElement: null },
    dom: {
      ownerDocument: { activeElement: null },
      contains: () => false,
    },
  } as unknown as EditorView;
}

test("[PERF-CI] mdlive caps foreground synchronous parsing to <=16ms", () => {
  assert(
    INLINE_PREVIEW_FOREGROUND_PARSE_BUDGET_MS > 0 &&
      INLINE_PREVIEW_FOREGROUND_PARSE_BUDGET_MS <= 16,
    `expected bounded foreground parse budget <=16ms, got ${INLINE_PREVIEW_FOREGROUND_PARSE_BUDGET_MS}`,
  );
});

test("[PERF-CI] same-line horizontal cursor moves on plain prose produce an identical preview key", () => {
  const doc = [
    "# Heading one",
    "",
    "Plain paragraph with no inline syntax markers at all.",
    "",
    "- **bold** item with [a link](https://example.com)",
    "```ts",
    "const x = 1;",
    "```",
  ].join("\n");
  let state = EditorState.create({ doc, extensions: [markdown()] });
  const plainLine = state.doc.line(3);
  state = state.update({ selection: { anchor: plainLine.from } }).state;
  const baselineKey = inlinePreviewStateKey(fakeView(state, true));

  // Moving across plain text on the same line keeps the exact same key (0 rebuilds).
  let keyChanges = 0;
  for (let offset = 1; offset <= 15; offset++) {
    state = state.update({ selection: { anchor: plainLine.from + offset } }).state;
    if (inlinePreviewStateKey(fakeView(state, true)) !== baselineKey) keyChanges += 1;
  }
  assertEquals(keyChanges, 0);

  // Moving onto a different line changes the key so markers reveal/hide.
  state = state.update({ selection: { anchor: 2 } }).state;
  assert(
    inlinePreviewStateKey(fakeView(state, true)) !== baselineKey,
    "moving to a different line must change the preview key",
  );

  // Moving inside a line with links/emphasis tracks exact offsets so link reveal updates.
  const listLine = state.doc.line(5);
  state = state.update({ selection: { anchor: listLine.from } }).state;
  const atListStart = inlinePreviewStateKey(fakeView(state, true));
  const linkOffset = listLine.text.indexOf("[a link]");
  state = state.update({ selection: { anchor: listLine.from + linkOffset + 2 } }).state;
  const insideLink = inlinePreviewStateKey(fakeView(state, true));
  assert(insideLink !== atListStart, "entering a link must change the preview key");

  // Unfocused view collapses to a single stable key regardless of selection.
  const origHtmlElement = globalThis.HTMLElement;
  globalThis.HTMLElement = class {} as unknown as typeof HTMLElement;
  try {
    assertEquals(inlinePreviewStateKey(fakeView(state, false)), "blur");
  } finally {
    globalThis.HTMLElement = origHtmlElement;
  }
});
