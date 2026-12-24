import { useLayoutEffect, useMemo } from "react";
import { Box, Button, List, ListItemText, Typography } from "@mui/material";
import { DetentSheet } from "@cowboy/app-shell";
import preview from "../../../.storybook/preview";
import type { TaskSummary } from "@cowboy/web/backgroundTasks";
import { closeBackgroundTasks, openBackgroundTask } from "@cowboy/web/backgroundTaskInspectorState";
import { ConfirmSheet, Sheet } from "@cowboy/web/components";
import { ReviewComparePicker } from "@cowboy/web/mobile/review/ReviewComparePicker";
import { FolderNameShell, FolderPickerShell } from "@cowboy/web/SessionFolderUi";
import { SurfaceScope, type SurfaceProfile } from "@cowboy/web/surface/SurfaceProfile";
import { MobileTasksSheet } from "@cowboy/web/tasks/MobileTasksSheet";
import type { BackgroundTasks } from "@cowboy/web/useBackgroundTasks";

const ID = "phone-sheets-story";
const TOUCH: SurfaceProfile = {
  kind: "mobile",
  input: "touch",
  touchCapable: true,
  finePointer: false,
  hover: false,
};
const noop = () => {};

function task(index: number): TaskSummary {
  const key = `subagent:task-${String(index)}`;
  return {
    key,
    source: "subagent",
    title: `Check export format ${String(index)}`,
    subtitle: "codex · 32s",
    group: index < 2 ? "active" : "done",
    chip: index < 2 ? "Working" : "Done",
    attention: "none",
    parentKey: null,
    childAttention: 0,
    childCount: 0,
    canStop: index < 2,
    anchorSeq: index,
    health: null,
    pendingRequests: 0,
    sortAt: 100 - index,
    diag: {
      source: "subagent",
      entity: key,
      execution: key,
      incarnation: key,
      sourceRevision: "1",
      observedSeq: index,
      anchorSeq: index,
      reconciledBy: "live",
      reconciledAt: 0,
    },
  };
}

function Tasks({ count }: { count: number }) {
  const background = useMemo<BackgroundTasks>(() => {
    const tasks = Array.from({ length: count }, (_, index) => task(index));
    return {
      items: [],
      tasks,
      byKey: new Map(tasks.map((item) => [item.key, item])),
      calls: [],
      callsObservedAt: null,
      callsError: null,
      refreshCalls: noop,
      unresolvedCalls: new Set(),
      backgroundActivity: 0,
    };
  }, [count]);
  useLayoutEffect(() => {
    openBackgroundTask(ID, null, "bar");
    return () => void closeBackgroundTasks();
  }, []);
  return <MobileTasksSheet sessionId={ID} background={background} />;
}

const rows = (count: number) => (
  <List dense>
    {Array.from({ length: count }, (_, index) => (
      <ListItemText key={index} primary={`Row ${String(index + 1)}`} secondary="Export screen" />
    ))}
  </List>
);
const folders = {
  folders: ["Export", "Import", "Reports"].map((name, position) => ({
    id: name,
    name,
    parent: null,
    position,
    project: null,
  })),
  placements: {},
} as unknown as Parameters<typeof FolderPickerShell>[0]["value"];
const comparisons = Array.from({ length: 14 }, (_, index) => ({
  reference: `refs/heads/export-${String(index)}`,
  label: `export-${String(index)}`,
}));
const done = <Button onClick={noop}>Done</Button>;

const SHEETS = {
  tasks: () => <Tasks count={3} />,
  tasksLong: () => <Tasks count={14} />,
  sessionsFromTop: () => (
    <DetentSheet open onClose={noop} anchor="top" ariaLabel="Sessions" frosted>
      <Box sx={{ px: 2 }}>{rows(5)}</Box>
    </DetentSheet>
  ),
  footerClose: () => (
    <ReviewComparePicker
      open
      onClose={noop}
      comparison={null}
      scenarios={[]}
      comparisons={comparisons}
      onSelect={noop}
    />
  ),
  confirm: () => (
    <ConfirmSheet
      open
      onClose={noop}
      title="Discard this draft?"
      confirm={{ label: "Discard", color: "error", onConfirm: noop }}
    >
      The text is lost.
    </ConfirmSheet>
  ),
  nameField: () => (
    <FolderNameShell
      title="New folder"
      initial=""
      confirmLabel="Create"
      onClose={noop}
      onConfirm={noop}
    />
  ),
  folderPicker: () => (
    <FolderPickerShell
      title="Move to folder"
      value={folders}
      current={null}
      onPick={noop}
      onClose={noop}
    />
  ),
  noFooter: () => (
    <Sheet open onClose={noop} title="Time range" forceSheet portal mobileDismiss="none">
      {rows(6)}
    </Sheet>
  ),
  longWithAction: () => (
    <Sheet open onClose={noop} title="Review actions" forceSheet portal actions={done}>
      {rows(30)}
    </Sheet>
  ),
  fillWithAction: () => (
    <Sheet open onClose={noop} title="Select sessions" forceSheet portal fill actions={done}>
      {rows(6)}
    </Sheet>
  ),
} as const;

/** Every shape of phone sheet that is not a cover, over a page. */
function Stage({ sheet }: { sheet: keyof typeof SHEETS }) {
  return (
    <SurfaceScope profile={TOUCH}>
      <Box sx={{ height: "100dvh", overflow: "hidden", p: 2, pt: 10 }}>
        {Array.from({ length: 24 }, (_, index) => (
          <Typography key={index} sx={{ mb: 2 }}>
            The page behind stays visible.
          </Typography>
        ))}
      </Box>
      {SHEETS[sheet]()}
    </SurfaceScope>
  );
}

const meta = preview.meta({
  title: "Matrix/Phone sheets",
  component: Stage,
  parameters: { appleDevice: { defaults: { device: "iphone18Pro", chrome: true } } },
});
export default meta;

export const TaskList = meta.story({ args: { sheet: "tasks" } });
export const TasksLong = meta.story({ args: { sheet: "tasksLong" } });
export const SessionsFromTop = meta.story({ args: { sheet: "sessionsFromTop" } });
export const FooterClose = meta.story({ args: { sheet: "footerClose" } });
export const Confirm = meta.story({ args: { sheet: "confirm" } });
export const NameField = meta.story({ args: { sheet: "nameField" } });
export const FolderPicker = meta.story({ args: { sheet: "folderPicker" } });
export const NoFooter = meta.story({ args: { sheet: "noFooter" } });
export const LongWithAction = meta.story({ args: { sheet: "longWithAction" } });
export const FillWithAction = meta.story({ args: { sheet: "fillWithAction" } });
