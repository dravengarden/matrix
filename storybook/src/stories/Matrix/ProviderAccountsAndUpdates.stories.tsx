import React, { useState } from "react";
import { Button, Paper, Stack, Typography } from "@mui/material";
import preview from "../../../.storybook/preview";
import {
  DesktopPanel,
  ProviderAccountIdentity,
  ProviderAccountStatus,
  ProviderAccountSwitch,
  ProviderUpdateCard,
  providerAccountCardSx,
} from "@cowboy/web/components";
import type { SessionMeta } from "@cowboy/web/protocol";
import { PROVIDER_MANIFESTS } from "../../fixtures/providers";

const DEMO_UPDATE_SESSION: SessionMeta = {
  id: "sess-update-1",
  provider: "claude-code",
  provider_version: "3.20.94",
  cwd: "/srv/storage/fast0/agent/worktrees/cowboy/storybook-11",
  workspace_name: "cowboy",
  title: "Storybook 11 Matrix Pilot",
  status: "busy",
  provider_update_available: {
    version: "3.20.96",
    digest: "sha256:demo-target",
    when_idle: false,
  },
};

function ProviderAccountsDemo() {
  const [note, setNote] = useState("Real ProviderAccountIdentity, ProviderAccountSwitch & ProviderUpdateCard");

  return (
    <Stack spacing={2.5} sx={{ p: 3, maxWidth: 820, mx: "auto" }}>
      <Typography variant="caption" color="primary.main" fontWeight={600}>
        {note}
      </Typography>

      <DesktopPanel
        label="ProviderAccountIdentity & ProviderAccountStatus"
        description="Single-provider subscription card and shared multi-provider credential card"
      >
        <Stack spacing={1.25} sx={{ px: 1.5, pt: 1.25 }}>
          <Paper variant="outlined" sx={providerAccountCardSx}>
            <ProviderAccountIdentity
              manifests={[PROVIDER_MANIFESTS.claudeCode]}
              title="Claude Code · Max Subscription"
              summary="OAuth credential synced across hawk & macbook-air"
              actions={
                <Stack direction="row" spacing={0.75}>
                  <Button size="small" variant="contained" onClick={() => setNote("Refreshed Claude Code account")}>
                    Refresh
                  </Button>
                  <Button size="small" color="inherit" onClick={() => setNote("Opened Claude Code settings")}>
                    Manage
                  </Button>
                </Stack>
              }
            >
              <ProviderAccountStatus label="ready" tone="success" detail="5h window 61% · auto-refresh enabled" />
            </ProviderAccountIdentity>
          </Paper>

          <Paper variant="outlined" sx={providerAccountCardSx}>
            <ProviderAccountIdentity
              manifests={[PROVIDER_MANIFESTS.antigravity, PROVIDER_MANIFESTS.codex]}
              title="Shared Columbus Portable Key"
              summary="Shared API credential consumed by Antigravity & Codex workers"
              actions={
                <Stack direction="row" spacing={0.75}>
                  <Button size="small" variant="contained" onClick={() => setNote("Rotated shared API key")}>
                    Rotate Key
                  </Button>
                </Stack>
              }
            >
              <ProviderAccountStatus label="expiring soon" tone="warning" detail="renews in 6 days" />
            </ProviderAccountIdentity>
          </Paper>
        </Stack>
      </DesktopPanel>

      <DesktopPanel
        label="ProviderAccountSwitch"
        description="Switch browser identity independently from Matrix credential replacement"
      >
        <Stack sx={{ px: 1.5, pt: 1.25 }}>
          <ProviderAccountSwitch
            notice="Open the login link in a clean browser profile to switch accounts."
            disabled={false}
            requiresCode
            onOpen={() => setNote("Opened sign-in URL in browser")}
            onCopy={() => setNote("Copied sign-in link to clipboard")}
          />
        </Stack>
      </DesktopPanel>

      <DesktopPanel
        label="ProviderUpdateCard"
        description="In-session compatible Provider release update offer (adopt immediately or when turn finishes)"
      >
        <Stack sx={{ px: 1.5, pt: 1.25 }}>
          <ProviderUpdateCard
            session={DEMO_UPDATE_SESSION}
            onUpdate={() => setNote("Queued Provider update to 3.20.96")}
          />
        </Stack>
      </DesktopPanel>
    </Stack>
  );
}

const meta = preview.meta({
  title: "Matrix/Provider/Accounts & Release Updates",
  parameters: { layout: "fullscreen" },
});

export const Default = meta.story({
  name: "Default",
  parameters: {
    appleDevice: { defaults: { device: "desktop", chrome: false, theme: "dark" } },
  },
  render: () => <ProviderAccountsDemo />,
});
