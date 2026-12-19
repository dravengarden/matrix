import React, { useMemo, useState } from "react";
import { Box, Paper, Stack, Typography } from "@mui/material";
import {
  ToolDetailsFormatBody,
  ToolDetailsHistoryRail,
  ToolTranscriptContext,
  UsageLogsView,
  type DiagnosticLogDetailState,
} from "@cowboy/web/components";
import {
  cloneDiagnosticLogFilters,
  DEFAULT_DIAGNOSTIC_LOG_FILTERS,
  type DiagnosticLogDetail,
  type DiagnosticLogFilters,
  type DiagnosticLogState,
  type DiagnosticLogSummary,
} from "@cowboy/web/diagnosticLogs";
import type { RenderItem } from "@cowboy/web/derive";
import type { ToolItem, ToolRun } from "@cowboy/web/tools/runs";
import preview from "../../../.storybook/preview";

const NOW = Date.UTC(2026, 11, 1, 13, 30, 0);

const DEMO_LOGS: DiagnosticLogSummary[] = [
  {
    id: "log-9041",
    occurred_at_ms: NOW - 45_000,
    kind: "provider_error",
    severity: "critical",
    state: "failed",
    agent: "claude-code",
    model: "claude-opus-4-6",
    session_ref: "sess-1796085530043",
    title: "Context window limit exceeded during compaction",
    summary: "Provider returned HTTP 400 invalid_request_error after 198,420 input tokens; session paused for manual rollover.",
  },
  {
    id: "log-9038",
    occurred_at_ms: NOW - 6 * 60_000,
    kind: "cache_anomaly",
    severity: "warning",
    state: "recovered",
    agent: "codex",
    model: "gpt-5.3-codex",
    session_ref: "sess-1796085511092",
    title: "Prompt cache miss on resumed session turn",
    summary: "Prefix digest shifted after MCP tool schema refresh; rebuilt 42.8k cached prefix tokens in 1.4s.",
  },
  {
    id: "log-9032",
    occurred_at_ms: NOW - 24 * 60_000,
    kind: "session_error",
    severity: "error",
    state: "retrying",
    agent: "antigravity",
    model: "gemini-3-pro",
    session_ref: "sess-1796085499010",
    title: "WebSocket frame dropped during mobile background resume",
    summary: "Foreground liveness probe closed half-open socket after 4,000ms and replayed queued mutation cmid-a48f.",
  },
  {
    id: "log-9025",
    occurred_at_ms: NOW - 78 * 60_000,
    kind: "automation",
    severity: "info",
    state: "succeeded",
    agent: "claude-code",
    model: "claude-sonnet-4-6",
    session_ref: "sess-1796085401001",
    title: "Scheduled follow-up prompt delivered cleanly",
    summary: "Fired scheduled follow-up at target window with zero cache drift on hawk.",
  },
];

const DEMO_LOG_DETAILS: Record<string, DiagnosticLogDetail> = {
  "log-9041": {
    id: "log-9041",
    kind: "provider_error",
    occurred_at_ms: NOW - 45_000,
    title: DEMO_LOGS[0]!.title,
    summary: DEMO_LOGS[0]!.summary,
    sections: [
      {
        title: "Provider Request",
        fields: [
          { label: "HTTP Status", value: "400 invalid_request_error", copyable: false },
          { label: "Input Tokens", value: "198,420 (141,200 cached)", copyable: false },
          { label: "Request ID", value: "req_01JFK9A2E4N7T0P", copyable: true },
        ],
      },
    ],
    evidence: { trace: "vlogs://hawk/cowboy-controller?trace=9041f8c2a", recovery: "context_rollover" },
  },
  "log-9038": {
    id: "log-9038",
    kind: "cache_anomaly",
    occurred_at_ms: NOW - 6 * 60_000,
    title: DEMO_LOGS[1]!.title,
    summary: DEMO_LOGS[1]!.summary,
    sections: [
      {
        title: "Cache Window",
        fields: [
          { label: "Rebuilt Prefix", value: "42,800 tokens", copyable: false },
          { label: "Latency", value: "1,420 ms", copyable: false },
          { label: "Trace", value: "vlogs://hawk/cowboy-worker?trace=9038b1e9", copyable: true },
        ],
      },
    ],
  },
  "log-9032": {
    id: "log-9032",
    kind: "session_error",
    occurred_at_ms: NOW - 24 * 60_000,
    title: DEMO_LOGS[2]!.title,
    summary: DEMO_LOGS[2]!.summary,
    sections: [
      {
        title: "Transport Recovery",
        fields: [
          { label: "Close Code", value: "1006", copyable: false },
          { label: "Replayed Mutation", value: "cmid-a48f", copyable: true },
          { label: "Reconnect", value: "680 ms", copyable: false },
        ],
      },
    ],
  },
  "log-9025": {
    id: "log-9025",
    kind: "automation",
    occurred_at_ms: NOW - 78 * 60_000,
    title: DEMO_LOGS[3]!.title,
    summary: DEMO_LOGS[3]!.summary,
    sections: [
      {
        title: "Execution",
        fields: [
          { label: "Machine", value: "hawk", copyable: false },
          { label: "Session", value: "sess-1796085401001", copyable: true },
        ],
      },
    ],
  },
};

function DiagnosticLogsShowcase(): React.JSX.Element {
  const [filters, setFilters] = useState<DiagnosticLogFilters>(() => ({
    ...cloneDiagnosticLogFilters(DEFAULT_DIAGNOSTIC_LOG_FILTERS),
    severities: [],
  }));
  const [draftFilters, setDraftFilters] = useState<DiagnosticLogFilters>(() => ({
    ...cloneDiagnosticLogFilters(DEFAULT_DIAGNOSTIC_LOG_FILTERS),
    severities: [],
  }));
  const [filterOpen, setFilterOpen] = useState(false);
  const [expandedId, setExpandedId] = useState<string | null>("log-9041");
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  const visibleLogs = useMemo(
    () =>
      DEMO_LOGS.filter((entry) => {
        if (filters.kinds.length > 0 && !filters.kinds.includes(entry.kind)) return false;
        if (filters.severities.length > 0 && !filters.severities.includes(entry.severity)) return false;
        if (filters.states.length > 0 && !filters.states.includes(entry.state as DiagnosticLogState)) return false;
        if (filters.agents.length > 0 && (!entry.agent || !filters.agents.includes(entry.agent))) return false;
        return true;
      }),
    [filters],
  );

  const details = useMemo<Record<string, DiagnosticLogDetailState>>(() => {
    const out: Record<string, DiagnosticLogDetailState> = {};
    for (const [id, value] of Object.entries(DEMO_LOG_DETAILS)) {
      out[id] = { loading: false, value };
    }
    return out;
  }, []);

  return (
    <Box sx={{ p: 3, maxWidth: 960, mx: "auto" }}>
      <Paper variant="outlined" sx={{ p: 2.5, borderRadius: 2.5 }}>
        <UsageLogsView
          filters={filters}
          draftFilters={draftFilters}
          filterOpen={filterOpen}
          logs={visibleLogs}
          nextCursor="cursor-page-2"
          loading={false}
          loadingMore={false}
          error={null}
          expandedId={expandedId}
          details={details}
          copiedKey={copiedKey}
          onRefresh={() => {}}
          onLoadMore={() => {}}
          onFiltersChange={setFilters}
          onDraftFiltersChange={setDraftFilters}
          onOpenFilters={() => {
            setDraftFilters(cloneDiagnosticLogFilters(filters));
            setFilterOpen(true);
          }}
          onCloseFilters={() => setFilterOpen(false)}
          onApplyFilters={() => {
            setFilters(draftFilters);
            setFilterOpen(false);
          }}
          onResetFilters={() => {
            const next = { ...cloneDiagnosticLogFilters(DEFAULT_DIAGNOSTIC_LOG_FILTERS), severities: [] };
            setFilters(next);
            setDraftFilters(cloneDiagnosticLogFilters(next));
            setFilterOpen(false);
          }}
          onToggleDetail={(entry) =>
            setExpandedId((curr) => (curr === entry.id ? null : entry.id))
          }
          onCopy={(key) => {
            setCopiedKey(key);
            window.setTimeout(() => setCopiedKey((c) => (c === key ? null : c)), 1200);
          }}
        />
      </Paper>
    </Box>
  );
}

const DEMO_TOOL_ITEMS: ToolItem[] = [
  {
    kind: "tool",
    key: "tool-1",
    id: "call-1",
    toolName: "Bash",
    toolKind: "execute",
    title: "nix develop -c just check-compact",
    status: "completed",
    rawInput: { command: "nix develop -c just check-compact", cwd: "/srv/storage/fast0/agent/worktrees/cowboy/storybook-11" },
    content: [
      {
        type: "content",
        content: {
          type: "text",
          text: "3238 pass, 0 fail (7.4s)\nmodule layers ok; largest cycle 8 modules\nstructure ok\nlogs-conformance: accepted=true checks=11",
        },
      },
    ],
  },
  {
    kind: "tool",
    key: "tool-2",
    id: "call-2",
    toolName: "Edit",
    toolKind: "edit",
    title: "web/src/store/connection.ts",
    status: "completed",
    rawInput: {
      file_path: "web/src/store/connection.ts",
      old_string: "ws.onclose = (event) => { /* inline */ };",
      new_string: "ws.onclose = (event) => handleBoundSocketClose(socketCtx, event);",
    },
    content: [
      {
        type: "diff",
        path: "web/src/store/connection.ts",
        oldText: "ws.onclose = (event) => {\n  guards.closed();\n  // inline socket teardown\n};",
        newText: "ws.onclose = (event) => handleBoundSocketClose(socketCtx, event);",
      },
    ],
  },
  {
    kind: "tool",
    key: "tool-3",
    id: "call-3",
    toolName: "mcp__zion__memory_search",
    toolKind: "other",
    title: "Search scoped memory for check-compact ratchet",
    status: "in_progress",
    rawInput: { query: "check-compact structure-growth ratchet", limit: 5 },
    content: undefined,
  },
];

const DEMO_RUNS: ToolRun[] = [
  { key: "run-1", tools: [DEMO_TOOL_ITEMS[0]!], server: null },
  { key: "run-2", tools: [DEMO_TOOL_ITEMS[1]!], server: null },
  { key: "run-3", tools: [DEMO_TOOL_ITEMS[2]!], server: "cowboy" },
];

const CONTEXT_BEFORE: RenderItem[] = [
  {
    kind: "message",
    role: "user",
    key: "m-1",
    chunks: [{ type: "text", text: "Decompose store.ts and verify check-compact passes cleanly." }],
  },
];

const CONTEXT_AFTER: RenderItem[] = [
  {
    kind: "message",
    role: "assistant",
    key: "m-2",
    chunks: [{ type: "text", text: "All 3,238 web tests, structure checks, and Rust/Postgres gates passed with exit 0." }],
  },
];

function ToolDetailsInspectorShowcase(): React.JSX.Element {
  const [selectedKey, setSelectedKey] = useState("tool-1");
  const [rawByKey, setRawByKey] = useState<Record<string, boolean>>({});
  const historyRef = React.useRef<HTMLElement | null>(null);

  const runIndex = Math.max(
    0,
    DEMO_RUNS.findIndex((r) => r.tools.some((t) => t.key === selectedKey)),
  );
  const item = DEMO_RUNS[runIndex]?.tools[0] ?? DEMO_TOOL_ITEMS[0]!;
  const raw = rawByKey[item.key] ?? false;
  const rawInputObj =
    item.rawInput && typeof item.rawInput === "object"
      ? (item.rawInput as Record<string, unknown>)
      : {};

  return (
    <Box sx={{ p: 3, maxWidth: 1120, mx: "auto" }}>
      <Typography variant="h6" fontWeight={750} sx={{ mb: 1.5 }}>
        Tool Details Inspector (History Rail + Formatted / Raw Body)
      </Typography>
      <Paper
        variant="outlined"
        sx={{
          display: "grid",
          gridTemplateColumns: { xs: "1fr", md: "300px minmax(0, 1fr)" },
          borderRadius: 2.5,
          overflow: "hidden",
          minHeight: 460,
        }}
      >
        <ToolDetailsHistoryRail
          historyRef={historyRef}
          runs={DEMO_RUNS}
          runIndex={runIndex}
          historyComplete
          provider="claude-code"
          onSelect={(tool) => setSelectedKey(tool.key)}
        />
        <Stack spacing={1.5} sx={{ p: 2.5, minWidth: 0 }}>
          <ToolTranscriptContext items={CONTEXT_BEFORE} position="before" phase="settled" defaultOpen />
          <ToolDetailsFormatBody
            item={item}
            ctx={{
              provider: "claude-code",
              toolName: item.toolName,
              kind: item.toolKind,
              title: item.title,
              status: item.status,
              rawInput: rawInputObj,
              content: item.content,
              running: item.status === "in_progress",
            }}
            raw={raw}
            rawOnly={false}
            running={item.status === "in_progress"}
            desktop
            detailReady
            provider="claude-code"
            onToggleRaw={(isRaw) => setRawByKey((prev) => ({ ...prev, [item.key]: isRaw }))}
          />
          <ToolTranscriptContext
            items={CONTEXT_AFTER}
            position="after"
            phase={item.status === "in_progress" ? "running" : "settled"}
            defaultOpen
          />
        </Stack>
      </Paper>
    </Box>
  );
}

const meta = preview.meta({
  title: "Matrix/Execution/Diagnostic Logs & Tool Details",
  parameters: { layout: "fullscreen" },
});

export const DiagnosticLogs = meta.story({
  name: "Diagnostic Logs Viewer",
  render: () => <DiagnosticLogsShowcase />,
});

export const ToolDetailsInspector = meta.story({
  name: "Tool Details Inspector",
  render: () => <ToolDetailsInspectorShowcase />,
});
