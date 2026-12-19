import type { DesktopReviewChanges } from "@cowboy/web/desktop/review/useDesktopReviewChanges";
import type { CodeChange } from "@cowboy/web/review/codeApi";
import { type GitReviewEntry, groupGitChanges, reviewQueue } from "@cowboy/web/review/gitReviewModel";
import React, { useMemo, useState } from "react";
import {
  Add,
  FolderOpen,
  KeyboardDoubleArrowLeft,
  KeyboardDoubleArrowRight,
  Send,
  Settings,
  Tune,
  WarningAmberRounded,
} from "@mui/icons-material";
import {
  alpha,
  Box,
  Button,
  ButtonBase,
  Chip,
  Divider,
  IconButton,
  InputBase,
  Paper,
  Stack,
  Tooltip,
  Typography,
} from "@mui/material";
import {
  BackgroundTasksBarView,
  ConfirmSheet,
  ConversationEmptyState,
  DesktopApprovalDockView,
  DesktopLeaderMenuView,
  DesktopPanel,
  DesktopSessionsRailView,
  DesktopStatusLineView,
  DesktopTabStripView,
  DesktopWorkViewTabs,
  MessageBubble,
  PlanDock,
  ProviderManagementCard,
  ProviderManagementIdentity,
  ProviderMark,
  ProviderQuotaStatusRow,
  ReviewChangesList,
  ReviewInlineCommentBar,
  RunConfigurationDialogView,
  SessionCacheSparkline,
  SessionPolicySummary,
  ShortcutKeycap,
  StatusChip,
  StatusDot,
  ThoughtCard,
  ToolCard,
  UsageLogsView,
  entryKey,
  type DesktopTabItemView,
  type DiagnosticLogDetailState,
  type ReviewCommentTarget,
} from "@cowboy/web/components";
import type { TaskSummary } from "@cowboy/web/backgroundTasks";
import type { TurnCacheFact } from "@cowboy/web/cacheMetricsApi";
import {
  cloneDiagnosticLogFilters,
  DEFAULT_DIAGNOSTIC_LOG_FILTERS,
  type DiagnosticLogFilters,
  type DiagnosticLogSummary,
} from "@cowboy/web/diagnosticLogs";
import type { ContentChunk } from "@cowboy/web/derive";
import type { DesktopWorkView } from "@cowboy/web/desktop/review/desktopWorkView";
import type { RailGroup } from "@cowboy/web/desktop/sessionsRailGroups";
import type { ConfigOption, SessionMeta, Status } from "@cowboy/web/protocol";
import type { ToolItem } from "@cowboy/web/tools/runs";
import { PROVIDER_MANIFESTS } from "../../fixtures/providers";
import preview from "../../../.storybook/preview";

const NOW = Date.UTC(2026, 11, 1, 13, 30, 0);

type DemoProvider = "claude-code" | "codex" | "antigravity";

function manifestFor(provider: DemoProvider) {
  if (provider === "codex") return PROVIDER_MANIFESTS.codex;
  if (provider === "antigravity") return PROVIDER_MANIFESTS.antigravity;
  return PROVIDER_MANIFESTS.claudeCode;
}

function makeCacheFacts(ratios: number[]): TurnCacheFact[] {
  return ratios.map((r, i) => ({
    turn_seq: i + 1,
    completed_at_ms: NOW - (ratios.length - i) * 60_000,
    input_tokens: 40_000,
    cached_input_tokens: Math.round(40_000 * r),
    cache_write_tokens: i === 0 ? 12_000 : 800,
    cache_hit_ratio: r,
    hit_ratio: r,
  } as unknown as TurnCacheFact));
}

interface ProductMessage {
  id: string;
  role: "user" | "assistant";
  chunks: ContentChunk[];
  thought?: string;
  tool?: ToolItem;
}

interface ProductSession {
  id: string;
  title: string;
  folder: string;
  provider: DemoProvider;
  model: string;
  machine: string;
  branch: string;
  status: Status;
  cacheTurns: TurnCacheFact[];
  messages: ProductMessage[];
  drafts: Array<{ id: string; text: string; scheduled?: boolean }>;
}

const INITIAL_SESSIONS: ProductSession[] = [
  {
    id: "desk-s1",
    title: "Matrix UI Refactor & Storybook 11",
    folder: "columbus / cowboy",
    provider: "claude-code",
    model: "Opus 4.6 · High",
    machine: "hawk",
    branch: "feat/cowboy-ui-refactor-deep",
    status: "busy",
    cacheTurns: makeCacheFacts([0.42, 0.78, 0.91, 0.94, 0.96, 0.95]),
    messages: [
      {
        id: "m1",
        role: "user",
        chunks: [{ type: "text", text: "Decompose store.ts into strictly acyclic domain modules and build a redesign-ready Storybook 11 workbench for Desktop and Mobile." }],
      },
      {
        id: "m2",
        role: "assistant",
        thought: "Split store.ts into 11 topologically ordered modules under web/src/store/* with rt.ops bridge so check-module-layers reports zero new cycles.",
        tool: {
          kind: "tool",
          key: "desk-tool-1",
          id: "desk-tc-1",
          toolName: "Bash",
          toolKind: "execute",
          title: "nix develop -c just check-compact",
          status: "completed",
          rawInput: { command: "nix develop -c just check-compact" },
          content: [{ type: "content", content: { type: "text", text: "3238 pass, 0 fail\nmodule layers ok; largest cycle 8 modules\nstructure ok (web file: 0, web hooks: 0)" } }],
        },
        chunks: [
          {
            type: "text",
            text: "Completed the full frontend cleanup:\n\n- **Zero** `web/` files over 800 lines (`store.ts` 5,737L → 195L across 11 acyclic modules)\n- **Zero** `web/` components over 40 hooks\n- **Zero** direct `fetch()` calls in production UI `.tsx` files\n- Full **Desktop** and **Mobile** Storybook 11 workbenches are ready for component and product redesign.",
          },
        ],
      },
    ],
    drafts: [
      { id: "d1", text: "Run final dark+light Chrome 151 CDP visual audit across all Storybook stories." },
      { id: "d2", text: "Sync origin/main and push verified commits once all gates are green.", scheduled: true },
    ],
  },
  {
    id: "desk-s2",
    title: "Cardea WebAuthn Passkey Prewarm",
    folder: "columbus / cardea",
    provider: "codex",
    model: "GPT-5.3 Codex · Medium",
    machine: "falcon",
    branch: "feat/passkey-prewarm",
    status: "interrupted",
    cacheTurns: makeCacheFacts([0.55, 0.84, 0.89, 0.92]),
    messages: [
      {
        id: "c1",
        role: "user",
        chunks: [{ type: "text", text: "Verify Touch ID step-up latency stays below 120ms on macOS Safari and WKWebView." }],
      },
      {
        id: "c2",
        role: "assistant",
        chunks: [{ type: "text", text: "Benchmarked median assertion round-trip at **84ms** (P95 112ms). Ready to push the handoff guard once you approve the git command below." }],
      },
    ],
    drafts: [],
  },
  {
    id: "desk-s3",
    title: "Stormbird Overlay Telemetry Rotation",
    folder: "columbus / stormbird",
    provider: "antigravity",
    model: "Gemini 3 Pro · High",
    machine: "hawk",
    branch: "chore/telemetry-rotation",
    status: "running",
    cacheTurns: makeCacheFacts([0.64, 0.79, 0.88, 0.93]),
    messages: [
      {
        id: "st1",
        role: "user",
        chunks: [{ type: "text", text: "Confirm VictoriaLogs retention window and Clio fallback when Hawk restarts." }],
      },
      {
        id: "st2",
        role: "assistant",
        chunks: [{ type: "text", text: "Verified `/etc/clio/sources.json` falls back cleanly to journald within 250ms with zero dropped events." }],
      },
    ],
    drafts: [],
  },
];

const DEMO_CHANGES: CodeChange[] = [
  {
    path: "web/src/store.ts",
    status: "modified",
    staged: true,
    unstaged: false,
    fingerprint: "fp-store-1",
    additions: 142,
    deletions: 5684,
  },
  {
    path: "web/src/usage/UsageLogsView.tsx",
    status: "added",
    staged: true,
    unstaged: false,
    fingerprint: "fp-logs-1",
    additions: 368,
    deletions: 0,
  },
  {
    path: "web/src/tools/ToolDetailsPanels.tsx",
    status: "added",
    staged: false,
    unstaged: true,
    fingerprint: "fp-tools-1",
    additions: 241,
    deletions: 0,
  },
];

const DEMO_TASKS: TaskSummary[] = [
  {
    key: "subagent:ui-audit",
    source: "subagent",
    title: "Audit dark+light contrast tokens",
    subtitle: "claude-code · 24s",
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
    sortAt: 2,
    diag: { source: "subagent", entity: "ui-audit", execution: "exec-1", incarnation: "inc-1", sourceRevision: "1", observedSeq: 12, anchorSeq: 12, reconciledBy: "live", reconciledAt: 0 },
  },
  {
    key: "call:store-dag",
    source: "call",
    title: "Architecture review: store/* DAG",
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
    sortAt: 1,
    diag: { source: "call", entity: "store-dag", execution: "exec-2", incarnation: "inc-1", sourceRevision: "1", observedSeq: 18, anchorSeq: 18, reconciledBy: "live", reconciledAt: 0 },
  },
];

const DEMO_DIAGNOSTIC_LOGS: DiagnosticLogSummary[] = [
  {
    id: "dlog-1",
    occurred_at_ms: NOW - 90_000,
    kind: "cache_anomaly",
    severity: "warning",
    state: "recovered",
    agent: "codex",
    model: "gpt-5.3-codex",
    session_ref: "desk-s2",
    title: "Prefix cache rebuilt after MCP schema update",
    summary: "Re-warmed 38.4k tokens in 1.1s; steady-state hit rate restored to 92%.",
  },
  {
    id: "dlog-2",
    occurred_at_ms: NOW - 15 * 60_000,
    kind: "automation",
    severity: "info",
    state: "succeeded",
    agent: "claude-code",
    model: "claude-opus-4-6",
    session_ref: "desk-s1",
    title: "Scheduled follow-up delivered cleanly on hawk",
    summary: "Fired queued verification prompt at target window with zero drift.",
  },
];

const DEMO_RUN_OPTIONS: ConfigOption[] = [
  {
    id: "model",
    name: "Model",
    category: "model",
    type: "select",
    currentValue: "claude-opus-4-6",
    options: [
      { value: "claude-opus-4-6", name: "Claude Opus 4.6" },
      { value: "claude-sonnet-4-6", name: "Claude Sonnet 4.6" },
    ],
  },
  {
    id: "reasoning",
    name: "Reasoning Effort",
    category: "thought_level",
    type: "select",
    currentValue: "high",
    options: [
      { value: "medium", name: "Medium" },
      { value: "high", name: "High" },
    ],
  },
];

interface DesktopProductProps {
  initialWorkView?: DesktopWorkView;
  initialSection?: "workspace" | "control-center";
  initialApprovalsOpen?: boolean;
  initialEmpty?: boolean;
}

function MatrixDesktopProduct({
  initialWorkView = "conversation",
  initialSection = "workspace",
  initialApprovalsOpen = false,
  initialEmpty = false,
}: DesktopProductProps): React.JSX.Element {
  const [sessions, setSessions] = useState<ProductSession[]>(INITIAL_SESSIONS);
  const [activeId, setActiveId] = useState(INITIAL_SESSIONS[0]!.id);
  const [railCollapsed, setRailCollapsed] = useState(false);
  const [section, setSection] = useState<"workspace" | "control-center">(initialSection);
  const [workView, setWorkView] = useState<DesktopWorkView>(initialWorkView);
  const [composerText, setComposerText] = useState("");
  const [showApproval, setShowApproval] = useState(initialApprovalsOpen);
  const [showLeader, setShowLeader] = useState(false);
  const [showRunConfig, setShowRunConfig] = useState(false);
  const [confirmClear, setConfirmClear] = useState(false);
  const [reviewed, setReviewed] = useState<Set<string>>(() => new Set());
  const [unreadOnly, setUnreadOnly] = useState(false);
  const [streamMode, setStreamMode] = useState(false);
  const desktopReviewChanges = useMemo<DesktopReviewChanges>(() => {
    const sections = groupGitChanges(DEMO_CHANGES);
    const queue = reviewQueue(sections);
    return {
      sections,
      queue,
      comparison: null,
      ownerKey: "desk-s1:local",
      result: {
        apiVersion: 1,
        head: "feat/cowboy-ui-refactor-deep",
        revision: "rev-88",
        changes: DEMO_CHANGES,
        truncated: false,
        comparisons: [],
      },
      comparisonMatched: true,
      dataRevision: 1,
      loading: false,
      error: false,
      bufferMode: "owned",
      setComparison: () => {},
      refresh: () => {},
    };
  }, []);
  const [selectedEntry, setSelectedEntry] = useState<GitReviewEntry>(() => desktopReviewChanges.queue[0]!);
  const [commentTarget, setCommentTarget] = useState<ReviewCommentTarget | null>(
    initialWorkView === "review"
      ? {
          ownerSessionId: "desk-s1",
          reviewSessionId: "desk-s1",
          path: "web/src/store.ts",
          startLine: 1,
          endLine: 3,
          side: "new",
          kind: "diff",
          codeSnippet: 'export { subscribe, useStore, useStoreSelector } from "./store/state";',
        }
      : null,
  );
  const [toast, setToast] = useState<string | null>(null);
  const [logFilters, setLogFilters] = useState<DiagnosticLogFilters>(() => ({
    ...cloneDiagnosticLogFilters(DEFAULT_DIAGNOSTIC_LOG_FILTERS),
    severities: [],
  }));
  const [draftFilters, setDraftFilters] = useState<DiagnosticLogFilters>(() => ({
    ...cloneDiagnosticLogFilters(DEFAULT_DIAGNOSTIC_LOG_FILTERS),
    severities: [],
  }));
  const [logFilterOpen, setLogFilterOpen] = useState(false);
  const [expandedLogId, setExpandedLogId] = useState<string | null>("dlog-1");
  const [draftOptions, setDraftOptions] = useState<ConfigOption[]>(DEMO_RUN_OPTIONS);

  const activeSession = sessions.find((s) => s.id === activeId) ?? sessions[0]!;

  const flash = (msg: string): void => {
    setToast(msg);
    window.setTimeout(() => setToast((curr) => (curr === msg ? null : curr)), 2600);
  };

  const tabs: DesktopTabItemView[] = useMemo(
    () =>
      sessions.map((s, idx) => ({
        key: s.id,
        kind: "session",
        title: s.title,
        leading: (
          <Stack direction="row" spacing={0.5} alignItems="center">
            <StatusDot status={s.status} />
            <ProviderMark manifest={manifestFor(s.provider)} size={14} />
          </Stack>
        ),
        pinned: idx === 0,
        preview: false,
      })),
    [sessions],
  );

  const railGroups: RailGroup[] = useMemo(
    () => [
      {
        id: "folder:columbus",
        kind: "folder",
        name: "Columbus",
        current: true,
        sessionCount: sessions.length,
        activity: { working: 2, attention: 1, live: 1 },
        sections: [
          {
            folder: "folder:columbus",
            title: null,
            depth: 0,
            sessions: sessions.map(
              (s) =>
                ({
                  id: s.id,
                  title: s.title,
                  provider: s.provider,
                  machine_id: s.machine,
                  cwd: `/srv/storage/fast0/agent/worktrees/${s.folder}`,
                  status: s.status,
                  updated_at_ms: NOW,
                }) as SessionMeta,
            ),
          },
        ],
      },
    ],
    [sessions],
  );

  const handleSend = (): void => {
    const trimmed = composerText.trim();
    if (!trimmed) return;
    setSessions((prev) =>
      prev.map((s) =>
        s.id !== activeSession.id
          ? s
          : {
              ...s,
              messages: [
                ...s.messages,
                { id: `u-${Date.now()}`, role: "user", chunks: [{ type: "text", text: trimmed }] },
                {
                  id: `a-${Date.now() + 1}`,
                  role: "assistant",
                  chunks: [
                    {
                      type: "text",
                      text: `Acknowledged in **${s.title}** (${s.model} on \`${s.machine}\`). Interactive Storybook workbench updated live.`,
                    },
                  ],
                },
              ],
            },
      ),
    );
    setComposerText("");
    flash("Prompt sent to active session");
  };

  const logDetails = useMemo<Record<string, DiagnosticLogDetailState>>(
    () => ({
      "dlog-1": {
        loading: false,
        value: {
          id: "dlog-1",
          kind: "cache_anomaly",
          occurred_at_ms: NOW - 90_000,
          title: DEMO_DIAGNOSTIC_LOGS[0]!.title,
          summary: DEMO_DIAGNOSTIC_LOGS[0]!.summary,
          sections: [
            {
              title: "Cache Window",
              fields: [
                { label: "Rebuilt Prefix", value: "38,400 tokens", copyable: false },
                { label: "Hit Rate", value: "92%", copyable: false },
              ],
            },
          ],
        },
      },
      "dlog-2": {
        loading: false,
        value: {
          id: "dlog-2",
          kind: "automation",
          occurred_at_ms: NOW - 15 * 60_000,
          title: DEMO_DIAGNOSTIC_LOGS[1]!.title,
          summary: DEMO_DIAGNOSTIC_LOGS[1]!.summary,
          sections: [
            {
              title: "Execution",
              fields: [{ label: "Host", value: "hawk", copyable: false }],
            },
          ],
        },
      },
    }),
    [],
  );

  return (
    <Box
      sx={{
        height: "100vh",
        minHeight: 740,
        display: "grid",
        gridTemplateRows: "auto minmax(0, 1fr) auto",
        bgcolor: "background.default",
        color: "text.primary",
        overflow: "hidden",
      }}
    >
      {/* Top Desktop Chrome */}
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 1,
          px: 1.25,
          py: 0.5,
          borderBottom: 1,
          borderColor: "divider",
          bgcolor: "background.paper",
          minHeight: 42,
        }}
      >
        <Stack direction="row" spacing={0.75} alignItems="center" sx={{ minWidth: 0, flex: 1 }}>
          <IconButton
            size="small"
            aria-label={railCollapsed ? "Expand sessions rail" : "Collapse sessions rail"}
            onClick={() => setRailCollapsed((v) => !v)}
          >
            {railCollapsed ? <KeyboardDoubleArrowRight fontSize="small" /> : <KeyboardDoubleArrowLeft fontSize="small" />}
          </IconButton>
          <Box sx={{ minWidth: 0, flex: 1 }}>
            <DesktopTabStripView
              items={tabs}
              currentKey={activeSession.id}
              leaderDigitsVisible={showLeader}
              onOpen={(key) => {
                setActiveId(key);
                setSection("workspace");
              }}
              onKeep={() => {}}
              onClose={(key) => flash(`Closed tab ${key}`)}
            />
          </Box>
        </Stack>

        <Stack direction="row" spacing={1} alignItems="center" sx={{ flexShrink: 0 }}>
          <Chip
            size="small"
            variant="outlined"
            icon={<ProviderMark manifest={PROVIDER_MANIFESTS.claudeCode} size={13} />}
            label="34% · 5h"
            sx={{ fontSize: "0.72rem" }}
          />
          <Chip
            size="small"
            variant="outlined"
            icon={<ProviderMark manifest={PROVIDER_MANIFESTS.codex} size={13} />}
            label="61% · wk"
            sx={{ fontSize: "0.72rem" }}
          />
          <Tooltip title="Leader command palette (Space)">
            <Button
              size="small"
              variant="outlined"
              onClick={() => setShowLeader((v) => !v)}
              sx={{ minWidth: 0, px: 1, py: 0.25, fontSize: "0.72rem", textTransform: "none" }}
            >
              <ShortcutKeycap keyLabel="␣" variant="context" />
            </Button>
          </Tooltip>
          <Button
            size="small"
            variant={section === "control-center" ? "contained" : "outlined"}
            startIcon={<Settings sx={{ fontSize: 15 }} />}
            onClick={() => setSection((s) => (s === "workspace" ? "control-center" : "workspace"))}
            sx={{ textTransform: "none", fontSize: "0.75rem" }}
          >
            {section === "control-center" ? "Back to Workspace" : "Control Center"}
          </Button>
        </Stack>
      </Box>

      {/* Main Split Body */}
      <Box
        sx={{
          display: "grid",
          gridTemplateColumns: railCollapsed ? "52px minmax(0, 1fr)" : "276px minmax(0, 1fr)",
          minHeight: 0,
          overflow: "hidden",
        }}
      >
        {/* Left Sessions Rail */}
        {railCollapsed ? (
          <DesktopSessionsRailView
            groups={railGroups}
            activeId={activeSession.id}
            allowNewSession
            onPick={(id) => {
              setActiveId(id);
              setSection("workspace");
            }}
            onNew={() => flash("Opened new session dialog")}
            onExpand={() => setRailCollapsed(false)}
            expandButton={<IconButton size="small" aria-label="Expand rail" onClick={() => setRailCollapsed(false)}><KeyboardDoubleArrowRight fontSize="small" /></IconButton>}
            renderStatus={(session) => <StatusDot status={session.status} />}
          />
        ) : (
          <Box
            sx={{
              borderRight: 1,
              borderColor: "divider",
              bgcolor: (theme) => alpha(theme.palette.background.paper, 0.72),
              display: "flex",
              flexDirection: "column",
              minHeight: 0,
            }}
          >
            <Stack direction="row" alignItems="center" justifyContent="space-between" sx={{ px: 1.5, py: 1, borderBottom: 1, borderColor: "divider" }}>
              <Stack direction="row" spacing={0.75} alignItems="center">
                <FolderOpen sx={{ fontSize: 16, color: "text.secondary" }} />
                <Typography variant="subtitle2" fontWeight={750}>
                  Sessions
                </Typography>
                <Chip label={sessions.length} size="small" sx={{ height: 18, fontSize: "0.68rem" }} />
              </Stack>
              <IconButton size="small" aria-label="New session" onClick={() => flash("New session triggered")}>
                <Add fontSize="small" />
              </IconButton>
            </Stack>

            <Stack spacing={0.5} sx={{ p: 1, overflowY: "auto", flex: 1 }}>
              {sessions.map((s) => {
                const selected = s.id === activeSession.id && section === "workspace";
                return (
                  <ButtonBase
                    key={s.id}
                    onClick={() => {
                      setActiveId(s.id);
                      setSection("workspace");
                    }}
                    sx={{
                      width: "100%",
                      textAlign: "left",
                      display: "block",
                      p: 1,
                      borderRadius: 1.5,
                      bgcolor: selected ? "action.selected" : "transparent",
                      "&:hover": { bgcolor: "action.hover" },
                    }}
                  >
                    <Stack direction="row" spacing={0.75} alignItems="center">
                      <ProviderMark manifest={manifestFor(s.provider)} size={15} />
                      <Typography variant="body2" fontWeight={selected ? 700 : 550} noWrap sx={{ flex: 1 }}>
                        {s.title}
                      </Typography>
                      <StatusDot status={s.status} />
                    </Stack>
                    <Stack direction="row" spacing={0.75} alignItems="center" justifyContent="space-between" sx={{ mt: 0.4 }}>
                      <Typography variant="caption" color="text.secondary" noWrap>
                        {s.machine} · {s.branch}
                      </Typography>
                      <SessionCacheSparkline turns={s.cacheTurns} compact />
                    </Stack>
                  </ButtonBase>
                );
              })}
            </Stack>

            <Divider />
            <Stack spacing={0.5} sx={{ p: 1.25 }}>
              <Typography variant="caption" color="text.secondary" fontWeight={650}>
                Quick Redesign Switches
              </Typography>
              <Stack direction="row" spacing={0.5} flexWrap="wrap" useFlexGap>
                <Chip
                  size="small"
                  label={showApproval ? "Hide Approval" : "Show Approval"}
                  onClick={() => setShowApproval((v) => !v)}
                  color={showApproval ? "warning" : "default"}
                />
                <Chip size="small" label="Run Config" onClick={() => setShowRunConfig(true)} />
              </Stack>
            </Stack>
          </Box>
        )}

        {/* Right Main Content Area */}
        {section === "control-center" ? (
          <Box sx={{ overflowY: "auto", p: 3 }}>
            <Stack spacing={3} sx={{ maxWidth: 980, mx: "auto" }}>
              <Box>
                <Typography variant="h5" fontWeight={800}>
                  Matrix Control Center
                </Typography>
                <Typography variant="body2" color="text.secondary">
                  Providers, multi-account quotas, session security policy, and live diagnostic logs.
                </Typography>
              </Box>

              <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", lg: "1fr 1fr" }, gap: 2 }}>
                <ProviderManagementCard pluginId="claude-code" pluginVersion="3.91.0" artifactDigest="sha256:desk-1">
                  <Stack spacing={1.25}>
                    <ProviderManagementIdentity
                      manifest={PROVIDER_MANIFESTS.claudeCode}
                      version="3.91.0"
                      statusLabel="Active · 2 accounts"
                      statusTone="success"
                      providerId="claude-code"
                      actions={<Button size="small" variant="outlined" onClick={() => flash("Configured Claude Code")}>Configure</Button>}
                    />
                    <ProviderQuotaStatusRow
                      displayName="Claude Code"
                      details="5h window · 34% used · resets in 2h 18m"
                      activeTurn={false}
                      desktop
                    />
                  </Stack>
                </ProviderManagementCard>

                <ProviderManagementCard pluginId="codex" pluginVersion="2.44.0" artifactDigest="sha256:desk-2">
                  <Stack spacing={1.25}>
                    <ProviderManagementIdentity
                      manifest={PROVIDER_MANIFESTS.codex}
                      version="2.44.0"
                      statusLabel="Update 2.45.1 ready"
                      statusTone="warning"
                      providerId="codex"
                      actions={<Button size="small" variant="contained" onClick={() => flash("Updated Codex")}>Update</Button>}
                    />
                    <ProviderQuotaStatusRow
                      displayName="Codex"
                      details="Weekly · 61% used · resets Thu"
                      activeTurn={false}
                      desktop
                    />
                  </Stack>
                </ProviderManagementCard>
              </Box>

              <Paper variant="outlined" sx={{ p: 2, borderRadius: 2.5 }}>
                <SessionPolicySummary
                  me={{
                    account: "draven",
                    role: "owner",
                    passkey_count: 2,
                    passkey_reauth_enabled: true,
                    passkey_reauth_required: false,
                    session_server_now_ms: NOW,
                    session_expires_at_ms: NOW + 6 * 86_400_000,
                    passkey_reauth_due_at_ms: NOW + 720_000,
                  }}
                  passkeys={{ enabled: true, prompt_after_login: true, session_refresh_enabled: true }}
                  policy={{
                    activity_sliding_enabled: true,
                    idle_timeout_ms: 86_400_000,
                    passkey_max_age_ms: 900_000,
                    passkey_warning_ms: 120_000,
                    primary_max_age_ms: 604_800_000,
                    primary_warning_ms: 3_600_000,
                  }}
                />
              </Paper>

              <Paper variant="outlined" sx={{ p: 2, borderRadius: 2.5 }}>
                <UsageLogsView
                  dense
                  filters={logFilters}
                  draftFilters={draftFilters}
                  filterOpen={logFilterOpen}
                  logs={DEMO_DIAGNOSTIC_LOGS}
                  nextCursor={null}
                  loading={false}
                  loadingMore={false}
                  error={null}
                  expandedId={expandedLogId}
                  details={logDetails}
                  copiedKey={null}
                  onRefresh={() => flash("Refreshed diagnostic logs")}
                  onLoadMore={() => {}}
                  onFiltersChange={setLogFilters}
                  onDraftFiltersChange={setDraftFilters}
                  onOpenFilters={() => setLogFilterOpen(true)}
                  onCloseFilters={() => setLogFilterOpen(false)}
                  onApplyFilters={() => {
                    setLogFilters(draftFilters);
                    setLogFilterOpen(false);
                  }}
                  onResetFilters={() => {
                    const next = { ...cloneDiagnosticLogFilters(DEFAULT_DIAGNOSTIC_LOG_FILTERS), severities: [] };
                    setLogFilters(next);
                    setDraftFilters(next);
                    setLogFilterOpen(false);
                  }}
                  onToggleDetail={(e) => setExpandedLogId((c) => (c === e.id ? null : e.id))}
                  onCopy={() => flash("Copied diagnostic log ID")}
                />
              </Paper>
            </Stack>
          </Box>
        ) : (
          <Box sx={{ display: "grid", gridTemplateRows: "auto minmax(0, 1fr) auto", minHeight: 0, overflow: "hidden" }}>
            {/* Workspace Sub-Header */}
            <Stack
              direction="row"
              alignItems="center"
              justifyContent="space-between"
              spacing={1.5}
              sx={{ px: 2, py: 0.75, borderBottom: 1, borderColor: "divider", bgcolor: "background.paper" }}
            >
              <Stack direction="row" spacing={1} alignItems="center" sx={{ minWidth: 0 }}>
                <ProviderMark manifest={manifestFor(activeSession.provider)} size={18} />
                <Typography variant="subtitle2" fontWeight={750} noWrap>
                  {activeSession.title}
                </Typography>
                <StatusChip label={activeSession.model} />
                <Chip label={`${activeSession.machine} · ${activeSession.branch}`} size="small" variant="outlined" sx={{ height: 22, fontSize: "0.7rem" }} />
              </Stack>
              <Stack direction="row" spacing={1} alignItems="center">
                <DesktopWorkViewTabs
                  view={workView}
                  onChange={setWorkView}
                  tasks={{ hasTasks: true, activeCount: 1, needsYouCount: showApproval ? 1 : 0, failedUnseenCount: 0 }}
                />
                <IconButton size="small" aria-label="Run configuration" onClick={() => setShowRunConfig(true)}>
                  <Tune fontSize="small" />
                </IconButton>
              </Stack>
            </Stack>

            {/* Center Viewport */}
            {workView === "review" ? (
              <Box sx={{ display: "grid", gridTemplateColumns: "340px minmax(0, 1fr)", minHeight: 0, overflow: "hidden" }}>
                <Box sx={{ borderRight: 1, borderColor: "divider", overflowY: "auto" }}>
                  <ReviewChangesList
                    sessionId={activeSession.id}
                    agentSessionId={activeSession.id}
                    findings={[
                      {
                        key: "f1",
                        path: "web/src/store.ts",
                        lineStart: 1,
                        lineEnd: 3,
                        severity: "low",
                        anchor: "current",
                        title: "All 11 store/* modules verified zero-cycle",
                        body: "Strict topological DAG with rt.ops bridge.",
                      },
                    ]}
                    changes={desktopReviewChanges}
                    reviewed={reviewed}
                    progress={{}}
                    openKey={entryKey(selectedEntry)}
                    unreadOnly={unreadOnly}
                    onUnreadOnly={setUnreadOnly}
                    streamMode={streamMode}
                    onToggleStream={() => setStreamMode((v) => !v)}
                    filter=""
                    compareRequest={0}
                    onOpen={(entry) => {
                      setSelectedEntry(entry);
                      setCommentTarget({
                        ownerSessionId: activeSession.id,
                        reviewSessionId: activeSession.id,
                        path: entry.change.path,
                        startLine: 1,
                        endLine: 4,
                        side: "new",
                        kind: "diff",
                        codeSnippet: entry.change.path,
                      });
                    }}
                  />
                </Box>
                <Stack spacing={1.5} sx={{ p: 2, overflowY: "auto" }}>
                  <DesktopPanel
                    label={selectedEntry.change.path}
                    description={`scope: ${selectedEntry.scope} · +${selectedEntry.change.additions ?? 0} / -${selectedEntry.change.deletions ?? 0}`}
                    actions={
                      <Button
                        size="small"
                        variant="outlined"
                        onClick={() => {
                          const key = entryKey(selectedEntry);
                          setReviewed((prev) => {
                            const next = new Set(prev);
                            if (next.has(key)) next.delete(key);
                            else next.add(key);
                            return next;
                          });
                        }}
                      >
                        {reviewed.has(entryKey(selectedEntry)) ? "Mark Unread" : "Mark Reviewed"}
                      </Button>
                    }
                  >
                    <Box sx={{ p: 1.5, fontFamily: "monospace", fontSize: "0.8rem" }}>
                      <Box sx={{ color: "error.main", py: 0.25 }}>- // Single 5,737-line monolithic WebSocket store</Box>
                      <Box sx={{ color: "success.main", py: 0.25 }}>+ // Single WebSocket store — thin barrel over 11 acyclic ./store/* modules</Box>
                      <Box sx={{ color: "success.main", py: 0.25 }}>+ export {"{ subscribe, useStore, useStoreSelector }"} from "./store/state";</Box>
                      <Box sx={{ color: "success.main", py: 0.25 }}>+ export {"{ submitPrompt, addDraft, activateDraft }"} from "./store/queueActions";</Box>
                    </Box>
                  </DesktopPanel>
                  {commentTarget && (
                    <ReviewInlineCommentBar
                      target={commentTarget}
                      onSaved={() => {
                        flash(`Saved review note on ${commentTarget.path}`);
                        setCommentTarget(null);
                      }}
                      onCancel={() => setCommentTarget(null)}
                    />
                  )}
                </Stack>
              </Box>
            ) : (
              <Box sx={{ overflowY: "auto", px: 3, py: 2.5 }}>
                <Stack spacing={2} sx={{ maxWidth: 820, mx: "auto" }}>
                  {initialEmpty ? (
                    <ConversationEmptyState
                      sessionId={activeSession.id}
                      kind="ready"
                      preparing={false}
                      context={{
                        provider: activeSession.provider,
                        project: "cowboy",
                        machine: activeSession.machine,
                        model: activeSession.model,
                        reasoning: "High",
                      }}
                      desktop
                    />
                  ) : (
                    <>
                      <PlanDock
                        desktop
                        entries={[
                          { content: "Route all UI fetch() through web/src/api & zero hooks>40", status: "completed", priority: "high" },
                          { content: "Decompose store.ts (5,737L -> 195L) into 11 acyclic modules", status: "completed", priority: "high" },
                          { content: "Build complete Desktop & Mobile Storybook 11 workbenches", status: "in_progress", priority: "high" },
                        ]}
                        onDismiss={() => flash("Dismissed Plan Dock")}
                      />

                      {activeSession.messages.map((m) => (
                        <Stack key={m.id} spacing={1}>
                          {m.thought && (
                            <ThoughtCard
                              provider={activeSession.provider}
                              manifest={manifestFor(activeSession.provider)}
                              desktop
                              sections={[m.thought]}
                              streaming={false}
                            />
                          )}
                          {m.tool && (
                            <ToolCard
                              item={m.tool}
                              desktop
                              selected={false}
                              onOpen={() => flash(`Inspected ${m.tool!.title}`)}
                            />
                          )}
                          <MessageBubble
                            role={m.role}
                            provider={activeSession.provider}
                            desktop
                            chunks={m.chunks}
                          />
                        </Stack>
                      ))}
                    </>
                  )}
                </Stack>
              </Box>
            )}

            {/* Bottom Composer + Approvals + Background Tasks */}
            <Box sx={{ borderTop: 1, borderColor: "divider", bgcolor: "background.paper", px: 2.5, py: 1.25 }}>
              <Stack spacing={1} sx={{ maxWidth: 820, mx: "auto" }}>
                <BackgroundTasksBarView
                  sessionId={activeSession.id}
                  desktop
                  tasks={DEMO_TASKS}
                  shortcut={<ShortcutKeycap keyLabel="␣G" variant="context" />}
                  onOpen={() => flash("Opened Background Tasks inspector")}
                />

                {showApproval && (
                  <DesktopApprovalDockView
                    kind="permission"
                    sessionId={activeSession.id}
                    approvalTarget="permission:push-main"
                    approvalRequest="req-push:1"
                    promptKey="permission:push-main"
                    tone="warning"
                    icon={<WarningAmberRounded sx={{ fontSize: 16 }} />}
                    title="Permission required"
                    detail="Push verified frontend cleanup commits to origin/main"
                    busyId={null}
                    notice={null}
                    noticeTone="warning"
                    choices={[
                      {
                        id: "allow",
                        label: "Allow once",
                        primary: true,
                        reject: false,
                        run: () => {
                          setShowApproval(false);
                          flash("Approved git push");
                        },
                      },
                      {
                        id: "deny",
                        label: "Deny",
                        primary: false,
                        reject: true,
                        run: () => {
                          setShowApproval(false);
                          flash("Denied git push");
                        },
                      },
                    ]}
                  >
                    <Typography variant="body2" sx={{ fontFamily: "monospace" }}>
                      git push origin HEAD:main (4 verified commits, check-compact exit 0)
                    </Typography>
                  </DesktopApprovalDockView>
                )}

                {activeSession.drafts.length > 0 && (
                  <Stack direction="row" spacing={0.75} alignItems="center" flexWrap="wrap" useFlexGap>
                    <Typography variant="caption" color="text.secondary" fontWeight={650}>
                      Staged ({activeSession.drafts.length}):
                    </Typography>
                    {activeSession.drafts.map((d) => (
                      <Chip
                        key={d.id}
                        size="small"
                        variant="outlined"
                        label={d.text.slice(0, 46) + (d.text.length > 46 ? "…" : "")}
                        onClick={() => setComposerText(d.text)}
                      />
                    ))}
                  </Stack>
                )}

                <Paper
                  variant="outlined"
                  sx={{
                    px: 1.5,
                    py: 0.75,
                    borderRadius: 2,
                    display: "flex",
                    alignItems: "center",
                    gap: 1,
                  }}
                >
                  <InputBase
                    fullWidth
                    multiline
                    maxRows={4}
                    placeholder={`Message ${activeSession.title}… (Enter to send)`}
                    value={composerText}
                    onChange={(e) => setComposerText(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && !e.shiftKey) {
                        e.preventDefault();
                        handleSend();
                      }
                    }}
                    sx={{ fontSize: "0.875rem" }}
                  />

                  <Button
                    size="small"
                    variant="contained"
                    endIcon={<Send sx={{ fontSize: 14 }} />}
                    onClick={handleSend}
                    disabled={!composerText.trim()}
                    sx={{ textTransform: "none", flexShrink: 0 }}
                  >
                    Send
                  </Button>
                </Paper>
              </Stack>
            </Box>
          </Box>
        )}
      </Box>

      {/* Bottom Desktop Status Line */}
      <DesktopStatusLineView
        modeLabel={showLeader ? "LEADER" : "NORMAL"}
        modeColor={showLeader ? "secondary.main" : "primary.main"}
        modeTooltip="Desktop keyboard mode"
        paneLabel={section === "control-center" ? "SETTINGS" : workView.toUpperCase()}
        regionSegment={activeSession.machine.toUpperCase()}
        regionTooltip={`Connected to ${activeSession.machine}`}
        syncLabel={toast ?? "Synced"}
        syncColor="success.main"
        syncTooltip="Connected to Matrix Controller"
        syncLive
        hints={[
          { keys: "Space", label: "Leader" },
          { keys: "Cmd+K", label: "Sessions" },
          { keys: "Space V", label: "Review" },
          { keys: "Space R", label: "Config" },
        ]}
      />

      {/* Interactive Overlays */}
      {showLeader && (
        <Box sx={{ position: "fixed", right: 20, bottom: 44, zIndex: 1300 }}>
          <DesktopLeaderMenuView
            groups={[
              {
                label: "Workspace",
                entries: [
                  { key: "v", keyLabel: "V", title: "Toggle Code Review", enabled: true, onRun: () => { setWorkView((v) => (v === "review" ? "conversation" : "review")); setShowLeader(false); } },
                  { key: "r", keyLabel: "R", title: "Run Configuration", enabled: true, onRun: () => { setShowRunConfig(true); setShowLeader(false); } },
                  { key: "s", keyLabel: "S", title: "Control Center & Logs", enabled: true, onRun: () => { setSection("control-center"); setShowLeader(false); } },
                  { key: "c", keyLabel: "C", title: "Clear Conversation…", enabled: true, onRun: () => { setConfirmClear(true); setShowLeader(false); } },
                ],
              },
            ]}
          />
        </Box>
      )}

      <RunConfigurationDialogView
        open={showRunConfig}
        onClose={() => setShowRunConfig(false)}
        dead={false}
        status="running"
        options={DEMO_RUN_OPTIONS}
        draftOptions={draftOptions}
        optionPresentations={new Map()}
        savedNames={new Map([["model", "Claude Opus 4.6"], ["reasoning", "High"]])}
        recommendedPresets={[]}
        unsaved={false}
        draftChangesCount={0}
        discardArmed={false}
        onEditConfig={(id, value) => setDraftOptions((prev) => prev.map((opt) => (opt.id === id ? { ...opt, currentValue: String(value) } : opt)))}
        onApply={() => {
          setShowRunConfig(false);
          flash("Applied Run Configuration");
        }}
        onDiscard={() => setShowRunConfig(false)}
        toolsContent={<Typography variant="body2" color="text.secondary">MCP servers: cowboy, chrome-devtools, ios-sim</Typography>}
        contextContent={<Typography variant="body2" color="text.secondary">Prompt cache active · auto-compaction enabled at 85%</Typography>}
      />


      <ConfirmSheet
        open={confirmClear}
        onClose={() => setConfirmClear(false)}
        title="Clear conversation context?"
        confirm={{
          label: "Clear Context",
          color: "error",
          onConfirm: () => {
            setConfirmClear(false);
            flash("Started fresh context window");
          },
        }}
      >
        <Typography variant="body2" color="text.secondary">
          Previous turns remain archived in session history; the next turn starts with a clean prompt cache.
        </Typography>
      </ConfirmSheet>
    </Box>
  );
}

const meta = preview.meta({
  title: "Product/Matrix Desktop",
  parameters: {
    layout: "fullscreen",
    appleDevice: {
      defaults: { device: "desktop", chrome: false, theme: "dark" },
    },
  },
});

export const ActiveCockpit = meta.story({
  name: "Active Multi-Agent Cockpit",
  render: () => <MatrixDesktopProduct />,
});

export const CodeReviewWorkbench = meta.story({
  name: "Code Review Split Workbench",
  render: () => <MatrixDesktopProduct initialWorkView="review" />,
});

export const ApprovalsAndTasks = meta.story({
  name: "Approvals, Plan & Background Tasks",
  render: () => <MatrixDesktopProduct initialApprovalsOpen />,
});

export const ControlCenterAndLogs = meta.story({
  name: "Control Center, Providers & Logs",
  render: () => <MatrixDesktopProduct initialSection="control-center" />,
});

export const EmptyWorkspace = meta.story({
  name: "Empty First-Run Workspace",
  render: () => <MatrixDesktopProduct initialEmpty />,
});
