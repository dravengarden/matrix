import { cssTint, tokenVar, shadeVar } from "./ui/themes/variables";
import { UI_MOTION, UI_FONT_FAMILY, UI_RADIUS, UI_TYPE, UI_WEIGHT, UI_BORDER, uiSize } from "./ui/tokens/designTokens";
import { MessageWithActions } from "./MessageActions";
import { ContextDock } from "./ui/primitives/ContextDock";
import { EntityTooltipWidget } from "./ui/tooltip/TooltipWidgets";
import { transcriptUserBubbleInlineSx } from "./transcript/TranscriptMarkdown";
import type { TurnForkPoint } from "./turnForkPoints";
import { NoticeRow } from "./NoticeRow";
import { ScrollEdges } from "@cowboy/app-shell";
import { glyphSize } from "./surface/desktopSize";
import { memo, useCallback, useMemo } from "react";
import { Box, Paper, Typography } from "@mui/material";
import { type Theme } from "@mui/material/styles";
import { TRANSCRIPT_INLINE_FOCUS_SURFACE_SX } from "./desktop/desktopFocusPrimitives";
import { shortcutKey } from "./desktop/commands/imeShortcut";
import { CheckCircleOutline, ChevronRight, CleaningServices, ErrorOutline, ExpandMore, WarningAmberRounded } from "@mui/icons-material";
import { PendingCallRow, TaskRow } from "./TaskRow";
import { callKey, subagentKey } from "./backgroundTasks";
import { type BackgroundTasks } from "./useBackgroundTasks";
import { ThoughtCard } from "./ThoughtCard";
import type { SendImagePreviews } from "./sendImagePreviews";
import { PutBackButton } from "./PutBackButton";
import { isRefusedInput } from "./turnRecovery";
import { summarizeToolRow, toolTooltipRows } from "./tools/rowSummary";
import { boundedRowText } from "./tools/matrixCodeSummary";
import { ToolGroupHeading } from "./tools/ToolGroupHeading";
import type { ToolRunRow } from "./transcript/transcriptToolRun";
import { ShellCommandPreview } from "./tools/ShellCommandPreview";
import { useUiTokens } from "./ui/primitives/useUiTokens";
import { uiHoverRow } from "./ui/primitives/hoverStyles";
import { type ContentChunk, isHumanPrompt, type PromptOrigin, type RenderItem } from "./derive";
import { prettifyCrashDetail } from "./crashDetail";
import { PromptOriginNote } from "./PromptOriginNote";
import { toolStatusLabel } from "./tools/ToolStatusChip";
import type { Status } from "./protocol";
import { messageBubbleLayoutSx, messageBubbleSurfaceSx } from "./messageBubble";
import { transcriptLifecycleLabel } from "./transcriptLoadingPresentation";
import { useReliableTouchTap } from "./useReliableTouchTap";
import { toolIcon } from "./ToolDetailsBrowser";
import { ToolStatusSlot } from "./ToolStatusSlot";
import { toolAdverseTone, toolBreathSx, toolCardIconColor, toolCardStatusSx } from "./toolBreath";
import { TOOL_GROUP_RAIL_SX, TRANSCRIPT_FIRST_LINE_GLYPH_SX, TRANSCRIPT_LEADING } from "./transcript/transcriptRowChrome";

// Blinking text caret — Claude.ai / Cursor put one at the end of streaming
// text so the user knows the model is still producing. `steps(2)` makes it
// blink-on / blink-off rather than fading, which reads as more "alive".
// Uses hoisted paint-only `matrix-thought-caret` (background-color toggle,
// never opacity) so the live streaming bubble never promotes a compositor
// layer inside the column-reverse Transcript scroller on WebKit.
export function StreamingCaret(): React.JSX.Element {
  return (
    <Box
      component="span"
      aria-hidden
      sx={{
        display: "inline-block",
        width: "0.55em",
        height: "1em",
        ml: 0.25,
        verticalAlign: "text-bottom",
        color: "text.primary",
        bgcolor: "currentColor",
        animation: "matrix-thought-caret 1s steps(2, jump-none) infinite",
        animationPlayState: "inherit",
        "@media (prefers-reduced-motion: reduce)": {
          animation: "none",
        },
      }}
    />
  );
}

// Claude Code's auto-compaction notice (`COMPACTING_NOTICE`, shared with derive):
// when its context window fills, the agent streams a STANDALONE assistant message
// whose entire text is the literal "Compacting..." (its own messageId, no
// `_meta`) while it condenses history, then continues the turn under a fresh
// message. Rendered verbatim it reads as a stray one-word reply, so this widget
// gives it a purpose-built treatment.
//
// True when a message item is exactly that compaction notice — every chunk is
// text and the concatenation trims to the literal. Concatenate (not "first
// chunk") so a split stream still matches.
export {
  ChunkView,
  CollapsibleUserBody,
  CompactingWidget,
  isCompactingMessage,
  isCompactionCommand,
  isCompactionCompletion,
  OptimisticUserBubble,
  TranscriptImage,
} from "./transcript/TranscriptBubbleViews";
export {
  ErrorDetails,
  PermissionCard,
  reportedTurnFailures,
  TurnFailureRecovery,
} from "./transcript/TranscriptRecoveryViews";
import {
  ChunkView,
  CollapsibleUserBody,
  CompactingWidget,
  isCompactingMessage,
  isCompactionCommand,
  isCompactionCompletion,
} from "./transcript/TranscriptBubbleViews";
import {
  ErrorDetails,
  PermissionCard,
  TurnFailureRecovery,
} from "./transcript/TranscriptRecoveryViews";

export function toolStatusTone(
  status: string,
  theme: Theme,
): string {
  if (status === "completed") return theme.palette.success.main;
  if (status === "failed") return theme.palette.error.main;
  // Running work takes the accent, not amber: an amber wash beside red
  // failures read as "something went wrong" (see ToolStatusChip).
  if (status === "in_progress") return theme.palette.primary.main;
  if (status === "interrupted") return theme.palette.warning.main;
  return theme.palette.text.disabled;
}

// A transcript image: a bounded, tappable thumbnail that opens the shared
// zoom/pan lightbox. The chunk's src is already a downscaled (~1568px) data URL
// (see attachments.ts), so it's light enough to inline here and sharp enough to
// zoom. plate={false}: chat images are screenshots/photos, not white-bg figures
// that need a frame.
const RELATIVE_STYLE: React.CSSProperties = { position: "relative" };
const TOOL_ELLIPSIS_SX = { minWidth: 0, overflow: "hidden", whiteSpace: "nowrap", textOverflow: "ellipsis" } as const;
// Reserve T7's physical perimeter in every row, without changing T9's
// measured padding or minimum hit area at any root font size.
const TOOL_HEADER_PADDING_SX = {
  px: TRANSCRIPT_LEADING.cardInset,
  py: `calc(${uiSize(3)} - ${TRANSCRIPT_LEADING.perimeter})`,
} as const;
// One shared text lane. Its title/header only claims its intrinsic width
// (up to a container-relative cap); the summary owns the remaining space.
const TOOL_ROW_GRID = {
  display: "grid", alignItems: "baseline", alignContent: "center", columnGap: TRANSCRIPT_LEADING.gap, rowGap: 0,
  ...TOOL_HEADER_PADDING_SX, position: "relative", zIndex: 1,
  fontFamily: UI_FONT_FAMILY.ui, fontSize: UI_TYPE.sm, minWidth: 0,
  gridTemplateColumns: `${TRANSCRIPT_LEADING.size} minmax(0, 1fr) minmax(0, max-content) ${uiSize(13.125)} ${uiSize(14.0625)}`,
  // Keep the diagnostic in the text lane; trailing status/disclosure span both lines.
  gridTemplateAreas: '"icon summary result status arrow" ". error error status arrow"',
  gridTemplateRows: "auto auto",
} as const;
const TOOL_DESKTOP_GRID = {
  minHeight: `calc(${uiSize(30)} - 2px)`,
  "& [data-tool-result]": { maxWidth: uiSize(170) },
  "@container tool-row (max-width: 40rem)": {
    gridTemplateColumns: `${TRANSCRIPT_LEADING.size} minmax(0, 1fr) ${uiSize(13.125)} ${uiSize(14.0625)}`,
    gridTemplateAreas: '"icon summary status arrow" ". error status arrow"',
    "& [data-tool-result]": { display: "none" },
  },
} as const;
const TOOL_MOBILE_GRID = {
  minHeight: 42, // 44px including the stable 1px perimeter.
  "& [data-tool-result]": { maxWidth: "min(24cqw, 8em)" },
} as const;
const TOOL_TEXT_LANE_SX = {
  gridArea: "summary", display: "flex", alignItems: "baseline", gap: TRANSCRIPT_LEADING.gap, minWidth: 0,
} as const;
const TOOL_ARGS_SX = {
  flex: "1 1 0", minWidth: 0, color: "text.secondary", fontFamily: UI_FONT_FAMILY.mono,
  // Match the x-height of the UI title at the sm step; both share a baseline.
  fontSize: "0.92em", lineHeight: 1.43,
} as const;
const TOOL_CHEVRON_SX = { transform: "rotate(-90deg)", fontSize: "1.125em", color: "text.secondary", opacity: 0.55, flexShrink: 0, mr: -0.25, transition: `color ${UI_MOTION.instant}`, "@media (prefers-reduced-motion: reduce)": { transition: "none" } } as const;
const TOOL_CHEVRON_ACTIVE_SX = { ...TOOL_CHEVRON_SX, color: "primary.main", opacity: 0.8 } as const;
const toolCardIconSxCache = new Map<string, (theme: Theme) => Record<string, unknown>>();
function toolCardIconSx(status: string): (theme: Theme) => Record<string, unknown> {
  let cached = toolCardIconSxCache.get(status);
  if (!cached) {
    cached = (theme: Theme) => ({ color: toolCardIconColor(status, theme), transition: `color ${UI_MOTION.instant}`, "@media (prefers-reduced-motion: reduce)": { transition: "none" } });
    toolCardIconSxCache.set(status, cached);
  }
  return cached;
}
const toolCardSxCache = new Map<string, (theme: Theme) => Record<string, unknown>>();
function toolCardPaperSx(status: string, running: boolean, desktop: boolean, grouped: boolean): (theme: Theme) => Record<string, unknown> {
  const key = `${status}:${running ? 1 : 0}:${desktop ? 1 : 0}:${grouped ? 1 : 0}`;
  let cached = toolCardSxCache.get(key);
  if (!cached) {
    cached = (theme: Theme) => ({
      position: "relative",
      alignSelf: "stretch",
      overflow: "hidden",
      ...toolBreathSx(running, theme),
      ...toolCardStatusSx(status, theme),
      containerType: "inline-size",
      containerName: "tool-row",
      borderRadius: grouped ? 0 : uiSize(UI_RADIUS.control),
      ...(grouped && { boxShadow: "none" }),
    });
    toolCardSxCache.set(key, cached);
  }
  return cached;
}

export const MessageBubble = memo(function MessageBubble({
  role,
  chunks,
  streaming,
  previewLinks,
  origin,
  imagePreviews,
  provider,
  providerVersion,
  providerDigest,
  desktop,
}: {
  role: "assistant" | "user";
  chunks: ContentChunk[];
  /** When true, append a blinking caret after the last text chunk to signal
   *  the model is still producing. */
  streaming?: boolean;
  previewLinks?: boolean;
  origin?: PromptOrigin | undefined;
  imagePreviews?: SendImagePreviews | undefined;
  provider: string;
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
  desktop: boolean;
}): React.JSX.Element | null {
  const mine = role === "user";
  const human = !mine || isHumanPrompt(origin);
  // Claude Code's "Compacting..." auto-compaction notice → purpose-built widget
  // instead of a stray one-word assistant reply. `streaming` (last item + turn
  // busy) means it's condensing right now; otherwise it's a finished record.
  if (!mine && isCompactingMessage(chunks)) {
    return (
      <CompactingWidget
        active={!!streaming}
        provider={provider}
        providerVersion={providerVersion}
        providerDigest={providerDigest}
        desktop={desktop}
      />
    );
  }
  if (!mine && isCompactionCompletion(chunks)) {
    return (
      <CompactingWidget
        active={false}
        provider={provider}
        providerVersion={providerVersion}
        providerDigest={providerDigest}
        desktop={desktop}
      />
    );
  }
  if (mine && isCompactionCommand(chunks)) {
    // The live-edge CompactingWidget is the one lifecycle surface on both
    // products. A second slash-command chip made Desktop diverge from Mobile.
    return null;
  }
  const lastChunkIdx = chunks.length - 1;
  let imageIndex = 0;
  const body = chunks.map((c, i) => (
    <div key={i} style={RELATIVE_STYLE}>
      <ChunkView
        chunk={c}
        invert={false}
        shrink={mine && human}
        streaming={!!streaming && i === lastChunkIdx}
        previewLinks={!!previewLinks && !mine && i === lastChunkIdx}
        imagePreview={c.type === "image" ? imagePreviews?.[imageIndex++] : undefined}
      />
      {streaming && i === lastChunkIdx && c.type === "text" && (
        <StreamingCaret />
      )}
    </div>
  ));
  // Non-human user-role prompts (historical Matrix continuation/schedule, agent runtime)
  // stay on the timeline but never use the accent-tinted human bubble.
  if (mine && origin && !human) {
    return (
      <PromptOriginNote
        origin={origin}
        chunks={chunks}
        provider={provider}
        providerVersion={providerVersion}
        providerDigest={providerDigest}
      />
    );
  }
  // Send and receive share a chat-card: three large corners, a tight tail on
  // the speaker-side bottom (right for you, left for the agent). Assistant
  // keeps a quiet fill so long Markdown still reads as a message.
  if (!mine) {
    return (
      <Paper elevation={0} data-transcript-message-body="true" sx={ASSISTANT_BUBBLE_SX}>
        {body}
      </Paper>
    );
  }
  return (
    <Paper elevation={0} data-user-bubble="" data-transcript-message-body="true" sx={USER_BUBBLE_SX}>
      <CollapsibleUserBody
        containsImage={chunks.some((chunk) => chunk.type === "image")}
      >
        {body}
      </CollapsibleUserBody>
    </Paper>
  );
});

const ASSISTANT_BUBBLE_SX = (theme: Theme) => ({
  p: { xs: 1.15, sm: 1.4 }, ...messageBubbleLayoutSx("assistant"), ...messageBubbleSurfaceSx("assistant", theme),
});
// Desktop transcript blocks share one padding model with the tool rows and
// agent cards (7px block / 10px inline); mobile keeps its touch padding.
const USER_BUBBLE_SX = (theme: Theme) => ({
  py: { xs: 1, sm: 0.875 }, ...transcriptUserBubbleInlineSx(theme), ...messageBubbleLayoutSx("user"), ...messageBubbleSurfaceSx("user", theme),
});

/** Flat lifecycle records share the carded transcript glyph lane. */
export const LIFECYCLE_ROW_SX = {
  display: "flex",
  alignItems: "flex-start",
  gap: TRANSCRIPT_LEADING.gap,
  typography: "caption",
  lineHeight: 1.5,
  ...TRANSCRIPT_INLINE_FOCUS_SURFACE_SX,
} as const;

/**
 * A tool call row: icon, title or shell command, status and a detail toggle.
 * @ux-role view
 * @ux-usage Transcript tool calls; onOpen opens the tool details.
 */
export function ToolRunCard({ children }: { children: React.ReactNode }): React.JSX.Element {
  return <Paper elevation={0} data-transcript-tool-run sx={TOOL_RUN_SX}>{children}</Paper>;
}

const TOOL_RUN_SX = (theme: Theme) => ({
  ...toolCardStatusSx("completed", theme),
  // The perimeter belongs to the individual rows, not the run's wrapper.
  border: "none",
  // No outer margin: the history recycler sums each measured row.
  // Adjacent prose/notice wrappers already supply inter-item clearance.
  display: "flex", flexDirection: "column-reverse", overflow: "hidden",
  borderRadius: uiSize(UI_RADIUS.control),
  "& > * + *": { borderBottom: UI_BORDER.subtle },
  "& > :first-child > [data-tool-status]": {
    borderBottomLeftRadius: uiSize(UI_RADIUS.control),
    borderBottomRightRadius: uiSize(UI_RADIUS.control),
  },
  "& > :last-child > [data-tool-status]:first-child": {
    borderTopLeftRadius: uiSize(UI_RADIUS.control),
    borderTopRightRadius: uiSize(UI_RADIUS.control),
  },
});

export function ToolCard({
  item,
  desktop,
  selected,
  onOpen,
  grouped = false,
  sameToolGroup = false,
  groupCount,
  groupOutcome,
  groupTone,
  groupEnd = false,
}: {
  item: Extract<RenderItem, { kind: "tool" }>;
  desktop: boolean;
  selected: boolean;
  onOpen: (key: string) => void;
  grouped?: boolean;
} & Partial<Omit<ToolRunRow, "item">>): React.JSX.Element {
  const summary = useMemo(() => summarizeToolRow(item), [item]);
  const tokens = useUiTokens();
  const hasDetail = item.rawInput !== undefined || item.content !== undefined || summary.mcp !== null;
  const openDetail = useCallback((): void => {
    if (hasDetail) onOpen(item.key);
  }, [hasDetail, onOpen, item.key]);
  const dockActions = useMemo(() => [{ key: "o", label: "Open tool details", icon: <ExpandMore />, onInvoke: openDetail }], [openDetail]);
  const openTap = useReliableTouchTap<HTMLDivElement>(openDetail);
  const running = item.status === "in_progress" || item.status === "pending";
  const statusLabel = toolStatusLabel(item.status);
  const adverse = toolAdverseTone(item.status);
  const dockTooltip = useCallback(() => (
    <EntityTooltipWidget title={summary.title} rows={[
      { label: "Status", value: statusLabel },
      ...toolTooltipRows(item, summary),
    ]} />
  ), [item, summary, statusLabel]);
  const pathSplit = Math.max(summary.path.lastIndexOf("/"), summary.path.lastIndexOf("\\"));
  const inlineHeading = desktop && groupCount !== undefined;
  // Native action glyphs identify the common tools on touch. The generic
  // MCP/other glyph does not identify its server, so retain a short inline
  // label for an ungrouped call, never a separate title-only line.
  const showTitle = !sameToolGroup && (desktop || !["execute", "read", "edit", "search"].includes(summary.iconKind));
  const mobileTitle = summary.title.startsWith("Matrix ") ? "Matrix" : summary.title;
  const args = (desktop ? summary.args : summary.mobileArgs) || (summary.path || summary.shell ? "" : running ? "Waiting for arguments…" : "No arguments");
  const accessibleLabel = [summary.title, statusLabel, groupCount && `${groupCount} calls · ${groupOutcome}`,
    summary.shell ? boundedRowText(summary.shell) : [summary.path, summary.args || args].filter(Boolean).join(" · ")].filter(Boolean).join(" · ");
  return (
    <Paper
      elevation={0}
      data-tool-status={item.status}
      data-transcript-focus-surface="true"
      sx={toolCardPaperSx(item.status, running, desktop, grouped)}
    >
      <Box
        {...(hasDetail ? {
          ...openTap, role: "button", tabIndex: desktop ? -1 : 0,
          "data-haptic": "selection", "aria-expanded": selected,
          "aria-haspopup": "dialog" as const,
          "aria-label": accessibleLabel,
          "data-desktop-item-action": "default",
          ...(desktop && { "data-desktop-widget-toggle": "tool" }),
          onKeyDown: (event: React.KeyboardEvent<HTMLDivElement>): void => {
            const key = shortcutKey(event.nativeEvent);
            if (key === "Enter" || key === " ") {
              event.preventDefault();
              openDetail();
            }
          },
        } : { role: "group", "aria-label": accessibleLabel })}
        sx={{
          ...TOOL_ROW_GRID, ...(desktop ? TOOL_DESKTOP_GRID : TOOL_MOBILE_GRID),
          ...(hasDetail && { cursor: "pointer", ...uiHoverRow(tokens, selected), outline: "none", "&:focus-visible": { bgcolor: tokens.surface.hover } }),
        }}
      >
        <Box component="span" data-tool-icon data-transcript-leading-glyph sx={(theme) => ({
          ...TRANSCRIPT_FIRST_LINE_GLYPH_SX, gridArea: "icon", ...toolCardIconSx(item.status)(theme),
          // A title-less row centres on its argument line, including the
          // compact single-line shell preview on Mobile.
          ...(!showTitle && !inlineHeading && { fontSize: TOOL_ARGS_SX.fontSize, lineHeight: summary.shell ? 1.2 : TOOL_ARGS_SX.lineHeight }),
          // Mobile threads a same-tool group's status dots on one rail from
          // the group heading's glyph; the row Paper clips it to the row.
          ...(sameToolGroup && !desktop && { position: "relative", "&::before": {
            ...TOOL_GROUP_RAIL_SX, top: "-100vh", bottom: groupEnd ? "50%" : "-100vh",
          } }),
        })} aria-hidden>
          {sameToolGroup && !inlineHeading
            ? <Box component="span" sx={{ position: "relative", width: TRANSCRIPT_LEADING.dot, height: TRANSCRIPT_LEADING.dot, borderRadius: "50%", bgcolor: (theme: Theme) => toolStatusTone(item.status, theme) }} />
            : toolIcon(summary.iconKind, true)}
        </Box>
        <Box sx={TOOL_TEXT_LANE_SX}>
          {inlineHeading && <ToolGroupHeading item={item} groupCount={groupCount} groupOutcome={groupOutcome} groupTone={groupTone} />}
          {showTitle && <Box data-tool-title sx={{ ...TOOL_ELLIPSIS_SX, fontWeight: UI_WEIGHT.medium, color: "text.primary", flexShrink: 0, maxWidth: desktop ? "min(45%, 17em)" : "32%" }}>{desktop ? summary.title : mobileTitle}</Box>}
          <Box sx={{ ...TOOL_ARGS_SX, ...(adverse && { color: tokenVar(`status.${adverse}.fg`) }) }} data-tool-args>
            {summary.shell
              ? <ShellCommandPreview command={summary.shell} maxLines={desktop ? 2 : 1} lineHeight={1.2} />
              : <Box sx={{ display: "flex", alignItems: "baseline", minWidth: 0, whiteSpace: "nowrap", overflow: "hidden" }}>
                  {summary.path && <>
                    <Box component="span" sx={{ ...TOOL_ELLIPSIS_SX, direction: "rtl", textAlign: "left" }}>{summary.path.slice(0, pathSplit + 1)}</Box>
                    <Box component="span" sx={{ ...TOOL_ELLIPSIS_SX, flexShrink: 0, maxWidth: args ? "65%" : "100%", fontWeight: UI_WEIGHT.strong }}>{summary.path.slice(pathSplit + 1)}</Box>
                    {args && <Box component="span" sx={{ flexShrink: 0, px: 0.25 }} aria-hidden>·</Box>}
                  </>}
                  <Box component="span" sx={{ ...TOOL_ELLIPSIS_SX, ...(summary.path && { flexShrink: 0, maxWidth: "35%" }) }}>{args}</Box>
                </Box>}
          </Box>
        </Box>
        <Box data-tool-result sx={{ ...TOOL_ELLIPSIS_SX, gridArea: "result", fontSize: UI_TYPE.xs, color: adverse ? tokenVar(`status.${adverse}.fg`) : summary.result.startsWith("rejected") ? tokenVar("status.error.fg") : "text.secondary" }}>{summary.result}</Box>
        <Box sx={{ gridArea: "status", display: "inline-flex", alignSelf: "center", fontSize: UI_TYPE.base }}><ToolStatusSlot status={item.status} desktop={desktop} /></Box>
        {hasDetail && <Box sx={{ gridArea: "arrow", display: "inline-flex", alignSelf: "center", fontSize: UI_TYPE.base }}><ExpandMore sx={running ? TOOL_CHEVRON_ACTIVE_SX : TOOL_CHEVRON_SX} /></Box>}
        {summary.error && <Box data-tool-error sx={{ ...TOOL_ELLIPSIS_SX, gridArea: "error", fontSize: UI_TYPE.xs, lineHeight: 1.25, color: tokenVar("status.error.fg") }}>{summary.error}</Box>}
      </Box>
      {desktop && hasDetail && (
        <ContextDock
          label="Tool row actions"
          anchorSelector="[data-key][data-desktop-item]"
          boundarySelector="[data-ui-context-dock-boundary], [data-desktop-transcript-scroller]"
          bottomObstacleSelector="[data-ui-pane-control-dock-main]"
          placement="top-end"
          actions={dockActions}
          tooltipContent={dockTooltip}
        />
      )}
    </Paper>
  );
}

// NOTE: the agent's plan is no longer rendered inline here — it's surfaced by
// the pinned, collapsible PlanDock above the composer (src/PlanDock.tsx), so the
// task's progress stays in view without scrolling. See derive.ts `latestPlan`.

type ItemViewProps = {
  item: RenderItem;
  sessionId: string;
  imagePreviews?: SendImagePreviews | undefined;
  /** The session's live status — a failed turn is only continuable while its
   *  worker is still there (turnRecovery.ts). */
  status: Status;
  /** True when this item is the last assistant chunk-bearing item and the
   *  session is still busy. Adds a blinking caret / dots accordingly. */
  streaming?: boolean;
  previewLinks?: boolean | undefined;
  provider: string;
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
  desktop: boolean;
  selectedToolKey: string | null;
  groupedTool?: boolean;
  onOpenTool: (key: string) => void;
  /** Background-task summaries for subagent and Call anchor rows. */
  tasks?: Pick<BackgroundTasks, "byKey" | "callsObservedAt" | "unresolvedCalls"> | undefined;
  stops?: ReadonlyMap<string, import("./useBackgroundTasks").StopState> | undefined; readOnly?: boolean;
  forkPoint?: TurnForkPoint | undefined;
  forkEligible?: boolean | undefined;
};

// `memo`'d: with `derive` memoized upstream, each item keeps a stable identity
// across renders that don't change the timeline (e.g. scroll-threshold or
// permission-sheet state). Without this, any such re-render would re-run the
// markdown parser + syntax highlighter for every visible row — the source of
// the scroll jitter on mobile.
export const ItemView = memo(function ItemView({
  item,
  streaming,
  previewLinks,
  sessionId,
  imagePreviews,
  status,
  provider,
  providerVersion,
  providerDigest,
  desktop,
  selectedToolKey,
  groupedTool,
  onOpenTool,
  tasks,
  stops,
  readOnly,
  forkPoint,
  forkEligible,
}: ItemViewProps): React.JSX.Element | null {
  switch (item.kind) {
    case "message": {
      const isStreaming = !!streaming && item.role === "assistant";
      const bubble = <MessageBubble role={item.role} chunks={item.chunks} streaming={isStreaming} previewLinks={previewLinks ?? isStreaming} origin={item.origin} imagePreviews={imagePreviews} provider={provider} providerVersion={providerVersion} providerDigest={providerDigest} desktop={desktop} />;
      return <MessageWithActions item={item} sessionId={sessionId} streaming={isStreaming} desktop={desktop} readOnly={readOnly} forkEligible={forkEligible} forkPoint={readOnly ? undefined : forkPoint}>{bubble}</MessageWithActions>;
    }
    case "thought":
      return (
        <ThoughtCard
          sections={item.sections}
          streaming={!!streaming}
          provider={provider}
          providerVersion={providerVersion}
          providerDigest={providerDigest}
          desktop={desktop}
        />
      );
    case "tool":
      return (
        <ToolCard
          item={item}
          desktop={desktop}
          selected={selectedToolKey === item.key}
          onOpen={onOpenTool}
          grouped={groupedTool ?? false}
        />
      );
    case "permission":
      return <PermissionCard item={item} sessionId={sessionId} />;
    case "subagent": {
      const task = tasks?.byKey.get(subagentKey(item.subagent.id));
      return task
        ? <TaskRow task={task} sessionId={sessionId} desktop={desktop} stop={stops?.get(task.key)} />
        : null;
    }
    case "call": {
      const task = tasks?.byKey.get(callKey(item.callId));
      if (task) return <TaskRow task={task} sessionId={sessionId} desktop={desktop} stop={stops?.get(task.key)} />;
      // Until the ledger answers, keep the row's geometry; only a call it says
      // is gone (dismissed or cleared) leaves no row behind.
      return tasks?.callsObservedAt === null || tasks?.unresolvedCalls.has(item.callId)
        ? <PendingCallRow desktop={desktop} />
        : null;
    }
    case "lifecycle": {
      if (item.recovered) {
        return (
          <Box data-transcript-focus-surface="true" sx={{ ...LIFECYCLE_ROW_SX, color: "text.secondary" }}>
            <Box component="span" data-transcript-leading-glyph sx={TRANSCRIPT_FIRST_LINE_GLYPH_SX}><CheckCircleOutline /></Box>
            <Box
              component="details"
              data-runtime-recovered
              sx={{
                minWidth: 0,
                // The disclosure is ours, sized with the caption: the native
                // marker ignored the font scale and the theme font.
                "& > summary": {
                  cursor: "pointer",
                  listStyle: "none",
                  display: "inline-flex",
                  alignItems: "center",
                  gap: "0.25em",
                  "&::-webkit-details-marker": { display: "none" },
                },
                "& > summary > svg": { fontSize: "1.25em", transition: "transform 120ms ease" },
                "&[open] > summary > svg": { transform: "rotate(90deg)" },
              }}
            >
              <Box component="summary">
                Session recovered
                <ChevronRight />
              </Box>
              <Box sx={{ mt: 0.5, overflowWrap: "anywhere", whiteSpace: "pre-wrap", maxHeight: "30vh", overflow: "auto" }}>
                Earlier error: {item.detail ?? "The session stopped unexpectedly."}
              <ScrollEdges /></Box>
            </Box>
            {/* A proven refusal recorded only as a crash folds once the text
                answer revives the session; it keeps the refused message's action. */}
            {isRefusedInput(item.detail) && (
              <PutBackButton sessionId={sessionId} failureKey={item.key} primary />
            )}
          </Box>
        );
      }
      // The interrupted marker (a turn cut off by a daemon restart) is a durable,
      // amber record that stays in the log after the session resumes; crashes are
      // red. Clean exits are session chrome, not a transcript event.
      const label = item.turnFailure && item.detail
        ? prettifyCrashDetail(item.detail)
        : transcriptLifecycleLabel(item.status, item.detail, prettifyCrashDetail);
      if (!label) return null;
      const interrupted = item.status === "interrupted";
      const color = item.status === "crashed"
        ? "error.main"
        : interrupted
        ? "warning.main"
        : "text.secondary";
      return (
        <Box data-transcript-focus-surface="true" sx={{ ...LIFECYCLE_ROW_SX, color }}>
          <Box component="span" data-transcript-leading-glyph sx={TRANSCRIPT_FIRST_LINE_GLYPH_SX}>
            {interrupted ? <WarningAmberRounded /> : <ErrorOutline />}
          </Box>
          <Box sx={{ minWidth: 0 }}>
            <Box component="span" sx={{ fontWeight: interrupted ? 600 : 400 }}>
              {label}
            </Box>
            {item.turnFailure && (
              <TurnFailureRecovery
                itemKey={item.key}
                detail={item.detail}
                sessionId={sessionId}
                status={status}
                provider={provider}
              />
            )}
            {item.turnFailure && item.detail && (
              <ErrorDetails detail={item.detail} />
            )}
          </Box>
        </Box>
      );
    }
    case "forked":
      // Filtered out of the Transcript; provenance lives in Session Settings.
      return null;
    case "cleared":
      // A compact context boundary, not a full-width divider. The old pair of
      // rules visually split an otherwise empty transcript and competed with
      // the Composer. This quiet badge still records the durable reset while
      // reading naturally whether older history exists above it or not.
      return (
        <Box
          data-transcript-context-boundary
          data-transcript-focus-surface="true"
          role="status"
          aria-label="Conversation cleared. New context started."
          sx={(theme) => ({
            alignSelf: "center",
            display: "inline-flex",
            alignItems: "center",
            gap: 0.625,
            my: 0.75,
            px: 1,
            py: 0.5,
            borderRadius: 999,
            color: "text.secondary",
            bgcolor: theme.palette.background.paper,
            border: "none",
            boxShadow: theme.palette.mode === "dark" ? `0 2px 8px ${cssTint(shadeVar(theme.palette.mode), 0.28)}, inset 0 1px 0 var(--cb-border-specular)` : "0 2px 8px color-mix(in oklch, var(--cb-text-primary) 4.5%, transparent), 0 1px 2px color-mix(in oklch, var(--cb-text-primary) 4%, transparent)",
          })}
        >
          <Box
            sx={(_theme) => ({
              width: 22,
              height: 22,
              borderRadius: "50%",
              display: "inline-flex",
              alignItems: "center",
              justifyContent: "center",
              color: "primary.main",
              bgcolor: cssTint(tokenVar("accent.solid"), 0.09),
            })}
          >
            <CleaningServices sx={{ fontSize: glyphSize(13) }} />
          </Box>
          <Typography
            variant="caption"
            sx={{ fontWeight: 650, letterSpacing: 0.1 }}
          >
            New conversation
          </Typography>
        </Box>
      );
    case "compaction": {
      if (item.status === "failed" || item.status === "cancelled") {
        const failed = item.status === "failed";
        return (
          <Box data-transcript-focus-surface="true" sx={{ ...LIFECYCLE_ROW_SX, color: failed ? "error.main" : "warning.main" }}>
            <Box component="span" data-transcript-leading-glyph sx={TRANSCRIPT_FIRST_LINE_GLYPH_SX}>
              {failed ? <ErrorOutline /> : <WarningAmberRounded />}
            </Box>
            <Box sx={{ minWidth: 0 }}>
              <Box component="span">
                {failed ? "Context compaction failed" : "Context compaction cancelled"}
              </Box>
              {item.error && <ErrorDetails detail={item.error} />}
            </Box>
          </Box>
        );
      }
      return (
        <Box sx={{ display: "flex", flexDirection: "column", alignItems: "flex-start" }}>
          <CompactingWidget
            active={item.status === "in_progress" && status === "busy"}
            provider={provider}
            providerVersion={providerVersion}
            providerDigest={providerDigest}
            desktop={desktop}
          />
          {item.summary.trim() && (
            <Box
              component="details"
              sx={{ color: "text.secondary", fontSize: desktop ? UI_TYPE.sm : glyphSize(12), maxWidth: "100%" }}
            >
              <Box component="summary" sx={{ cursor: "pointer" }}>Retained summary</Box>
              <Box
                component="div"
                sx={{
                  whiteSpace: "pre-wrap",
                  overflowWrap: "anywhere",
                  mt: 0.5,
                  maxHeight: "40vh",
                  overflow: "auto",
                }}
              >
                {item.summary.trim()}
              <ScrollEdges /></Box>
            </Box>
          )}
        </Box>
      );
    }
    case "notice":
      return <NoticeRow item={item} sessionId={sessionId} />;
  }
});
