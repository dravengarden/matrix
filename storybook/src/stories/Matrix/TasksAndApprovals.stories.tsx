import React, { useState } from "react";
import { Box, Button, Paper, Stack, Typography } from "@mui/material";
import WarningAmberRounded from "@mui/icons-material/WarningAmberRounded";
import preview from "../../../.storybook/preview";
import {
  ApprovalChoiceButtons,
  BackgroundTasksBarView,
  DesktopApprovalDockView,
  DesktopPanel,
  PendingCallRow,
  ShortcutKeycap,
  TaskChip,
} from "@cowboy/web/components";
import { buildTaskSummaries, type TaskSummary } from "@cowboy/web/backgroundTasks";
import { TaskRoster } from "@cowboy/web/tasks/TaskRoster";

const DEMO_TASKS: readonly TaskSummary[] = [
  {
    key: "subagent:ui-audit",
    source: "subagent",
    title: "Audit Mobile 44px touch targets",
    subtitle: "claude-code · 32s",
    group: "active",
    chip: "Working",
    attention: "none",
    parentKey: null,
    childAttention: 0,
    childCount: 0,
    canStop: true,
    anchorSeq: 12,
    health: null,
    pendingRequests: 0,
    sortAt: 3,
    diag: { source: "subagent", entity: "ui-audit", execution: "exec-1", incarnation: "inc-1", sourceRevision: "1", observedSeq: 12, anchorSeq: 12, reconciledBy: "live", reconciledAt: 0 },
  },
  {
    key: "call:review-1",
    source: "call",
    title: "Security review on OIDC handoff",
    subtitle: "codex · waiting for approval",
    group: "needs_you",
    chip: "Needs you",
    attention: "needs_you",
    parentKey: null,
    childAttention: 0,
    childCount: 0,
    canStop: false,
    anchorSeq: 18,
    health: null,
    pendingRequests: 1,
    sortAt: 2,
    diag: { source: "call", entity: "review-1", execution: "exec-2", incarnation: "inc-1", sourceRevision: "1", observedSeq: 18, anchorSeq: 18, reconciledBy: "live", reconciledAt: 0 },
  },
  {
    key: "subagent:build-check",
    source: "subagent",
    title: "Verify nix flake check",
    subtitle: "antigravity · 1m 08s",
    group: "done",
    chip: "Done",
    attention: "none",
    parentKey: null,
    childAttention: 0,
    childCount: 0,
    canStop: false,
    anchorSeq: 22,
    health: null,
    pendingRequests: 0,
    sortAt: 1,
    diag: { source: "subagent", entity: "build-check", execution: "exec-3", incarnation: "inc-1", sourceRevision: "1", observedSeq: 22, anchorSeq: 22, reconciledBy: "live", reconciledAt: 0 },
  },
];

function TasksAndApprovalsDemo() {
  const [lastAction, setLastAction] = useState<string>("Waiting for operator decision...");
  const [busyId, setBusyId] = useState<string | null>(null);
  const [mobileBusy, setMobileBusy] = useState(false);

  const answerDesktop = (id: string, label: string) => {
    setBusyId(id);
    window.setTimeout(() => {
      setBusyId(null);
      setLastAction(`Desktop approval answered: ${label}`);
    }, 450);
  };

  return (
    <Stack spacing={2.5} sx={{ p: 3, maxWidth: 880, mx: "auto" }}>
      <Typography variant="caption" color="primary.main" fontWeight={600}>
        {lastAction}
      </Typography>

      <DesktopPanel
        label="BackgroundTasksBarView (Desktop & Mobile)"
        description="Compact bar summarizing needs-you, failed, and working background tasks without inflating layout"
      >
        <Stack spacing={1} sx={{ px: 1.5, pt: 1 }}>
          <Paper variant="outlined" sx={{ overflow: "hidden" }}>
            <BackgroundTasksBarView
              sessionId="story-s1"
              desktop
              tasks={DEMO_TASKS}
              shortcut={<ShortcutKeycap keyLabel="␣G" variant="context" />}
              onOpen={() => setLastAction("Opened Desktop Background Tasks Inspector")}
            />
          </Paper>
          <Stack direction="row" spacing={1} alignItems="center" flexWrap="wrap" useFlexGap>
            <TaskChip task={{ group: "active", chip: "Working", childAttention: 0 }} />
            <TaskChip task={{ group: "needs_you", chip: "Needs you", childAttention: 1 }} />
            <TaskChip task={{ group: "failed", chip: "Failed", childAttention: 0 }} />
            <TaskChip task={{ group: "done", chip: "Done", childAttention: 0 }} />
          </Stack>
          <PendingCallRow desktop />
        </Stack>
      </DesktopPanel>

      <DesktopPanel
        label="DesktopApprovalDockView"
        description="Real Conversation-pane approval dock: docked full-width under transcript with numbered Leader shortcuts"
      >
        <Box sx={{ mt: 1, borderRadius: 1.5, overflow: "hidden", border: 1, borderColor: "divider" }}>
          <DesktopApprovalDockView
            kind="permission"
            sessionId="story-s1"
            approvalTarget="permission:req-42"
            approvalRequest="req-42:1"
            promptKey="permission:req-42:1"
            tone="warning"
            icon={<WarningAmberRounded sx={{ fontSize: 16 }} />}
            title="Permission required"
            detail="Asked by subagent ui-audit · 1 of 2 waiting"
            busyId={busyId}
            notice={null}
            noticeTone="warning"
            choices={[
              {
                id: "allow-once",
                label: "Allow once",
                primary: true,
                reject: false,
                run: () => answerDesktop("allow-once", "Allow once"),
              },
              {
                id: "allow-session",
                label: "Allow for session",
                primary: false,
                reject: false,
                run: () => answerDesktop("allow-session", "Allow for session"),
              },
              {
                id: "reject",
                label: "Deny",
                primary: false,
                reject: true,
                run: () => answerDesktop("reject", "Deny"),
              },
            ]}
          >
            <Typography variant="body2" sx={{ fontFamily: "monospace" }}>
              git push origin HEAD:main
            </Typography>
          </DesktopApprovalDockView>
        </Box>
      </DesktopPanel>

      <DesktopPanel
        label="ApprovalChoiceButtons (Mobile / Touch Row)"
        description="Touch-safe approval buttons shared across mobile sheets and permission cards"
      >
        <Box sx={{ px: 1.5, pt: 1.25, pb: 0.5 }}>
          <ApprovalChoiceButtons
            busy={mobileBusy}
            busyChoice={mobileBusy ? "allow" : null}
            choices={[
              {
                id: "allow",
                label: "Approve push",
                reject: false,
                disabled: false,
                run: () => {
                  setMobileBusy(true);
                  window.setTimeout(() => {
                    setMobileBusy(false);
                    setLastAction("Mobile ApprovalChoiceButtons: Approved push");
                  }, 400);
                },
              },
              {
                id: "deny",
                label: "Reject",
                reject: true,
                disabled: false,
                run: () => setLastAction("Mobile ApprovalChoiceButtons: Rejected"),
              },
            ]}
          />
          <Button
            size="small"
            sx={{ mt: 1, textTransform: "none" }}
            onClick={() => setLastAction("Reset approval demo")}
          >
            Reset status
          </Button>
        </Box>
      </DesktopPanel>
    </Stack>
  );
}

const meta = preview.meta({
  title: "Matrix/Execution/Background Tasks & Approvals",
  parameters: { layout: "fullscreen" },
});

export const Default = meta.story({
  name: "Default",
  parameters: {
    appleDevice: { defaults: { device: "desktop", chrome: false, theme: "dark" } },
  },
  render: () => <TasksAndApprovalsDemo />,
});

function WatchedExecutorDemo({ desktop }: { desktop: boolean }) {
  const [opened, setOpened] = useState<string | null>(null);
  const [startedAt] = useState(() => Date.now() - 96_000);
  const session = { provider: "codex", cwd: "/tmp", status: "busy" } as const;
  const watch = { sender: "planner", started_at_ms: startedAt, last_reminder: null, preset: "Sol Max" } as const;
  const tasks = buildTaskSummaries({
    subagents: [], calls: [], approval: null, pending: [],
    watchTargets: [
      { ...session, id: "export", title: "Implement export" },
      { ...session, id: "restore", title: "Verify restore" },
      { ...session, id: "migration", title: "Review migration" },
    ],
    watches: [
      { ...watch, target: "export", prompt: "brief", kind: "create", state: "queued", attention: null },
      { ...watch, target: "restore", prompt: "brief", kind: "create", state: "running", attention: null },
      { ...watch, target: "migration", prompt: "message", kind: "submit", state: "running", attention: "approval" },
    ],
  });
  return (
    <Box sx={{ maxWidth: desktop ? 300 : 390, mx: "auto", p: 1 }}>
      <TaskRoster
        sessionId="planner"
        tasks={tasks}
        calls={[]}
        selectedKey={null}
        desktop={desktop}
        hideEnded={false}
        onToggleHideEnded={() => undefined}
        collapsedKeys={new Set()}
        onToggleFold={() => undefined}
        onSelect={(key) => setOpened(tasks.find((task) => task.key === key)?.title ?? null)}
        onRefreshCalls={() => undefined}
      />
      {opened && <Typography role="status" variant="caption">Opened {opened}</Typography>}
    </Box>
  );
}

export const WatchedExecutorsDesktop = meta.story({
  render: () => <WatchedExecutorDemo desktop />,
});

export const WatchedExecutorsMobile = meta.story({
  render: () => <WatchedExecutorDemo desktop={false} />,
});
