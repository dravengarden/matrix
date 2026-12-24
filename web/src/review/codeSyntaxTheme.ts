import { CSS_TOKENS } from "../ui/themes/variables";
import { HighlightStyle } from "@codemirror/language";
import { tags } from "@lezer/highlight";
export interface CodeSyntaxPalette {
  foreground: string;
  muted: string;
  keyword: string;
  string: string;
  number: string;
  type: string;
  function: string;
  property: string;
  constant: string;
  operator: string;
  tag: string;
  invalid: string;
}

/** The complete shared syntax vocabulary, independent of appearance. The
 * mode parameter is kept for existing editor callers. */
export function codeSyntaxPalette(_mode: "light" | "dark"): CodeSyntaxPalette {
  return {
    foreground: CSS_TOKENS.syntax.variable,
    muted: CSS_TOKENS.syntax.comment,
    ...CSS_TOKENS.syntax,
  };
}

const highlightStyles = new Map<"light" | "dark", HighlightStyle>();

/** Review's syntax colours for CodeMirror, shared by Mobile and Desktop. One
 * style per mode: CodeMirror never removes a mounted one (see sharedEditorThemes.ts). */
export function reviewHighlightStyle(mode: "light" | "dark"): HighlightStyle {
  let style = highlightStyles.get(mode);
  if (!style) {
    style = defineReviewHighlightStyle(mode);
    highlightStyles.set(mode, style);
  }
  return style;
}

function defineReviewHighlightStyle(mode: "light" | "dark"): HighlightStyle {
  const syntax = codeSyntaxPalette(mode);
  return HighlightStyle.define([
    { tag: tags.keyword, color: syntax.keyword, fontWeight: "600" },
    {
      tag: [tags.string, tags.special(tags.string)],
      color: syntax.string,
    },
    {
      tag: [tags.number, tags.bool, tags.null],
      color: syntax.number,
    },
    {
      tag: [tags.typeName, tags.className, tags.namespace],
      color: syntax.type,
    },
    {
      tag: [tags.function(tags.variableName), tags.function(tags.propertyName)],
      color: syntax.function,
    },
    {
      tag: [tags.propertyName, tags.labelName],
      color: syntax.property,
    },
    {
      tag: [tags.constant(tags.name), tags.standard(tags.name), tags.local(tags.name)],
      color: syntax.constant,
    },
    {
      tag: tags.operator,
      color: syntax.operator,
    },
    {
      tag: [tags.comment, tags.docComment, tags.meta],
      color: syntax.muted,
      fontStyle: "italic",
    },
    { tag: tags.tagName, color: syntax.tag },
    { tag: tags.heading, color: CSS_TOKENS.syntax.heading },
    { tag: tags.regexp, color: CSS_TOKENS.syntax.regexp },
    { tag: tags.escape, color: CSS_TOKENS.syntax.escape },
    { tag: tags.attributeName, color: CSS_TOKENS.syntax.attribute },
    { tag: [tags.punctuation, tags.bracket], color: CSS_TOKENS.syntax.punctuation },
    { tag: tags.link, color: CSS_TOKENS.syntax.link },
    {
      tag: [tags.variableName, tags.name],
      color: syntax.foreground,
    },
    {
      tag: tags.invalid,
      color: syntax.invalid,
      textDecoration: "underline wavy",
    },
  ]);
}
