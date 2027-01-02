import { codeChunkSx } from "../scrollPaint";
import { desktopSize, glyphSize } from "../surface/desktopSize";
import { type ReactNode, useCallback, useContext, useEffect, useState } from "react";
import { useToolLineWrap } from "./lineWrapPreference";
import { LineLayoutControl, ShellPresentationControl, type ShellPresentationMode, ToolInspectorDesktopLayout } from "./ToolLineLayoutControl";
import { uiSize } from "../ui";
import { Box, Chip, IconButton, Stack, Tooltip, Typography, useMediaQuery, useTheme } from "@mui/material";
import { CheckRounded, ContentCopyRounded } from "@mui/icons-material";
import { Markdown } from "../Markdown";
import { ProtectedImage } from "../ProtectedImage";
import { imageBlockPreviewUrl } from "../attachments";
import type { ContentBlock } from "../protocol";
import { copyText } from "../clipboard";
import { Collapsible } from "./Collapsible";
import { nestedMarkerColor } from "./nestedMarkerColors";
import { unifiedDiff } from "./diff";
import { languageFromPath } from "../syntaxLanguages";
import { addShellPathBreaks, formatShellForDisplay, stripStructuralMarkerReference } from "../shellFormatter";
import { SHELL_SYNTAX_LANGUAGE } from "../shellLanguage";
import {
  chunkCodeForRendering,
  previewCodeForRendering,
  shouldUseLightweightCode,
} from "../codeRendering";
import { HintTooltip } from "../HintTooltip";
import { jsonTextValue, record, resultText, toolResult } from "./result";

export { LineLayoutControl } from "./ToolLineLayoutControl";

// Reusable presentational primitives for tool cards. They compose the existing
// lazy `Markdown` (which wraps react-syntax-highlighter) for all syntax
// highlighting — so there's ONE highlighter in the bundle and tool code gets the
// same theme/copy affordance as message code. Plain command output isn't a
// language, so it uses a lightweight <pre> (no highlighter) instead. Everything
// long is wrapped in `Collapsible`. Provider adapters (registry.tsx) reference
// these; they hold no provider knowledge themselves.

export function langFromPath(path: string): string {
  return languageFromPath(path);
}

/** A small caption above a block (Input / Output / Command …). */
export function Labeled({
  label,
  action,
  children,
}: {
  label: string;
  action?: ReactNode;
  children: ReactNode;
}): React.JSX.Element {
  return (
    <Box sx={{ "& + &": { mt: 1 } }}>
      <Stack direction="row" alignItems="center" justifyContent="space-between" sx={{ minHeight: action ? 36 : 0, mb: 0.25, flexWrap: "wrap", columnGap: 1 }}>
        <Typography variant="caption" sx={{ color: "text.secondary", fontWeight: 600 }}>
          {label}
        </Typography>
        {action}
      </Stack>
      {children}
    </Box>
  );
}

/** Compact semantic copy action for a labelled value. The icon is visually
 * small while retaining a 44px touch target on mobile. */
export function CopyTextButton({ text, label }: { text: string; label: string }): React.JSX.Element {
  const [copied, setCopied] = useState(false);
  const onCopy = useCallback(() => {
    void copyText(text).then((ok) => {
      if (!ok) return;
      setCopied(true);
      globalThis.setTimeout(() => setCopied(false), 1400);
    });
  }, [text]);
  return (
    <Tooltip title={copied ? "Copied" : `Copy ${label.toLowerCase()}`}>
      <IconButton
        aria-label={copied ? `${label} copied` : `Copy ${label.toLowerCase()}`}
        onClick={onCopy}
        sx={{ width: desktopSize(44), height: desktopSize(36), "@media (pointer: coarse)": { width: 44, height: 44 } }}
      >
        {copied
          ? <CheckRounded color="success" sx={{ fontSize: glyphSize(18) }} />
          : <ContentCopyRounded sx={{ fontSize: glyphSize(18) }} />}
      </IconButton>
    </Tooltip>
  );
}

/** Highlighted source code (via Markdown's fenced highlighter), folded if long. */
export function CodeView({
  code,
  lang,
  maxHeight,
  tokenSafeWrap = false,
  wrapControl = true,
  hideCopy = false,
  wrap,
}: {
  code: string;
  lang?: string;
  maxHeight?: number;
  touchWrap?: boolean;
  tokenSafeWrap?: boolean;
  wrapControl?: boolean;
  hideCopy?: boolean;
  /** Optional parent-controlled line layout (for mixed terminal output). */
  wrap?: boolean;
}): React.JSX.Element {
  const [preferredWrap, setPreferredWrap] = useToolLineWrap();
  const wrapped = wrap ?? preferredWrap;
  const lightweight = shouldUseLightweightCode(code);
  const lightweightWrap = wrapped;
  const lightweightSx = {
    m: 0,
    p: "12px 12px 18px",
    maxWidth: "100%",
    overflowX: lightweightWrap ? "hidden" : "auto",
    whiteSpace: lightweightWrap ? "pre-wrap" : "pre",
    overflowWrap: lightweightWrap ? "anywhere" : "normal",
    wordBreak: lightweightWrap ? "break-word" : "normal",
    bgcolor: "var(--cb-editor-background)",
    color: "var(--cb-text-primary)",
    fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
    fontSize: "0.8em",
    lineHeight: 1.5,
    WebkitOverflowScrolling: "touch",
  } as const;
  return (
    <Box
      sx={{
        ...(wrapped && {
          "& pre, & code": {
            whiteSpace: "pre-wrap !important",
            // Readable shell keeps each parsed token intact. Ordinary spaces
            // remain wrap opportunities, while a truly viewport-wide token
            // scrolls instead of being rendered as misleading fragments such
            // as `--no-` / `pager`.
            overflowWrap: tokenSafeWrap ? "normal" : "anywhere",
            wordBreak: tokenSafeWrap ? "normal" : "break-word",
            overflowX: tokenSafeWrap ? "auto !important" : "hidden !important",
          },
          ...(tokenSafeWrap && {
            // Prism marks flags as `.parameter`; keep those atomic. Quoted
            // strings and other free-form highlighted values may still be
            // wider than a phone, so let only those tokens make an emergency
            // break instead of forcing every subsequent line to scroll.
            "& code .token:not(.parameter)": {
              overflowWrap: "anywhere",
              wordBreak: "break-word",
            },
          }),
        }),
        // CodeView owns one copy action in its toolbar. Suppress the Markdown
        // fence's floating copy action so no independent overlay competes with
        // the fold control or obscures code.
        "& .matrix-copy-btn": { display: "none" },
      }}
    >
      <Collapsible
        maxHeight={maxHeight ?? 280}
        forceOverflow={lightweight}
        toolbar={wrapControl || !hideCopy
          ? <>
            {wrapControl && <LineLayoutControl wrapped={wrapped} onChange={setPreferredWrap} label="Code line layout" />}
            {!hideCopy && <CopyTextButton text={code} label="Code" />}
          </>
          : undefined}
        collapsedChildren={lightweight
          ? <Box component="pre" data-code-renderer="lightweight-preview" sx={lightweightSx}>
            {previewCodeForRendering(code)}
          </Box>
          : undefined}
      >
        {lightweight
          ? (
            <Box component="pre" data-code-renderer="lightweight" sx={lightweightSx}>
              {chunkCodeForRendering(code).map((chunk, index) => (
                <Box
                  component="span"
                  key={index}
                  sx={codeChunkSx}
                >
                  {chunk}
                </Box>
              ))}
            </Box>
          )
          : (
            <Markdown
              text={"```" + (lang ?? "") + "\n" + code + "\n```"}
              touchWrap={false}
            />
          )}
      </Collapsible>
    </Box>
  );
}

/** A shell-aware, display-only view. mvdan/sh is loaded only when this component
 * is opened; parser failure leaves the exact source view untouched. */
export function ShellCommandView({ command }: { command: string }): React.JSX.Element {
  const desktop = useContext(ToolInspectorDesktopLayout);
  const touch = useMediaQuery("(hover:none), (pointer:coarse)");
  const phone = useMediaQuery("(max-width:600px)");
  const theme = useTheme();
  const [readable, setReadable] = useState<Awaited<ReturnType<typeof formatShellForDisplay>> | undefined>(undefined);
  const [mode, setMode] = useState<ShellPresentationMode>("source");
  const [wrapped, setWrapped] = useToolLineWrap();

  useEffect(() => {
    let active = true;
    setReadable(undefined);
    setMode("source");
    void formatShellForDisplay(command, phone ? 46 : 88).then((formatted) => {
      if (!active) return;
      setReadable(formatted);
      if (formatted) setMode(formatted.frames.length > 1 ? "nested" : "readable");
    });
    return () => {
      active = false;
    };
  }, [command, phone]);

  return (
    <Labeled
      label="Command"
      action={
        <Stack
          direction="row"
          alignItems="center"
          spacing={desktop ? 0 : 0.5}
          sx={desktop ? { ml: "auto", flexWrap: "wrap", gap: uiSize(4) } : { ml: "auto" }}
        >
          <ShellPresentationControl
            mode={mode}
            pending={readable === undefined}
            enhanced={readable != null}
            nested={!!readable && readable.frames.length > 1}
            touch={touch}
            onChange={setMode}
          />
          <LineLayoutControl wrapped={wrapped} onChange={setWrapped} label="Command line layout" />
          <CopyTextButton text={command} label="Command" />
        </Stack>
      }
    >
      {mode === "nested" && readable
        ? (
          <Collapsible maxHeight={touch ? 360 : 320}>
            <Stack
              data-shell-frame-count={readable.frames.length}
              sx={{
                gap: 0,
                pb: readable.frames.length > 1 ? 0.625 : 0,
                borderRadius: 1,
                overflow: "hidden",
                bgcolor: "var(--cb-editor-background)",
              }}
            >
            {readable.frames.map((frame, index) => {
              const depth = frame.depth ?? index;
              const markerColor = nestedMarkerColor(frame.marker, theme.palette.mode === "dark", frame.color);
              const displayText = stripStructuralMarkerReference(frame.text, frame.marker);
              // Every nested frame redraws the still-active ancestor rails in
              // the same coordinate system. This makes a parent rail continue
              // through its descendants instead of disappearing when the
              // child adds another level of indentation.
              const rails = Array.from({ length: depth }, (_, railIndex) => {
                const level = railIndex + 1;
                let owner = frame;
                for (let candidateIndex = index; candidateIndex >= 0; candidateIndex -= 1) {
                  const candidate = readable.frames[candidateIndex];
                  if (!candidate) continue;
                  const candidateDepth = candidate.depth ?? candidateIndex;
                  if (candidateDepth < level) break;
                  if (candidateDepth === level) {
                    owner = candidate;
                    break;
                  }
                }
                return {
                  level,
                  color: nestedMarkerColor(owner.marker, theme.palette.mode === "dark", owner.color),
                  current: level === depth,
                };
              });
              return (
              <Box
                key={`${index}:${frame.launcher}`}
                data-shell-frame={index}
                data-shell-depth={depth}
                sx={{
                  position: "relative",
                  // One compact gutter carries the hierarchy. Code blocks
                  // already have internal padding, so a second full indent
                  // wastes scarce phone width without adding information.
                  pl: depth === 0 ? 0 : `${10 + (depth - 1) * 8}px`,
                  py: depth === 0 ? 0 : 0.25,
                  ...(depth > 0 && {
                    "& pre": { paddingLeft: "6px !important" },
                  }),
                }}
              >
                {rails.map((rail) => (
                  <Box
                    key={rail.level}
                    aria-hidden="true"
                    data-shell-rail={rail.level}
                    sx={{
                      position: "absolute",
                      left: `${4 + (rail.level - 1) * 8}px`,
                      top: rail.current ? 8 : 0,
                      bottom: 0,
                      width: 2,
                      borderRadius: 999,
                      bgcolor: rail.color,
                      opacity: rail.current ? 0.72 : 0.48,
                    }}
                  />
                ))}
                {depth > 0 && frame.marker && !frame.label && (
                  <Box
                    component="span"
                    aria-label={`${frame.label ?? frame.language ?? "Shell"} nested program ${frame.marker}`}
                    sx={{
                      position: "absolute",
                      zIndex: 1,
                      left: `${-3 + (depth - 1) * 8}px`,
                      top: 0,
                      display: "grid",
                      placeItems: "center",
                      minWidth: uiSize(18),
                      height: uiSize(16),
                      px: 0.25,
                      borderRadius: "50%",
                      bgcolor: "var(--cb-editor-background)",
                      fontSize: uiSize(8),
                      lineHeight: 1,
                    }}
                  >
                    {frame.marker}
                  </Box>
                )}
                {depth > 0 && frame.label && (
                  <Box
                    data-shell-language={frame.language ?? "unknown"}
                    sx={{
                      display: "flex",
                      alignItems: "center",
                      gap: 0.5,
                      minHeight: 20,
                      pl: 0.75,
                      pb: 0.125,
                      color: markerColor,
                      fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
                      fontSize: "0.6875rem",
                      fontWeight: 650,
                      letterSpacing: "0.015em",
                    }}
                  >
                    <Box component="span" aria-hidden="true" sx={{ fontSize: "0.875rem", lineHeight: 1 }}>
                      {frame.marker}
                    </Box>
                    {frame.language === "bash" && frame.label === "Shell" ? "Bash" : frame.label}
                    {frame.dialect && frame.dialect !== frame.label.toLowerCase() && (
                      <Box component="span" sx={{ color: "text.disabled", fontWeight: 500 }}>
                        · {frame.dialect}
                      </Box>
                    )}
                  </Box>
                )}
                {frame.text && (
                  <CodeView
                    code={phone && (!frame.language || frame.language === "bash") ? addShellPathBreaks(displayText) : displayText}
                    lang={frame.language === "bash" || !frame.language
                      ? SHELL_SYNTAX_LANGUAGE
                      : frame.language}
                    // Nested mode is one semantic disclosure. Its outer fold
                    // owns expansion so a parent frame cannot collapse while
                    // its children remain floating below it.
                    maxHeight={100000}
                    touchWrap
                    tokenSafeWrap
                    wrapControl={false}
                    wrap={wrapped}
                    hideCopy
                  />
                )}
              </Box>
              );
            })}
            </Stack>
          </Collapsible>
        )
        : mode === "readable" && readable
        ? (
          <CodeView
            key={mode}
            code={phone ? addShellPathBreaks(readable.flatText) : readable.flatText}
            lang={SHELL_SYNTAX_LANGUAGE}
            maxHeight={touch ? 260 : 180}
            touchWrap
            tokenSafeWrap
            wrapControl={false}
            wrap={wrapped}
            hideCopy
          />
        )
        : (
          <CodeView
            key={mode}
            code={command}
            lang={SHELL_SYNTAX_LANGUAGE}
            maxHeight={touch ? 260 : 180}
            wrapControl={false}
            wrap={wrapped}
            hideCopy
          />
        )}
    </Labeled>
  );
}

/** Plain monospace output (command stdout, generic text) — NOT a language, so a
 *  lightweight scrollable <pre> rather than the highlighter. Folded if long. */
export function PreBlock({
  text,
  maxHeight,
  wrap,
}: {
  text: string;
  maxHeight?: number;
  wrap?: boolean;
}): React.JSX.Element {
  const explicitLayout = wrap !== undefined;
  return (
    <Collapsible maxHeight={maxHeight ?? 240}>
      <Box
        component="pre"
        sx={{
          m: 0,
          p: 1,
          borderRadius: 1,
          bgcolor: "var(--cb-terminal-background)",
          color: "var(--cb-terminal-foreground)",
          "& ::selection": { backgroundColor: "var(--cb-terminal-selection)" },
          fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
          fontSize: "0.8em",
          lineHeight: 1.5,
          whiteSpace: wrap ? "pre-wrap" : "pre",
          overflowWrap: wrap ? "anywhere" : "normal",
          wordBreak: wrap ? "break-word" : "normal",
          overflowX: wrap ? "hidden" : "auto",
          overscrollBehaviorX: "contain",
          WebkitOverflowScrolling: "touch",
          "@media (hover: none), (pointer: coarse)": {
            ...(!explicitLayout && {
              whiteSpace: "pre-wrap",
              overflowWrap: "anywhere",
              wordBreak: "break-word",
              overflowX: "hidden",
            }),
          },
        }}
      >
        {text || "—"}
      </Box>
    </Collapsible>
  );
}

/** A unified diff (old → new) coloured by the Markdown ```diff fence, with a
 *  compact +adds / −removes stat. Folded if long. */
export function DiffView({
  oldText,
  newText,
  path,
}: {
  oldText: string;
  newText: string;
  path?: string | undefined;
}): React.JSX.Element {
  const { text, added, removed } = unifiedDiff(oldText, newText);
  const sourceLanguage = path ? languageFromPath(path) : "";
  return (
    <Box>
      <Stack direction="row" spacing={0.75} sx={{ mb: 0.5 }}>
        <Typography variant="caption" sx={{ color: "success.main", fontWeight: 700 }}>
          +{added}
        </Typography>
        <Typography variant="caption" sx={{ color: "error.main", fontWeight: 700 }}>
          −{removed}
        </Typography>
      </Stack>
      <CodeView
        code={text}
        lang={sourceLanguage ? `diff-${sourceLanguage}` : "diff"}
        maxHeight={320}
        touchWrap
      />
    </Box>
  );
}

/** A file path as a code-styled chip; the basename shows, full path on hover. */
export function FileChip({ path }: { path: string }): React.JSX.Element {
  const name = path.split("/").pop() || path;
  return (
    <HintTooltip title={path}>
      <Chip
        size="small"
        label={name}
        sx={{
          height: uiSize(20),
          fontSize: "0.6875rem",
          fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
          "& .MuiChip-label": { px: 0.75 },
        }}
      />
    </HintTooltip>
  );
}

/** A compact key→value table for a tool's raw args (the generic fallback). Long
 *  string values are folded individually; nested objects fall back to JSON. */
export function KeyValues({ data }: { data: Record<string, unknown> }): React.JSX.Element {
  const entries = Object.entries(data);
  if (entries.length === 0) return <Typography variant="caption" color="text.disabled">No arguments</Typography>;
  return (
    <Stack spacing={0.5}>
      {entries.map(([k, v]) => {
        const structured = typeof v !== "string";
        const str = structured ? JSON.stringify(v, null, 2) ?? String(v) : v;
        const multiline = str.includes("\n") || str.length > 80;
        return (
          <Box key={k} sx={multiline ? { minWidth: 0 } : { display: "flex", flexWrap: "wrap", gap: 1, alignItems: "baseline", minWidth: 0 }}>
            <Typography
              variant="caption"
              sx={{ color: "text.secondary", fontWeight: 600, fontFamily: "ui-monospace, SFMono-Regular, monospace", overflowWrap: "anywhere", minWidth: 0 }}
            >
              {k}
            </Typography>
            {multiline
              ? structured
                ? <CodeView code={str} lang="json" maxHeight={200} touchWrap />
                : <PreBlock text={str} maxHeight={160} />
              : (
                <Typography
                  variant="caption"
                  sx={{ fontFamily: "ui-monospace, SFMono-Regular, monospace", wordBreak: "break-word", color: "text.primary" }}
                >
                  {str}
                </Typography>
              )}
          </Box>
        );
      })}
    </Stack>
  );
}

// --- ACP content-block plumbing ---------------------------------------------

interface DiffBlock { type: "diff"; path?: string; oldText?: string; newText?: string }

/** Concatenated plain text from a tool's content blocks (for output rendering). */
export function textOfContent(content: unknown): string {
  return resultText(content);
}

/** Displayable images in a tool's content blocks (a Read of a PNG, an MCP
 *  screenshot). History may have externalized the bytes to `/api/artifacts/…`;
 *  a block with neither loadable bytes nor a URL is skipped. */
export function imagesOfContent(content: unknown): string[] {
  const sources: string[] = [];
  for (const block of toolResult(content).blocks) {
    if (block.kind !== "image") continue;
    const image = block.value as ContentBlock;
    const mimeType = typeof image.mimeType === "string" ? image.mimeType : "image/png";
    const src = imageBlockPreviewUrl(image, mimeType);
    if (src) sources.push(src);
  }
  return sources;
}

/** Tool output images. An image that fails to load is dropped; when none can
 *  be shown, `fallback` (the tool's ordinary text-only presentation) renders. */
export function OutputImages({
  sources,
  fallback = null,
}: {
  sources: readonly string[];
  fallback?: ReactNode;
}): React.JSX.Element {
  const [failed, setFailed] = useState<ReadonlySet<string>>(() => new Set());
  const visible = sources.filter((src) => !failed.has(src));
  if (visible.length === 0) return <>{fallback}</>;
  return (
    <Stack spacing={1} data-tool-output-images>
      {visible.map((src) => (
        <Box
          key={src}
          component={ProtectedImage}
          src={src}
          alt=""
          onError={(): void => setFailed((previous) => new Set(previous).add(src))}
          sx={{
            display: "block",
            maxWidth: "100%",
            maxHeight: 480,
            objectFit: "contain",
            borderRadius: 1,
            border: 1,
            borderColor: "divider",
          }}
        />
      ))}
    </Stack>
  );
}

/** Does this content carry a structured diff block? (edit/write/apply_patch) */
export function hasDiff(content: unknown): boolean {
  return toolResult(content).blocks.some((block) => block.kind === "diff");
}

// A tool's text content is ALREADY markdown as the agent sent it — a Read result
// is a ```-fenced code block, a sub-agent's result is prose, etc. So render it
// THROUGH Markdown verbatim; the old code wrapped it in ANOTHER ```lang fence,
// which double-fenced a Read: the agent's inner ``` immediately closed the outer
// fence, leaving an empty block (React rendered `String(undefined)` → the literal
// "undefined") and dumping the code below it as plain prose. When we DO know the
// language (a file read) and the agent's leading fence is bare (```), inject it so
// the block highlights instead of rendering plain.
function withFenceLang(text: string, lang?: string): string {
  if (!lang) return text;
  return text.replace(/^```[ \t]*(\r?\n)/, "```" + lang + "$1");
}

/** Render ACP/MCP results: prose, code, data, diffs and media. Unknown blocks
 * retain a JSON fallback; Raw in the inspector keeps the original envelope. */
export function OutputBlocks({
  content,
  lang,
  fallbackPath,
  renderData,
}: {
  content: unknown;
  lang?: string;
  fallbackPath?: string;
  renderData?: (value: unknown) => ReactNode;
}): React.JSX.Element | null {
  const blocks = toolResult(content).blocks;
  const rendered: ReactNode[] = [];
  const dataView = (value: unknown): ReactNode => renderData
    ? renderData(value)
    : <CodeView code={JSON.stringify(value, null, 2) ?? String(value)} lang="json" maxHeight={360} touchWrap />;
  blocks.forEach((b, i) => {
    if (b.kind === "data") {
      rendered.push(<Box key={i} sx={{ minWidth: 0 }}>{dataView(b.value)}</Box>);
      return;
    }
    if (b.kind === "resource") {
      const resource = record(b.value.resource) ?? b.value;
      const text = typeof resource.text === "string" ? resource.text : "";
      const metadata = Object.fromEntries(Object.entries(resource).filter(([key]) => !["data", "blob", "text"].includes(key)));
      rendered.push(
        <Stack key={i} spacing={0.5}>
          <KeyValues data={metadata} />
          {text && <Collapsible maxHeight={300}><Markdown text={text} /></Collapsible>}
          {b.value.type === "audio" && typeof resource.data === "string" &&
            typeof resource.mimeType === "string" && /^audio\/[\w.+-]+$/u.test(resource.mimeType) && (
            <Box component="audio" controls preload="none" src={`data:${resource.mimeType};base64,${resource.data}`} sx={{ maxWidth: "100%" }} />
          )}
          {typeof resource.blob === "string" && <Typography variant="caption" color="text.secondary">Binary resource · inspect Raw for encoded content</Typography>}
        </Stack>,
      );
      return;
    }
    if (b.kind === "diff") {
      const d = b.value as unknown as DiffBlock;
      rendered.push(
        <DiffView
          key={i}
          oldText={d.oldText ?? ""}
          newText={d.newText ?? ""}
          path={d.path ?? fallbackPath}
        />,
      );
      return;
    }
    if (b.kind !== "text") return;
    if (b.literal) {
      const text = b.text;
      if (text) {
        // Codex Read events expose file bytes as rawOutput.formatted_output,
        // which derive normalizes to raw_output. "Raw" describes the ACP
        // transport shape, not the file's presentation: a known Markdown file
        // should still use the document renderer in Formatted mode.
        rendered.push(
          lang === "markdown"
            ? <Collapsible key={i} maxHeight={300}><Markdown text={text} frontmatter /></Collapsible>
            : <PreBlock key={i} text={text} maxHeight={420} />,
        );
      }
      return;
    }
    const text = b.text;
    if (text) {
      const json = !lang ? jsonTextValue(text) : undefined;
      if (json !== undefined) {
        rendered.push(<Box key={i} sx={{ minWidth: 0 }}>{dataView(json)}</Box>);
        return;
      }
      // Markdown files are documents, not source-code samples. Feed them to
      // the existing GFM renderer directly; Raw mode remains the exact-source
      // escape hatch in Tool details. Other known file languages stay fenced
      // for syntax highlighting.
      const markdownDocument = lang === "markdown";
      const source = !markdownDocument && lang && !text.trimStart().startsWith("```");
      rendered.push(
        <Collapsible key={i} maxHeight={300}>
          <Markdown
            text={markdownDocument
              ? text
              : source
              ? "```" + lang + "\n" + text + "\n```"
              : withFenceLang(text, lang)}
            frontmatter={markdownDocument}
          />
        </Collapsible>,
      );
    }
  });
  const images = imagesOfContent(content);
  if (blocks.some((block) => block.kind === "image")) {
    rendered.push(<OutputImages key="images" sources={images} fallback={<Typography variant="body2" color="text.secondary">Image preview unavailable. Inspect Raw for the recorded result.</Typography>} />);
  }
  if (rendered.length === 0) return null;
  return <Stack spacing={1}>{rendered}</Stack>;
}
