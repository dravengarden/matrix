import React, { useMemo, useState } from "react";
import {
  Add,
  Code,
  FolderOpen,
  Menu as MenuIcon,
  Send,
  Settings,
  UnfoldMoreRounded,
} from "@mui/icons-material";
import {
  alpha,
  Box,
  ButtonBase,
  IconButton,
  InputBase,
  Paper,
  Stack,
  Typography,
} from "@mui/material";
import {
  ApprovalChoiceButtons,
  BackgroundTasksBarView,
  MessageBubble,
  MobileSessionsDock,
  PageTurnFooter,
  PlanDock,
  ProviderMark,
  ProviderQuotaStatusRow,
  ReviewComparisonButton,
  ReviewContextButton,
  ReviewDocumentFooter,
  ReviewModeSwitcher,
  ReviewTabStrip,
  SegmentedTabs,
  SessionCacheSparkline,
  SessionPolicySummary,
  SessionStatusBarView,
  Sheet,
  StatusDot,
  ThoughtCard,
  ToolCard,
  UsageLogsView,
  type DiagnosticLogDetailState,
} from "@cowboy/web/components";
import type { TaskSummary } from "@cowboy/web/backgroundTasks";
import type { TurnCacheFact } from "@cowboy/web/cacheMetricsApi";
import type { ContentChunk } from "@cowboy/web/derive";
import {
  cloneDiagnosticLogFilters,
  DEFAULT_DIAGNOSTIC_LOG_FILTERS,
  type DiagnosticLogFilters,
  type DiagnosticLogSummary,
} from "@cowboy/web/diagnosticLogs";
import type { ReviewMode } from "@cowboy/web/mobile/review/reviewMode";
import { reviewTabKey, type ReviewTab } from "@cowboy/web/mobile/review/reviewTabs";
import type { Status } from "@cowboy/web/protocol";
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
    input_tokens: 32_000,
    cached_input_tokens: Math.round(32_000 * r),
    cache_write_tokens: i === 0 ? 10_000 : 600,
    cache_hit_ratio: r,
    hit_ratio: r,
  } as unknown as TurnCacheFact));
}

interface MobileSession {
  id: string;
  title: string;
  provider: DemoProvider;
  machine: string;
  branch: string;
  status: Status;
  cacheTurns: TurnCacheFact[];
  messages: Array<{ id: string; role: "user" | "assistant"; chunks: ContentChunk[]; thought?: string }>;
}

const MOBILE_SESSIONS: MobileSession[] = [
  {
    id: "mob-1",
    title: "Matrix Mobile Redesign Prep",
    provider: "claude-code",
    machine: "hawk",
    branch: "feat/cowboy-ui-refactor-deep",
    status: "busy",
    cacheTurns: makeCacheFacts([0.51, 0.82, 0.93, 0.96]),
    messages: [
      {
        id: "mm1",
        role: "user",
        chunks: [{ type: "text", text: "Show the complete Mobile product in Storybook with iPhone 18 Pro & iPad Pro frames so we can redesign every touch surface." }],
      },
      {
        id: "mm2",
        role: "assistant",
        thought: "Mounted real MobileSessionsDock, ReviewModeSwitcher, PageTurnFooter, PlanDock, and UsageLogsView inside Apple Device Addon frames.",
        chunks: [
          {
            type: "text",
            text: "Matrix Mobile is now interactive inside Storybook:\n\n- Tap the **Sessions** button to slide in folders & sparklines\n- Tap **Review** for the bottom Diff/Source workbench\n- Switch to **Explore** for page-turn reading mode\n- Tap **Settings** for Passkey policy, Quotas & Diagnostic Logs",
          },
        ],
      },
    ],
  },
  {
    id: "mob-2",
    title: "Cardea iOS Passkey Prewarm",
    provider: "codex",
    machine: "falcon",
    branch: "feat/passkey-prewarm",
    status: "interrupted",
    cacheTurns: makeCacheFacts([0.64, 0.88, 0.91]),
    messages: [
      {
        id: "mm3",
        role: "user",
        chunks: [{ type: "text", text: "Confirm Face ID step-up stays responsive in WKWebView." }],
      },
      {
        id: "mm4",
        role: "assistant",
        chunks: [{ type: "text", text: "Face ID assertion verified at 91ms median. Waiting for your approval to merge." }],
      },
    ],
  },
  {
    id: "mob-3",
    title: "Stormbird Tailnet Probe",
    provider: "antigravity",
    machine: "hawk",
    branch: "main",
    status: "running",
    cacheTurns: makeCacheFacts([0.7, 0.85, 0.9]),
    messages: [
      {
        id: "mm5",
        role: "user",
        chunks: [{ type: "text", text: "Check mobile cellular reconnect handoff." }],
      },
      {
        id: "mm6",
        role: "assistant",
        chunks: [{ type: "text", text: "Foreground probe recovered socket in 410ms with zero duplicate prompts." }],
      },
    ],
  },
];

const MOBILE_REVIEW_TABS: ReviewTab[] = [
  { kind: "diff", scope: "staged", path: "web/src/store.ts", pinned: true },
  { kind: "diff", scope: "staged", path: "web/src/usage/UsageLogsView.tsx", pinned: false },
  { kind: "source", path: "web/src/components/index.ts", pinned: false },
];

const MOBILE_TASKS: TaskSummary[] = [
  {
    key: "subagent:mob-touch",
    source: "subagent",
    title: "Check 44px touch targets",
    subtitle: "claude-code · 19s",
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
    diag: { source: "subagent", entity: "mob-touch", execution: "exec-1", incarnation: "inc-1", sourceRevision: "1", observedSeq: 12, anchorSeq: 12, reconciledBy: "live", reconciledAt: 0 },
  },
  {
    key: "call:mob-gesture",
    source: "call",
    title: "Review iOS composer gestures",
    subtitle: "codex · waiting",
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
    diag: { source: "call", entity: "mob-gesture", execution: "exec-2", incarnation: "inc-1", sourceRevision: "1", observedSeq: 18, anchorSeq: 18, reconciledBy: "live", reconciledAt: 0 },
  },
];

const MOBILE_LOGS: DiagnosticLogSummary[] = [
  {
    id: "mlog-1",
    occurred_at_ms: NOW - 120_000,
    kind: "session_error",
    severity: "warning",
    state: "recovered",
    agent: "claude-code",
    model: "claude-opus-4-6",
    session_ref: "mob-1",
    title: "Cellular handoff reconnected WebSocket",
    summary: "Foreground probe detected dead socket after 5G switch and replayed cmid-71a cleanly.",
  },
];

type MobileOverlay = "none" | "sessions" | "review" | "settings" | "tasks";

interface MobileProductProps {
  initialOverlay?: MobileOverlay;
  initialMode?: "chat" | "explore";
  wideTablet?: boolean;
}

function MatrixMobileProduct({
  initialOverlay = "none",
  initialMode = "chat",
  wideTablet = false,
}: MobileProductProps): React.JSX.Element {
  const [sessions, setSessions] = useState(MOBILE_SESSIONS);
  const [activeId, setActiveId] = useState(MOBILE_SESSIONS[0]!.id);
  const [overlay, setOverlay] = useState<MobileOverlay>(initialOverlay);
  const [mode, setMode] = useState<"chat" | "explore">(initialMode);
  const [pageIndex, setPageIndex] = useState(0);
  const [composer, setComposer] = useState("");
  const [reviewMode, setReviewMode] = useState<ReviewMode>("git");
  const [reviewTabs, setReviewTabs] = useState<ReviewTab[]>(MOBILE_REVIEW_TABS);
  const [activeReviewKey, setActiveReviewKey] = useState(reviewTabKey(MOBILE_REVIEW_TABS[0]!));
  const [foldedSessions, setFoldedSessions] = useState(false);
  const [approvalDone, setApprovalDone] = useState(false);
  const [logFilters, setLogFilters] = useState<DiagnosticLogFilters>(() => ({
    ...cloneDiagnosticLogFilters(DEFAULT_DIAGNOSTIC_LOG_FILTERS),
    severities: [],
  }));
  const [draftFilters, setDraftFilters] = useState<DiagnosticLogFilters>(() => ({
    ...cloneDiagnosticLogFilters(DEFAULT_DIAGNOSTIC_LOG_FILTERS),
    severities: [],
  }));
  const [logFilterOpen, setLogFilterOpen] = useState(false);
  const [expandedLogId, setExpandedLogId] = useState<string | null>("mlog-1");

  const activeSession = sessions.find((s) => s.id === activeId) ?? sessions[0]!;

  const logDetails = useMemo<Record<string, DiagnosticLogDetailState>>(
    () => ({
      "mlog-1": {
        loading: false,
        value: {
          id: "mlog-1",
          kind: "session_error",
          occurred_at_ms: NOW - 120_000,
          title: MOBILE_LOGS[0]!.title,
          summary: MOBILE_LOGS[0]!.summary,
          sections: [
            {
              title: "Reconnect",
              fields: [
                { label: "Duration", value: "410 ms", copyable: false },
                { label: "Replayed", value: "cmid-71a", copyable: true },
              ],
            },
          ],
        },
      },
    }),
    [],
  );

  const sendMessage = (): void => {
    const text = composer.trim();
    if (!text) return;
    setSessions((prev) =>
      prev.map((s) =>
        s.id !== activeSession.id
          ? s
          : {
              ...s,
              messages: [
                ...s.messages,
                { id: `u-${Date.now()}`, role: "user", chunks: [{ type: "text", text }] },
                {
                  id: `a-${Date.now() + 1}`,
                  role: "assistant",
                  chunks: [{ type: "text", text: `Updated in **${s.title}** on \`${s.machine}\`.` }],
                },
              ],
            },
      ),
    );
    setComposer("");
  };

  const sessionListContent = (
    <Stack spacing={1} sx={{ p: 1.5, height: "100%" }}>
      <Stack direction="row" alignItems="center" justifyContent="space-between">
        <Stack direction="row" spacing={0.75} alignItems="center">
          <FolderOpen sx={{ fontSize: 18, color: "text.secondary" }} />
          <Typography variant="subtitle1" fontWeight={750}>
            Sessions
          </Typography>
        </Stack>
        <IconButton size="small" aria-label="New session" onClick={() => setOverlay("none")}>
          <Add />
        </IconButton>
      </Stack>

      <Stack spacing={0.75} sx={{ flex: 1, overflowY: "auto" }}>
        {sessions
          .filter((s) => !foldedSessions || s.status !== "exited")
          .map((s) => {
            const selected = s.id === activeSession.id;
            return (
              <ButtonBase
                key={s.id}
                onClick={() => {
                  setActiveId(s.id);
                  if (!wideTablet) setOverlay("none");
                }}
                sx={{
                  width: "100%",
                  textAlign: "left",
                  display: "block",
                  p: 1.25,
                  borderRadius: 2,
                  bgcolor: selected ? "action.selected" : (theme) => alpha(theme.palette.text.primary, 0.03),
                }}
              >
                <Stack direction="row" spacing={1} alignItems="center">
                  <ProviderMark manifest={manifestFor(s.provider)} size={16} />
                  <Typography variant="body2" fontWeight={700} noWrap sx={{ flex: 1 }}>
                    {s.title}
                  </Typography>
                  <StatusDot status={s.status} />
                </Stack>
                <Stack direction="row" alignItems="center" justifyContent="space-between" sx={{ mt: 0.5 }}>
                  <Typography variant="caption" color="text.secondary">
                    {s.machine} · {s.branch}
                  </Typography>
                  <SessionCacheSparkline turns={s.cacheTurns} compact />
                </Stack>
              </ButtonBase>
            );
          })}
      </Stack>

      <MobileSessionsDock
        phone={!wideTablet}
        fold={{
          action: foldedSessions ? "expand" : "focus",
          label: foldedSessions ? "Show all" : "Fold done",
          icon: <UnfoldMoreRounded fontSize="small" aria-hidden />,
          run: () => setFoldedSessions((v) => !v),
        }}
        onNew={() => setOverlay("none")}
        onOpenSettings={() => setOverlay("settings")}
      />
    </Stack>
  );

  const mainMobileColumn = (
    <Box
      sx={{
        height: "100%",
        display: "grid",
        gridTemplateRows: "auto minmax(0, 1fr) auto",
        bgcolor: "background.default",
        overflow: "hidden",
        position: "relative",
      }}
    >
      {/* Top Frosted Mobile Header */}
      <Stack
        direction="row"
        alignItems="center"
        justifyContent="space-between"
        spacing={0.75}
        sx={{
          px: 1.25,
          py: 0.75,
          borderBottom: 1,
          borderColor: "divider",
          bgcolor: (theme) => alpha(theme.palette.background.paper, 0.88),
          backdropFilter: "blur(14px)",
        }}
      >
        <Stack direction="row" spacing={0.75} alignItems="center" sx={{ minWidth: 0, flex: 1 }}>
          {!wideTablet && (
            <IconButton size="small" aria-label="Open sessions" onClick={() => setOverlay("sessions")}>
              <MenuIcon fontSize="small" />
            </IconButton>
          )}
          <ProviderMark manifest={manifestFor(activeSession.provider)} size={16} />
          <Box sx={{ minWidth: 0, flex: 1 }}>
            <Typography variant="subtitle2" fontWeight={750} noWrap>
              {activeSession.title}
            </Typography>
            <Typography variant="caption" color="text.secondary" noWrap display="block">
              {activeSession.machine} · {activeSession.branch}
            </Typography>
          </Box>
        </Stack>

        <Stack direction="row" spacing={0.5} alignItems="center">
          <SegmentedTabs
            aria-label="Mobile reading mode"
            value={mode}
            onChange={(v) => setMode(v as "chat" | "explore")}
            options={[
              { value: "chat", label: "Chat" },
              { value: "explore", label: "Explore" },
            ]}
          />
          <IconButton size="small" aria-label="Code Review" onClick={() => setOverlay("review")}>
            <Code fontSize="small" />
          </IconButton>
          <IconButton size="small" aria-label="Settings" onClick={() => setOverlay("settings")}>
            <Settings fontSize="small" />
          </IconButton>
        </Stack>
      </Stack>

      {/* Main Conversation / Explore Viewport */}
      <Box sx={{ overflowY: "auto", px: 1.75, py: 1.5 }}>
        <Stack spacing={1.5}>
          <PlanDock
            entries={[
              { content: "Decompose store.ts & remove all UI fetch()", status: "completed", priority: "high" },
              { content: "Build complete Mobile & Desktop Storybook workbenches", status: "in_progress", priority: "high" },
            ]}
            onDismiss={() => {}}
          />

          {mode === "explore" ? (
            <Stack spacing={1.5}>
              <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2.5 }}>
                <Typography variant="overline" color="primary.main" fontWeight={750}>
                  Explore Page {pageIndex + 1} of 2
                </Typography>
                <Box sx={{ mt: 1 }}>
                  <MessageBubble
                    role="assistant"
                    provider={activeSession.provider}
                    desktop={false}
                    chunks={activeSession.messages[Math.min(pageIndex, activeSession.messages.length - 1)]!.chunks}
                  />
                </Box>
              </Paper>
              <PageTurnFooter
                currentOrdinal={pageIndex + 1}
                total={2}
                previousDisabled={pageIndex <= 0}
                nextDisabled={pageIndex >= 1}
                previousQuestion="Previous turn"
                nextQuestion="Next turn"
                loadingPrevious={false}
                loadingNext={false}
                onPrevious={() => setPageIndex((p) => Math.max(0, p - 1))}
                onNext={() => setPageIndex((p) => Math.min(1, p + 1))}
                desktop={false}
              />
            </Stack>
          ) : (
            <>
              {activeSession.messages.map((m) => (
                <Stack key={m.id} spacing={0.75}>
                  {m.thought && (
                    <ThoughtCard
                      provider={activeSession.provider}
                      manifest={manifestFor(activeSession.provider)}
                      desktop={false}
                      sections={[m.thought]}
                      streaming={false}
                    />
                  )}
                  <MessageBubble role={m.role} provider={activeSession.provider} desktop={false} chunks={m.chunks} />
                </Stack>
              ))}
              <ToolCard
                item={{
                  kind: "tool",
                  key: "mob-tool-1",
                  id: "mob-tc-1",
                  toolName: "Bash",
                  toolKind: "execute",
                  title: "nix develop -c just check-compact",
                  status: "completed",
                  rawInput: { command: "nix develop -c just check-compact" },
                  content: [{ type: "content", content: { type: "text", text: "3238 pass, 0 fail · structure ok" } }],
                }}
                desktop={false}
                selected={false}
                onOpen={() => {}}
              />
            </>
          )}

          {initialMode === "explore" && !approvalDone && (
            <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2.5 }}>
              <Typography variant="subtitle2" fontWeight={750} sx={{ mb: 0.75 }}>
                Approve mobile handoff push?
              </Typography>
              <ApprovalChoiceButtons
                busy={false}
                busyChoice={null}
                choices={[
                  { id: "allow", label: "Allow once", reject: false, disabled: false, run: () => setApprovalDone(true) },
                  { id: "deny", label: "Deny", reject: true, disabled: false, run: () => setApprovalDone(true) },
                ]}
              />
            </Paper>
          )}
        </Stack>
      </Box>

      {/* Bottom Frosted Composer & Tasks Strip */}
      <Box
        sx={{
          borderTop: 1,
          borderColor: "divider",
          bgcolor: (theme) => alpha(theme.palette.background.paper, 0.92),
          backdropFilter: "blur(16px)",
          px: 1.25,
          py: 1,
        }}
      >
        <Stack spacing={0.75}>
          <BackgroundTasksBarView
            sessionId={activeSession.id}
            desktop={false}
            tasks={MOBILE_TASKS}
            onOpen={() => setOverlay("tasks")}
          />

          <SessionStatusBarView status={activeSession.status} crashDetail={null} crashKey={null} />

          <Paper
            variant="outlined"
            sx={{
              px: 1.25,
              py: 0.5,
              borderRadius: 3,
              display: "flex",
              alignItems: "center",
              gap: 0.75,
            }}
          >
            <InputBase
              fullWidth
              placeholder="Ask Matrix…"
              value={composer}
              onChange={(e) => setComposer(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  sendMessage();
                }
              }}
              sx={{ fontSize: "0.95rem" }}
            />

            <IconButton
              size="small"
              color="primary"
              aria-label="Send"
              disabled={!composer.trim()}
              onClick={sendMessage}
            >
              <Send fontSize="small" />
            </IconButton>
          </Paper>
        </Stack>
      </Box>

      {/* Mobile Overlays */}
      {!wideTablet && (
        <Sheet open={overlay === "sessions"} onClose={() => setOverlay("none")} title="Sessions">
          {sessionListContent}
        </Sheet>
      )}

      <Sheet open={overlay === "review"} onClose={() => setOverlay("none")} title="Code Review" wide>
        <Stack spacing={1.25} sx={{ p: 0.5 }}>
          <Stack direction="row" spacing={1} alignItems="center" justifyContent="space-between">
            <Box sx={{ flex: 1, minWidth: 0 }}>
              <ReviewContextButton
                label="Repository"
                title="cowboy"
                subtitle="hawk · feat/cowboy-ui-refactor-deep"
                statusColor="success.main"
                branch="feat/cowboy-ui-refactor-deep"
                changes={3}
                onOpen={() => {}}
              />
            </Box>
            <ReviewComparisonButton label="HEAD" disabled={false} onClick={() => {}} />
            <ReviewModeSwitcher mode={reviewMode} onChange={setReviewMode} />
          </Stack>
          <ReviewTabStrip
            tabs={reviewTabs}
            activeKey={activeReviewKey}
            onActivate={(tab) => setActiveReviewKey(reviewTabKey(tab))}
            onClose={(key) => setReviewTabs((prev) => prev.filter((t) => reviewTabKey(t) !== key))}
            onCloseOthers={(key) => setReviewTabs((prev) => prev.filter((t) => reviewTabKey(t) === key || t.pinned))}
            onCloseAll={() => setReviewTabs((prev) => prev.filter((t) => t.pinned))}
            onTogglePin={(key) =>
              setReviewTabs((prev) => prev.map((t) => (reviewTabKey(t) === key ? { ...t, pinned: !t.pinned } : t)))
            }
          />
          <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2, fontFamily: "monospace", fontSize: "0.78rem" }}>
            <Box sx={{ color: "error.main" }}>- web/src/store.ts (5,737 lines)</Box>
            <Box sx={{ color: "success.main" }}>+ web/src/store.ts (195 lines barrel)</Box>
            <Box sx={{ color: "success.main" }}>+ web/src/store/* (11 acyclic modules, all &lt;= 726L)</Box>
          </Paper>
          <ReviewDocumentFooter
            sessionId={activeSession.id}
            path="web/src/store.ts"
            checks={false}
            visible
            counts={{ added: 142, removed: 5684 }}
            hunkCount={3}
            hunkIndex={0}
            onPrevious={() => {}}
            onNext={() => {}}
            hasMore={false}
            loadingMore={false}
            loadMoreError={false}
            onLoadMore={() => {}}
            limited={false}
            diff
          />
        </Stack>
      </Sheet>

      <Sheet open={overlay === "settings"} onClose={() => setOverlay("none")} title="Mobile Settings" wide>
        <Stack spacing={2} sx={{ pb: 2 }}>
          <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2 }}>
            <Typography variant="subtitle2" fontWeight={750} sx={{ mb: 1 }}>
              Provider Quotas
            </Typography>
            <Stack spacing={1}>
              <ProviderQuotaStatusRow displayName="Claude Code" details="5h window · 34% used" activeTurn={false} desktop={false} />
              <ProviderQuotaStatusRow displayName="Codex" details="Weekly · 61% used" activeTurn={false} desktop={false} />
            </Stack>
          </Paper>
          <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2 }}>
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
          <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2 }}>
            <UsageLogsView
              dense
              filters={logFilters}
              draftFilters={draftFilters}
              filterOpen={logFilterOpen}
              logs={MOBILE_LOGS}
              nextCursor={null}
              loading={false}
              loadingMore={false}
              error={null}
              expandedId={expandedLogId}
              details={logDetails}
              copiedKey={null}
              onRefresh={() => {}}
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
              onCopy={() => {}}
            />
          </Paper>
        </Stack>
      </Sheet>

      <Sheet open={overlay === "tasks"} onClose={() => setOverlay("none")} title="Background Tasks & Approvals">
        <Stack spacing={1.5} sx={{ pb: 2 }}>
          {MOBILE_TASKS.map((t) => (
            <Paper key={t.key} variant="outlined" sx={{ p: 1.25, borderRadius: 2 }}>
              <Typography variant="body2" fontWeight={700}>{t.title}</Typography>
              <Typography variant="caption" color="text.secondary">{t.subtitle}</Typography>
            </Paper>
          ))}
        </Stack>
      </Sheet>

    </Box>
  );

  if (wideTablet) {
    return (
      <Box
        sx={{
          height: "100vh",
          minHeight: 740,
          display: "grid",
          gridTemplateColumns: "300px minmax(0, 1fr)",
          bgcolor: "background.default",
          overflow: "hidden",
        }}
      >
        <Box sx={{ borderRight: 1, borderColor: "divider", bgcolor: "background.paper", minHeight: 0 }}>
          {sessionListContent}
        </Box>
        {mainMobileColumn}
      </Box>
    );
  }

  return <Box sx={{ height: "100vh", minHeight: 760 }}>{mainMobileColumn}</Box>;
}

const meta = preview.meta({
  title: "Product/Matrix Mobile",
  parameters: { layout: "fullscreen" },
});

const IPHONE_PARAMS = {
  appleDevice: {
    defaults: {
      device: "iphone18Pro",
      orientation: "portrait",
      chrome: true,
      keyboard: false,
      theme: "dark",
    },
  },
};

export const IPhoneActiveChat = meta.story({
  name: "iPhone · Active Chat & Composer",
  parameters: IPHONE_PARAMS,
  render: () => <MatrixMobileProduct />,
});

export const IPhoneSessionsDrawer = meta.story({
  name: "iPhone · Sessions Drawer & Dock",
  parameters: IPHONE_PARAMS,
  render: () => <MatrixMobileProduct initialOverlay="sessions" />,
});

export const IPhoneCodeReview = meta.story({
  name: "iPhone · Bottom Code Review Workbench",
  parameters: IPHONE_PARAMS,
  render: () => <MatrixMobileProduct initialOverlay="review" />,
});

export const IPhoneExploreAndApprovals = meta.story({
  name: "iPhone · Explore Page View & Approvals",
  parameters: IPHONE_PARAMS,
  render: () => <MatrixMobileProduct initialMode="explore" />,
});

export const IPhoneSettingsAndLogs = meta.story({
  name: "iPhone · Settings, Quotas & Logs",
  parameters: IPHONE_PARAMS,
  render: () => <MatrixMobileProduct initialOverlay="settings" />,
});

export const IPadWideWorkspace = meta.story({
  name: "iPad · Landscape Split Workspace",
  parameters: {
    appleDevice: {
      defaults: {
        device: "ipadPro13",
        orientation: "landscape",
        chrome: true,
        keyboard: false,
        theme: "dark",
      },
    },
  },
  render: () => <MatrixMobileProduct wideTablet />,
});
