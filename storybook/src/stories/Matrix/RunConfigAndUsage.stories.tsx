import React, { useMemo, useState } from "react";
import { Box, Button, Chip, Stack, Typography } from "@mui/material";
import preview from "../../../.storybook/preview";
import {
  DesktopPanel,
  ProviderMark,
  ProviderQuotaStatusRow,
  RunConfigurationDialogView,
  ShortcutKeycap,
  UsageGroupedSegment,
} from "@cowboy/web/components";
import type { ConfigOption } from "@cowboy/web/protocol";
import {
  type RunConfigDraft,
  runConfigDraftChanges,
  runConfigDraftEdit,
  withRunConfigDraft,
} from "@cowboy/web/runConfigPresets";
import { currentOptionName } from "@cowboy/web/desktop/runConfigOptions";
import type { UsageAccountCard } from "@cowboy/web/usageAccounts";
import type { UsageWidgetGroup } from "@cowboy/web/usageWidget";
import { PROVIDER_MANIFESTS } from "../../fixtures/providers";

const INITIAL_OPTIONS: readonly ConfigOption[] = [
  {
    id: "model",
    name: "Model",
    category: "model",
    currentValue: "claude-opus-4-7",
    options: [
      { value: "claude-opus-4-7", name: "Claude Opus 4.7", description: "Deepest reasoning for complex refactors" },
      { value: "claude-sonnet-4-6", name: "Claude Sonnet 4.6", description: "Balanced speed & accuracy" },
      { value: "claude-haiku-4-5", name: "Claude Haiku 4.5", description: "Fastest turnaround" },
    ],
  },
  {
    id: "reasoning_effort",
    name: "Reasoning Effort",
    category: "thought_level",
    currentValue: "high",
    options: [
      { value: "low", name: "Low" },
      { value: "medium", name: "Medium" },
      { value: "high", name: "High" },
      { value: "xhigh", name: "Max" },
    ],
  },
  {
    id: "approval_mode",
    name: "Approval Policy",
    category: "mode",
    currentValue: "ask",
    options: [
      { value: "ask", name: "Ask on risky actions" },
      { value: "auto", name: "Auto-approve workspace edits" },
      { value: "strict", name: "Ask before every tool" },
    ],
  },
];

const DEMO_PRESETS = [
  {
    id: "deep-refactor",
    name: "Deep Refactor",
    isDefault: true,
    detail: "Opus 4.7 · Max effort",
    values: { model: "claude-opus-4-7", reasoning_effort: "xhigh" },
  },
  {
    id: "fast-loop",
    name: "Fast Loop",
    isDefault: false,
    detail: "Sonnet 4.6 · Medium effort",
    values: { model: "claude-sonnet-4-6", reasoning_effort: "medium" },
  },
] as const;

const FIXED_NOW = Date.UTC(2026, 11, 1, 13, 30, 0);

const ANTIGRAVITY_GROUPS: readonly UsageWidgetGroup[] = [
  {
    id: "gemini",
    label: "Gemini",
    binding: { periodLabel: "5h", remaining: 62, resetsAt: FIXED_NOW + 2 * 3600_000 },
    windows: [
      { periodLabel: "5h", remaining: 62, resetsAt: FIXED_NOW + 2 * 3600_000 },
      { periodLabel: "Weekly", remaining: 84, resetsAt: FIXED_NOW + 3 * 86400_000 },
    ],
  },
  {
    id: "claude",
    label: "Claude",
    binding: { periodLabel: "5h", remaining: 18, resetsAt: FIXED_NOW + 45 * 60_000 },
    windows: [
      { periodLabel: "5h", remaining: 18, resetsAt: FIXED_NOW + 45 * 60_000 },
      { periodLabel: "Weekly", remaining: 49, resetsAt: FIXED_NOW + 2 * 86400_000 },
    ],
  },
];

const DEMO_ACCOUNT = {
  id: "acct-antigravity-main",
  title: "Antigravity · Draven",
} as unknown as UsageAccountCard;

function RunConfigurationWorkbenchDemo() {
  const [open, setOpen] = useState(true);
  const [savedOptions, setSavedOptions] = useState<readonly ConfigOption[]>(INITIAL_OPTIONS);
  const [draft, setDraft] = useState<RunConfigDraft>({});
  const [discardArmed, setDiscardArmed] = useState(false);

  const draftOptions = useMemo(
    () => withRunConfigDraft(savedOptions, draft),
    [savedOptions, draft],
  );
  const draftChanges = useMemo(
    () => runConfigDraftChanges(savedOptions, draft),
    [savedOptions, draft],
  );
  const savedNames = useMemo(
    () =>
      new Map(
        draftChanges.map(({ configId }) => {
          const saved = savedOptions.find((o) => o.id === configId);
          return [configId, saved ? currentOptionName(saved) : ""] as const;
        }),
      ),
    [draftChanges, savedOptions],
  );

  const handleEdit = (id: string, value: string | boolean) => {
    setDraft((prev) => runConfigDraftEdit(prev, savedOptions, id, value));
    setDiscardArmed(false);
  };

  const handleApply = () => {
    setSavedOptions(draftOptions);
    setDraft({});
    setDiscardArmed(false);
  };

  const handleDiscard = () => {
    setDraft({});
    setDiscardArmed(false);
  };

  const handleClose = () => {
    if (draftChanges.length > 0 && !discardArmed) {
      setDiscardArmed(true);
      return;
    }
    setOpen(false);
  };

  return (
    <Box sx={{ p: 3, minHeight: "100dvh", bgcolor: "background.default" }}>
      <DesktopPanel
        label="Production RunConfigurationDialogView"
        description="Real 3-pane Agent · Tools · Context workbench with staged edits, (saved: ...) indicators, and keyboard footer"
        actions={
          <Button
            size="small"
            variant="contained"
            onClick={() => setOpen(true)}
            endIcon={<ShortcutKeycap keyLabel="R" variant="modal" onPrimary />}
          >
            Open Run Configuration
          </Button>
        }
      >
        <Stack direction="row" spacing={1} sx={{ px: 1.5, pt: 1.5, pb: 0.5 }} flexWrap="wrap" useFlexGap>
          {savedOptions.map((opt) => (
            <Chip
              key={opt.id}
              size="small"
              variant="outlined"
              label={`${opt.name}: ${currentOptionName(opt)}`}
              sx={{ fontFamily: "monospace" }}
            />
          ))}
        </Stack>
      </DesktopPanel>

      <RunConfigurationDialogView
        open={open}
        onClose={handleClose}
        dead={false}
        status="running"
        options={savedOptions}
        draftOptions={draftOptions}
        optionPresentations={new Map()}
        savedNames={savedNames}
        recommendedPresets={[...DEMO_PRESETS]}
        unsaved={draftChanges.length > 0}
        draftChangesCount={draftChanges.length}
        discardArmed={discardArmed}
        onEditConfig={handleEdit}
        onApply={handleApply}
        onDiscard={handleDiscard}
        toolsContent={
          <Stack spacing={1.25}>
            <Typography variant="body2" color="text.secondary">
              Managed MCP & workspace tools enabled for this session:
            </Typography>
            <Stack direction="row" spacing={0.75} flexWrap="wrap" useFlexGap>
              <Chip size="small" label="chrome-devtools" color="primary" variant="outlined" />
              <Chip size="small" label="ios-sim" color="primary" variant="outlined" />
              <Chip size="small" label="zion-memory" color="primary" variant="outlined" />
              <Chip size="small" label="cowboy-mcp" color="primary" variant="outlined" />
            </Stack>
          </Stack>
        }
        contextContent={
          <Stack spacing={1.25}>
            <Typography variant="body2" fontWeight={600}>
              hawk · /srv/storage/fast0/agent/worktrees/cowboy/storybook-11
            </Typography>
            <Typography variant="caption" color="text.secondary">
              Prompt cache warm (91% hit rate across last 8 turns). Isolated worktree branch
              `feat/cowboy-ui-refactor-phase1`.
            </Typography>
          </Stack>
        }
      />
    </Box>
  );
}

function UsageSegmentsDemo() {
  const [refreshing, setRefreshing] = useState(false);
  const [updatedLabel, setUpdatedLabel] = useState("2m ago");

  const handleRefresh = async () => {
    setRefreshing(true);
    await new Promise((r) => window.setTimeout(r, 400));
    setUpdatedLabel("just now");
    setRefreshing(false);
  };

  return (
    <Stack spacing={2} sx={{ p: 3, maxWidth: 820, mx: "auto" }}>
      <DesktopPanel
        label="Top-Bar UsageGroupedSegment"
        description="Real Antigravity multi-group quota matrix (5h & Weekly columns with attention colors)"
      >
        <Box sx={{ px: 1.5, pt: 1.5, pb: 1 }}>
          <UsageGroupedSegment
            groups={ANTIGRAVITY_GROUPS}
            kind="antigravity"
            account={DEMO_ACCOUNT}
            refreshing={refreshing}
            now={FIXED_NOW}
            label="Antigravity quotas"
            nameCell={
              <Stack direction="row" spacing={0.5} alignItems="center">
                <ProviderMark manifest={PROVIDER_MANIFESTS.antigravity} size={14} appearance="plain" />
                <Typography variant="caption" fontWeight={700}>
                  Antigravity
                </Typography>
              </Stack>
            }
            sx={{
              display: "inline-grid",
              px: 1.25,
              py: 0.75,
              borderRadius: 1.5,
              border: 1,
              borderColor: "divider",
              bgcolor: "background.default",
            }}
          />
        </Box>
      </DesktopPanel>

      <DesktopPanel
        label="ProviderQuotaStatusRow"
        description="Composer inline quota limit warning & refresh trigger"
      >
        <Stack spacing={1} sx={{ px: 1.5, pt: 1.5, pb: 0.5 }}>
          <ProviderQuotaStatusRow
            displayName="Claude Code"
            details={`5h window 82% used · resets in 45m · refreshed ${updatedLabel}`}
            activeTurn
            desktop
            refreshing={refreshing}
            refresh={handleRefresh}
          />
          <ProviderQuotaStatusRow
            displayName="Codex"
            details={`Weekly quota 94% used · refreshed ${updatedLabel}`}
            activeTurn={false}
            desktop
            refreshing={refreshing}
            refresh={handleRefresh}
          />
        </Stack>
      </DesktopPanel>
    </Stack>
  );
}

const meta = preview.meta({
  title: "Matrix/Desktop/Run Configuration & Usage",
  parameters: { layout: "fullscreen" },
});

export const RunConfigurationWorkbench = meta.story({
  name: "Run Configuration Workbench",
  parameters: {
    appleDevice: { defaults: { device: "desktop", chrome: false, theme: "dark" } },
  },
  render: () => <RunConfigurationWorkbenchDemo />,
});

export const UsageAndQuotas = meta.story({
  name: "Usage & Quotas",
  parameters: {
    appleDevice: { defaults: { device: "desktop", chrome: false, theme: "dark" } },
  },
  render: () => <UsageSegmentsDemo />,
});
