import React, { useState } from "react";
import { Box, Paper, Stack, Typography } from "@mui/material";
import {
  ConversationEmptyState,
  ErrorDetails,
  MessageBubble,
  OutgoingDeliveryLineView,
  outgoingWait,
  PermissionCard,
  ProviderThoughtSteps,
  ScrollbackLoadingSkeleton,
  SegmentedTabs,
  ThinkingIndicator,
  TranscriptSkeleton,
  TurnFailureRecovery,
  type ConversationEmptyContext,
  type ConversationEmptyKind,
  type RenderItem,
} from "@cowboy/web/components";
import { PROVIDER_MANIFESTS } from "../../fixtures/providers";
import preview from "../../../.storybook/preview";

const DEMO_CONTEXT: ConversationEmptyContext = {
  provider: "claude-code",
  project: "cowboy",
  machine: "hawk",
  model: "Opus 4.6",
  reasoning: "High",
};

function EmptyAndLoadingShowcase(): React.JSX.Element {
  const [kind, setKind] = useState<ConversationEmptyKind>("ready");
  const [desktop, setDesktop] = useState(true);

  return (
    <Box sx={{ p: 3, maxWidth: 1080, mx: "auto" }}>
      <Stack spacing={3}>
        <Stack direction="row" spacing={1.5} alignItems="center" flexWrap="wrap" useFlexGap>
          <Typography variant="h6" fontWeight={750}>
            Conversation Empty & Loading States
          </Typography>
          <SegmentedTabs
            aria-label="Empty state mode"
            value={kind}
            onChange={(next) => setKind(next as ConversationEmptyKind)}
            options={[
              { value: "ready", label: "Ready" },
              { value: "preparing", label: "Preparing" },
              { value: "blocked", label: "Blocked" },
              { value: "cleared", label: "Cleared" },
            ]}
          />
          <SegmentedTabs
            aria-label="Density"
            value={desktop ? "desktop" : "mobile"}
            onChange={(next) => setDesktop(next === "desktop")}
            options={[
              { value: "desktop", label: "Desktop" },
              { value: "mobile", label: "Mobile" },
            ]}
          />
        </Stack>

        <Paper variant="outlined" sx={{ p: 3, borderRadius: 2.5, minHeight: 260, display: "flex", alignItems: "center", justifyContent: "center" }}>
          <ConversationEmptyState
            sessionId="demo-empty-sess"
            kind={kind}
            preparing={kind === "preparing"}
            crashDetail={
              kind === "blocked"
                ? "Worker exited before bootstrap: ANTHROPIC_API_KEY revoked or account session expired."
                : null
            }
            context={DEMO_CONTEXT}
            desktop={desktop}
          />
        </Paper>

        <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", md: "1fr 1fr" }, gap: 2 }}>
          <Paper variant="outlined" sx={{ p: 2, borderRadius: 2.5 }}>
            <Typography variant="overline" fontWeight={750} color="text.secondary">
              Initial Transcript Skeleton
            </Typography>
            <Box sx={{ mt: 1 }}>
              <TranscriptSkeleton desktop={desktop} provider="claude-code" />
            </Box>
          </Paper>

          <Stack spacing={2}>
            <Paper variant="outlined" sx={{ p: 2, borderRadius: 2.5 }}>
              <Typography variant="overline" fontWeight={750} color="text.secondary">
                Scrollback Backfill Skeleton (Loading & Failed Retry)
              </Typography>
              <Stack spacing={1.5} sx={{ mt: 1 }}>
                <ScrollbackLoadingSkeleton height={84} loading failed={false} onRetry={() => {}} />
                <ScrollbackLoadingSkeleton height={44} loading={false} failed onRetry={() => {}} />
              </Stack>
            </Paper>

            <Paper variant="outlined" sx={{ p: 2, borderRadius: 2.5 }}>
              <Typography variant="overline" fontWeight={750} color="text.secondary">
                Live Thinking & Waiting Indicators
              </Typography>
              <Stack spacing={1.5} sx={{ mt: 1 }}>
                <ThinkingIndicator provider="claude-code" activityKey="demo-think-1" />
                <ThinkingIndicator provider="codex" activityKey="demo-think-2" />
              </Stack>
            </Paper>
          </Stack>
        </Box>
      </Stack>
    </Box>
  );
}

const PENDING_PERMISSION_ITEM: Extract<RenderItem, { kind: "permission" }> = {
  kind: "permission",
  key: "perm-1",
  requestId: "req-101",
  requestKind: "permission",
  title: "Run `git push origin HEAD:main` in /srv/storage/fast0/agent/worktrees/cowboy",
  resolved: false,
  chosen: null,
  options: [
    { optionId: "allow_once", name: "Allow once", kind: "allow_once" },
    { optionId: "allow_always", name: "Always allow", kind: "allow_always" },
    { optionId: "reject_once", name: "Deny", kind: "reject_once" },
  ],
};

const RESOLVED_PERMISSION_ITEM: Extract<RenderItem, { kind: "permission" }> = {
  kind: "permission",
  key: "perm-2",
  requestId: "req-102",
  requestKind: "permission",
  title: "Write updated web/src/components/index.ts",
  resolved: true,
  chosen: "allow_once",
  options: [
    { optionId: "allow_once", name: "Allow once", kind: "allow_once" },
    { optionId: "reject_once", name: "Deny", kind: "reject_once" },
  ],
};

function RecoveryAndPermissionsShowcase(): React.JSX.Element {
  return (
    <Box sx={{ p: 3, maxWidth: 960, mx: "auto" }}>
      <Stack spacing={2.5}>
        <Typography variant="h6" fontWeight={750}>
          Turn Failure Recovery, Permission Cards & Provider Thought Steps
        </Typography>

        <Paper variant="outlined" sx={{ p: 2, borderRadius: 2.5 }}>
          <Typography variant="overline" fontWeight={750} color="text.secondary">
            Permission Cards (Pending & Resolved)
          </Typography>
          <Stack spacing={1.5} sx={{ mt: 1 }}>
            <PermissionCard item={PENDING_PERMISSION_ITEM} />
            <PermissionCard item={RESOLVED_PERMISSION_ITEM} />
          </Stack>
        </Paper>

        <Paper variant="outlined" sx={{ p: 2, borderRadius: 2.5 }}>
          <Typography variant="overline" fontWeight={750} color="text.secondary">
            Turn Failure & Crash Recovery
          </Typography>
          <Stack spacing={1.5} sx={{ mt: 1 }}>
            <TurnFailureRecovery
              itemKey="fail-1"
              detail="HTTP 429 rate_limit_error: Too many concurrent requests on claude-opus-4-6. Retry after 18s."
              sessionId="demo-recovery-sess"
              status="interrupted"
              provider="claude-code"
            />
            <ErrorDetails detail={"RPC -32001: Worker transport closed unexpectedly\n  at SocketHost::read_frame (src/worker/transport.rs:214)\n  session_id=sess-1796085530043 epoch=4"} />
          </Stack>
        </Paper>

        <Paper variant="outlined" sx={{ p: 2, borderRadius: 2.5 }}>
          <Typography variant="overline" fontWeight={750} color="text.secondary">
            Provider Thought Steps
          </Typography>
          <Box sx={{ mt: 1 }}>
            <ProviderThoughtSteps
              provider="claude-code"
              manifest={PROVIDER_MANIFESTS.claudeCode}
              sections={[
                "Checked module layer graph: all 11 store/* modules form a strict topological DAG with 0 new cycles.",
                "Verified tools/check-structure.ts reports 0 web/ file entries and 0 web/ hooks entries above limits.",
                "Preparing Storybook 11 full-product presets for Matrix Desktop and Mobile.",
              ]}
              streaming={false}
            />
          </Box>
        </Paper>
      </Stack>
    </Box>
  );
}

const REFUSED_WAIT = outgoingWait(
  {
    status: "exited",
    machine_id: "local",
    resource_wait: "an earlier worker of this session still runs on another Provider release",
    resource_wait_action: "reload",
  },
  [],
);

function RefusedStartShowcase({ desktop }: { desktop: boolean }): React.JSX.Element {
  return (
    <Stack spacing={0.5} alignItems="flex-end" sx={{ p: 2, maxWidth: desktop ? 860 : 520, mx: "auto" }}>
      <MessageBubble
        role="user"
        provider="claude-code"
        desktop={desktop}
        chunks={[{ type: "text", text: "Continue with the next step of the plan." }]}
      />
      <OutgoingDeliveryLineView
        label={REFUSED_WAIT.label}
        tone={REFUSED_WAIT.tone}
        desktop={desktop}
        onReload={() => undefined}
        onCancel={async () => undefined}
      />
    </Stack>
  );
}

const meta = preview.meta({
  title: "Matrix/Transcript/Empty States, Loading & Recovery",
  parameters: { layout: "fullscreen" },
});

export const EmptyAndLoadingStates = meta.story({
  name: "Empty States & Loading Skeletons",
  render: () => <EmptyAndLoadingShowcase />,
});

export const RecoveryAndPermissions = meta.story({
  name: "Recovery, Crash Details & Permissions",
  render: () => <RecoveryAndPermissionsShowcase />,
});

export const RefusedStartPhone = meta.story({
  name: "Queued Message, Start Refused (Phone)",
  render: () => <RefusedStartShowcase desktop={false} />,
});

export const RefusedStartDesktop = meta.story({
  name: "Queued Message, Start Refused (Desktop)",
  render: () => <RefusedStartShowcase desktop />,
  parameters: { appleDevice: { defaults: { device: "reset" } } },
});
