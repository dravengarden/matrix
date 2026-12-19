import React, { useState } from "react";
import { Box, Button, Paper, Stack, Switch, FormControlLabel, Typography } from "@mui/material";
import { KeyboardDoubleArrowRight } from "@mui/icons-material";
import preview from "../../../.storybook/preview";
import {
  DesktopPanel,
  DesktopSessionsRailView,
  DesktopStatusLineView,
  DesktopTabStripView,
  ProviderMark,
  StatusDot,
  type DesktopTabItemView,
  type StatusLineHint,
} from "@cowboy/web/components";
import type { SessionMeta } from "@cowboy/web/protocol";
import type { RailGroup } from "@cowboy/web/desktop/sessionsRailGroups";
import { PROVIDER_MANIFESTS } from "../../fixtures/providers";

const INITIAL_TABS: DesktopTabItemView[] = [
  {
    key: "s-codex",
    kind: "session",
    title: "Refactor Matrix UI primitives",
    leading: (
      <Stack direction="row" spacing={0.5} alignItems="center">
        <StatusDot status="busy" />
        <ProviderMark manifest={PROVIDER_MANIFESTS.codex} size={14} />
      </Stack>
    ),
    pinned: true,
    preview: false,
  },
  {
    key: "s-claude",
    kind: "session",
    title: "Audit Stormbird NAT routing",
    leading: (
      <Stack direction="row" spacing={0.5} alignItems="center">
        <StatusDot status="running" />
        <ProviderMark manifest={PROVIDER_MANIFESTS.claudeCode} size={14} />
      </Stack>
    ),
    pinned: false,
    preview: false,
  },
  {
    key: "s-agy",
    kind: "session",
    title: "Storybook 11 visual verification",
    leading: (
      <Stack direction="row" spacing={0.5} alignItems="center">
        <StatusDot status="interrupted" />
        <ProviderMark manifest={PROVIDER_MANIFESTS.antigravity} size={14} />
      </Stack>
    ),
    pinned: false,
    preview: true,
  },
  {
    key: "draft:d-1",
    kind: "draft",
    title: "Q4 Deployment Checklist",
    leading: <Typography component="span" sx={{ fontSize: "0.8rem" }}>▤</Typography>,
    pinned: false,
    preview: false,
  },
];

const SAMPLE_SESSIONS: SessionMeta[] = [
  {
    id: "s-codex",
    title: "Refactor Matrix UI primitives",
    provider: "codex",
    machine_id: "hawk",
    cwd: "/srv/storage/fast0/agent/worktrees/cowboy/storybook-11",
    status: "busy",
    created_at_ms: 1_764_630_000_000,
    updated_at_ms: 1_764_635_000_000,
  } as SessionMeta,
  {
    id: "s-claude",
    title: "Audit Stormbird NAT routing",
    provider: "claude-code",
    machine_id: "falcon",
    cwd: "/home/draven/columbus",
    status: "running",
    created_at_ms: 1_764_620_000_000,
    updated_at_ms: 1_764_634_000_000,
  } as SessionMeta,
];

const RAIL_GROUPS: RailGroup[] = [
  {
    id: "folder:cowboy",
    kind: "folder",
    name: "Matrix",
    current: true,
    sessionCount: 4,
    activity: { working: 2, attention: 1, live: 1 },
    sections: [
      {
        folder: "folder:cowboy",
        title: null,
        depth: 0,
        sessions: SAMPLE_SESSIONS,
      },
    ],
  },
  {
    id: "folder:columbus",
    kind: "folder",
    name: "Columbus",
    current: false,
    sessionCount: 2,
    activity: { working: 1, attention: 0, live: 1 },
    sections: [
      {
        folder: "folder:columbus",
        title: null,
        depth: 0,
        sessions: [SAMPLE_SESSIONS[1]!],
      },
    ],
  },
  {
    id: "unfiled",
    kind: "unfiled",
    name: "Unfiled",
    current: false,
    sessionCount: 1,
    activity: { working: 0, attention: 0, live: 1 },
    sections: [],
  },
];

const STATUS_HINTS: StatusLineHint[] = [
  { keys: "Ctrl+H/J/K/L", label: "Window" },
  { keys: "Space Space", label: "Switch" },
  { keys: "Space Y", label: "Answer", priority: "high" },
  { keys: "Ctrl+C", label: "Stop", priority: "high" },
];

function DesktopChromeDemo() {
  const [tabs, setTabs] = useState(INITIAL_TABS);
  const [currentTab, setCurrentTab] = useState("s-codex");
  const [showLeaderDigits, setShowLeaderDigits] = useState(false);
  const [mode, setMode] = useState<"NORMAL" | "INSERT" | "RESIZE" | "COMMAND">("NORMAL");
  const [recording, setRecording] = useState(false);
  const [syncLive, setSyncLive] = useState(true);
  const [lastAction, setLastAction] = useState("Click tabs, rail folders, or toggle status bar modes");

  return (
    <Stack spacing={2.5} sx={{ p: 3, maxWidth: 1080, mx: "auto" }}>
      <DesktopPanel
        label="Real DesktopTabStripView"
        description="Production tab pill geometry with pinned, kept, italic preview tabs, and Space-leader jump digits"
        actions={
          <Stack direction="row" spacing={1} alignItems="center">
            <FormControlLabel
              control={
                <Switch
                  size="small"
                  checked={showLeaderDigits}
                  onChange={(_, checked) => setShowLeaderDigits(checked)}
                />
              }
              label={<Typography variant="caption">Leader digits</Typography>}
            />
            {tabs.length < INITIAL_TABS.length && (
              <Button size="small" variant="outlined" onClick={() => setTabs(INITIAL_TABS)}>
                Reset tabs
              </Button>
            )}
          </Stack>
        }
      >
        <Paper variant="outlined" sx={{ overflow: "hidden", mx: 1.5, mt: 1 }}>
          <DesktopTabStripView
            items={tabs}
            currentKey={currentTab}
            leaderDigitsVisible={showLeaderDigits}
            onOpen={(key) => {
              setCurrentTab(key);
              setLastAction(`Opened tab ${key}`);
            }}
            onKeep={(key) => {
              setTabs((prev) => prev.map((t) => (t.key === key ? { ...t, preview: false } : t)));
              setLastAction(`Kept preview tab ${key}`);
            }}
            onTogglePin={(key) => {
              setTabs((prev) => prev.map((t) => (t.key === key ? { ...t, pinned: !t.pinned } : t)));
              setLastAction(`Toggled pin on ${key}`);
            }}
            onClose={(key) => {
              if (tabs.length <= 1) return;
              setTabs((prev) => prev.filter((t) => t.key !== key));
              setLastAction(`Closed tab ${key}`);
            }}
          />
        </Paper>
      </DesktopPanel>

      <DesktopPanel
        label="Real DesktopStatusLineView"
        description="Production Vim mode, active pane/region, buffer badge, macro REC indicator, priority hints, and live/offline sync segment"
        actions={
          <Stack direction="row" spacing={0.75} flexWrap="wrap" useFlexGap>
            {(["NORMAL", "INSERT", "RESIZE", "COMMAND"] as const).map((m) => (
              <Button
                key={m}
                size="small"
                variant={mode === m ? "contained" : "outlined"}
                onClick={() => setMode(m)}
              >
                {m}
              </Button>
            ))}
            <Button
              size="small"
              variant={recording ? "contained" : "outlined"}
              color="error"
              onClick={() => setRecording((r) => !r)}
            >
              {recording ? "Stop Macro" : "Macro REC"}
            </Button>
            <Button
              size="small"
              variant="outlined"
              onClick={() => setSyncLive((s) => !s)}
            >
              Sync: {syncLive ? "Live" : "Reconnecting"}
            </Button>
          </Stack>
        }
      >
        <Paper variant="outlined" sx={{ overflow: "hidden", mx: 1.5, mt: 1 }}>
          <DesktopStatusLineView
            modeLabel={mode}
            modeColor={
              mode === "INSERT"
                ? "success.main"
                : mode === "COMMAND"
                  ? "secondary.main"
                  : "primary.main"
            }
            modeTooltip={`Workspace mode: ${mode}`}
            paneLabel="PROMPT"
            regionSegment="COMPOSER"
            regionTooltip="Focused region"
            bufferBadge={{
              label: "DRAFT 1/3",
              color: "primary.main",
              tooltip: "Editing session draft in Prompt canvas",
            }}
            macro={recording ? { register: "q", stop: () => setRecording(false) } : null}
            hints={STATUS_HINTS}
            allHighPriority={mode === "RESIZE" || mode === "COMMAND"}
            status="busy"
            syncLabel={syncLive ? "LIVE" : "RETRY 4S"}
            syncColor={syncLive ? "success.main" : "warning.main"}
            syncTooltip={syncLive ? "Connected to Matrix controller" : "Reconnecting WebSocket"}
            syncLive={syncLive}
            onRetrySync={() => setSyncLive(true)}
            onOpenCommands={() => setLastAction("Opened Command Palette")}
            onOpenShortcuts={() => setLastAction("Opened Shortcuts Guide")}
          />
        </Paper>
      </DesktopPanel>

      <DesktopPanel
        label="Real DesktopSessionsRailView"
        description="56px collapsed Sessions activity rail with actionable folder count badges and Vim-navigable folder flyout menus"
      >
        <Stack direction="row" spacing={2} sx={{ px: 1.5, pt: 1, height: 320 }}>
          <Paper variant="outlined" sx={{ overflow: "hidden", display: "flex" }}>
            <DesktopSessionsRailView
              groups={RAIL_GROUPS}
              activeId={currentTab}
              allowNewSession
              onPick={(id) => {
                setCurrentTab(id);
                setLastAction(`Picked session ${id} from collapsed rail`);
              }}
              onNew={() => setLastAction("Triggered New Session from collapsed rail")}
              onExpand={() => setLastAction("Expanded Sessions sidebar")}
              expandButton={
                <Button
                  size="small"
                  sx={{ minWidth: 32, px: 0.5 }}
                  onClick={() => setLastAction("Expanded Sessions sidebar")}
                  aria-label="Expand Sessions"
                >
                  <KeyboardDoubleArrowRight fontSize="small" />
                </Button>
              }
              renderStatus={(session) => <StatusDot status={session.status} />}
            />
          </Paper>
          <Box sx={{ flex: 1, display: "flex", alignItems: "center", justifyContent: "center" }}>
            <Typography variant="caption" color="text.secondary">
              Last interaction: {lastAction}
            </Typography>
          </Box>
        </Stack>
      </DesktopPanel>
    </Stack>
  );
}

const meta = preview.meta({
  title: "Matrix/Desktop/Tab Strip, Status Line & Sessions Rail",
  component: DesktopChromeDemo,
  parameters: {
    layout: "fullscreen",
    appleDevice: {
      defaults: {
        device: "desktop",
      },
    },
  },
});

export const DesktopChrome = meta.story({});
