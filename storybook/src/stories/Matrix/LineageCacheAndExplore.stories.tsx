import React, { useState } from "react";
import { Box, Paper, Stack, Typography } from "@mui/material";
import preview from "../../../.storybook/preview";
import {
  BranchListBody,
  CallBadge,
  CallOutcomeBadge,
  DesktopPanel,
  LiveCacheWindowBox,
  PageTurnFooter,
  PromptCacheEfficiency,
  PromptCacheHeader,
  RecentTurnsDisclosure,
  StateChip,
  TrashItemDetails,
  VerdictChip,
  type SwitcherEntry,
} from "@cowboy/web/components";
import type { ManagedCallSummary } from "@cowboy/web/managedCalls";
import type { TrashRow } from "@cowboy/web/trashModel";
import type { SessionCacheMetricsResponse, TurnCacheFact } from "@cowboy/web/cacheMetricsApi";

const LINEAGE_ENTRIES: SwitcherEntry[] = [
  {
    key: "anc:s-root",
    section: "ancestor",
    sessionId: "s-root",
    title: "Initial Storybook 11 architecture evaluation",
    provider: "claude-code",
    kind: "fork",
    openable: true,
    hop: {
      depth: 1,
      session_id: "s-root",
      child_session_id: "s-current",
      edge_version: 1,
      segment_id: "seg-1",
      created_at_ms: Date.UTC(2026, 11, 1, 10, 0, 0),
      title: "Initial Storybook 11 architecture evaluation",
      provider: "claude-code",
      kind: "fork",
      before_seq: 184,
      parent_state: "live",
      history_state: "live",
    },
  },
  {
    key: "cur:s-current",
    section: "current",
    sessionId: "s-current",
    title: "Matrix UI componentization & pure-view refactor",
    provider: "codex",
    kind: "current",
    badge: "Current",
    openable: false,
  },
  {
    key: "br:s-child",
    section: "child",
    sessionId: "s-child",
    title: "Desktop status line & tab strip extraction",
    provider: "antigravity",
    kind: "fork",
    openable: true,
  },
  {
    key: "br:s-sibling",
    section: "sibling",
    sessionId: "s-sibling",
    title: "Archive: legacy HTML renderer spike",
    provider: "codex",
    kind: "replace",
    badge: "In Trash",
    openable: false,
  },
];

const SAMPLE_TURNS: TurnCacheFact[] = [
  {
    turn_end_seq: 102,
    occurred_at_ms: Date.UTC(2026, 11, 2, 0, 28, 0),
    model: "gpt-5.4",
    stop_reason: "end_turn",
    prompt_origin: "user",
    idle_gap_ms: 42_000,
    input_tokens: 48_200,
    cached_input_tokens: 44_900,
    cache_write_tokens: 1_200,
    uncached_input_tokens: 2_100,
    output_tokens: 1_450,
    cached_input_share: 0.931,
    renewed: false,
    compacted: false,
    telemetry_kind: "exact",
  } as unknown as TurnCacheFact,
  {
    turn_end_seq: 108,
    occurred_at_ms: Date.UTC(2026, 11, 2, 0, 31, 0),
    model: "gpt-5.4",
    stop_reason: "end_turn",
    prompt_origin: "user",
    idle_gap_ms: 180_000,
    input_tokens: 52_600,
    cached_input_tokens: 49_800,
    cache_write_tokens: 900,
    uncached_input_tokens: 1_900,
    output_tokens: 980,
    cached_input_share: 0.946,
    renewed: false,
    compacted: false,
    telemetry_kind: "exact",
  } as unknown as TurnCacheFact,
];

const SAMPLE_CACHE_METRICS = {
  session_id: "s-current",
  totals: {
    total_turns: 2,
    eligible_turns: 2,
    observed_cache_turns: 2,
    input_tokens: 100_800,
    cached_input_tokens: 94_700,
    cache_write_tokens: 2_100,
    uncached_input_tokens: 4_000,
    cached_input_share: 0.939,
    totals_saturated: false,
  },
  coverage: {
    backfill_complete: true,
    measured_turns: 2,
    total_turns: 2,
    has_missing_turns: false,
  },
  recent_turns: SAMPLE_TURNS,
} as unknown as SessionCacheMetricsResponse;

const SAMPLE_CALLS: ManagedCallSummary[] = [
  {
    call_id: "call-rev-1",
    request_id: "req-1",
    parent_session_id: "s-current",
    child_session_id: "s-child-1",
    provider: "codex",
    provider_version: "0.2.53",
    purpose: "review",
    title: "correctness · round 1",
    state: "running",
    cancel_requested: false,
    verdict: null,
    finding_count: undefined,
    placement: { machine_id: "hawk", cwd: "/srv/storage/fast0/cowboy" },
    runtime_machine_id: "hawk",
    input_revision: "22396d4ef81a",
    created_at_ms: Date.UTC(2026, 11, 2, 0, 30, 0),
    started_at_ms: Date.UTC(2026, 11, 2, 0, 30, 2),
    updated_at_ms: Date.UTC(2026, 11, 2, 0, 33, 0),
    labels: { risk: "routine" },
  } as unknown as ManagedCallSummary,
  {
    call_id: "call-rev-2",
    request_id: "req-2",
    parent_session_id: "s-current",
    child_session_id: "s-child-2",
    provider: "claude-code",
    provider_version: "2.1.0",
    purpose: "review",
    title: "architecture · round 1",
    state: "completed",
    cancel_requested: false,
    verdict: "needs-attention",
    finding_count: 2,
    placement: { machine_id: "hawk", cwd: "/srv/storage/fast0/cowboy" },
    runtime_machine_id: "hawk",
    input_revision: "22396d4ef81a",
    created_at_ms: Date.UTC(2026, 11, 2, 0, 12, 0),
    started_at_ms: Date.UTC(2026, 11, 2, 0, 12, 1),
    finished_at_ms: Date.UTC(2026, 11, 2, 0, 14, 15),
    updated_at_ms: Date.UTC(2026, 11, 2, 0, 14, 15),
    labels: { risk: "high" },
  } as unknown as ManagedCallSummary,
];

const SAMPLE_TRASH_ROW = {
  kind: "trash-session",
  key: "trash:session:s-old",
  id: "s-old",
  title: "Old spike: experimental canvas renderer",
  depth: 0,
  trashedAt: Date.UTC(2026, 11, 1, 18, 0, 0),
  origin: "Matrix / Experiments",
  session: {
    id: "s-old",
    title: "Old spike: experimental canvas renderer",
    provider: "codex",
    machine_id: "hawk",
    cwd: "/srv/storage/fast0/agent/worktrees/cowboy/spike",
    status: "exited",
  },
} as unknown as TrashRow;

function LineageCacheExploreDemo() {
  const [page, setPage] = useState(2);
  const [activeBranchIndex, setActiveBranchIndex] = useState(1);
  const [note, setNote] = useState("Click any branch, turn disclosure, or page navigation control");

  return (
    <Stack spacing={2.5} sx={{ p: 3, maxWidth: 960, mx: "auto" }}>
      <Stack direction={{ xs: "column", md: "row" }} spacing={2}>
        <Box sx={{ flex: 1, minWidth: 0 }}>
          <DesktopPanel
            label="Real Lineage Tree (BranchListBody)"
            description="Ancestor, current, child, and sibling session graph with peek and fork actions"
          >
            <Box sx={{ px: 1.5, pt: 1 }}>
              <BranchListBody
                sessionId="s-current"
                entries={LINEAGE_ENTRIES}
                loading={false}
                desktop
                activeIndex={activeBranchIndex}
                onSelectIndex={setActiveBranchIndex}
                onOpen={(entry) => setNote(`Opened branch ${entry.sessionId} (${entry.title})`)}
                onPeek={(hop) => setNote(`Peeking ancestor ${hop.session_id}`)}
                onNewFork={() => setNote("Started new fork from current session")}
              />
            </Box>
          </DesktopPanel>
        </Box>

        <Box sx={{ flex: 1, minWidth: 0 }}>
          <DesktopPanel
            label="Real Prompt Cache Primitives"
            description="Header badge, live cache TTL countdown box, efficiency breakdown, and expandable per-turn facts"
          >
            <Stack spacing={1.25} sx={{ px: 1.5, pt: 1 }}>
              <PromptCacheHeader
                badge={{
                  label: "Rollover 5m",
                  tone: "success",
                  paid: false,
                  provenance: "Default context rollover policy",
                  canJumpToDefaults: true,
                }}
                telemetry={{
                  label: "Exact",
                  tooltip: "Reported directly by provider usage telemetry.",
                }}
                readOnly={false}
                onNavigateToDefaults={() => setNote("Navigated to Rollover Defaults")}
              />
              <LiveCacheWindowBox
                windowState={{
                  kind: "rollover_window",
                  stateLabel: "Warm · 4m 18s left",
                  tone: "success",
                  progressPercent: 86,
                  timingLabel: "Idle 42s of 5m window",
                  thresholdSummary: "Context 52.6k / 20k threshold met",
                  thresholdMet: true,
                }}
              />
              <PromptCacheEfficiency
                data={SAMPLE_CACHE_METRICS}
                segments={[
                  { label: "Cached", value: 94_700, tone: "success" },
                  { label: "Written", value: 2_100, tone: "info" },
                  { label: "Uncached", value: 4_000, tone: "neutral" },
                ]}
                compact={false}
                syncPending={false}
              />
              <RecentTurnsDisclosure turns={SAMPLE_TURNS} />
            </Stack>
          </DesktopPanel>
        </Box>
      </Stack>

      <DesktopPanel
        label="Real Explore PageTurnFooter & Managed Call Badges"
        description="Page-view footer navigation (Desktop & Mobile), Managed Calls status/verdict badges, and TrashItemDetails"
      >
        <Stack spacing={2} sx={{ px: 1.5, pt: 1 }}>
          <Stack direction="row" spacing={1} alignItems="center" flexWrap="wrap" useFlexGap>
            <StateChip call={SAMPLE_CALLS[0]!} desktop />
            <CallOutcomeBadge call={SAMPLE_CALLS[1]!} />
            <VerdictChip verdict="needs-attention" findings={2} desktop />
            <CallBadge label="gpt-5.4 · high" color="default" />
            <CallBadge label="hawk" color="primary" />
          </Stack>
          <PageTurnFooter
            currentOrdinal={page}
            total={4}
            previousDisabled={page <= 1}
            nextDisabled={page >= 4}
            previousQuestion="Audit Matrix web/src monoliths and structure baseline"
            nextQuestion="Verify Storybook 11 builds and live Hawk Chrome stories"
            loadingPrevious={false}
            loadingNext={false}
            onPrevious={() => setPage((p) => Math.max(1, p - 1))}
            onNext={() => setPage((p) => Math.min(4, p + 1))}
            desktop
          />
          <Paper variant="outlined" sx={{ p: 1.5 }}>
            <TrashItemDetails
              row={SAMPLE_TRASH_ROW}
              deadline={Date.UTC(2026, 11, 31, 18, 0, 0)}
              now={Date.UTC(2026, 11, 2, 0, 35, 0)}
              parentTrashed={false}
              alone={null}
              liveSourceSession={false}
              busy={false}
              onOpenSession={() => setNote("Restore and open trashed session")}
              onRestoreAsDraft={() => setNote("Restore as draft")}
              onConfirmDelete={() => setNote("Confirm permanent deletion")}
            />
          </Paper>
          <Typography variant="caption" color="text.secondary">
            Interaction log: {note}
          </Typography>
        </Stack>
      </DesktopPanel>
    </Stack>
  );
}

const meta = preview.meta({
  title: "Matrix/Workbench/Lineage, Prompt Cache, Calls & Explore",
  component: LineageCacheExploreDemo,
  parameters: {
    layout: "fullscreen",
    appleDevice: {
      defaults: {
        device: "desktop",
      },
    },
  },
});

export const LineageCacheExplore = meta.story({});
