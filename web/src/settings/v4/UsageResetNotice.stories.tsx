import type { NativeAccountUsage } from "../../nativeAccountUsage";
import { UsageQuotaAccountActions } from "./UsageQuotaAccountActions";

export default { title: "Settings/Accounts/Reset notice" };

const NOW = 1_800_000_000_000;

function Card({ native }: { native: Partial<NativeAccountUsage> }) {
  const usage = {
    provider: "anthropic",
    status: "available",
    source: "fixture",
    observed_at_ms: NOW,
    rate_limits: {
      rateLimitResetCredits: {
        availableCount: 1,
        credits: [{ id: "credit-1", status: "available" }],
      },
    },
  };
  return (
    <UsageQuotaAccountActions
      account={{
        id: "example",
        group: "anthropic",
        providerId: "claude-code",
        title: "Example account",
        usage,
        native: {
          account_id: "example",
          provider_id: "claude-code",
          refreshing: false,
          resets_supported: true,
          usage,
          ...native,
        },
      }}
      snapshot={undefined}
      now={NOW}
      refreshing={false}
      onRefresh={async () => {}}
      onUsageChanged={async () => {}}
    />
  );
}

export function PausedSchedule() {
  return (
    <Card
      native={{
        reset_schedule: { fire_at_ms: NOW + 3_600_000 },
        reset_notice: {
          kind: "paused",
          message:
            "The scheduled reset is paused until the server restarts and can check that its database was not restored from a backup.",
        },
      }}
    />
  );
}

export function NewScheduleWillNotRun() {
  return (
    <Card
      native={{
        reset_notice: {
          kind: "paused",
          message:
            "A new scheduled reset will not run until the server restarts and can check that its database was not restored from a backup.",
        },
      }}
    />
  );
}

export function Withdrawn() {
  return (
    <Card
      native={{
        reset_notice: {
          kind: "withdrawn",
          message:
            "The database was restored from a backup; the scheduled reset was withdrawn, none was sent.",
        },
      }}
    />
  );
}
