// vendored from kenforthewin/atomic-editor@eba2066, MIT — see ./SYNC.md
// DO NOT EDIT by hand (except `// LOCAL:`-tagged lines logged in SYNC.md).
// @ts-nocheck — LOCAL: vendored third-party code, not re-typechecked under
// cowboy strict tsconfig (noUncheckedIndexedAccess flags upstream index access
// as noise; runtime is unaffected). Re-apply on every upstream sync. See SYNC.md.
import { HighlightStyle, syntaxHighlighting } from '@codemirror/language';
import { EditorView } from '@codemirror/view';
import { tags as t } from '@lezer/highlight';
import type { Extension } from '@codemirror/state';

// LOCAL: colour fallback aliases use Matrix's semantic theme variables.
// The prefixed customization seam remains available; no local palette.
export const atomicEditorTheme: Extension = EditorView.theme(
  {
    '&': {
      color: 'var(--atomic-editor-fg, var(--cb-text-primary))',
      backgroundColor: 'transparent',
      fontFamily: 'var(--atomic-editor-font, system-ui, -apple-system, BlinkMacSystemFont, sans-serif)',
      fontSize: 'var(--atomic-editor-body-size, 1rem)',
      height: '100%',
    },
    '.cm-scroller': {
      fontFamily: 'var(--atomic-editor-font, system-ui, -apple-system, BlinkMacSystemFont, sans-serif)',
      lineHeight: 'var(--atomic-editor-body-leading, 1.7)',
      overflow: 'auto',
    },
    '.cm-content': {
      caretColor: 'var(--atomic-editor-accent-bright, var(--cb-accent-fg))',
      padding: '0',
      paddingBottom: '40vh',
      // CM6's base theme sets `min-width: max-content` on
      // `.cm-content` so it always grows to fit its widest child.
      // That defeats every width constraint on our block widgets
      // (tables especially): a wide table tells `.cm-content`
      // "I'm 800px", content grows to 800px, and the scroller
      // shows horizontal scroll — the "editor overflows
      // horizontally" behavior you see on mobile when a wide
      // table enters the viewport. Forcing `min-width: 0` lets
      // the content box stay at its parent width; wide children
      // are expected to own their own horizontal scroll (see
      // `.cm-atomic-table-scroll`) rather than pushing the
      // content.
      minWidth: '0',
    },
    '.cm-line': {
      padding: '0',
      // Force-wrap words that have no natural break opportunity —
      // long URLs, base64 chunks, and code tokens that would
      // otherwise overflow the line and push the scroll container
      // wider than the viewport. Without this, long unbroken
      // tokens blow past the reading column and we get the
      // transient horizontal overflow on mobile.
      overflowWrap: 'anywhere',
    },
    '&.cm-focused': {
      outline: 'none',
    },
    '.cm-cursor, .cm-dropCursor': {
      borderLeftColor: 'var(--atomic-editor-accent-bright, var(--cb-accent-fg))',
      borderLeftWidth: '2px',
    },
    // The focused-selection selector must mirror CodeMirror's base-theme
    // path (`&dark.cm-focused > .cm-scroller > .cm-selectionLayer
    // .cm-selectionBackground`, which paints a default `#233`). A flat
    // `.cm-selectionBackground` rule loses on specificity, so the
    // `--atomic-editor-selection-bg` token silently had no effect. This
    // matches the depth (the same approach oneDark uses) so the token
    // actually wins, while keeping the unfocused + native fallbacks.
    '&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, ::selection':
      {
        backgroundColor:
          'var(--atomic-editor-selection-bg, var(--cb-editor-selection))',
      },
    '.cm-activeLine': {
      backgroundColor: 'transparent',
    },
    '.cm-gutters': {
      display: 'none',
    },
    '.cm-tooltip': {
      backgroundColor: 'var(--atomic-editor-bg-surface, var(--cb-element-hover))',
      color: 'var(--atomic-editor-fg, var(--cb-text-primary))',
      border: '1px solid var(--atomic-editor-border, var(--cb-border-default))',
      borderRadius: '6px',
    },
    '.cm-panels': {
      backgroundColor: 'var(--atomic-editor-bg-panel, var(--cb-surface-panel))',
      color: 'var(--atomic-editor-fg, var(--cb-text-primary))',
      borderColor: 'var(--atomic-editor-border, var(--cb-border-default))',
    },
    '.cm-panel.cm-search': {
      padding: '8px 12px',
      fontFamily: 'var(--atomic-editor-font, system-ui, sans-serif)',
    },
    '.cm-panel.cm-search input, .cm-panel.cm-search button, .cm-panel.cm-search label': {
      fontFamily: 'var(--atomic-editor-font, system-ui, sans-serif)',
      fontSize: '0.8125rem',
    },
    '.cm-panel.cm-search input[type=text]': {
      backgroundColor: 'var(--atomic-editor-bg, var(--cb-surface-inset))',
      color: 'var(--atomic-editor-fg, var(--cb-text-primary))',
      border: '1px solid var(--atomic-editor-border, var(--cb-border-default))',
      borderRadius: '4px',
      padding: '4px 8px',
    },
    '.cm-panel.cm-search button': {
      backgroundColor: 'transparent',
      color: 'var(--atomic-editor-fg-muted, var(--cb-text-secondary))',
      border: '1px solid var(--atomic-editor-border, var(--cb-border-default))',
      borderRadius: '4px',
      padding: '4px 10px',
      cursor: 'pointer',
    },
    '.cm-searchMatch': {
      backgroundColor:
        'var(--atomic-editor-search-bg, var(--cb-editor-findMatch))',
      borderRadius: '2px',
    },
    '.cm-searchMatch.cm-searchMatch-selected': {
      backgroundColor:
        'var(--atomic-editor-search-bg-active, var(--cb-editor-findMatchActive))',
      outline: '1px solid var(--atomic-editor-accent-bright, var(--cb-accent-fg))',
    },
  },
  { dark: true },
);

// Markdown syntax tinting plus highlight colors for tokens emitted by
// grammars nested inside fenced code blocks (see `code-languages.ts`).
// Punctuation tokens (#, *, `, [, ]) stay muted so the surrounding
// prose reads cleanly; headings and structural markdown tokens get
// real visual weight. Code-language tokens (keyword, string, number,
// etc.) adopt a Material Palenight palette tuned for dark backgrounds;
// override any color via the `--atomic-editor-hl-*` CSS variables.
export const atomicMarkdownHighlight = HighlightStyle.define([
  { tag: t.heading1, fontWeight: '700' },
  { tag: t.heading2, fontWeight: '700' },
  { tag: t.heading3, fontWeight: '700' },
  { tag: t.heading4, fontWeight: '700' },
  { tag: [t.heading5, t.heading6], fontWeight: '700' },

  { tag: t.strong, fontWeight: '700', color: 'var(--atomic-editor-fg, var(--cb-text-primary))' },
  { tag: t.emphasis, fontStyle: 'italic', color: 'var(--atomic-editor-fg, var(--cb-text-primary))' },
  { tag: t.strikethrough, textDecoration: 'line-through', color: 'var(--atomic-editor-fg-muted, var(--cb-text-secondary))' },

  {
    tag: [t.monospace],
    fontFamily: 'var(--atomic-editor-font-mono, ui-monospace, SFMono-Regular, monospace)',
    color: 'var(--atomic-editor-link, var(--cb-text-link))',
  },

  { tag: t.link, color: 'var(--atomic-editor-link, var(--cb-text-link))' },
  { tag: t.url, color: 'var(--atomic-editor-link, var(--cb-text-link))' },

  { tag: t.processingInstruction, color: 'var(--atomic-editor-fg-faint, var(--cb-text-disabled))' },
  { tag: t.contentSeparator, color: 'var(--atomic-editor-fg-faint, var(--cb-text-disabled))' },
  { tag: t.quote, color: 'var(--atomic-editor-fg-muted, var(--cb-text-secondary))' },
  { tag: t.list, color: 'var(--atomic-editor-fg, var(--cb-text-primary))' },
  { tag: t.meta, color: 'var(--atomic-editor-fg-faint, var(--cb-text-disabled))' },

  // Nested code-language tokens. `@codemirror/lang-markdown` wires the
  // grammars from `code-languages.ts` into fenced blocks whose info
  // string matches — each fence gets a real AST, so tags below apply.
  {
    tag: [t.keyword, t.modifier, t.operatorKeyword, t.controlKeyword, t.definitionKeyword, t.moduleKeyword, t.self],
    color: 'var(--atomic-editor-hl-keyword, var(--cb-syntax-keyword))',
  },
  {
    tag: [t.string, t.special(t.string), t.character, t.attributeValue],
    color: 'var(--atomic-editor-hl-string, var(--cb-syntax-string))',
  },
  {
    tag: [t.number, t.integer, t.float, t.bool, t.null, t.atom],
    color: 'var(--atomic-editor-hl-number, var(--cb-syntax-number))',
  },
  {
    tag: [t.comment, t.lineComment, t.blockComment, t.docComment],
    color: 'var(--atomic-editor-hl-comment, var(--cb-syntax-comment))',
    fontStyle: 'italic',
  },
  {
    tag: [t.typeName, t.className, t.namespace, t.standard(t.variableName)],
    color: 'var(--atomic-editor-hl-type, var(--cb-syntax-type))',
  },
  {
    tag: [t.function(t.variableName), t.function(t.propertyName), t.macroName],
    color: 'var(--atomic-editor-hl-function, var(--cb-syntax-function))',
  },
  {
    tag: [t.propertyName, t.attributeName, t.definition(t.propertyName)],
    color: 'var(--atomic-editor-hl-property, var(--cb-syntax-property))',
  },
  { tag: t.regexp, color: 'var(--atomic-editor-hl-regexp, var(--cb-syntax-regexp))' },
  { tag: t.escape, color: 'var(--atomic-editor-hl-escape, var(--cb-syntax-escape))' },
  {
    tag: [t.tagName, t.angleBracket],
    color: 'var(--atomic-editor-hl-tag, var(--cb-syntax-tag))',
  },
  {
    tag: [t.variableName, t.labelName, t.definition(t.variableName), t.local(t.variableName)],
    color: 'var(--atomic-editor-hl-variable, var(--cb-syntax-variable))',
  },
  { tag: t.operator, color: 'var(--atomic-editor-hl-operator, var(--cb-syntax-operator))' },
  { tag: t.invalid, color: 'var(--atomic-editor-hl-invalid, var(--cb-syntax-invalid))' },

  { tag: [t.punctuation, t.bracket, t.squareBracket, t.paren, t.brace], color: 'var(--atomic-editor-fg-muted, var(--cb-text-secondary))' },
]);

export const atomicMarkdownSyntax = syntaxHighlighting(atomicMarkdownHighlight);
