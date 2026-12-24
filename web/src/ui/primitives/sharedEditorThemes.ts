// CodeMirror keeps every theme module it has mounted in one document `<style>`
// for good, and rewrites that whole element whenever it meets a new one. WebKit
// then recalculates the style of the entire document. `@uiw/react-codemirror`
// builds a theme on every render, and so do our own dynamic themes, so each
// session switch paid that recalculation and left the next one more rules.
//
// Equal specs therefore share one module: only a new appearance reaches the
// document stylesheet. Specs must stay a bounded set (appearance, font size,
// wrapping), never a per-document value. Import this module for its effect
// wherever an editor can be created; `cmTheme.ts` already covers its users.
import type { Extension } from "@codemirror/state";
import { EditorView } from "@codemirror/view";

const themes = new Map<string, Extension>();
const createTheme = EditorView.theme;

EditorView.theme = (spec, options) => {
  const key = JSON.stringify([options?.dark === true, spec]);
  let theme = themes.get(key);
  if (!theme) {
    theme = createTheme.call(EditorView, spec, options);
    themes.set(key, theme);
  }
  return theme;
};
