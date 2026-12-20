import { CSS_TOKENS as colors } from "../../ui/themes/variables";
import {
  UI_FONT_FAMILY,
  UI_RADIUS,
  UI_TYPE,
  UI_TYPE_STEPS,
  UI_TYPOGRAPHY_VARIANTS,
  UI_WEIGHT,
  uiSize,
} from "../../ui";
import { markdownCodeFontSize } from "../../markdown/markdownStyles";

/** Design px. A page of prose keeps one comfortable line; a side-by-side
 * comparison needs two of them. */
const READING_MEASURE = 800;
const COMPARISON_MEASURE = 1360;

const READING_STEP = UI_TYPE_STEPS[5];
const CODE_SIZE = markdownCodeFontSize(READING_STEP);
/** A neutral ink wash. A specification names an identifier in every other
 * sentence; the transcript's bordered accent chip would outshout the prose. */
const INK_WASH = `color-mix(in oklch, ${colors.text.primary} 7%, transparent)`;

export const docReaderSx = {
  flex: 1,
  minWidth: 0,
  overflow: "auto",
  overflowAnchor: "none",
  scrollbarGutter: "stable",
  px: uiSize(28),
  pt: uiSize(24),
  pb: uiSize(56),
} as const;

export const docPageSx = (comparison: boolean) =>
  ({
    ...UI_TYPOGRAPHY_VARIANTS.reading,
    // Read by MarkdownImpl: the copy control overlays the corner on hover, so
    // a fence needs no reserved row above its first line.
    "--matrix-code-padding": "0.9em 1.1em",
    color: colors.text.primary,
    maxWidth: uiSize(comparison ? COMPARISON_MEASURE : READING_MEASURE),
    mx: "auto",
    minWidth: 0,
    // `&&` outranks the shared Markdown surface, which sets the same roles.
    "& [data-ui-action], & [data-ui-status-badge]": { fontFamily: UI_FONT_FAMILY.ui },
    "&& h1": { fontSize: UI_TYPE["3xl"], lineHeight: 1.25, letterSpacing: "-0.02em" },
    "&& h2": { fontSize: UI_TYPE["2xl"], lineHeight: 1.3, letterSpacing: "-0.015em" },
    "&& h3": { fontSize: UI_TYPE.xl, lineHeight: 1.4, letterSpacing: "-0.01em" },
    "&& :is(h4, h5, h6)": { fontSize: UI_TYPE.lg, lineHeight: 1.4, color: colors.text.secondary },
    "&& strong": { fontWeight: UI_WEIGHT.heading },
    "&& [data-md-inline-code='true']": {
      px: "0.35em",
      py: "0.1em",
      border: "none",
      bgcolor: INK_WASH,
      color: colors.text.primary,
      fontSize: CODE_SIZE,
    },
    "&& :is(h1, h2, h3, h4, h5, h6) [data-md-inline-code='true']": { fontSize: "0.9em" },
    "&& [data-md-list='true']": { pl: "1.6em" },
    "&& li > [data-md-list='true']": { my: "0.2em" },
    "&& li + li": { mt: "0.2em" },
    "&& [data-md-quote='true']": { my: 0, px: "1em", py: "0.6em" },
    "&& li.task-list-item": { listStyle: "none" },
    "&& li.task-list-item input[type='checkbox']": {
      width: "1em",
      height: "1em",
      m: 0,
      ml: "-1.6em",
      mr: "0.6em",
      verticalAlign: "-0.1em",
      accentColor: colors.accent.solid,
    },
    "&& hr": { border: 0, borderTop: `1px solid ${colors.border.default}`, m: 0 },
    // The editor's own background may equal the page: the hairline, not the
    // fill, is what makes a fence read as one object on every theme.
    "&& [data-code-lines]": {
      my: 0,
      p: 0,
      overflow: "hidden",
      bgcolor: colors.editor.background,
      border: `1px solid ${colors.border.default}`,
      borderRadius: `${UI_RADIUS.control}px`,
    },
    "&& [data-code-lines] pre": { fontSize: CODE_SIZE, lineHeight: 1.55 },
    "&& [data-code-lines='single'] .matrix-copy-btn": { mr: uiSize(6) },
    "@media (hover: hover)": {
      "&& [data-code-lines] .matrix-copy-btn": { opacity: 0 },
      "&& [data-code-lines]:hover .matrix-copy-btn, && .matrix-copy-btn:focus-visible, && .matrix-copy-btn[aria-label='Copied']":
        { opacity: 1 },
    },
  }) as const;

export const docMonoSx = {
  m: 0,
  whiteSpace: "pre-wrap",
  overflowWrap: "anywhere",
  fontFamily: UI_FONT_FAMILY.mono,
  fontSize: UI_TYPE.md,
  lineHeight: 1.55,
} as const;
