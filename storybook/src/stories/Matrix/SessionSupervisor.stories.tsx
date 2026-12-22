import React, { useState } from "react";
import { Box, Divider, Paper, Stack, Typography } from "@mui/material";
import preview from "../../../.storybook/preview";
import {
  SessionSupervisorNoticeView,
  SessionSupervisorToggleView,
  type SupervisorNoticeData,
  type SupervisorToggleState,
} from "../../../../web/src/components";

const FIXED_NOW = Date.UTC(2026, 11, 22, 12, 0, 0);

const CASE_1_NOTICE: SupervisorNoticeData = {
  caseKind: "session_quota_hold",
  causeId: "acct:acct-alpha:gemini",
  causeEpoch: `until:${FIXED_NOW + 45 * 60_000}`,
  accountId: "acct-alpha",
  providerId: "antigravity",
  quotaGroup: "gemini",
  reason: "Gemini quota hold active",
  resetAtMs: FIXED_NOW + 45 * 60_000,
  usableAgents: [
    { agentId: "ag-codex", name: "Codex Main", providerId: "codex", accountId: "acct-codex" },
    { agentId: "ag-claude", name: "Claude OVH", providerId: "claude-code", accountId: "acct-claude" },
  ],
  delegatedChildren: [],
};

const CASE_1_UNKNOWN_RESET: SupervisorNoticeData = {
  ...CASE_1_NOTICE,
  reason: "Claude 5h limit reached",
  providerId: "claude-code",
  resetAtMs: null,
  usableAgents: [],
};

const CASE_2_DELEGATED: SupervisorNoticeData = {
  caseKind: "delegated_quota_hold",
  causeId: "acct:acct-alpha:claude_gpt",
  causeEpoch: `until:${FIXED_NOW + 2 * 3_600_000}`,
  accountId: "acct-alpha",
  providerId: "antigravity",
  quotaGroup: "claude_gpt",
  reason: "Claude/GPT quota hold active",
  resetAtMs: FIXED_NOW + 2 * 3_600_000,
  usableAgents: [
    { agentId: "ag-codex", name: "Codex Main", providerId: "codex", accountId: "acct-codex" },
  ],
  delegatedChildren: [
    {
      childSessionId: "sess-child-1",
      childTitle: "Implement quota guard",
      promptId: "q-42",
      taskId: "task-quota",
      startedAtMs: FIXED_NOW - 14 * 60_000,
      waitingMs: 14 * 60_000,
      causeId: "acct:acct-alpha:claude_gpt",
      causeEpoch: `until:${FIXED_NOW + 2 * 3_600_000}`,
      accountId: "acct-alpha",
      providerId: "antigravity",
      quotaGroup: "claude_gpt",
      reason: "Claude/GPT quota hold active",
      resetAtMs: FIXED_NOW + 2 * 3_600_000,
    },
  ],
};

function ToggleGallery({ desktop }: { desktop: boolean }) {
  const [interactiveEnabled, setInteractiveEnabled] = useState(false);
  const states: Array<{ label: string; state: SupervisorToggleState; interactive?: boolean }> = [
    {
      label: "Interactive (off by default)",
      interactive: true,
      state: {
        globalEnabled: true,
        enabled: interactiveEnabled,
        eligible: true,
        status: interactiveEnabled ? "watching" : "off",
        packAvailable: true,
      },
    },
    {
      label: "Blocked on confirmed quota hold",
      state: {
        globalEnabled: true,
        enabled: true,
        eligible: true,
        status: "blocked",
        packAvailable: true,
      },
    },
    {
      label: "Globally disabled (sessions.supervisor_enabled = false)",
      state: {
        globalEnabled: false,
        enabled: false,
        eligible: true,
        status: "disabled_globally",
        packAvailable: true,
      },
    },
    {
      label: "Pack unavailable (graceful degradation)",
      state: {
        globalEnabled: true,
        enabled: true,
        eligible: true,
        status: "unavailable",
        packAvailable: false,
      },
    },
  ];

  return (
    <Box sx={{ p: 2, maxWidth: desktop ? 520 : 390, mx: "auto" }}>
      <Paper variant="outlined" sx={{ p: 2 }}>
        <Stack spacing={1.5} divider={<Divider />}>
          {states.map((entry) => (
            <Box key={entry.label}>
              <Typography variant="overline" color="text.secondary">
                {entry.label}
              </Typography>
              <SessionSupervisorToggleView
                state={entry.state}
                desktop={desktop}
                onChange={(next) => {
                  if (entry.interactive) setInteractiveEnabled(next);
                }}
              />
            </Box>
          ))}
        </Stack>
      </Paper>
    </Box>
  );
}

function NoticeGallery({ desktop }: { desktop: boolean }) {
  return (
    <Box sx={{ p: 2, maxWidth: desktop ? 760 : 390, mx: "auto" }}>
      <Stack spacing={2}>
        <Paper variant="outlined" sx={{ overflow: "hidden" }}>
          <Typography variant="overline" color="text.secondary" sx={{ px: 1.5, pt: 1, display: "block" }}>
            Case 1 · Confirmed quota hold with reset time and usable agents
          </Typography>
          <SessionSupervisorNoticeView notice={CASE_1_NOTICE} desktop={desktop} nowMs={FIXED_NOW} />
        </Paper>
        <Paper variant="outlined" sx={{ overflow: "hidden" }}>
          <Typography variant="overline" color="text.secondary" sx={{ px: 1.5, pt: 1, display: "block" }}>
            Case 1 · Unknown reset time and no other usable agents
          </Typography>
          <SessionSupervisorNoticeView
            notice={CASE_1_UNKNOWN_RESET}
            desktop={desktop}
            nowMs={FIXED_NOW}
          />
        </Paper>
        <Paper variant="outlined" sx={{ overflow: "hidden" }}>
          <Typography variant="overline" color="text.secondary" sx={{ px: 1.5, pt: 1, display: "block" }}>
            Case 2 · Delegated executor waiting 14m on confirmed quota hold
          </Typography>
          <SessionSupervisorNoticeView notice={CASE_2_DELEGATED} desktop={desktop} nowMs={FIXED_NOW} />
        </Paper>
      </Stack>
    </Box>
  );
}

const meta = preview.meta({
  title: "Matrix/SessionSupervisor",
  tags: ["autodocs"],
});

export const DesktopToggleStates = meta.story({
  render: () => <ToggleGallery desktop />,
});

export const PhoneToggleStates = meta.story({
  render: () => <ToggleGallery desktop={false} />,
});

export const DesktopQuotaHoldNotices = meta.story({
  render: () => <NoticeGallery desktop />,
});

export const PhoneQuotaHoldNotices = meta.story({
  render: () => <NoticeGallery desktop={false} />,
});
