import { glyphSize } from "../surface/desktopSize";
import { Component, type ReactNode, useMemo } from "react";
import { Alert, Box, Stack, Typography } from "@mui/material";
import { SkeletonLine } from "../ui/primitives/Loading";
import CheckCircleRounded from "@mui/icons-material/CheckCircleRounded";
import RadioButtonUncheckedRounded from "@mui/icons-material/RadioButtonUncheckedRounded";
import AutorenewRounded from "@mui/icons-material/AutorenewRounded";
import type { ProviderUiManifest } from "@cowboy/provider-ui";
import { currentProviderEntry } from "../providerCatalogRegistry";
import {
  CodeView,
  CopyTextButton,
  FileChip,
  hasDiff,
  imagesOfContent,
  KeyValues,
  Labeled,
  langFromPath,
  LineLayoutControl,
  OutputBlocks,
  OutputImages,
  PreBlock,
  ShellCommandView,
  textOfContent,
} from "./blocks";
import { mcpIdentity, mcpPresentationIdentity } from "./presentation";
import { terminalDisplaySegments } from "./terminalHighlight";
import { resultNotReady, toolResult } from "./result";
import { StructuredResult } from "./StructuredResult";
import { Collapsible } from "./Collapsible";
import { useToolLineWrap } from "./lineWrapPreference";

// The dispatch layer: given a tool call, pick how to render its body. Two tiers,
// both leaning on the provider-agnostic primitives in blocks.tsx:
//
//  1. Signed Provider `host.tool_presentations` select a closed bespoke
//     renderer for exact upstream tool names (e.g. a todo list).
//  2. `BY_KIND` — keyed by the ACP `kind`, which the adapters NORMALIZE across
//     providers (codex `shell`→execute, `apply_patch`→edit, …). This is where the
//     bulk of the work happens, so one renderer serves every provider's tools of
//     that kind. Falls back to a generic args+result view for unknown kinds.
//
// The Raw-JSON escape hatch lives in the card shell (Transcript.tsx), so it wraps
// whatever these return and is always one tap away.

export interface ToolCtx {
  /** Session provider; tool names and argument shapes differ across adapters. */
  provider: string;
  /** Exact immutable Provider package identity pinned by the session. */
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
  /** Programmatic tool name (ACP `name`, else `_meta.<provider>.toolName`), or "" if absent. */
  toolName: string;
  /** ACP kind: read | edit | execute | search | fetch | think | other | … */
  kind: string;
  title: string;
  rawInput: Record<string, unknown>;
  content: unknown;
  running: boolean;
  status?: string;
}

type Renderer = (ctx: ToolCtx) => ReactNode;

function RunningHint(): React.JSX.Element {
  return (
    <Stack spacing={0.5}>
      <SkeletonLine size="sm" width="80%" />
      <SkeletonLine size="sm" width="55%" />
    </Stack>
  );
}

/** The shell command, whether a string (claude `Bash`) or argv array (codex). */
function commandText(raw: Record<string, unknown>): string {
  const c = raw["command"] ?? raw["cmd"];
  if (typeof c === "string") return c;
  if (Array.isArray(c)) return c.map((x) => String(x)).join(" ");
  return "";
}

function terminalText(content: unknown): string {
  const text = textOfContent(content);
  const fenced = text.match(/^```[^\n]*\n([\s\S]*?)\n```\s*$/);
  return fenced?.[1] ?? text;
}

function TerminalOutput(
  { text, running }: { text: string; running: boolean },
): React.JSX.Element {
  const [wrapped, setWrapped] = useToolLineWrap();
  const segments = useMemo(() => terminalDisplaySegments(text), [text]);
  const control = text
    ? (
      <LineLayoutControl
        wrapped={wrapped}
        onChange={setWrapped}
        label="Output line layout"
      />
    )
    : undefined;
  return (
    <Labeled label="Output" action={control}>
      {text
        ? segments.some((segment) => segment.language)
          ? (
            <Stack spacing={0.5} data-terminal-structured-output>
              {segments.map((segment, index) =>
                segment.language
                  ? (
                    <CodeView
                      key={index}
                      code={segment.text}
                      lang={segment.language}
                      maxHeight={240}
                      wrap={wrapped}
                      wrapControl={false}
                      hideCopy
                    />
                  )
                  : <PreBlock key={index} text={segment.text} wrap={wrapped} />
              )}
            </Stack>
          )
          : <PreBlock text={text} wrap={wrapped} />
        : running
        ? <RunningHint />
        : <Empty />}
    </Labeled>
  );
}

function FileReadContent({
  content,
  language,
}: {
  content: unknown;
  language: string;
}): React.JSX.Element | null {
  const text = terminalText(content);
  const [wrapped, setWrapped] = useToolLineWrap();
  if (!text) return null;
  if (language === "markdown") {
    return <OutputBlocks content={content} lang={language} />;
  }
  const control = (
    <LineLayoutControl
      wrapped={wrapped}
      onChange={setWrapped}
      label="File line layout"
    />
  );
  return (
    <Labeled label={language ? "Source" : "Contents"} action={control}>
      {language
        ? (
          <CodeView
            code={text}
            lang={language}
            maxHeight={420}
            wrap={wrapped}
            wrapControl={false}
          />
        )
        : <PreBlock text={text} maxHeight={420} wrap={wrapped} />}
    </Labeled>
  );
}

// --- kind renderers (provider-agnostic via the normalized ACP kind) ----------

const executeTool: Renderer = ({ rawInput, content, running }) => {
  const cmd = commandText(rawInput);
  const out = terminalText(content);
  const cwd = typeof rawInput["cwd"] === "string" ? rawInput["cwd"] : "";
  return (
    <>
      {cwd && (
        <Typography
          variant="caption"
          color="text.secondary"
          sx={{ display: "block", mb: 0.75 }}
        >
          {cwd}
        </Typography>
      )}
      {cmd && <ShellCommandView command={cmd} />}
      <TerminalOutput text={out} running={running} />
    </>
  );
};

const editTool: Renderer = ({ rawInput, content, running }) => {
  const fallbackPath = String(rawInput["file_path"] ?? rawInput["path"] ?? "");
  const out = <OutputBlocks content={content} fallbackPath={fallbackPath} />;
  if (out && (hasDiff(content) || textOfContent(content))) return out;
  return running ? <RunningHint /> : <Empty />;
};

const readTool: Renderer = ({ rawInput, content, running }) => {
  const path = String(rawInput["file_path"] ?? rawInput["path"] ?? "");
  const lang = path ? langFromPath(path) : "";
  const has = textOfContent(content);
  // Claude Code returns an image Read as image blocks rather than text.
  const images = has ? [] : imagesOfContent(content);
  const offset = rawInput["offset"];
  const limit = rawInput["limit"];
  return (
    <Stack spacing={0.75}>
      {path && (
        <Stack
          direction="row"
          spacing={1}
          alignItems="center"
          sx={{ flexWrap: "wrap" }}
        >
          <FileChip path={path} />
          {(offset !== undefined || limit !== undefined) && (
            <Typography variant="caption" color="text.disabled">
              {offset !== undefined ? `from line ${String(offset)}` : ""}
              {limit !== undefined ? ` · ${String(limit)} lines` : ""}
            </Typography>
          )}
        </Stack>
      )}
      {has
        ? <FileReadContent content={content} language={lang} />
        : images.length > 0
        ? <OutputImages sources={images} fallback={<Empty />} />
        : running
        ? <RunningHint />
        : <Empty />}
    </Stack>
  );
};

const genericTool: Renderer = (ctx) => {
  const { rawInput } = ctx;
  return (
    <Stack spacing={1}>
      {Object.keys(rawInput).length > 0 && (
        <Labeled label="Arguments">
          <KeyValues data={rawInput} />
        </Labeled>
      )}
      <ResultBody ctx={ctx} />
    </Stack>
  );
};

const searchTool: Renderer = ({ rawInput, content, running }) => {
  const action = rawInput["action"] && typeof rawInput["action"] === "object"
    ? rawInput["action"] as Record<string, unknown>
    : {};
  const query = typeof rawInput["query"] === "string"
    ? rawInput["query"]
    : typeof action["query"] === "string"
    ? action["query"]
    : "";
  const details = Object.fromEntries(
    Object.entries(rawInput).filter(([key]) =>
      !["type", "id", "query", "action"].includes(key)
    ),
  );
  const hasResult = Boolean(textOfContent(content) || hasDiff(content));
  return (
    <Stack spacing={1}>
      {query && (
        <Labeled
          label="Query"
          action={<CopyTextButton text={query} label="Query" />}
        >
          <CodeView
            code={query}
            lang="text"
            maxHeight={160}
            touchWrap
            hideCopy
          />
        </Labeled>
      )}
      {Object.keys(details).length > 0 && (
        <Labeled label="Options">
          <KeyValues data={details} />
        </Labeled>
      )}
      {hasResult
        ? (
          <Labeled label="Result">
            <OutputBlocks content={content} />
          </Labeled>
        )
        : running
        ? <RunningHint />
        : null}
    </Stack>
  );
};

interface McpWidget {
  primary: string;
  label: string;
  language?: string;
}

// Only tool-specific presentation belongs here. Identity parsing, the argument
// frame, results, loading and failure behavior remain shared across ACPs and MCP
// servers. New MCPs therefore get a useful generic view before a tailored
// primary field is added to this small registry.
const MCP_WIDGETS: Record<string, McpWidget> = {
  "chrome-devtools:evaluate_script": {
    primary: "function",
    label: "Script",
    language: "javascript",
  },
  "chrome-devtools:navigate_page": { primary: "url", label: "Destination" },
  "chrome-devtools:new_page": { primary: "url", label: "Destination" },
  "openaiDeveloperDocs:search_openai_docs": {
    primary: "query",
    label: "Query",
  },
  "openaiDeveloperDocs:fetch_openai_doc": { primary: "url", label: "Document" },
  "matrix:matrix_execute": { primary: "action", label: "Action", language: "text" },
  "matrix:matrix_receipt": { primary: "operation", label: "Operation ID", language: "text" },
  "zion:memory_get": { primary: "id", label: "Memory ID", language: "text" },
  "zion:memory_forget": { primary: "id", label: "Memory ID", language: "text" },
  "zion:memory_put": { primary: "body", label: "Memory", language: "markdown" },
};

const mcpTool: Renderer = (ctx) => {
  const mcp = mcpIdentity(ctx.toolName, ctx.rawInput, ctx.title);
  if (!mcp) return genericTool(ctx);
  const args = { ...mcp.arguments };
  const widget = MCP_WIDGETS[mcpPresentationIdentity(mcp)] ??
    (typeof args.help === "string"
      ? { primary: "help", label: "Help topic", language: "text" }
      : typeof args.code === "string"
      ? { primary: "code", label: "Program", language: args.language === "js" ? "javascript" : "typescript" }
      : typeof args.function === "string"
      ? { primary: "function", label: "Script", language: "javascript" }
      : typeof args.query === "string"
      ? { primary: "query", label: "Query" }
      : typeof args.url === "string"
      ? { primary: "url", label: "URL" }
      : undefined);
  const primary = widget && typeof args[widget.primary] === "string"
    ? String(args[widget.primary])
    : "";
  if (primary && widget) delete args[widget.primary];
  return (
    <Stack spacing={1}>
      {primary && widget && (
        <Labeled
          label={widget.label}
          action={<CopyTextButton text={primary} label={widget.label} />}
        >
          {widget.primary === "code" || widget.primary === "function"
            ? <CodeView code={primary} lang={widget.language ?? "typescript"} maxHeight={260} touchWrap hideCopy />
            : <Collapsible maxHeight={200}><Typography variant="body2" sx={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere", fontFamily: ["id", "operation", "action"].includes(widget.primary) ? "ui-monospace, SFMono-Regular, monospace" : "inherit" }}>{primary}</Typography></Collapsible>}
        </Labeled>
      )}
      {Object.keys(args).length > 0 && (
        <Labeled label="Arguments">
          <KeyValues data={args} />
        </Labeled>
      )}
      <ResultBody ctx={ctx} />
    </Stack>
  );
};

function ResultBody({ ctx }: { ctx: ToolCtx }): React.JSX.Element {
  const result = useMemo(() => toolResult(ctx.content), [ctx.content]);
  const mcp = mcpIdentity(ctx.toolName, ctx.rawInput, ctx.title);
  const memory = mcp !== null && mcpPresentationIdentity(mcp).startsWith("zion:memory_");
  const failed = ctx.status === "failed" || (result.error && !resultNotReady(ctx.content, mcp));
  const missing = ctx.running
    ? "Waiting for tool result…"
    : failed
    ? "Tool failed without a recorded error message."
    : ctx.status === "interrupted" || ctx.status === "cancelled"
    ? "Tool stopped before a result was recorded."
    : result.recorded
    ? "Tool returned an empty result."
    : "No result was recorded for this call.";
  return (
    <Labeled label="Result">
      <Stack spacing={0.75} sx={{ minWidth: 0 }}>
        {failed && result.blocks.length > 0 && <Alert severity="error">Tool reported an error</Alert>}
        {result.blocks.length > 0
          ? <OutputBlocks content={ctx.content} renderData={(value) => <StructuredResult value={value} memory={memory} />} />
          : <Typography role="status" variant="body2" color={failed ? "error.main" : "text.secondary"}>{missing}</Typography>}
        {ctx.running && <RunningHint />}
      </Stack>
    </Labeled>
  );
}

function Empty(): React.JSX.Element {
  return (
    <Typography variant="caption" color="text.disabled">No output</Typography>
  );
}

const BY_KIND: Record<string, Renderer> = {
  execute: executeTool,
  edit: editTool,
  read: readTool,
  search: searchTool,
  // search / fetch / think / delete / move / other → the generic args+result.
};

// --- signed per-tool presentation -------------------------------------------

const todoTool: Renderer = (ctx) => {
  const todos = ctx.rawInput["todos"];
  if (!Array.isArray(todos)) return genericTool(ctx);
  return (
    <Stack spacing={0.5}>
      {todos.map((t, i) => {
        const todo = t as { content?: string; status?: string };
        const status = todo.status ?? "pending";
        const icon = status === "completed"
          ? <CheckCircleRounded sx={{ fontSize: glyphSize(16), color: "success.main" }} />
          : status === "in_progress"
          ? <AutorenewRounded sx={{ fontSize: glyphSize(16), color: "primary.main" }} />
          : (
            <RadioButtonUncheckedRounded
              sx={{ fontSize: glyphSize(16), color: "text.disabled" }}
            />
          );
        return (
          <Stack key={i} direction="row" spacing={0.75} alignItems="center">
            {icon}
            <Typography
              variant="body2"
              sx={{
                fontSize: "0.85em",
                color: status === "completed"
                  ? "text.disabled"
                  : "text.primary",
                textDecoration: status === "completed"
                  ? "line-through"
                  : "none",
              }}
            >
              {todo.content ?? ""}
            </Typography>
          </Stack>
        );
      })}
    </Stack>
  );
};

type ToolRendererId =
  ProviderUiManifest["host"]["tool_presentations"][number]["renderer"];

const DECLARED_RENDERERS: Record<ToolRendererId, Renderer> = {
  todo_list_v1: todoTool,
};

function declaredToolRenderer(ctx: ToolCtx): Renderer | undefined {
  const declaration = currentProviderEntry(
    ctx.provider,
    ctx.providerVersion,
    ctx.providerDigest,
  )?.manifest.host.tool_presentations.find((candidate) =>
    candidate.tool_name === ctx.toolName
  );
  return declaration ? DECLARED_RENDERERS[declaration.renderer] : undefined;
}

// A tool renderer formats arbitrary agent-supplied data; a malformed payload
// must never crash the whole transcript. This boundary catches a renderer throw
// and degrades to a hint — the card's Raw toggle still shows the verbatim JSON.
class ToolBoundary
  extends Component<{ children: ReactNode }, { failed: boolean }> {
  override state = { failed: false };
  static getDerivedStateFromError(): { failed: boolean } {
    return { failed: true };
  }
  override render(): ReactNode {
    if (this.state.failed) {
      return (
        <Typography variant="caption" color="text.disabled">
          Couldn&apos;t format this tool — tap “{"{ } Raw"}” above to see the
          data.
        </Typography>
      );
    }
    return this.props.children;
  }
}

/** Render a tool call's expanded body — the public entry the card shell calls. */
export function ToolBody({ ctx }: { ctx: ToolCtx }): React.JSX.Element {
  const renderer = declaredToolRenderer(ctx) ??
    (mcpIdentity(ctx.toolName, ctx.rawInput, ctx.title)
      ? mcpTool
      : undefined) ??
    BY_KIND[ctx.kind] ?? genericTool;
  return (
    <Box sx={{ minWidth: 0, overflowWrap: "anywhere" }}>
      <ToolBoundary key={`${ctx.toolName}:${ctx.title}`}>{renderer(ctx)}</ToolBoundary>
    </Box>
  );
}
