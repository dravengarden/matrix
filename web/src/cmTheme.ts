import "./ui/primitives/sharedEditorThemes";
import type { Theme } from "@mui/material";
import { prefersCoarsePointer } from "./platform";
import { CSS_TOKENS as colors } from "./ui/themes/variables";
import { UI_TYPE } from "./ui/tokens/designTokens";
import { EditorView } from "@codemirror/view";
import type { Extension } from "@codemirror/state";

/** Vim's block is a copy of the document glyph on a separate cursor layer.
 * Desktop may leave native focus on that editor while a popup or leader
 * owns the keys. Only a truly focused editor on an uncovered plane is solid.
 */
function vimBlockCursorStyles(coarse: boolean) {
  const accent = colors.editor.cursor;
  // Retain the old paint on coarse-pointer surfaces. Desktop Vim is
  // deliberately separate from the Mobile native caret and its IME path.
  if (coarse) {
    return {
      ".cm-fat-cursor": {
        background: `${accent} !important`,
        color: `${colors.accent.onSolid} !important`,
      },
      "&:not(.cm-focused) .cm-fat-cursor": {
        background: "none !important",
        outline: `solid 1px ${accent}`,
      },
      "&:focus-within:not(.cm-focused) .cm-fat-cursor, &.cm-vim-command-focused:not(.cm-focused) .cm-fat-cursor":
        {
          background: `${accent} !important`,
          color: `${colors.accent.onSolid} !important`,
          outline: "none !important",
          opacity: "1 !important",
        },
      "&:not(.cm-focused):not(:focus-within):not(.cm-vim-command-focused) .cm-fat-cursor": {
        background: "transparent !important",
        color: "transparent !important",
        opacity: "0 !important",
        outline: "none !important",
      },
    };
  }
  // Empty Normal has exactly one position. Anchor the block to the real
  // line even when coordsAtPos returned null during the Insert handoff.
  const empty = "[data-vim-empty=true]:not(.cm-vim-native-caret) > .cm-scroller.cm-vimMode";
  const block = `${empty} > .cm-content > .cm-line:first-child::before`;
  const focused =
    "html:not([data-desktop-overlay-active]:not([data-desktop-overlay-active=''])) &:focus-within";
  return {
    [`&${empty} > .cm-vimCursorLayer`]: { display: "none !important" },
    [`&${block}`]: {
      content: '""',
      position: "absolute",
      pointerEvents: "none",
      width: "1ch",
      height: "1lh",
    },
    [`.cm-fat-cursor, &${block}`]: {
      background: `color-mix(in oklch, ${colors.text.muted} 22%, transparent) !important`,
      outline: `1px solid color-mix(in oklch, ${colors.text.muted} 52%, transparent) !important`,
      // Make only the duplicate glyph transparent, not the document glyph
      // below the cursor. Keep the resting block visible without blinking.
      color: "transparent !important",
      opacity: "1 !important",
    },
    // :focus-within includes the non-editable Vim Normal command sink.
    // Unlike .cm-focused it cannot leave a solid block on an unfocused
    // editor; the document layer marker also covers overlays that never
    // move native focus off the editor.
    [`${focused} .cm-fat-cursor, ${focused}${block}`]: {
      background: `${colors.accent.solid} !important`,
      color: `${colors.accent.onSolid} !important`,
      outline: "none !important",
      opacity: "1 !important",
    },
  };
}

// Map a MUI theme to a CodeMirror theme so the editor surface — and its
// autocomplete tooltip — read as native Material: palette, typography, the
// accent for caret/selection, light vs dark. Pure styling, no behavior. Driven
// from theme tokens so it tracks light/dark + accent changes automatically.
// (Task composer-cm6, plan Step 6 — the "yes, customizable to MUI" answer.)
export function cmTheme(theme: Theme, mono = false): Extension {
  const dark = theme.palette.mode === "dark";
  const coarse = prefersCoarsePointer();
  const accent = colors.editor.cursor;
  // Match the MUI theme's own typography so the editor text is indistinguishable
  // from a real MUI input.
  const fontStack =
    theme.typography.fontFamily ??
    'system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif';
  // Zed-style monospace buffer font, used when `mono` is on (vim mode). CJK has
  // no glyphs in these faces, so Chinese falls back to the system CJK font —
  // same as Zed; this is why mono is gated to vim, not to normal prose chat.
  const monoStack =
    'ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace';
  const editorFont = mono ? monoStack : fontStack;
  // On Desktop, match UI_TYPE.base (root-relative rem anchored at 10.4px = 65% default)
  // so composer prose aligns with the v4 type scale and tracks global font scale;
  // on Mobile keep `1rem`.
  const editorFontSize = coarse ? "1rem" : UI_TYPE.base;
  return EditorView.theme(
    {
      "&": {
        color: colors.text.primary,
        backgroundColor: "transparent",
        fontSize: editorFontSize,
        // Keep the vendored live-preview CSS interface, but all paints
        // resolve from the same document tokens (no standalone palette).
        "--atomic-editor-fg": colors.text.primary,
        "--atomic-editor-fg-muted": colors.text.secondary,
        "--atomic-editor-fg-faint": colors.text.disabled,
        "--atomic-editor-bg": colors.surface.inset,
        "--atomic-editor-bg-panel": colors.surface.panel,
        "--atomic-editor-bg-surface": colors.element.hover,
        "--atomic-editor-border": colors.border.default,
        "--atomic-editor-accent": colors.accent.solid,
        "--atomic-editor-accent-bright": colors.accent.fg,
        "--atomic-editor-accent-soft": colors.accent.border,
        "--atomic-editor-link": colors.text.link,
        "--atomic-editor-link-hover": colors.text.linkHover,
        "--atomic-editor-code-bg": colors.accent.bg,
        "--atomic-editor-selection-bg": colors.editor.selection,
        "--atomic-editor-initial-reveal-bg": colors.highlight.mention,
        "--atomic-editor-initial-reveal-bg-strong": colors.accent.border,
        "--atomic-editor-search-bg": colors.editor.findMatch,
        "--atomic-editor-search-bg-active": colors.editor.findMatchActive,
      },
      ".cm-content": {
        fontFamily: editorFont,
        fontSize: editorFontSize,
        // The MUI-outline shell owns the padding (see ComposerEditor).
        padding: "0",
        caretColor: accent,
        lineHeight: "var(--matrix-reading-line-height, var(--cowboy-reading-line-height, 1.5))",
        // `min-height: 100%` makes the contenteditable FILL the scroller, so the
        // empty area below the text is part of `.cm-content` — a long-press there
        // lands on the editable element, iOS resolves a caret (doc end), and the
        // Paste menu appears. This is exactly what Obsidian's mobile editor does
        // (verified against its `.cm-content` CSS: `min-height:100%`). Without it
        // the empty area is the non-editable `.cm-scroller`, so iOS finds no caret
        // target and shows nothing — the long-press only worked ON the text. (An
        // earlier note here claimed min-height BROKE the menu; that was a
        // misdiagnosis confounded by the now-removed drawSelection/translateZ
        // hacks — the transparent caret had no anchor regardless of the fill.)
        // No effect on the compact composer: its scroller is content-height, so
        // 100% resolves to that — it only fills the fixed-height fullscreen editor.
        minHeight: "100%",
      },
      ".cm-scroller": {
        fontFamily: editorFont,
        fontSize: editorFontSize,
        lineHeight: "var(--matrix-reading-line-height, var(--cowboy-reading-line-height, 1.5))",
        // Deliberately no compositing layer. The current normal-flow editor has
        // no fixed-body repaint bug, and the retired translateZ workaround
        // interfered with iOS native text interaction. See mdlive/PITFALLS.md.
      },
      ".cm-cursor, .cm-dropCursor": { borderLeftColor: accent },
      ...vimBlockCursorStyles(coarse),
      // The placeholder and the first document character must share the exact
      // same inline origin. Vim's block cursor is paint, not layout: reserving a
      // character cell only for `.cm-placeholder` made the prompt jump left by
      // 1.15ch as soon as the first character was entered. This stays ungated so
      // Normal / Insert / blur all inherit CodeMirror's zero-offset placeholder.
      // Don't blink the block cursor (Zed keeps it solid). The vim cursor layer
      // blinks via a JS-set CSS animation on `.cm-vimCursorLayer`; cancel it.
      ".cm-cursorLayer.cm-vimCursorLayer": { animation: "none !important" },
      // Insert mode owns a real native caret (required by macOS/iOS IME). Vim's
      // synchronous mode callback publishes `.cm-vim-native-caret` before the
      // WebView commits focus, so the stale Vim layer cannot share a paint with
      // the native caret. Browser focus is deliberately NOT a fallback: Desktop
      // workspace navigation focuses `.cm-content` before the Normal-mode sink
      // takes ownership, and hiding the layer from `.cm-focused` leaves that
      // legitimate Normal frame with neither a native nor a Vim cursor.
      // Normal/Visual remove this class and retain their block cursor.
      "&.cm-vim-native-caret .cm-cursorLayer.cm-vimCursorLayer": {
        display: "none !important",
      },
      ".cm-placeholder": { color: colors.text.placeholder },
      "&.cm-focused": { outline: "none" },
      // Selection — use the MUI selection token in both the focused and
      // unfocused states so it matches a real input.
      "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection":
        { backgroundColor: colors.editor.selection },
      // Desktop Vim Visual mode keeps focus on its IME-safe command sink, so
      // native ::selection is not painted. Its Desktop-only decoration uses the
      // same semantic selection colour, with enough opacity to remain legible
      // on both light and dark themes.
      ".cm-vim-visual-selection": {
        backgroundColor: colors.editor.selection,
        borderRadius: "2px",
      },
      ".cm-vim-visual-line": {
        backgroundColor: colors.editor.selectionInactive,
      },
      // Autocomplete popup → MUI Paper.
      ".cm-tooltip": {
        backgroundColor: colors.surface.elevated,
        color: colors.text.primary,
        border: `1px solid ${colors.border.default}`,
        borderRadius: "8px",
        boxShadow: colors.shadow.panel,
        overflow: "hidden",
      },
      ".cm-tooltip.cm-tooltip-autocomplete > ul": {
        fontFamily: fontStack,
        maxHeight: "15rem",
      },
      ".cm-tooltip.cm-tooltip-autocomplete > ul > li": {
        padding: "6px 12px",
        lineHeight: "1.4",
      },
      ".cm-tooltip-autocomplete ul li[aria-selected]": {
        backgroundColor: colors.element.hover,
        color: colors.text.primary,
      },
      ".cm-tooltip-autocomplete ul li.cm-completion-held": {
        color: colors.text.disabled,
        cursor: "default",
      },
      ".cm-completionLabel": { fontFamily: fontStack },
      ".cm-completionDetail": {
        color: colors.text.secondary,
        fontStyle: "normal",
        marginLeft: "8px",
        fontSize: "0.85em",
      },
      // `@path` / `/skill` chips (see fileTokenWidget).
      ".cm-token-chip": {
        display: "inline-flex",
        alignItems: "center",
        padding: "0 6px",
        margin: "0 1px",
        borderRadius: "6px",
        backgroundColor: colors.editor.selectionInactive,
        color: colors.text.primary,
        fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
        fontSize: "0.9em",
        lineHeight: "1.5",
        whiteSpace: "nowrap",
        cursor: "default",
      },
      // GFM task checkbox. The vendored mdlive emits a NATIVE <input
      // type=checkbox>, which on iOS WebKit renders as a gray hollow CIRCLE
      // (accent-color only tints the checked state) — out of place next to the
      // Material composer ("样式有点丑"). Override to an Obsidian-style rounded
      // square: empty box w/ a muted border when unchecked, accent fill + white
      // tick when done. `input.` + the CM-theme class prefix beats the vendored
      // plain-class rule, so this stays in OUR file (mdlive CSS is DO-NOT-EDIT).
      // Footprint stays 0.9em box + 0.3em gap so the shared list alcove math
      // (ALCOVE_EM in inline-preview.ts) is untouched.
      "input.cm-atomic-task-checkbox": {
        appearance: "none",
        WebkitAppearance: "none",
        boxSizing: "border-box",
        width: "0.9em",
        height: "0.9em",
        margin: "0 0.3em 0 0",
        verticalAlign: "-0.15em",
        position: "relative",
        border: `1.5px solid ${colors.text.placeholder}`,
        borderRadius: "0.28em",
        backgroundColor: "transparent",
        cursor: "pointer",
        transition: "background-color 0.12s ease, border-color 0.12s ease",
      },
      "input.cm-atomic-task-checkbox:hover": { borderColor: accent },
      "input.cm-atomic-task-checkbox:checked": {
        backgroundColor: accent,
        borderColor: accent,
      },
      // The tick — a rotated bottom-right border corner, classic CSS checkmark.
      "input.cm-atomic-task-checkbox:checked::after": {
        content: '""',
        position: "absolute",
        left: "0.28em",
        top: "0.08em",
        width: "0.2em",
        height: "0.42em",
        border: `solid ${colors.accent.onSolid}`,
        borderWidth: "0 0.12em 0.12em 0",
        transform: "rotate(45deg)",
      },
      // Bold must read as bold in CJK too. PingFang (and most CJK system
      // fonts) stop at Semibold, so `700` alone barely separates 加粗 from
      // body text that is already near full contrast. Bold takes the full
      // ink colour and a hairline stroke that thickens CJK strokes the way
      // a real Bold cut would; Latin bold only gains a fraction of a pixel.
      // Headings share the treatment.
      ".cm-atomic-strong, .cm-atomic-strong *, .cm-line.cm-atomic-h1, .cm-line.cm-atomic-h2, .cm-line.cm-atomic-h3":
        {
          color: colors.text.primary,
          fontWeight: 700,
          WebkitTextStroke: "0.025em currentColor",
        },
      // Inline code is a chip in the body colour, not a second link colour:
      // the markdown highlighter tints monospace tokens with the accent, which
      // made `code` indistinguishable from a link.
      ".cm-atomic-inline-code, .cm-atomic-inline-code *": {
        color: colors.text.primary,
      },
      // `==highlight==` (composerHighlight.ts + the mdlive node-class entries).
      // A yellow marker like Obsidian — theme-tuned: a solid warm yellow on
      // light (default dark text stays legible), a translucent amber on dark
      // (inherited light text stays legible). box-decoration-break so a wrapped
      // highlight keeps its rounding on each line fragment.
      ".cm-atomic-highlight": {
        backgroundColor: colors.highlight.match,
        color: colors.text.primary,
        borderRadius: "3px",
        padding: "0 1px",
        WebkitBoxDecorationBreak: "clone",
        boxDecorationBreak: "clone",
      },
    },
    { dark },
  );
}
