import React, { useState } from "react";
import { Box, Button, Paper, Stack, Typography } from "@mui/material";
import { AttachFile, AutoAwesome, FormatBold, Send } from "@mui/icons-material";
import preview from "../../../.storybook/preview";
import {
  DesktopLeaderMenuView,
  DesktopPanel,
  DesktopPromptBufferBar,
  MobileComposerAccessoryButton,
  MobileComposerAccessoryDock,
  MobileDecisionActions,
  ProviderMark,
  SegmentedTabs,
  SessionActionBadgeView,
  SessionCacheSparkline,
  SessionMachineBadge,
  SessionObligationBadgeView,
  SessionRowTitleView,
} from "@cowboy/web/components";
import type { SessionMeta } from "@cowboy/web/protocol";
import type { TurnCacheFact } from "@cowboy/web/cacheMetricsApi";
import { PROVIDER_MANIFESTS } from "../../fixtures/providers";

const DEMO_SESSIONS: readonly (SessionMeta & {
  providerKey: "antigravity" | "claudeCode" | "codex";
  runningCalls: number;
  pendingOffline: number;
  uncached: boolean;
  actionLabel: string | null;
})[] = [
  {
    id: "sess-1",
    provider: "antigravity",
    cwd: "/srv/storage/fast0/agent/worktrees/cowboy/storybook-11",
    workspace_name: "cowboy",
    title: "Storybook 11 Matrix UI Refactor",
    status: "busy",
    machine_id: "hawk",
    execution_binding: { machine_id: "hawk", machine_name: "hawk", remote: false },
    providerKey: "antigravity",
    runningCalls: 2,
    pendingOffline: 0,
    uncached: false,
    actionLabel: null,
  },
  {
    id: "sess-2",
    provider: "claude-code",
    cwd: "/srv/storage/fast0/agent/worktrees/cardea/passkey",
    workspace_name: "cardea",
    title: "Cardea iOS Passkey Prewarm",
    status: "running",
    machine_id: "macbook-air",
    execution_binding: { machine_id: "macbook-air", machine_name: "macbook-air", remote: true },
    providerKey: "claudeCode",
    runningCalls: 0,
    pendingOffline: 1,
    uncached: false,
    actionLabel: "1 approval",
  },
  {
    id: "sess-3",
    provider: "codex",
    cwd: "/srv/storage/fast0/agent/worktrees/stormbird/mtu",
    workspace_name: "stormbird",
    title: "Stormbird Tailnet Overlay Probe",
    status: "crashed",
    machine_id: "sparrow",
    execution_binding: { machine_id: "sparrow", machine_name: "sparrow", remote: true, online: false },
    providerKey: "codex",
    runningCalls: 0,
    pendingOffline: 0,
    uncached: true,
    actionLabel: null,
  },
];

const DEMO_CACHE_TURNS: readonly TurnCacheFact[] = [
  { turn_end_seq: 1, occurred_at_ms: 1796100000000, model: "claude-opus-4-7", stop_reason: "end_turn", prompt_origin: "owner", idle_gap_ms: null, renewed: false, compacted: false, usage_observed: true, inclusive_input_tokens: 42000, cached_read_tokens: 34000, cache_write_tokens: 6000, uncached_input_tokens: 2000, other_uncached_input_tokens: 0, output_tokens: 900, reasoning_tokens: 400, cached_input_share: 0.81, accounting_source: "provider" },
  { turn_end_seq: 2, occurred_at_ms: 1796100060000, model: "claude-opus-4-7", stop_reason: "end_turn", prompt_origin: "owner", idle_gap_ms: 45000, renewed: false, compacted: false, usage_observed: true, inclusive_input_tokens: 48000, cached_read_tokens: 44000, cache_write_tokens: 2500, uncached_input_tokens: 1500, other_uncached_input_tokens: 0, output_tokens: 1100, reasoning_tokens: 500, cached_input_share: 0.92, accounting_source: "provider" },
  { turn_end_seq: 3, occurred_at_ms: 1796100120000, model: "claude-opus-4-7", stop_reason: "end_turn", prompt_origin: "owner", idle_gap_ms: 30000, renewed: false, compacted: false, usage_observed: true, inclusive_input_tokens: 55000, cached_read_tokens: 52000, cache_write_tokens: 2000, uncached_input_tokens: 1000, other_uncached_input_tokens: 0, output_tokens: 800, reasoning_tokens: 350, cached_input_share: 0.95, accounting_source: "provider" },
  { turn_end_seq: 4, occurred_at_ms: 1796100900000, model: "claude-opus-4-7", stop_reason: "end_turn", prompt_origin: "owner", idle_gap_ms: 780000, renewed: true, compacted: false, usage_observed: true, inclusive_input_tokens: 58000, cached_read_tokens: 24000, cache_write_tokens: 31000, uncached_input_tokens: 3000, other_uncached_input_tokens: 0, output_tokens: 720, reasoning_tokens: 280, cached_input_share: 0.41, accounting_source: "provider" },
  { turn_end_seq: 5, occurred_at_ms: 1796100960000, model: "claude-opus-4-7", stop_reason: "end_turn", prompt_origin: "owner", idle_gap_ms: 40000, renewed: false, compacted: false, usage_observed: true, inclusive_input_tokens: 61000, cached_read_tokens: 57500, cache_write_tokens: 2400, uncached_input_tokens: 1100, other_uncached_input_tokens: 0, output_tokens: 950, reasoning_tokens: 410, cached_input_share: 0.94, accounting_source: "provider" },
];

function SessionsAndWorkbenchDemo() {
  const [bufferKind, setBufferKind] = useState<"queued" | "draft" | "scheduled">("queued");
  const [tab, setTab] = useState<"agent" | "review" | "files">("agent");
  const [showLeader, setShowLeader] = useState(false);
  const [note, setNote] = useState("Click any real Matrix primitive below");

  return (
    <Stack spacing={2.5} sx={{ p: 3, maxWidth: 920, mx: "auto" }}>
      <Typography variant="caption" color="primary.main" fontWeight={600}>
        {note}
      </Typography>

      <DesktopPanel
        label="Real Session Row Primitives"
        description="SessionRowTitleView (StatusDot + ProviderMark + SessionCallsBadgeView + SessionCacheGlyphView) + SessionMachineBadge + SessionActionBadgeView + SessionObligationBadgeView"
      >
        <Stack spacing={1} sx={{ px: 1.5, pt: 1 }}>
          {DEMO_SESSIONS.map((s) => (
            <Paper
              key={s.id}
              variant="outlined"
              onClick={() => setNote(`Selected session: ${s.title}`)}
              sx={{ p: 1.25, cursor: "pointer", "&:hover": { borderColor: "primary.main" } }}
            >
              <SessionRowTitleView
                session={s}
                providerIcon={
                  <ProviderMark manifest={PROVIDER_MANIFESTS[s.providerKey]} size={16} appearance="plain" />
                }
                runningCalls={s.runningCalls}
                uncached={s.uncached}
              />
              <Stack direction="row" spacing={0.75} alignItems="center" sx={{ mt: 0.5 }} flexWrap="wrap" useFlexGap>
                <Typography variant="caption" color="text.secondary">
                  {s.workspace_name}
                </Typography>
                <SessionMachineBadge
                  session={s}
                  compact
                  onInfo={() => setNote(`Machine info: ${s.machine_id}`)}
                />
                <SessionActionBadgeView label={s.actionLabel} />
                <SessionObligationBadgeView pending={s.pendingOffline} />
              </Stack>
            </Paper>
          ))}
        </Stack>
      </DesktopPanel>

      <DesktopPanel
        label="SessionCacheSparkline & SegmentedTabs"
        description="Chronological turn-by-turn prompt cache hit sparkline + touch/desktop segmented switcher"
      >
        <Stack spacing={1.5} sx={{ px: 1.5, pt: 1.25 }}>
          <SessionCacheSparkline turns={DEMO_CACHE_TURNS} />
          <SegmentedTabs
            aria-label="Workspace mode"
            value={tab}
            onChange={(next) => {
              setTab(next as "agent" | "review" | "files");
              setNote(`Switched SegmentedTabs to ${next}`);
            }}
            options={[
              { value: "agent", label: "Agent" },
              { value: "review", label: "Review (12)" },
              { value: "files", label: "Files" },
            ]}
          />
        </Stack>
      </DesktopPanel>

      <DesktopPanel
        label="DesktopPromptBufferBar & DesktopLeaderMenuView"
        description="Real queued/draft/scheduled buffer editing header and floating Space which-key menu"
        actions={
          <Button size="small" variant="outlined" onClick={() => setShowLeader((v) => !v)}>
            {showLeader ? "Hide Leader Menu" : "Show DesktopLeaderMenuView"}
          </Button>
        }
      >
        <Stack spacing={1.25} sx={{ px: 1.5, pt: 1.25 }}>
          <SegmentedTabs
            aria-label="Buffer kind"
            value={bufferKind}
            onChange={(next) => setBufferKind(next as "queued" | "draft" | "scheduled")}
            options={[
              { value: "queued", label: "Queued (Held)" },
              { value: "draft", label: "Draft" },
              { value: "scheduled", label: "Scheduled" },
            ]}
          />
          <DesktopPromptBufferBar
            kind={bufferKind}
            index={0}
            total={2}
            dirty={bufferKind === "queued"}
            saving={false}
            savedLabel={bufferKind === "draft" ? "Saved 14:22" : "Tomorrow 09:00"}
            holdStatus="confirmed"
            scheduleLabel="Tomorrow 09:00"
            flashHint={null}
            onBack={() => setNote("Prompt buffer: Back")}
            onDiscard={() => setNote("Prompt buffer: Discard")}
            onDemoteToDraft={bufferKind === "queued" ? () => setNote("Demoted queued item to draft") : undefined}
            onMoveToSession={() => setNote("Move draft to another session")}
          />
        </Stack>
      </DesktopPanel>

      <DesktopPanel
        label="MobileComposerAccessoryDock & MobileDecisionActions"
        description="Real mobile bottom accessory bar and touch-safe decision buttons (>=44px targets)"
      >
        <Stack spacing={1.5} sx={{ px: 1.5, pt: 1.25 }}>
          <MobileComposerAccessoryDock
            mode="insert"
            formatActions={
              <MobileComposerAccessoryButton
                title="Format bold"
                onClick={() => setNote("Mobile accessory: Bold")}
              >
                <FormatBold fontSize="small" />
              </MobileComposerAccessoryButton>
            }
            utilityActions={
              <>
                <MobileComposerAccessoryButton
                  title="Attach file"
                  onClick={() => setNote("Mobile accessory: Attach")}
                >
                  <AttachFile fontSize="small" />
                </MobileComposerAccessoryButton>
                <MobileComposerAccessoryButton
                  title="Run config"
                  onClick={() => setNote("Mobile accessory: Config")}
                >
                  <AutoAwesome fontSize="small" />
                </MobileComposerAccessoryButton>
              </>
            }
            fixedAction={
              <MobileComposerAccessoryButton
                title="Attach"
                onClick={() => setNote("Mobile accessory: Fixed slot")}
              >
                <AttachFile fontSize="small" />
              </MobileComposerAccessoryButton>
            }
            primaryLabel="Send"
            primaryDisabled={false}
            onPrimary={() => setNote("Mobile accessory: Primary Send")}
            primaryIcon={<Send fontSize="small" />}
          />
          <MobileDecisionActions
            confirmLabel="Apply Changes"
            onConfirm={() => setNote("MobileDecisionActions: Apply")}
            cancelLabel="Cancel"
            onCancel={() => setNote("MobileDecisionActions: Cancel")}
          />
        </Stack>
      </DesktopPanel>

      {showLeader && (
        <DesktopLeaderMenuView
          compact
          title="Leader"
          groups={[
            {
              label: "Here",
              highlight: true,
              entries: [
                { key: "r", keyLabel: "R", title: "Run configuration", enabled: true, onRun: () => { setShowLeader(false); setNote("Leader → Run configuration"); } },
                { key: "g", keyLabel: "G", title: "Background tasks", enabled: true, onRun: () => { setShowLeader(false); setNote("Leader → Background tasks"); } },
                { key: "d", keyLabel: "D", title: "Save draft", enabled: true, onRun: () => { setShowLeader(false); setNote("Leader → Save draft"); } },
              ],
            },
            {
              label: "Navigate",
              entries: [
                { key: "n", keyLabel: "N", title: "New session", enabled: true, onRun: () => { setShowLeader(false); setNote("Leader → New session"); } },
                { key: "v", keyLabel: "V", title: "Code review …", enabled: true, onRun: () => { setShowLeader(false); setNote("Leader → Code review"); } },
              ],
            },
          ]}
        />
      )}
    </Stack>
  );
}

const meta = preview.meta({
  title: "Matrix/Workbench/Sessions, Buffers & Accessories",
  parameters: { layout: "fullscreen" },
});

export const Default = meta.story({
  name: "Default",
  parameters: {
    appleDevice: { defaults: { device: "desktop", chrome: false, theme: "dark" } },
  },
  render: () => <SessionsAndWorkbenchDemo />,
});
