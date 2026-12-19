import React, { useState } from "react";
import { Box, Button, Paper, Stack, Typography } from "@mui/material";
import {
  ProviderAccountIdentity,
  ProviderAccountStatus,
  ProviderManagementCard,
  ProviderManagementIdentity,
  ProviderQuotaStatusRow,
  ProviderUpdateCard,
  providerAccountCardSx,
} from "@cowboy/web/components";
import type { SessionMeta } from "@cowboy/web/protocol";
import { PROVIDER_MANIFESTS } from "../../fixtures/providers";
import preview from "../../../.storybook/preview";

const NOW = Date.UTC(2026, 11, 1, 13, 30, 0);

const DEMO_UPDATE_SESSION: SessionMeta = {
  id: "demo-prov-update",
  title: "Matrix Storybook 11 Pilot",
  provider: "codex",
  provider_version: "2.44.0",
  status: "running",
  cwd: "/srv/storage/fast0/agent/worktrees/cowboy/storybook-11",
  updated_at_ms: NOW,
  available_provider_update: {
    version: "2.45.1",
    artifact_digest: "sha256:codex2451",
  },
} as SessionMeta;

function ProviderManagementShowcase(): React.JSX.Element {
  const [actionLog, setActionLog] = useState("Click any card action to preview provider management controls.");

  const cards = [
    {
      id: "claude-code",
      manifest: PROVIDER_MANIFESTS.claudeCode,
      version: "3.91.0",
      statusLabel: "Active · 2 accounts",
      statusTone: "success" as const,
      accountTitle: "Draven Max (Personal)",
      accountSummary: "dravengarden@gmail.com · Max 20x · hawk & falcon",
      quotaDetails: "5h window · 34% used · resets in 2h 18m",
      updateAvailable: false,
    },
    {
      id: "codex",
      manifest: PROVIDER_MANIFESTS.codex,
      version: "2.44.0",
      statusLabel: "Update 2.45.1 available",
      statusTone: "warning" as const,
      accountTitle: "Codex Pro · Work",
      accountSummary: "draven@stormbird.xyz · Pro · hawk",
      quotaDetails: "Weekly · 61% used · resets Thu",
      updateAvailable: true,
    },
    {
      id: "antigravity",
      manifest: PROVIDER_MANIFESTS.antigravity,
      version: "1.18.0",
      statusLabel: "Active · 1 account",
      statusTone: "success" as const,
      accountTitle: "Antigravity Ultra",
      accountSummary: "dravengarden@gmail.com · Ultra · hawk & falcon",
      quotaDetails: "Daily · 22% used · resets in 9h",
      updateAvailable: false,
    },
    {
      id: "claude-deepseek",
      manifest: PROVIDER_MANIFESTS.deepseek,
      version: "1.6.2",
      statusLabel: "API Key configured",
      statusTone: "default" as const,
      accountTitle: "DeepSeek Direct",
      accountSummary: "api-key ···84f2 · Pay-as-you-go · hawk",
      quotaDetails: "$4.82 / $35 monthly soft cap · 94% cache hit",
      updateAvailable: false,
    },
  ];

  return (
    <Box sx={{ p: 3, maxWidth: 1020, mx: "auto" }}>
      <Stack spacing={2.5}>
        <Box>
          <Typography variant="h6" fontWeight={750}>
            Provider Management, Multi-Account Cards & Release Updates
          </Typography>
          <Typography variant="caption" color="text.secondary">
            {actionLog}
          </Typography>
        </Box>

        <ProviderUpdateCard
          session={DEMO_UPDATE_SESSION}
          onUpdate={() => setActionLog("Queued Codex 2.45.1 upgrade on hawk")}
        />

        <Stack spacing={2}>
          {cards.map((card) => (
            <ProviderManagementCard
              key={card.id}
              pluginId={card.id}
              pluginVersion={card.version}
              artifactDigest="sha256:demo-digest-0001"
            >
              <Stack spacing={1.5}>
                <ProviderManagementIdentity
                  manifest={card.manifest}
                  version={card.version}
                  statusLabel={card.statusLabel}
                  statusTone={card.statusTone}
                  providerId={card.id}
                  actions={
                    <Stack direction="row" spacing={1}>
                      {card.updateAvailable && (
                        <Button
                          size="small"
                          variant="contained"
                          onClick={() => setActionLog(`Upgrading ${card.manifest.display.name}…`)}
                        >
                          Update
                        </Button>
                      )}
                      <Button
                        size="small"
                        variant="outlined"
                        onClick={() => setActionLog(`Opened ${card.manifest.display.name} settings`)}
                      >
                        Configure
                      </Button>
                    </Stack>
                  }
                />
                <Paper variant="outlined" sx={providerAccountCardSx}>
                  <Stack spacing={1}>
                    <ProviderAccountIdentity
                      manifests={[card.manifest]}
                      title={card.accountTitle}
                      summary={card.accountSummary}
                      actions={
                        <Button
                          size="small"
                          variant="text"
                          onClick={() => setActionLog(`Refreshed ${card.accountTitle}`)}
                        >
                          Refresh
                        </Button>
                      }
                    >
                      <ProviderAccountStatus label="Signed in" tone="success" detail={card.quotaDetails} />
                    </ProviderAccountIdentity>
                    <ProviderQuotaStatusRow
                      displayName={card.manifest.display.name}
                      details={card.quotaDetails}
                      activeTurn={false}
                      desktop
                    />
                  </Stack>
                </Paper>
              </Stack>
            </ProviderManagementCard>
          ))}
        </Stack>
      </Stack>
    </Box>
  );
}

const meta = preview.meta({
  title: "Matrix/Provider/Provider Management & Catalog",
  parameters: { layout: "fullscreen" },
});

export const ProviderManagementCards = meta.story({
  name: "Provider Management & Account Quotas",
  render: () => <ProviderManagementShowcase />,
});
