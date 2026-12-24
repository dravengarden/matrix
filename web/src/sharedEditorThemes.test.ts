import { test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { syntaxHighlighting } from "@codemirror/language";
import { EditorState, type Extension } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { createTheme } from "@mui/material";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import { cmTheme } from "./cmTheme";
import { promptSuggestionExtension } from "./composer/promptSuggestionExtension";
import { livePreviewExtensions } from "./composerExtensions";
import { reviewHighlightStyle } from "./review/codeSyntaxTheme";

const modules = (extensions: Extension) =>
  EditorState.create({ extensions }).facet(EditorView.styleModule);

test("[PERF-CI-16] a second editor adds no module to the document stylesheet", () => {
  // Built afresh for each editor, as a session switch does.
  const editor = () =>
    modules([
      // The theme @uiw/react-codemirror builds on every render.
      EditorView.theme({
        "&": { height: "100%", minHeight: null as never },
        "& .cm-scroller": { height: "100% !important" },
      }),
      cmTheme(createTheme()),
      livePreviewExtensions(),
      promptSuggestionExtension(() => {}),
      syntaxHighlighting(reviewHighlightStyle("light")),
    ]);
  const first = editor();
  const second = editor();
  assert(first.length > 4);
  assertEquals(second.length, first.length);
  second.forEach((module, index) => assert(module === first[index], `module ${index} was rebuilt`));
});

test("[PERF-CI-16] a different appearance still gets its own theme", () => {
  const spec = (fontSize: string) => ({ "&": { fontSize } });
  assert(EditorView.theme(spec("12px")) === EditorView.theme(spec("12px")));
  assert(EditorView.theme(spec("12px")) !== EditorView.theme(spec("13px")));
  assert(EditorView.theme(spec("12px")) !== EditorView.theme(spec("12px"), { dark: true }));
});

test("[PERF-CI-16] every module that mounts an editor shares its themes", () => {
  const root = new URL("./", import.meta.url).pathname;
  const mounts = readdirSync(root, { recursive: true, encoding: "utf8" }).filter((path) => {
    if (!/\.tsx?$/.test(path) || /\.test\.|Conformance|Fixture|\.stories\./.test(path)) return false;
    const source = readFileSync(root + path, "utf8");
    return (
      /import CodeMirror\b.*"@uiw\/react-codemirror"/.test(source) || source.includes("new EditorView(")
    );
  });
  assert(mounts.length >= 5);
  for (const path of mounts) {
    assert(
      /from ".*\/cmTheme"|import ".*\/sharedEditorThemes"/.test(readFileSync(root + path, "utf8")),
      `${path} mounts an editor without sharedEditorThemes`,
    );
  }
});
