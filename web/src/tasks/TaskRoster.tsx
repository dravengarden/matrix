import { BackgroundWorkRow } from "../BackgroundWorkRow";
import { backgroundWorkItem } from "../backgroundWorkModel";
// Real parentKey tree roster shared by Desktop Work Pane Tasks and Mobile Triage Peek.

import { cssTint, tokenVar } from "../ui/themes/variables";
import { useMemo } from "react";
import {
  Box,
  Button,
  Chip,
  IconButton,
  Stack,
  Typography,
} from "@mui/material";
import {
  ChevronRight,
  ExpandMore,
} from "@mui/icons-material";
import {
  TASK_SECTION_LABEL,
  type TaskSection,
  type TaskSummary,
} from "../backgroundTasks";
import { CallCleanup } from "../CallCleanup";
import { ServiceGate } from "../service/ServiceGate";
import { desktopItemFocusBoxShadow } from "../desktop/desktopFocusPrimitives";
import type { ManagedCallSummary } from "../managedCalls";
import { usePresentationClock } from "./presentationClock";
import {
  buildTaskForest,
  flattenTaskSections,
  type FlatTaskRow,
  taskNeedsPresentationClock,
} from "./taskTree";

function RosterRowContent({ row, selected, desktop, now, onSelect }: {
  row: FlatTaskRow;
  selected: boolean;
  desktop: boolean;
  now: number;
  onSelect: (key: string) => void;
}): React.JSX.Element {
  const { task, collapsed, descendantCount, descendantAttention } = row;
  return <BackgroundWorkRow item={backgroundWorkItem(task)} desktop={desktop} now={now}
    roster selected={selected} onOpen={() => onSelect(task.key)}
    suffix={<>{collapsed && descendantCount > 0 && ` (+${descendantCount})`}{collapsed && descendantAttention > 0 && <Box component="span" data-task-folded-attention={descendantAttention} sx={{ color: "warning.main" }}> !</Box>}</>}
  />;
}

function RosterRow({
  row,
  selected,
  cursor,
  desktop,
  now,
  onSelect,
  onToggleFold,
  onReviewRequest,
}: {
  row: FlatTaskRow;
  selected: boolean;
  cursor: boolean;
  desktop: boolean;
  now: number;
  onSelect: (key: string) => void;
  onToggleFold: (key: string) => void;
  onReviewRequest?: ((task: TaskSummary) => void) | undefined;
}): React.JSX.Element {
  const { task, depth, hasChildren, collapsed } = row;
  const actionableRequest = !desktop && !task.watch && (task.source === "approval" || task.group === "needs_you");
  const chevronSlot = desktop ? 24 : 32;
  const step = desktop ? 18 : 16;
  const indent = depth === 0 ? 0 : (hasChildren ? depth * step : chevronSlot + depth * step);
  const guideLeft = Math.max(8, indent - 10);
  return (
    <Box
      data-task-tree-row={task.key}
      data-task-depth={depth}
      sx={{
        display: "flex",
        alignItems: "stretch",
        pl: indent > 0 ? `${String(indent)}px` : 0,
        position: "relative",
        ...(depth > 0 && {
          "&::before": { content: '""', position: "absolute", left: `${String(guideLeft)}px`, top: 4, bottom: 4, width: "1px", bgcolor: "divider" },
        }),
      }}
    >
      {hasChildren && (
        <IconButton
          size="small"
          aria-label={collapsed ? `Expand ${task.title}` : `Collapse ${task.title}`}
          data-task-fold={task.key}
          onClick={(event): void => {
            event.stopPropagation();
            onToggleFold(task.key);
          }}
          sx={{ alignSelf: "center", width: chevronSlot - 2, height: chevronSlot - 2, mr: 0.25, flexShrink: 0, color: "text.secondary" }}
        >
          {collapsed ? <ChevronRight fontSize="inherit" /> : <ExpandMore fontSize="inherit" />}
        </IconButton>
      )}
      <Box
        data-ui-row
        sx={(theme) => ({
          flex: 1,
          minWidth: 0,
          overflow: "hidden",
          display: "flex",
          flexDirection: "column",
          borderRadius: desktop ? 1 : 1.5,
          border: desktop ? 0 : 1,
          borderColor: selected ? "primary.main" : task.group === "needs_you" ? cssTint(tokenVar("status.warning.solid"), 0.45) : task.attention === "failed_unseen" ? cssTint(tokenVar("status.error.solid"), 0.4) : "divider",
          bgcolor: selected ? cssTint(tokenVar("accent.solid"), theme.palette.mode === "dark" ? 0.16 : 0.1) : cursor ? "action.hover" : desktop ? "transparent" : cssTint(tokenVar("surface.panel"), theme.palette.mode === "dark" ? 0.52 : 0.72),
          boxShadow: cursor && !selected ? desktopItemFocusBoxShadow(theme) : "none",
          outline: "none",
          transition: "background-color 100ms ease, box-shadow 100ms ease",
        })}
      >
        <RosterRowContent row={row} selected={selected} desktop={desktop} now={now} onSelect={onSelect} />
        {actionableRequest && onReviewRequest && (
          <Box sx={{ px: 1.25, pb: 0.85, pt: 0.1, display: "flex", justifyContent: "flex-end" }}>
            <Button size="small" variant="outlined" color="warning" data-task-review-request={task.key} onClick={(event): void => { event.stopPropagation(); onReviewRequest(task); }} sx={{ textTransform: "none", minHeight: 34, fontSize: "0.75rem", fontWeight: 650 }}>
              Review request
            </Button>
          </Box>
        )}
      </Box>
    </Box>
  );
}

export function TaskRoster({
  sessionId,
  tasks,
  calls,
  selectedKey,
  cursorKey,
  desktop,
  hideEnded,
  onToggleHideEnded,
  collapsedKeys,
  onToggleFold,
  onSelect,
  onRefreshCalls,
  onReviewRequest,
  now,
  live = true,
}: {
  sessionId: string;
  tasks: readonly TaskSummary[];
  calls: readonly ManagedCallSummary[];
  selectedKey: string | null;
  cursorKey?: string | null;
  desktop: boolean;
  hideEnded: boolean;
  onToggleHideEnded: () => void;
  collapsedKeys: ReadonlySet<string>;
  onToggleFold: (key: string) => void;
  onSelect: (key: string) => void;
  onRefreshCalls: () => void;
  onReviewRequest?: ((task: TaskSummary) => void) | undefined;
  now?: number;
  live?: boolean;
}): React.JSX.Element {
  const forest = useMemo(() => buildTaskForest(tasks), [tasks]);
  const flatRows = useMemo(() => flattenTaskSections(forest, { collapsedKeys, hideEnded }), [forest, collapsedKeys, hideEnded]);
  const needsClock = live && now === undefined && flatRows.some(({ task }) => taskNeedsPresentationClock(task));
  const clock = usePresentationClock(needsClock);
  const renderTime = now ?? (needsClock ? clock : Date.now());
  const groupedRows = useMemo(() => {
    const bySection = new Map<TaskSection, FlatTaskRow[]>();
    for (const row of flatRows) {
      const list = bySection.get(row.section) ?? [];
      list.push(row);
      bySection.set(row.section, list);
    }
    return (["needs_you", "active", "ended"] as const)
      .map((section) => ({ section, rows: bySection.get(section) ?? [] }))
      .filter((entry) => entry.rows.length > 0);
  }, [flatRows]);

  const hasEnded = useMemo(() => tasks.some((task) => task.group === "done" || task.group === "failed" || task.group === "stopped" || task.group === "ended" || task.group === "unavailable"), [tasks]);
  const hasEndedCalls = useMemo(() => calls.some((call) => call.state === "completed" || call.state === "failed" || call.state === "cancelled"), [calls]);

  return (
    <Stack spacing={1} sx={{ minWidth: 0, p: desktop ? 1 : 0 }}>
      {(hasEnded || hasEndedCalls) && (
        <Stack direction="row" spacing={0.75} alignItems="center" flexWrap="wrap" useFlexGap sx={{ px: desktop ? 0.5 : 0 }}>
          {hasEnded && (
            <Chip size="small" clickable data-task-hide-ended variant={hideEnded ? "filled" : "outlined"} color={hideEnded ? "primary" : "default"} label={hideEnded ? "Showing active" : "Hide ended"} onClick={onToggleHideEnded} sx={{ height: desktop ? 24 : 28, fontSize: "0.75rem" }} />
          )}
          {hasEndedCalls && <Box sx={{ ml: "auto" }}><ServiceGate fn="call.clear" session={sessionId}><CallCleanup parent={sessionId} calls={calls} onChange={onRefreshCalls} /></ServiceGate></Box>}
        </Stack>
      )}
      {groupedRows.length === 0
        ? (
          <Typography variant="body2" color="text.secondary" sx={{ p: 1.5 }}>
            {hideEnded && tasks.length > 0 ? "All tasks have ended. Clear the filter to view history." : "No background tasks in this session."}
          </Typography>
        )
        : (
          <Stack component="nav" aria-label="Background tasks" spacing={1.25}>
            {groupedRows.map(({ section, rows }) => (
              <Box key={section} data-task-section={section}>
                <Typography variant="caption" sx={{ display: "block", px: 0.75, pb: 0.4, color: section === "needs_you" ? "warning.main" : "text.secondary", fontWeight: 700, letterSpacing: "0.03em" }}>
                  {TASK_SECTION_LABEL[section]}
                </Typography>
                <Stack spacing={desktop ? 0.25 : 0.75} role="listbox" aria-label={TASK_SECTION_LABEL[section]}>
                  {rows.map((row) => (
                    <RosterRow key={row.task.key} row={row} selected={row.task.key === selectedKey} cursor={row.task.key === (cursorKey ?? null)} desktop={desktop} now={renderTime} onSelect={onSelect} onToggleFold={onToggleFold} onReviewRequest={onReviewRequest} />
                  ))}
                </Stack>
              </Box>
            ))}
          </Stack>
        )}
    </Stack>
  );
}
