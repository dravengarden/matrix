import React, { useState } from "react";
import { Box, Button, Paper, Stack, Typography } from "@mui/material";
import preview from "../../../.storybook/preview";
import {
  AttachmentPreviews,
  DesktopPanel,
  DesktopSettingsChoice,
  DesktopSettingsRow,
  DesktopSettingsSectionTabs,
  DetailRow,
  FolderActivityBadges,
  InfoRow,
  LoadingState,
  MachineNpmUpdateButton,
  MovePickLabel,
  SessionStatusBarView,
} from "@cowboy/web/components";
import type { Attachment } from "@cowboy/web/attachments";

const SAMPLE_ATTACHMENTS: Attachment[] = [
  {
    id: "att-1",
    name: "architecture-diff.patch",
    mimeType: "text/x-diff",
    isImage: false,
    block: { type: "resource", resource: { uri: "file:///architecture-diff.patch", text: "" } },
  },
  {
    id: "att-2",
    name: "check-structure-report.json",
    mimeType: "application/json",
    isImage: false,
    block: { type: "resource", resource: { uri: "file:///check-structure-report.json", text: "" } },
  },
  {
    id: "att-3",
    name: "hawk-routing-trace.log",
    mimeType: "text/plain",
    isImage: false,
    block: { type: "resource", resource: { uri: "file:///hawk-routing-trace.log", text: "" } },
  },
];

const RECOVERABLE_STEP_FAILURE = `antigravity_step_failed:not_found_404: ${JSON.stringify({
  message: "Antigravity backend error (NOT_FOUND, HTTP 404).",
  errorKind: "provider_step_failed",
  cowboy: {
    antigravity_backend: { class: "ok", successes: 3, refusals: [] },
    antigravity_step_failure: { status: "NOT_FOUND", code: 404 },
  },
})}`;

function SettingsAndStatusDemo() {
  const [section, setSection] = useState<"agent" | "code">("agent");
  const [fontScale, setFontScale] = useState("65%");
  const [vimEnabled, setVimEnabled] = useState(true);
  const [updating, setUpdating] = useState(false);
  const [continuing, setContinuing] = useState(false);
  const [attachments, setAttachments] = useState(SAMPLE_ATTACHMENTS);

  return (
    <Stack spacing={2.5} sx={{ p: 3, maxWidth: 960, mx: "auto" }}>
      <DesktopPanel
        label="Real Desktop Settings Primitives"
        description="Shortcut-keyed settings rows, selectable choice tiles, section tabs, and touch-safe Machine update control"
        actions={<DesktopSettingsSectionTabs value={section} onChange={setSection} />}
      >
        <Stack spacing={1} sx={{ px: 1.5, pt: 1 }}>
          <DesktopSettingsRow
            shortcut="Z"
            label="Font size"
            description="Scale application text"
          >
            <Box sx={{ display: "grid", gridTemplateColumns: "repeat(4, minmax(0, 1fr))", gap: 0.75 }}>
              {["65%", "80%", "100%", "115%"].map((preset) => (
                <DesktopSettingsChoice
                  key={preset}
                  active={fontScale === preset}
                  onClick={() => setFontScale(preset)}
                  ariaLabel={`${preset} font size`}
                >
                  {preset}
                </DesktopSettingsChoice>
              ))}
            </Box>
          </DesktopSettingsRow>
          <DesktopSettingsRow
            shortcut="M"
            label="Vim keybindings"
            description="Modal editing in the composer"
          >
            <DesktopSettingsChoice
              active={vimEnabled}
              onClick={() => setVimEnabled((v) => !v)}
              ariaLabel="Toggle Vim keybindings"
            >
              {vimEnabled ? "On" : "Off"}
            </DesktopSettingsChoice>
          </DesktopSettingsRow>
          <Stack direction="row" spacing={1.5} alignItems="center" sx={{ px: 1.5, py: 0.5 }}>
            <Typography variant="caption" color="text.secondary">
              Machine update action:
            </Typography>
            <MachineNpmUpdateButton
              updating={updating}
              onUpdate={() => setUpdating((u) => !u)}
            />
          </Stack>
        </Stack>
      </DesktopPanel>

      <DesktopPanel
        label="Real SessionStatusBarView (All Non-Live States)"
        description="Pure presentational banner for interrupted, crashed, recoverable step failure, and asleep sessions"
      >
        <Stack spacing={1} sx={{ px: 1.5, pt: 1 }}>
          <Paper variant="outlined" sx={{ overflow: "hidden" }}>
            <SessionStatusBarView
              status="interrupted"
              crashDetail={null}
              crashKey={null}
            />
          </Paper>
          <Paper variant="outlined" sx={{ overflow: "hidden" }}>
            <SessionStatusBarView
              status="crashed"
              crashDetail={RECOVERABLE_STEP_FAILURE}
              crashKey="turn-42"
              recoverableLiveWorker
              recoveryEnabled
              continuing={continuing}
              onContinue={() => setContinuing((c) => !c)}
            />
          </Paper>
          <Paper variant="outlined" sx={{ overflow: "hidden" }}>
            <SessionStatusBarView
              status="crashed"
              crashDetail="Process terminated with exit code 137 (OOM killed by kernel)"
              crashKey={null}
            />
          </Paper>
          <Paper variant="outlined" sx={{ overflow: "hidden" }}>
            <SessionStatusBarView
              status="exited"
              crashDetail={null}
              crashKey={null}
            />
          </Paper>
        </Stack>
      </DesktopPanel>

      <Stack direction={{ xs: "column", md: "row" }} spacing={2}>
        <Box sx={{ flex: 1, minWidth: 0 }}>
          <DesktopPanel
            label="Shared InfoRow & DetailRow Primitives"
            description="Consolidated metadata rows shared across Session Info, Usage Details, and Managed Calls"
          >
            <Stack spacing={1} sx={{ px: 1.5, pt: 1 }}>
              <InfoRow k="Machine" v="hawk · linux x86_64" />
              <InfoRow k="Workspace" v="/srv/storage/fast0/agent/worktrees/cowboy/storybook-11" />
              <InfoRow k="Stored events" v="4,812 events · 1.4 MB" />
              <DetailRow label="Call ID" value="call-84b7f09a23c1" mono />
              <DetailRow label="Model / effort" value="gpt-5.4 · high" />
            </Stack>
          </DesktopPanel>
        </Box>

        <Box sx={{ flex: 1, minWidth: 0 }}>
          <DesktopPanel
            label="Sessions Chrome & Attachment Strip"
            description="FolderActivityBadges, MovePickLabel jump tokens, and staged AttachmentPreviews"
            actions={
              attachments.length < SAMPLE_ATTACHMENTS.length ? (
                <Button size="small" onClick={() => setAttachments(SAMPLE_ATTACHMENTS)}>
                  Restore
                </Button>
              ) : undefined
            }
          >
            <Stack spacing={1.5} sx={{ px: 1.5, pt: 1 }}>
              <Stack direction="row" spacing={1.5} alignItems="center" flexWrap="wrap" useFlexGap>
                <FolderActivityBadges activity={{ working: 2, attention: 1, live: 3 }} total={8} />
                <MovePickLabel label="AF" typed="A" />
                <MovePickLabel label="K" typed="" />
              </Stack>
              <AttachmentPreviews
                attachments={attachments}
                onRemove={(id) => setAttachments((prev) => prev.filter((a) => a.id !== id))}
                onOpen={() => undefined}
              />
              <LoadingState compact />
            </Stack>
          </DesktopPanel>
        </Box>
      </Stack>
    </Stack>
  );
}

const meta = preview.meta({
  title: "Matrix/Workbench/Settings, Status Banners & Shared Rows",
  component: SettingsAndStatusDemo,
  parameters: {
    layout: "fullscreen",
    appleDevice: {
      defaults: {
        device: "desktop",
      },
    },
  },
});

export const SettingsAndStatus = meta.story({});
