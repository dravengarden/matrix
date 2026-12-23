import React from "react";
import { Box, Stack, Typography } from "@mui/material";
import { DesktopProviderUsage } from "../../../../web/src/desktop/DesktopProviderUsage";
import { ProviderUsageCard } from "../../../../web/src/InfoSheet";
import type { NativeAccountUsage } from "../../../../web/src/nativeAccountUsage";
import { UsageQuotaAccountActions } from "../../../../web/src/settings/v4/UsageQuotaAccountActions";
import { applyUsageHostPlugins } from "../../../../web/src/usageLimits";
import preview from "../../../.storybook/preview";

const meta = preview.meta({
  title: "Matrix/Usage/Reset notice",
  parameters: { layout: "fullscreen" },
});

const NOW = Date.now();
const done = async (): Promise<void> => {};

/** Each place that shows an account's usage, with the same notice. */
function Cards({ native }: { native: Partial<NativeAccountUsage> }): React.JSX.Element {
  applyUsageHostPlugins([
    { id: "codex", usage: { account: "openai", product: "OpenAI", order: 1, reset: "codex" } },
  ]);
  const usage = {
    provider: "openai",
    status: "available",
    source: "openai",
    observed_at_ms: NOW,
    rate_limits: {
      rateLimitResetCredits: {
        availableCount: 1,
        credits: [{ id: "credit-1", status: "available", expiresAt: NOW / 1000 + 864_000 }],
      },
    },
  };
  const account = {
    id: "example",
    group: "openai",
    providerId: "codex",
    title: "Example account",
    subtitle: "OpenAI",
    usage,
    native: {
      account_id: "example",
      provider_id: "codex",
      available: true,
      refreshing: false,
      resets_supported: true,
      usage,
      ...native,
    },
  };
  const places: [string, React.JSX.Element][] = [
    ["Usage sheet", <ProviderUsageCard account={account} usage={usage} now={NOW} onUsageChanged={done} onRefresh={done} />],
    ["Desktop usage", <DesktopProviderUsage account={account} onUsageChanged={done} onRefresh={done} refreshing={false} />],
    [
      "Settings",
      <UsageQuotaAccountActions
        account={account}
        snapshot={undefined}
        now={NOW}
        refreshing={false}
        onRefresh={done}
        onUsageChanged={done}
      />,
    ],
  ];
  return (
    <Stack spacing={3} sx={{ p: 2, maxWidth: 720 }}>
      {places.map(([place, card]) => (
        <Box key={place}>
          <Typography variant="overline" color="text.secondary">{place}</Typography>
          {card}
        </Box>
      ))}
    </Stack>
  );
}

export const PausedSchedule = meta.story({
  render: () => (
    <Cards
      native={{
        reset_schedule: { fire_at_ms: NOW + 3_600_000 },
        reset_notice: {
          kind: "paused",
          message:
            "The scheduled reset is paused until the server restarts and can check that its database was not restored from a backup.",
        },
      }}
    />
  ),
});

export const NewScheduleWillNotRun = meta.story({
  render: () => (
    <Cards
      native={{
        reset_notice: {
          kind: "paused",
          message:
            "A new scheduled reset will not run until the server restarts and can check that its database was not restored from a backup.",
        },
      }}
    />
  ),
});

export const Withdrawn = meta.story({
  render: () => (
    <Cards
      native={{
        reset_notice: {
          kind: "withdrawn",
          message:
            "The database was restored from a backup; the scheduled reset was withdrawn, none was sent.",
        },
      }}
    />
  ),
});
