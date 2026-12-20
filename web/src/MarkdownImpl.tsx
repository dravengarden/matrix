// Markdown renderer used by message bubbles. GitHub-Flavored Markdown
// (tables, strikethrough, task lists) + syntax-highlighted code fences via
// `react-syntax-highlighter` (Prism Light + per-language async loading).
//
// Mobile-first concerns:
// - Code blocks `overflow-x: auto` so they never stretch the bubble width.
// - Tables sit in an `overflow-x: auto` wrapper for the same reason, except
//   in touch-wrapped documents, which fit them instead (markdownTableFit.ts).
//   Cells wrap at a readable measure, so a prose column neither squeezes its
//   neighbours nor becomes one endless line; only a table wider than the
//   column scrolls.
// - Long URLs `word-break` so they don't push the bubble off-screen.
//
// Heavy stuff (Prism, language defs) is dynamic-imported by RSH on first
// use so the initial page load stays light.

import { codeChunkSx } from "./scrollPaint";
import {
  type HTMLAttributes,
  isValidElement,
  memo,
  type ReactNode,
  useCallback,
  useContext,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { Box, IconButton, Link, Menu, MenuItem } from "@mui/material";
import { Check, ContentCopy } from "@mui/icons-material";
import type { Components } from "react-markdown";
import { MarkdownBlocks, MarkdownSource } from "./markdown/MarkdownBlocks";
import "katex/dist/katex.min.css";
import { ProtectedImageLightbox as ImageLightbox } from "./ProtectedImageLightbox";
import { richFence } from "./richFence";
import { copyText } from "./clipboard";
import { headingSlug } from "./mobile/review/reviewLinkTarget";
import { hasNativeExternalOpener, openExternalUrl, safeExternalUrl, shouldRouteExternalClick } from "./openExternal";
import { inAppRequestHash } from "./projectEnvironments/model";
import { SurfaceContext } from "./surface/SurfaceProfile";
import { Collapsible } from "./tools/Collapsible";
import { PrismAsyncLight as SyntaxHighlighter } from "react-syntax-highlighter";
import { PRISM_THEME } from "./markdown/prismTheme";
import { CSS_TOKENS as colors } from "./ui/themes/variables";
import { UI_FONT_FAMILY, UI_RADIUS } from "./ui/tokens/designTokens";
import { normalizeSyntaxLanguage } from "./syntaxLanguages";
import { cachedInlineRenderer } from "./syntaxRenderer";
import {
  chunkCodeForRendering,
  previewCodeForRendering,
  shouldUseLightweightCode,
} from "./codeRendering";
import { fencedCodeIsOpen } from "./markdownFence";
import { normalizeMarkdownMath } from "./markdownMath";
import { bindMarkdownTableFit, markdownTableFitSx } from "./markdownTableFit";

import "./markdown/cowboyShellGrammar";
import { MarkdownImage, parseImages } from "./markdown/MarkdownImage";
import { MarkdownCodeBoundary } from "./markdown/MarkdownCodeBoundary";
import { CODE_TRAILING_SLOT_SX, CODE_COPY_SURFACE_SX, MARKDOWN_CODE_FONT_SIZE, MARKDOWN_INVERT_SX, MARKDOWN_SURFACE_SX } from "./markdown/markdownStyles";

// Keep these renderer component identities stable across streamed Markdown
// updates. Defining them inside MarkdownImpl makes ReactMarkdown receive a new
// component type for every chunk, which unmounts/remounts the horizontal
// scroller and resets its native scrollLeft to zero on iOS.
export function MarkdownTable({ children }: { children?: ReactNode }): React.JSX.Element {
  return (
    <Box
      data-markdown-table-scroll
      sx={{
        overflowX: "auto",
        maxWidth: "100%",
        my: 1,
        WebkitOverflowScrolling: "touch",
        // Use separate borders with zero spacing instead of border-collapse:
        // Apple WebKit drops collapsed 1px table borders inside transform: scale(...)
        // transcript containers, leaving mobile tables completely borderless.
        "& table": {
          borderCollapse: "separate",
          borderSpacing: 0,
          width: "max-content",
          borderTop: "1px solid",
          borderLeft: "1px solid",
          borderColor: "divider",
        },
      }}
    >
      <table>{children}</table>
    </Box>
  );
}

// Table layout ignores `max-width` on a cell itself, so the readable measure
// lives on an inner block. Short cells keep their natural single-line width
// (the table is `max-content`); a prose cell wraps at the measure. On a phone
// `80vw` wins, so one long cell never needs more than a screen of panning.
// Inside a scaled transcript (`zoom` or `transform: scale()`), TranscriptMarkdown
// supplies `--matrix-table-cell-vw` pre-divided by the active scale so `80vw`
// remains 80% of the visual viewport rather than shrinking with font scale.
const MARKDOWN_TABLE_CELL_MEASURE = "min(36em, var(--matrix-table-cell-vw, 80vw))";

function MarkdownTableHead({ children }: { children?: ReactNode }): React.JSX.Element {
  return (
    <Box
      component="th"
      sx={{
        borderRight: "1px solid",
        borderBottom: "1px solid",
        borderColor: "divider",
        px: 1,
        py: 0.5,
        textAlign: "left",
        verticalAlign: "top",
      }}
    >
      <Box sx={{ maxWidth: MARKDOWN_TABLE_CELL_MEASURE }}>{children}</Box>
    </Box>
  );
}

function MarkdownTableCell({ children }: { children?: ReactNode }): React.JSX.Element {
  return (
    <Box
      component="td"
      sx={{
        borderRight: "1px solid",
        borderBottom: "1px solid",
        borderColor: "divider",
        px: 1,
        py: 0.5,
        verticalAlign: "top",
      }}
    >
      <Box sx={{ maxWidth: MARKDOWN_TABLE_CELL_MEASURE }}>{children}</Box>
    </Box>
  );
}

function CodeContents({ children }: { children?: ReactNode }) {
  return <>{children}</>;
}

function codePresentation(code: string, lang: string, touchWrap: boolean, coarse: boolean, pending: boolean) {
  const diffLanguage = lang.startsWith("diff-")
    ? normalizeSyntaxLanguage(lang.slice("diff-".length))
    : "";
  const syntaxLanguage = diffLanguage || normalizeSyntaxLanguage(lang) || "text";
  const diffLines = diffLanguage ? code.split("\n") : [];
  // Only apply diff row treatment to a real prefixed patch. This also makes a
  // hand-written ```diff-typescript fence degrade safely if it contains plain
  // source rather than the structured diff format Matrix emits.
  const sourceAwareDiff = Boolean(diffLanguage) &&
    diffLines.some((line) => line.startsWith("+") || line.startsWith("-")) &&
    diffLines.every((line) => line === "" || /^[ +-]/u.test(line));
  // A horizontally panned diff loses both its line prefix and the left edge of
  // every changed row. That is especially easy to trigger while vertically
  // scrolling a sheet on a phone, and leaves the coloured row backgrounds
  // looking detached from their text. Keep ordinary code user-selectable, but
  // make structured diffs wrap by default on touch surfaces: the +/- and full
  // statement remain visible together, while Desktop retains exact-line
  // horizontal scrolling.
  const wrapOnTouch = touchWrap || (sourceAwareDiff && coarse);
  const diffSigns = sourceAwareDiff && !pending ? diffLines.map((line) => line[0] ?? " ") : [];
  // A source-aware diff needs two independent layers: Prism should tokenize
  // the underlying file language, while the row keeps its +/- diff meaning.
  // Feeding the prefix into (for example) TypeScript makes the first token on
  // every changed line invalid, so remove it for tokenization and paint it back
  // with a row pseudo-element. Copy still uses the untouched `code`.
  const highlightedCode = sourceAwareDiff && !pending
    ? diffLines.map((line) => line.slice(1)).join("\n")
    : code;
  return { syntaxLanguage, sourceAwareDiff, wrapOnTouch, diffSigns, highlightedCode };
}

// A compact fence reserves a trailing copy slot beside its scroll viewport.
// Multi-line fences reserve a top row for the pinned copy control.
const CodeBlock = memo(function CodeBlock({
  code,
  lang,
  centerCopy,
  touchWrap,
  pending = false,
}: {
  code: string;
  lang: string;
  centerCopy: boolean;
  touchWrap: boolean;
  /** The fence is still streaming; copying now would capture partial code. */
  pending?: boolean;
}): React.JSX.Element {
  const [copied, setCopied] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const coarse = ((s) => s ? !s.hover || s.input === "touch" : globalThis.matchMedia?.("(hover:none), (pointer:coarse)").matches ?? false)(useContext(SurfaceContext));
  const onCopy = useCallback(() => {
    void copyText(code).then((ok) => {
      if (!ok) return;
      setCopied(true);
      globalThis.setTimeout(() => setCopied(false), 1500);
    });
  }, [code]);
  const centerCompactCopy = centerCopy || !code.includes("\n");
  const { syntaxLanguage, sourceAwareDiff, wrapOnTouch, diffSigns, highlightedCode } =
    codePresentation(code, lang, touchWrap, coarse, pending);
  const lightweight = shouldUseLightweightCode(code);
  const lightweightChunks = lightweight ? chunkCodeForRendering(code) : [];
  const lightweightPreview = lightweight ? previewCodeForRendering(code) : "";
  const lightweightSx = {
    m: 0,
    p: "12px 12px 18px",
    maxWidth: "100%",
    overflowX: wrapOnTouch ? "hidden" : "auto",
    whiteSpace: wrapOnTouch ? "pre-wrap" : "pre",
    overflowWrap: wrapOnTouch ? "anywhere" : "normal",
    wordBreak: wrapOnTouch ? "break-word" : "normal",
    bgcolor: colors.editor.background,
    color: colors.text.primary,
    fontFamily: UI_FONT_FAMILY.mono,
    fontSize: MARKDOWN_CODE_FONT_SIZE,
    lineHeight: 1.5,
    WebkitOverflowScrolling: "touch",
  } as const;
  // Tool details reuses this component while stepping between transcript
  // entries. A native horizontally scrolled <pre> otherwise keeps its old
  // scrollLeft and makes the next file/diff appear clipped from the left.
  // Reset only when the underlying block changes; ordinary reading scrolls are
  // left untouched. A freshly mounted <pre> already starts at 0; writing it
  // anyway forces a layout per code block while a transcript mounts.
  const skipReset = useRef(true);
  useLayoutEffect(() => {
    const keepPosition = skipReset.current || pending;
    skipReset.current = pending;
    if (keepPosition) return;
    const pre = rootRef.current?.querySelector("pre");
    if (pre) pre.scrollLeft = 0;
  }, [highlightedCode, syntaxLanguage, wrapOnTouch, pending]);
  const copyControl = (
    <IconButton
      className="matrix-copy-btn"
      onClick={onCopy}
      disabled={pending && !copied}
      aria-label={copied ? "Copied" : pending ? "Copy available when output finishes" : "Copy code"}
      size="small"
      sx={{
        position: lightweight || centerCompactCopy ? "static" : "absolute",
        top: 6,
        right: 6,
        height: "2em",
        minWidth: "2em",
        // Explicit width to OVERRIDE the global MuiIconButton `width: 44` —
        // without it the button is locked at 44px and the morphed "Copied" label
        // overflows / gets clipped at the code block's right edge. Resting: a
        // compact square scaled with surrounding prose; copied: `auto` so it grows to fit "✓ Copied".
        width: copied ? "auto" : "2em",
        // The success label grows within the reserved slot (or top row).
        px: copied ? 0.9 : 0,
        gap: copied ? 0.5 : 0,
        ...CODE_COPY_SURFACE_SX,
        fontSize: "0.78em",
        fontWeight: 600,
        lineHeight: 1,
        whiteSpace: "nowrap",
        "& .MuiSvgIcon-root": { fontSize: "1.35em" },
        color: copied ? colors.status.success.fg : colors.text.secondary,
        bgcolor: copied ? colors.status.success.bg : colors.surface.elevated,
        // Do not give every code block its own backdrop-filter layer. Long
        // generated answers can contain hundreds of copy controls; WebKit
        // otherwise re-samples every off-screen blur while the transcript
        // scrolls. The existing opaque tint keeps the same readable affordance.
        border: 1,
        borderColor: copied ? "success.main" : "divider",
        "@media (hover: none), (pointer: coarse)": {
          ...(lightweight && { height: 44, minWidth: 44, width: copied ? "auto" : 44 }),
        },
        transition:
          "opacity .15s, background-color .18s, color .18s, border-color .18s, padding .18s, gap .18s",
        ...(!copied && {
          "&:hover": {
            bgcolor: colors.surface.elevated,
          },
        }),
        // Streaming: a muted, inert control in the same place, so the button
        // does not appear to jump in when the fence closes.
        "&.Mui-disabled": {
          opacity: 1,
          color: colors.text.disabled,
        },
      }}
    >
      {copied ? <Check sx={{ fontSize: "1.35em" }} /> : <ContentCopy sx={{ fontSize: "1.28em" }} />}
      {copied && <Box component="span">Copied</Box>}
    </IconButton>
  );
  return (
    <Box
      ref={rootRef}
      data-code-lines={code.includes("\n") ? "multiple" : "single"}
      sx={{
        my: 1,
        maxWidth: "100%",
        position: "relative",
        ...(!lightweight && centerCompactCopy && CODE_TRAILING_SLOT_SX),
        // `wrapLongLines={false}` keeps lines intact; the pre scrolls sideways
        // (touch momentum) instead of overflowing the bubble.
        "& pre": {
          ...(!lightweight && centerCompactCopy && CODE_TRAILING_SLOT_SX["& pre"]),
          borderRadius: `${UI_RADIUS.control}px`,
          fontSize: MARKDOWN_CODE_FONT_SIZE,
          overflowX: "auto",
          maxWidth: "100%",
          WebkitOverflowScrolling: "touch",
        },
        "& code > [data-diff-sign]::before": {
          content: "attr(data-diff-sign)",
          display: "inline-block",
          width: "1ch",
          color: "currentColor",
          fontWeight: 700,
        },
        "& [data-diff-sign='+']::before": { color: colors.diff.added.gutter },
        "& [data-diff-sign='-']::before": { color: colors.diff.removed.gutter },
        ...(wrapOnTouch && {
          "@media (hover: none), (pointer: coarse)": {
            "& pre, & code": {
              whiteSpace: "pre-wrap !important",
              overflowWrap: "anywhere",
              wordBreak: "break-word",
              overflowX: "hidden !important",
            },
          },
        }),
        ...(syntaxLanguage === "cowboy-shell" && {
          "& .token.dsl-expression": {
            display: "inline",
            boxDecorationBreak: "clone",
            WebkitBoxDecorationBreak: "clone",
            fontWeight: 540,
          },
          "& .token.dsl-regex-expression": {
            boxShadow: `inset 0 -1px ${colors.accent.border}`,
          },
          "& .token.dsl-sed-expression": {
            boxShadow: `inset 0 -1px ${colors.status.warning.border}`,
          },
          "& .token.shell-origin": {
            display: "inline-block",
            color: colors.accent.fg,
            backgroundColor: colors.accent.bg,
            border: "1px solid",
            borderColor: colors.accent.border,
            borderRadius: "0.34em",
            paddingInline: "0.32em",
            fontSize: "0.86em",
            fontWeight: 650,
            letterSpacing: "0.01em",
          },
          "& .token.shell-resource-path": {
            color: colors.syntax.link,
            textDecoration: "underline dotted",
            textDecorationColor: colors.accent.border,
            textUnderlineOffset: "0.16em",
          },
          "& .token.embedded-json-inline": {
            // A subtle edge marks the language boundary without turning a
            // short argument into a pill or stealing space from the command.
            boxShadow: `inset 2px 0 ${colors.accent.border}`,
            paddingInlineStart: "0.28em",
          },
        }),
      }}
    >
      {lightweight
        ? (
          <Collapsible
            maxHeight={280}
            forceOverflow
            toolbar={copyControl}
            collapsedChildren={
              <Box component="pre" data-code-renderer="lightweight-preview" sx={lightweightSx}>
                {lightweightPreview}
              </Box>
            }
          >
          <Box
            component="pre"
            data-code-renderer="lightweight"
            sx={lightweightSx}
          >
            {lightweightChunks.map((chunk, index) => (
              <Box
                component="span"
                key={index}
                sx={codeChunkSx}
              >
                {chunk}
              </Box>
            ))}
          </Box>
          </Collapsible>
        )
        : (
          <pre
            style={{
              ...PRISM_THEME['pre[class*="language-"]'],
              margin: 0,
              borderRadius: `${UI_RADIUS.control}px`,
              padding: `var(--matrix-code-padding, ${centerCompactCopy ? "12px" : "40px"} 12px 18px)`,
              overflowX: wrapOnTouch ? "hidden" : "auto",
              maxWidth: "100%",
            }}
          >
            {pending ? (
              <code style={{ ...PRISM_THEME['code[class*="language-"]'], whiteSpace: wrapOnTouch ? "pre-wrap" : "pre" }}>{code}</code>
            ) : (
              <SyntaxHighlighter
                language={syntaxLanguage}
                style={PRISM_THEME}
                // The library renderer recomputes the theme's selector list for
                // every token; this one caches each class list's style.
                renderer={cachedInlineRenderer}
                wrapLongLines={wrapOnTouch}
                wrapLines={sourceAwareDiff}
                // RSH only supplies an actual row index to `lineProps` when line
                // numbers are enabled. Keep that indexing contract, but hide the
                // number gutter: the diff prefix itself is the useful marker here.
                showLineNumbers={sourceAwareDiff}
                lineNumberStyle={sourceAwareDiff ? { display: "none" } : undefined}
                lineProps={sourceAwareDiff
                  ? (lineNumber: number): HTMLAttributes<HTMLElement> & { "data-diff-sign": string } => {
                    const sign = diffSigns[lineNumber - 1] ?? " ";
                    return {
                      "data-diff-sign": sign,
                      style: {
                        display: "block",
                        marginInline: -12,
                        paddingInline: 12,
                        background: sign === "+"
                          ? colors.diff.added.bg
                          : sign === "-"
                          ? colors.diff.removed.bg
                          : "transparent",
                      },
                    };
                  }
                  : undefined}
                PreTag={CodeContents}
              >
                {highlightedCode}
              </SyntaxHighlighter>
            )}
          </pre>
        )}
      {!lightweight && copyControl}
    </Box>
  );
});

// Build a heading component renderer at a given em size + line-height. Kept at
// module scope so the `components` map below stays declarative; `mt`/`mb` are
// uniform so consecutive headings/paragraphs keep an even rhythm.
function headingText(children: ReactNode): string {
  if (typeof children === "string" || typeof children === "number") {
    return String(children);
  }
  if (Array.isArray(children)) return children.map(headingText).join("");
  if (isValidElement<{ children?: ReactNode }>(children)) {
    return headingText(children.props.children);
  }
  return "";
}

function makeHeading(
  _fontSize: string,
  _lineHeight: number,
  Tag: "h1" | "h2" | "h3" | "h4" | "h5" | "h6",
): (props: { children?: ReactNode }) => React.JSX.Element {
  return function Heading({ children }): React.JSX.Element {
    const slug = headingSlug(headingText(children));
    return <Tag {...(slug === "" ? {} : { id: slug })}>{children}</Tag>;
  };
}

const MARKDOWN_HEADINGS = {
  h1: makeHeading("1.35em", 1.3, "h1"),
  h2: makeHeading("1.2em", 1.3, "h2"),
  h3: makeHeading("1.08em", 1.35, "h3"),
  h4: makeHeading("1em", 1.4, "h4"),
  h5: makeHeading("0.92em", 1.4, "h5"),
  h6: makeHeading("0.85em", 1.4, "h6"),
} as const;
const MarkdownP = ({ children }: { children?: ReactNode }): React.JSX.Element => <div data-md-p="true">{children}</div>;
const MarkdownUl = ({ children }: { children?: ReactNode }): React.JSX.Element => <ul data-md-list="true">{children}</ul>;
const MarkdownOl = ({
  children,
  start,
}: {
  children?: ReactNode;
  start?: number | undefined;
}): React.JSX.Element => (
  <ol data-md-list="true" start={start}>
    {children}
  </ol>
);
const MarkdownBlockquote = ({ children }: { children?: ReactNode }): React.JSX.Element => <blockquote data-md-quote="true">{children}</blockquote>;

type MarkdownImplProps = {
  /** Raw markdown source. */
  text: string;
  /** The text is still being produced; its unclosed code fence is not final. */
  streaming?: boolean;
  previewLinks?: boolean;
  /** When true, render on a primary-colored bubble (the user's own
   *  messages). Code wells always use the active editor tokens. */
  invert?: boolean;
  centerCopy?: boolean;
  touchWrap?: boolean;
  /** Parse leading YAML front matter (Markdown files only). Chat prose keeps
   *  it off: a reply shaped `---\n\ntext\n\n---` would otherwise vanish. */
  frontmatter?: boolean;
  /** Claim a link before it is opened as a web address. Return true when the
   *  host navigated instead; the anchor's default and the external opener are
   *  both suppressed. Omit for ordinary prose (the transcript). */
  onLinkClick?: (href: string, event: React.MouseEvent) => boolean;
};

const MarkdownImpl = memo(function MarkdownImpl({
  text,
  invert = false,
  centerCopy = false,
  touchWrap = false,
  streaming = false,
  previewLinks = false,
  frontmatter = false,
  onLinkClick,
}: MarkdownImplProps): React.JSX.Element {
  const renderedText = useMemo(() => normalizeMarkdownMath(text), [text]);
  const surface = useContext(SurfaceContext);
  const coarse = surface
    ? surface.kind !== "desktop"
    : typeof globalThis.matchMedia === "function" &&
      globalThis.matchMedia("(hover:none), (pointer:coarse)").matches;
  const fitTables = touchWrap && coarse;
  const rootRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const root = rootRef.current;
    if (!fitTables || !root) return undefined;
    return bindMarkdownTableFit(root);
  }, [fitTables, renderedText]);

  // Images render as capped thumbnails in the bubble; tapping opens the shared
  // fullscreen lightbox. Gallery = this message's images (per-message scope), so
  // swipe/←→ pages within the one message.
  // An image that fails to load leaves the gallery, so paging never lands on
  // a broken frame.
  const [failedImages, setFailedImages] = useState<ReadonlySet<string>>(() => new Set());
  const galleryImages = useMemo(
    () => parseImages(text).filter((image) => !failedImages.has(image.src)),
    [text, failedImages],
  );
  const [lbIndex, setLbIndex] = useState<number | null>(null);
  // Renderer components are element types. A fresh function per render makes
  // ReactMarkdown remount every paragraph, heading, and link, which detaches
  // the node an in-flight touch started on. Read per-render inputs through
  // refs so a host re-render never changes those identities.
  const galleryImagesRef = useRef(galleryImages);
  galleryImagesRef.current = galleryImages;
  const openImage = useCallback((url: string): void => {
    const i = galleryImagesRef.current.findIndex((g) => g.src === url);
    setLbIndex(i >= 0 ? i : 0);
  }, []);
  const markImageFailed = useCallback((url: string): void => {
    setFailedImages((previous) => previous.has(url) ? previous : new Set(previous).add(url));
  }, []);
  const onLinkClickRef = useRef(onLinkClick);
  onLinkClickRef.current = onLinkClick;
  const nativeLinkMenu = useContext(SurfaceContext)?.kind === "desktop" && hasNativeExternalOpener();
  const [linkMenu, setLinkMenu] = useState<{ url: string; top: number; left: number } | null>(null);
  const components = useMemo((): Components => ({
    img({ src, alt }) {
      const url = typeof src === "string" ? src : "";
      // Composer placement tokens are not HTTP resources. Rendering them as
      // `<img src="cowboy-att:…">` is the blank rounded box in a user bubble.
      if (!url || url.startsWith("matrix-att:") || url.startsWith("cowboy-att:")) return null;
      return (
        <MarkdownImage
          src={url}
          alt={alt ?? ""}
          onOpen={openImage}
          onFail={markImageFailed}
        />
      );
    },
    // Remark appends a newline to nonempty block code, even for an
    // untagged, single-line fence. Inline code has normalized spaces.
    code: function MarkdownCode({ className, children, node, ...rest }) {
      const renderedTextRef = useContext(MarkdownSource);
      const raw = String(children ?? "");
      const text = raw.replace(/\n$/, "");
      const inline = !className?.startsWith("language-") && raw !== "" && !raw.includes("\n");
      if (inline) {
        return <code data-md-inline-code="true" {...rest}>{children}</code>;
      }
      const lang = className?.replace("language-", "") ?? "";
      // A fence still being streamed is not final, so it cannot be copied yet.
      const start = node?.position?.start.offset;
      const end = node?.position?.end.offset;
      const pending = !!renderedTextRef && start !== undefined && end !== undefined &&
        fencedCodeIsOpen(renderedTextRef.current.slice(start, end));
      const block = (
        <MarkdownCodeBoundary code={text}>
          <CodeBlock
            code={text}
            lang={lang}
            centerCopy={centerCopy}
            touchWrap={touchWrap}
            pending={pending}
          />
        </MarkdownCodeBoundary>
      );
      // A rich fence (diagram, widget) owns the block for its whole life, so the
      // streamed source, the drawing and a failed render replace one another.
      return richFence(lang, text, pending, block);
    },
    // ReactMarkdown wraps a fenced block in `<pre><code>`. The `code` override
    // above already renders its own scrollable container (the highlighter's
    // pre), so collapse the outer default `<pre>` to a passthrough — otherwise
    // it's a second, un-styled pre that expands to the code's width and gets
    // clipped by the transcript's `overflow-x: hidden` instead of scrolling.
    pre({ children }) {
      return <>{children}</>;
    },
    a({ children, href }) {
      return (
        <Link
          href={href ?? "#"}
          target="_blank"
          rel="noopener noreferrer"
          onContextMenu={(event): void => {
            const url = href ? safeExternalUrl(href) : null;
            if (!nativeLinkMenu || !url) return;
            event.preventDefault();
            event.stopPropagation();
            setLinkMenu({ url, top: event.clientY, left: event.clientX });
          }}
          onClick={(event): void => {
            // A host may CLAIM a link before it is treated as a web address:
            // inside the code reviewer a relative href is another file in the
            // workspace, not a page on this origin. Claiming is the host's call
            // because only it knows which document this markdown came from.
            if (href && onLinkClickRef.current?.(href, event) === true) {
              event.preventDefault();
              return;
            }
            // An approval opens over this conversation, not in another window.
            const request = href && event.button === 0 && !event.metaKey && !event.ctrlKey &&
              !event.shiftKey && !event.altKey && inAppRequestHash(href, globalThis.location);
            if (request) {
              event.preventDefault();
              globalThis.location.replace(request);
              return;
            }
            // Browser/PWA navigation remains a real anchor. WKWebView cannot
            // reliably create a `_blank` window, so native shells alone route
            // the same user gesture through Tauri's operating-system opener.
            if (!href || !shouldRouteExternalClick(event)) return;
            event.preventDefault();
            openExternalUrl(href);
          }}
          // On an inverted (user) bubble the text is white on the primary fill, so
          // the default theme link colour is near-invisible — a link (e.g. a bare
          // `git@github.com` that remark-gfm auto-linked) then reads as "lost". Make
          // links inherit the bubble's text colour there; the underline still marks
          // them as links.
          sx={invert
            ? { color: "inherit", textDecorationColor: "inherit" }
            : undefined}
        >
          {children}
        </Link>
      );
    },
    // Stable component references are required here. See MarkdownTable above:
    // replacing these functions while a response streams resets iOS horizontal
    // scroll even when the already-rendered table itself did not change.
    table: MarkdownTable,
    th: MarkdownTableHead,
    td: MarkdownTableCell,
    ...MARKDOWN_HEADINGS,
    p: MarkdownP,
    ul: MarkdownUl,
    ol: MarkdownOl,
    blockquote: MarkdownBlockquote,
  }), [centerCopy, invert, touchWrap, nativeLinkMenu]);

  return (
    <>
      <Box
        ref={rootRef}
        data-md-root=""
        sx={fitTables
          ? (t) => ({ ...(fitTables && markdownTableFitSx), ...(invert ? MARKDOWN_INVERT_SX : MARKDOWN_SURFACE_SX(t)) })
          : (invert ? MARKDOWN_INVERT_SX : MARKDOWN_SURFACE_SX)}
      >
        <MarkdownBlocks
          root={rootRef}
          text={renderedText}
          components={components}
          streaming={streaming}
          frontmatter={frontmatter}
          previewLinks={previewLinks}
        />
      </Box>
      {linkMenu !== null && (
        <Menu
          open
          onClose={() => setLinkMenu(null)}
          anchorReference="anchorPosition"
          anchorPosition={{ top: linkMenu.top, left: linkMenu.left }}
        >
          <MenuItem onClick={() => {
            openExternalUrl(linkMenu.url);
            setLinkMenu(null);
          }}>Open in browser</MenuItem>
          <MenuItem onClick={() => {
            void copyText(linkMenu.url);
            setLinkMenu(null);
          }}>Copy link</MenuItem>
        </Menu>
      )}
      {lbIndex !== null && (
        <ImageLightbox
          images={galleryImages}
          index={lbIndex}
          onIndex={setLbIndex}
          onClose={() => setLbIndex(null)}
          plate={false}
        />
      )}
    </>
  );
});

export default MarkdownImpl;
