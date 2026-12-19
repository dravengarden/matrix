import React, { useState } from "react";
import {
  Box,
  Button,
  FormControlLabel,
  MenuItem,
  Paper,
  Stack,
  Switch,
  TextField,
  Typography,
} from "@mui/material";
import { TuneRounded } from "@mui/icons-material";
import preview from "../../../.storybook/preview";
import {
  DesktopModal,
  DesktopModalBody,
  DesktopModalFooter,
  DesktopShortcutBar,
  InfoRow,
  ProviderMark,
  SegmentedTabs,
  ShortcutKeycap,
  type DesktopShortcutGroup,
  type ShortcutKeycapAvailability,
  type ShortcutKeycapVariant,
} from "@cowboy/web/components";
import { PROVIDER_MANIFESTS } from "../../fixtures/providers";

const VARIANTS: readonly ShortcutKeycapVariant[] = ["default", "global", "context", "modal"];
const STATES: readonly ShortcutKeycapAvailability[] = ["inactive", "available", "active"];

const DEMO_SHORTCUT_GROUPS: readonly DesktopShortcutGroup[] = [
  {
    label: "Navigate",
    slots: [
      { shortcut: "j", label: "Next", availability: "available" },
      { shortcut: "k", label: "Prev", availability: "available" },
      { shortcut: "l", label: "Open", availability: "active" },
    ],
  },
  {
    label: "Prompt",
    slots: [
      { shortcut: "Mod+Enter", label: "Send", availability: "available" },
      { shortcut: "Mod+Shift+.", label: "Compact", availability: "inactive" },
      { shortcut: "Mod+.", label: "Stop", availability: "available" },
    ],
  },
  {
    label: "Leader",
    slots: [
      { shortcut: "Space", label: "Leader", availability: "active" },
      { shortcut: "Mod+Shift+P", label: "Palette", availability: "available" },
      { shortcut: "Mod+/", label: "Help", availability: "available" },
    ],
  },
];

const MODEL_OPTIONS = [
  { value: "claude-opus-4-7", label: "Claude Opus 4.7 · Deep reasoning" },
  { value: "claude-sonnet-4-6", label: "Claude Sonnet 4.6 · Balanced" },
  { value: "claude-haiku-4-5", label: "Claude Haiku 4.5 · Fast" },
] as const;

const EFFORT_OPTIONS = [
  { value: "low", label: "Low" },
  { value: "medium", label: "Medium" },
  { value: "high", label: "High" },
  { value: "xhigh", label: "Max" },
];

function DesktopShortcutGrammarShowcase() {
  const [modalOpen, setModalOpen] = useState(false);
  const [model, setModel] = useState<string>("claude-opus-4-7");
  const [effort, setEffort] = useState<string>("high");
  const [autoApproveEdits, setAutoApproveEdits] = useState(true);
  const [appliedSummary, setAppliedSummary] = useState("claude-opus-4-7 · high effort");

  return (
    <Box
      sx={{
        minHeight: "100vh",
        display: "flex",
        flexDirection: "column",
        justifyContent: "space-between",
      }}
    >
      <Box sx={{ p: 3, maxWidth: 920, mx: "auto", width: "100%", display: "grid", gap: 2.5 }}>
        <Box>
          <Typography variant="h6" fontWeight={700}>
            Matrix Desktop Always-Visible Shortcut Grammar
          </Typography>
          <Typography variant="body2" color="text.secondary">
            Shared ShortcutKeycap grammar across global chrome, focused regions, and modal actions.
          </Typography>
        </Box>

        <Paper variant="outlined" sx={{ p: 2, borderRadius: 2 }}>
          <Typography variant="overline" color="text.secondary">
            ShortcutKeycap Matrix (4 Variants × 3 Live Availability States)
          </Typography>
          <Box sx={{ mt: 1.5, display: "grid", gap: 1.5 }}>
            {VARIANTS.map((variant) => (
              <Stack
                key={variant}
                direction="row"
                alignItems="center"
                spacing={2}
                sx={{ py: 0.5, borderBottom: 1, borderColor: "divider" }}
              >
                <Typography variant="caption" sx={{ width: 76, fontFamily: "monospace" }}>
                  {variant}
                </Typography>
                {STATES.map((availability) => (
                  <Stack key={availability} direction="row" alignItems="center" spacing={0.75}>
                    <ShortcutKeycap
                      keyLabel="SPC"
                      variant={variant}
                      availability={availability}
                    />
                    <ShortcutKeycap
                      keyLabel="T"
                      variant={variant}
                      availability={availability}
                    />
                    <ShortcutKeycap
                      keyLabel="Enter"
                      variant={variant}
                      availability={availability}
                    />
                    <Typography variant="caption" color="text.secondary" sx={{ mr: 1 }}>
                      {availability}
                    </Typography>
                  </Stack>
                ))}
              </Stack>
            ))}
          </Box>
        </Paper>

        <Paper variant="outlined" sx={{ p: 2, borderRadius: 2 }}>
          <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={2}>
            <Box>
              <Typography variant="subtitle2" fontWeight={600}>
                Run Configuration Dialog
              </Typography>
              <Typography variant="caption" color="text.secondary">
                Active: {appliedSummary} · {autoApproveEdits ? "auto-approve workspace edits" : "ask before edits"}
              </Typography>
            </Box>
            <Button
              variant="contained"
              size="small"
              disableElevation
              onClick={() => setModalOpen(true)}
              endIcon={<ShortcutKeycap keyLabel="R" variant="modal" onPrimary />}
              sx={{ textTransform: "none", fontWeight: 600 }}
            >
              Open Run Configuration
            </Button>
          </Stack>
        </Paper>

        <DesktopModal
          open={modalOpen}
          onClose={() => setModalOpen(false)}
          title="Run Configuration"
          description="hawk · claude-code · isolated worktree"
          icon={<TuneRounded fontSize="small" color="primary" />}
          width={560}
          footer={
            <DesktopModalFooter
              leading={
                <Stack direction="row" spacing={0.75} alignItems="center">
                  <ProviderMark manifest={PROVIDER_MANIFESTS.claudeCode} size={14} />
                  <Typography variant="caption" color="text.secondary" noWrap>
                    Applies cleanly on next turn
                  </Typography>
                </Stack>
              }
            >
              <Button
                size="small"
                color="inherit"
                onClick={() => setModalOpen(false)}
                endIcon={<ShortcutKeycap keyLabel="Esc" variant="modal" />}
                sx={{ textTransform: "none", fontWeight: 600 }}
              >
                Cancel
              </Button>
              <Button
                size="small"
                variant="contained"
                disableElevation
                onClick={() => {
                  setAppliedSummary(`${model} · ${effort} effort`);
                  setModalOpen(false);
                }}
                endIcon={<ShortcutKeycap keyLabel="Enter" variant="modal" onPrimary />}
                sx={{ textTransform: "none", fontWeight: 600 }}
              >
                Apply &amp; Reload
              </Button>
            </DesktopModalFooter>
          }
        >
          <DesktopModalBody>
            <Stack spacing={2}>
              <TextField
                select
                size="small"
                label="Model"
                value={model}
                onChange={(event) => setModel(event.target.value)}
                fullWidth
              >
                {MODEL_OPTIONS.map((opt) => (
                  <MenuItem key={opt.value} value={opt.value}>
                    {opt.label}
                  </MenuItem>
                ))}
              </TextField>

              <Box>
                <Typography
                  variant="caption"
                  color="text.secondary"
                  sx={{ display: "block", mb: 0.75, fontWeight: 600 }}
                >
                  Reasoning effort
                </Typography>
                <SegmentedTabs
                  value={effort}
                  options={EFFORT_OPTIONS}
                  onChange={setEffort}
                  aria-label="Reasoning effort"
                />
              </Box>

              <Paper variant="outlined" sx={{ px: 1.5, py: 1, borderRadius: 1.5 }}>
                <Stack spacing={0.75}>
                  <InfoRow k="Machine" v="hawk (NixOS · local worktree)" />
                  <InfoRow k="Workspace" v="/srv/storage/fast0/agent/worktrees/cowboy/storybook-11" />
                </Stack>
              </Paper>

              <FormControlLabel
                control={
                  <Switch
                    size="small"
                    checked={autoApproveEdits}
                    onChange={(_, checked) => setAutoApproveEdits(checked)}
                  />
                }
                label={
                  <Typography variant="body2">
                    Auto-approve workspace file edits inside this worktree
                  </Typography>
                }
              />
            </Stack>
          </DesktopModalBody>
        </DesktopModal>
      </Box>

      <DesktopShortcutBar groups={DEMO_SHORTCUT_GROUPS} sticky />
    </Box>
  );
}

const meta = preview.meta({
  title: "Matrix/Desktop/Shortcuts & Modal",
  component: DesktopShortcutGrammarShowcase,
  tags: ["autodocs"],
});

export default meta;

export const Default = meta.story({
  name: "Default",
  parameters: {
    appleDevice: {
      defaults: {
        device: "desktop",
        orientation: "landscape",
        chrome: false,
        theme: "dark",
      },
    },
  },
});
