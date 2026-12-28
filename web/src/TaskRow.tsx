import { UI_MOTION, UI_RADIUS } from "./ui/tokens/designTokens";
import { cssTint, tokenVar } from "./ui/themes/variables";
import { StatusChip } from "./StatusChip";
// One compact transcript row per background task anchor (a subagent child or
// an accepted Call): leading kind icon, title, subtitle, optional Stop action,
// and a unified trailing status icon slot + chevron matching ToolCard.
// Opening details never expands the transcript — they open in the
// background-tasks inspector (Desktop Dialog, Mobile Sheet). The row keeps a
// minimum height, not a fixed one, so text scaling may grow it.

import { memo, useState } from "react";
import { Box, ButtonBase, CircularProgress, IconButton, Paper, Typography } from "@mui/material";
import { type Theme } from "@mui/material/styles";
import {
  AccountTreeOutlined,
  Block,
  CallSplitOutlined,
  CheckCircleOutline,
  ChevronRight,
  ErrorOutline,
  StopCircleOutlined,
  WarningAmberRounded,
} from "@mui/icons-material";
import { ServiceGate } from "./service/ServiceGate";
import type { TaskSummary } from "./backgroundTasks";
import { openBackgroundTask } from "./backgroundTaskInspectorState";
import { desktopRowFocusSx } from "./desktop/DesktopEmbeddedControl";
import { Kbd } from "./Kbd";
import { SubagentStopConfirm, taskChipColor } from "./SubagentCard";
import { TRANSCRIPT_FIRST_LINE_GLYPH_SX, TRANSCRIPT_GLYPH_BOX_SX, TRANSCRIPT_LEADING } from "./transcript/transcriptRowChrome";
import { SUBAGENT_STOP_KEY, type DisplayGroup, type SubagentTone } from "./subagents";
import { compactTaskChipLabel, taskHeadline } from "./tasks/taskTree";
import { toolCardIconColor, toolCardStatusSx } from "./toolBreath";
import {
  TOOL_PENDING_DOT_SX,
  TOOL_SPINNER_MOBILE_SX,
  TOOL_STATUS_ICON_SX,
  TOOL_STATUS_SLOT_SX,
  TOOL_TRAILING_SX,
  ToolStatusSlot,
} from "./ToolStatusSlot";
import { STOP_MESSAGE, type StopState } from "./useBackgroundTasks";
import { useBoundStopConfirm } from "./tasks/useBoundStopConfirm";

export function taskTone(group: DisplayGroup): SubagentTone {
  switch (group) {
    case "active":
    case "stopping":
      return "working";
    case "waiting":
    case "needs_you":
      return "waiting";
    case "done":
      return "done";
    case "failed":
      return "failed";
    case "stopped":
      return "stopped";
    case "ended":
    case "not_reporting":
    case "unavailable":
      return "unknown";
  }
}

function taskSurfaceStatus(tone: SubagentTone): string {
  if (tone === "working") return "in_progress";
  if (tone === "failed") return "failed";
  if (tone === "waiting") return "interrupted";
  return "completed";
}

function taskLeadingIconColor(tone: SubagentTone, theme: Theme): string {
  if (tone === "stopped" || tone === "unknown") {
    return cssTint(tokenVar("accent.solid"), theme.palette.mode === "dark" ? 0.6 : 0.54);
  }
  return theme.palette.primary.main;
}

/** Pill status chip retained for inspector/roster views (`TaskRoster`,
 *  `TaskResultReader`), mirroring `ToolStatusChip` in tool detail views. */
export function TaskChip(
  {
    task,
    size = "small",
    compact = false,
  }: {
    task: Pick<TaskSummary, "chip" | "group" | "childAttention">;
    size?: "small" | "medium";
    compact?: boolean;
  },
): React.JSX.Element {
  const label = compact ? compactTaskChipLabel(task) : task.chip;
  return (
    <Box
      sx={{
        position: "relative",
        display: "inline-flex",
        flex: "0 1 auto",
        minWidth: 0,
        maxWidth: compact ? "52%" : "55%",
      }}
    >
      <StatusChip
        data-task-chip
        size={size}
        variant="outlined"
        color={taskChipColor(taskTone(task.group))}
        label={label}
        title={label !== task.chip ? task.chip : undefined}
      />
      {task.childAttention > 0 && (
        <Box
          data-task-child-attention={task.childAttention}
          aria-label={`${String(task.childAttention)} nested task${task.childAttention === 1 ? "" : "s"} need attention`}
          sx={{
            position: "absolute",
            top: -2,
            right: -2,
            width: 8,
            height: 8,
            borderRadius: "50%",
            bgcolor: "warning.main",
          }}
        />
      )}
    </Box>
  );
}

/** Unified trailing status icon slot for collapsed transcript task rows,
 *  matching `ToolStatusSlot` so loading / done / failed / warning states
 *  share identical visual weight without bulky outlined pills. */
export function TaskStatusSlot({
  task,
  desktop,
}: {
  task: Pick<TaskSummary, "chip" | "group" | "childAttention">;
  desktop: boolean;
}): React.JSX.Element {
  const tone = taskTone(task.group);
  const label = compactTaskChipLabel(task);
  return (
    <Box
      component="span"
      data-task-status-slot
      data-task-status-glyph={tone}
      data-task-status-label={label}
      title={task.chip}
      aria-label={label}
      sx={{ ...TOOL_STATUS_SLOT_SX, position: "relative" }}
    >
      {tone === "working" ? (
        <CircularProgress
          size="0.92em"
          color="primary"
          aria-hidden
          sx={desktop ? undefined : TOOL_SPINNER_MOBILE_SX}
        />
      ) : tone === "done" ? (
        <CheckCircleOutline color="success" aria-hidden sx={TOOL_STATUS_ICON_SX} />
      ) : tone === "failed" ? (
        <ErrorOutline color="error" aria-hidden sx={TOOL_STATUS_ICON_SX} />
      ) : tone === "waiting" ? (
        <WarningAmberRounded color="warning" aria-hidden sx={TOOL_STATUS_ICON_SX} />
      ) : tone === "stopped" ? (
        <Block aria-hidden sx={{ ...TOOL_STATUS_ICON_SX, color: "text.secondary" }} />
      ) : (
        <Box component="span" aria-hidden sx={TOOL_PENDING_DOT_SX} />
      )}
      {task.childAttention > 0 && (
        <Box
          data-task-child-attention={task.childAttention}
          aria-label={`${String(task.childAttention)} nested task${task.childAttention === 1 ? "" : "s"} need attention`}
          sx={{
            position: "absolute",
            top: -2,
            right: -2,
            width: 7,
            height: 7,
            borderRadius: "50%",
            bgcolor: "warning.main",
          }}
        />
      )}
    </Box>
  );
}

function stopLine(stop: StopState | undefined): string | null {
  if (!stop || stop.outcome === "stopping") return null;
  return stop.message ? `${STOP_MESSAGE[stop.outcome]}: ${stop.message}` : STOP_MESSAGE[stop.outcome];
}

const TASK_TRAILING_SX = {
  position: "relative",
  zIndex: 1,
  ...TOOL_TRAILING_SX,
  pointerEvents: "none",
} as const;

const TASK_ROW_OPEN_SX = {
  position: "relative",
  zIndex: 1,
  flex: 1,
  minWidth: 0,
  alignSelf: "stretch",
  display: "grid",
  gridTemplateColumns: `${TRANSCRIPT_LEADING.size} minmax(0, 1fr)`,
  alignItems: "start",
  alignContent: "center",
  textAlign: "left",
  gap: TRANSCRIPT_LEADING.gap,
  pl: TRANSCRIPT_LEADING.cardInset,
  py: 0.625,
  borderRadius: "inherit",
  "&:focus-visible": desktopRowFocusSx(),
} as const;

const TASK_ROW_STOP_SX = {
  position: "relative",
  zIndex: 1,
  flexShrink: 0,
  minWidth: { xs: 36, sm: 28 },
  minHeight: { xs: 36, sm: 28 },
} as const;

function taskRowSubtitle(task: TaskSummary, stop: StopState | undefined): string | null {
  const stopText = stopLine(stop);
  if (stopText) return stopText;
  if (task.source === "call") return taskHeadline(task);
  if (
    task.group === "stopped" || task.group === "ended" ||
    task.group === "not_reporting" || task.group === "unavailable"
  ) {
    return [task.chip, task.subtitle].filter(Boolean).join(" · ");
  }
  return task.subtitle;
}

export const TaskRow = memo(function TaskRow({
  task,
  sessionId,
  desktop,
  stop,
  stopSender,
}: {
  task: TaskSummary;
  sessionId: string;
  desktop: boolean;
  stop?: StopState | undefined;
  /** Fixtures capture a subagent Stop instead of sending it. */
  stopSender?: ((sessionId: string, child: string) => boolean) | undefined;
}): React.JSX.Element {
  const stopGuard = useBoundStopConfirm(sessionId, task, { stop, stopSender });
  const [focused, setFocused] = useState(false);
  const tone = taskTone(task.group);
  const surfaceStatus = taskSurfaceStatus(tone);
  const subtitle = taskRowSubtitle(task, stop);
  const nested = task.source === "subagent" && task.parentKey !== null;
  const Icon = task.source === "call" ? CallSplitOutlined : AccountTreeOutlined;
  return (
    <Paper
      elevation={0}
      data-task-row={task.key}
      data-transcript-focus-surface="true"
      data-task-group={task.group}
      {...(task.source === "subagent" && task.subagent
        ? {
          "data-subagent-row": task.subagent.id,
          "data-subagent-state": task.subagent.state,
          "data-subagent-reporting": task.subagent.reporting ? undefined : "false",
        }
        : {})}
      {...(task.call ? { "data-call-row": task.call.call_id } : {})}
      onFocus={(): void => setFocused(true)}
      onBlur={(event: React.FocusEvent<HTMLElement>): void => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setFocused(false);
      }}
      sx={(theme) => ({
        position: "relative",
        alignSelf: "stretch",
        display: "flex",
        alignItems: "center",
        gap: 0.625,
        pr: 1.25,
        minHeight: desktop ? 40 : 44,
        overflow: "hidden",
        ...toolCardStatusSx(surfaceStatus, theme),
        borderRadius: desktop ? `${UI_RADIUS.control}px` : 1,
      })}
    >
      <ButtonBase
        data-desktop-item-action="default"
        data-task-open
        {...(desktop ? { "data-desktop-widget-toggle": "task" } : {})}
        aria-haspopup="dialog"
        aria-expanded={false}
        aria-label={`${task.title}: ${task.chip}. Open details`}
        onClick={(event): void =>
          openBackgroundTask(sessionId, task.key, "row", event.currentTarget)}
        sx={TASK_ROW_OPEN_SX}
      >
        <Box component="span" data-transcript-leading-glyph sx={(theme) => ({
          ...TRANSCRIPT_FIRST_LINE_GLYPH_SX, typography: "body2", fontSize: "inherit",
          color: taskLeadingIconColor(tone, theme),
          transition: `color ${UI_MOTION.instant}`,
          "@media (prefers-reduced-motion: reduce)": { transition: "none" },
        })}>
          <Icon />
        </Box>
        <Box sx={{ flex: 1, minWidth: 0 }}>
          <Typography
            variant="body2"
            noWrap
            sx={{ fontSize: "inherit", fontWeight: 600, fontFamily: "var(--matrix-reading-font, var(--cowboy-reading-font, inherit))" }}
          >
            {nested ? "↳ " : ""}
            {task.title}
            {task.childCount > 0 && (
              <Box component="span" data-task-children sx={{ color: "text.secondary", fontWeight: 500 }}>
                {` (+${String(task.childCount)})`}
              </Box>
            )}
          </Typography>
          {subtitle && (
            <Typography
              variant="caption"
              noWrap
              data-task-subtitle
              sx={{ display: "block", color: stopLine(stop) ? "warning.main" : "text.secondary" }}
            >
              {subtitle}
            </Typography>
          )}
        </Box>
      </ButtonBase>
      {task.health && (
        <Typography variant="caption" data-task-health sx={{ position: "relative", zIndex: 1, color: "warning.main", flexShrink: 0 }}>
          {task.health}
        </Typography>
      )}
      {task.canStop && (
        <ServiceGate fn="call.stop" session={sessionId}>
        <IconButton
          size="small"
          color="error"
          data-subagent-stop
          data-task-stop
          disabled={stop?.outcome === "stopping"}
          aria-label={`Stop ${task.source === "call" ? "call" : "subagent"} ${task.title}`}
          onClick={stopGuard.trigger}
          sx={TASK_ROW_STOP_SX}
        >
          <StopCircleOutlined fontSize="small" />
          {desktop && focused && <Kbd keys={SUBAGENT_STOP_KEY} variant="context" />}
        </IconButton>
        </ServiceGate>
      )}
      <SubagentStopConfirm
        open={stopGuard.open}
        title={stopGuard.pending?.task.title ?? task.title}
        noun={(stopGuard.pending?.task.source ?? task.source) === "call" ? "call" : "subagent"}
        onClose={stopGuard.close}
        onConfirm={stopGuard.confirm}
      />
      <Box component="span" sx={TASK_TRAILING_SX}>
        <TaskStatusSlot task={task} desktop={desktop} />
        <ChevronRight
          aria-hidden
          sx={{ fontSize: "1.1em", color: tone === "working" ? "text.secondary" : "text.disabled", opacity: tone === "working" ? 0.85 : 0.65, flexShrink: 0 }}
        />
      </Box>
    </Paper>
  );
});

/** The anchor row of a Call the ledger has not answered for yet. It keeps the
 *  row's geometry so the first poll does not reflow the transcript. */
export function PendingCallRow({ desktop }: { desktop: boolean }): React.JSX.Element {
  return (
    <Paper
      elevation={0}
      data-call-row-pending
      data-transcript-focus-surface="true"
      sx={(theme) => ({
        position: "relative",
        alignSelf: "stretch",
        minHeight: desktop ? 40 : 44,
        display: "flex",
        alignItems: "center",
        gap: TRANSCRIPT_LEADING.gap,
        px: TRANSCRIPT_LEADING.cardInset,
        overflow: "hidden",
        color: "text.secondary",
        ...toolCardStatusSx("in_progress", theme),
        borderRadius: desktop ? `${UI_RADIUS.control}px` : 1,
      })}
    >
      <Box component="span" data-transcript-leading-glyph sx={(theme) => ({
        ...TRANSCRIPT_GLYPH_BOX_SX, position: "relative", zIndex: 1,
        color: toolCardIconColor("in_progress", theme),
      })}>
        <CallSplitOutlined />
      </Box>
      <Typography variant="body2" sx={{ position: "relative", zIndex: 1, flex: 1, fontWeight: 500 }}>
        Call
      </Typography>
      <Box component="span" sx={TASK_TRAILING_SX}>
        <ToolStatusSlot status="in_progress" desktop={desktop} />
      </Box>
    </Paper>
  );
}
