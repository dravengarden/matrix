import { Box } from "@mui/material";
import { useEffect, useState } from "react";
import { readControllerJson } from "../../networkRecovery";
import { productSyncPrincipal } from "../../productSyncIdentity";
import type { SubscriptionSnapshot } from "../../subscriptionAccounts";
import { type UsageAccountCard } from "../../usageAccounts";
import { usageLimits } from "../../usageLimits";
import { SettingsSelect } from "../SettingsSelect";
import { LoadingMark, Notice, Text, useUiTokens } from "../../ui/primitives";
import { UI_RADIUS, UI_TYPE, UI_WEIGHT, uiSize } from "../../ui/tokens/designTokens";

type Totals = {
  turns: number;
  input?: number;
  output?: number;
  cache_share_pct?: number;
  estimated_usd?: number;
};
type Windows = Record<"today" | "days_7" | "days_30", Totals>;
type Evidence = {
  rate_limit?: { headers: Record<string, string>; observed_at: string };
  last_429?: { observed_at: string; retry_after?: string };
};
type Report = {
  all: Windows;
  agents: Record<string, Windows>;
  unattributed: Windows;
  credentials: Record<string, Evidence>;
};

export function observedWindows(cards: UsageAccountCard[]) {
  const selected = new Map<
    string,
    { label: string; remaining: number; at: number; credentials: string[] }
  >();
  for (const card of cards) {
    for (const limit of usageLimits(card.usage)) {
      const meter = limit.id.replace(/-[01]$/, "");
      const pool = card.native?.verified_pools?.[meter];
      const verified = pool && meter && meter !== "unknown" && limit.windowMinutes !== undefined;
      const key = verified
        ? JSON.stringify([pool, meter, limit.windowMinutes])
        : JSON.stringify([card.id, limit.id]);
      const old = selected.get(key);
      const at = card.usage.observed_at_ms;
      const credentials = [...new Set([...(old?.credentials ?? []), card.title + " · " + card.id])];
      if (!old || at > old.at)
        selected.set(key, { label: limit.label, remaining: limit.remaining, at, credentials });
      else old.credentials = credentials;
    }
  }
  return [...selected.values()];
}

export function reportInputs(
  account: UsageAccountCard,
  cards: UsageAccountCard[],
  refresh: number,
) {
  const root = (card: UsageAccountCard) => card.identity?.id ?? card.id;
  return JSON.stringify([
    refresh,
    cards
      .filter((c) => root(c) === root(account))
      .map((c) => [c.id, c.usage.observed_at_ms, c.native?.refreshing, c.native?.passive]),
  ]);
}

export function agentWindows(report: Pick<Report, "all" | "agents">, agent: string): Windows {
  if (agent === "") return report.all;
  if (Object.hasOwn(report.agents, agent)) return report.agents[agent]!;
  return { today: { turns: 0 }, days_7: { turns: 0 }, days_30: { turns: 0 } };
}

const WINDOW_ROWS = [
  ["today", "Today (UTC)"],
  ["days_7", "Trailing 7 days"],
  ["days_30", "Trailing 30 days"],
] as const;

function UsageWindowTable({ selected }: { selected: Windows }) {
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${UI_RADIUS.inset}px`,
        bgcolor: tokens.surface.subtle,
        overflow: "hidden",
      }}
    >
      <Box
        sx={{
          display: "grid",
          gridTemplateColumns: "minmax(0, 1.3fr) repeat(4, minmax(0, 1fr))",
          gap: uiSize(8),
          px: uiSize(8),
          py: uiSize(4),
          borderBottom: `1px solid ${tokens.border.subtle}`,
        }}
      >
        <Text role="overline" tone="muted">
          Window
        </Text>
        <Text role="overline" tone="muted" sx={{ textAlign: "right" }}>
          Turns
        </Text>
        <Text role="overline" tone="muted" sx={{ textAlign: "right" }}>
          Tokens
        </Text>
        <Text role="overline" tone="muted" sx={{ textAlign: "right" }}>
          Cached
        </Text>
        <Text role="overline" tone="muted" sx={{ textAlign: "right" }}>
          Est. USD
        </Text>
      </Box>
      {WINDOW_ROWS.map(([key, label], index) => {
        const t = selected[key];
        return (
          <Box
            key={key}
            sx={{
              display: "grid",
              gridTemplateColumns: "minmax(0, 1.3fr) repeat(4, minmax(0, 1fr))",
              gap: uiSize(8),
              px: uiSize(8),
              py: uiSize(5),
              borderTop: index === 0 ? 0 : `1px solid ${tokens.border.subtle}`,
              bgcolor: tokens.surface.panel,
            }}
          >
            <Text role="caption" weight={UI_WEIGHT.medium} truncate>
              {label}
            </Text>
            <Text role="mono" tabular sx={{ fontSize: UI_TYPE.sm, textAlign: "right" }}>
              {t.turns.toLocaleString()}
            </Text>
            <Text role="mono" tabular sx={{ fontSize: UI_TYPE.sm, textAlign: "right" }}>
              {t.input !== undefined && t.output !== undefined
                ? (t.input + t.output).toLocaleString()
                : "—"}
            </Text>
            <Text role="mono" tabular sx={{ fontSize: UI_TYPE.sm, textAlign: "right" }}>
              {t.cache_share_pct !== undefined ? `${t.cache_share_pct.toFixed(1)}%` : "—"}
            </Text>
            <Text role="mono" tabular sx={{ fontSize: UI_TYPE.sm, textAlign: "right" }}>
              {t.estimated_usd !== undefined ? `$${t.estimated_usd.toFixed(4)}` : "—"}
            </Text>
          </Box>
        );
      })}
    </Box>
  );
}

function CredentialEvidence({
  members,
  credentials,
}: {
  members: UsageAccountCard[];
  credentials: Record<string, Evidence>;
}) {
  const windows = observedWindows(members);
  return (
    <>
      {windows.length > 0 && (
        <Box sx={{ display: "flex", flexDirection: "column", gap: uiSize(3) }}>
          {windows.map((w, i) => (
            <Box
              key={i}
              sx={{
                display: "flex",
                alignItems: "baseline",
                justifyContent: "space-between",
                gap: uiSize(8),
              }}
            >
              <Text role="micro" tone="secondary" truncate>
                {w.credentials.length > 1 ? "Shared · " : ""}
                {w.credentials.join(", ")} · {w.label}
              </Text>
              <Text role="mono" tabular sx={{ fontSize: UI_TYPE.xs, flexShrink: 0 }}>
                {w.remaining}% left
              </Text>
            </Box>
          ))}
        </Box>
      )}
      {members.map((c) => {
        const evidence = credentials[c.id]!;
        const headerEntries = Object.entries(evidence.rate_limit?.headers ?? {});
        if (headerEntries.length === 0 && !evidence.last_429) return null;
        return (
          <Box key={c.id} sx={{ display: "flex", flexDirection: "column", gap: uiSize(2) }}>
            {headerEntries.map(([name, value]) => (
              <Text role="micro" tone="muted" key={name}>
                {c.title} · {c.id} · {name} · {value} · {evidence.rate_limit?.observed_at}
              </Text>
            ))}
            {evidence.last_429 && (
              <Text role="micro" tone="warning">
                {c.title} · {c.id} · Last 429 · {evidence.last_429.observed_at}{" "}
                {evidence.last_429.retry_after}
              </Text>
            )}
          </Box>
        );
      })}
    </>
  );
}

export function IdentityUsage({
  account,
  snapshot,
  cards,
  refresh,
}: {
  refresh: number;
  account: UsageAccountCard;
  snapshot: SubscriptionSnapshot;
  cards: UsageAccountCard[];
}) {
  const tokens = useUiTokens();
  const [report, setReport] = useState<Report>();
  const [failed, fail] = useState(false);
  const [agent, setAgent] = useState("");
  const owner = snapshot.dataset.user_id;
  const inputs = reportInputs(account, cards, refresh);
  useEffect(() => {
    fail(false);
    let active = true;
    void readControllerJson<Report>(
      "/api/provider-accounts/" + encodeURIComponent(account.id) + "/identity-usage",
      "Could not load observed turns",
    )
      .then((value) => {
        if (active && productSyncPrincipal() === owner) setReport(value);
      })
      .catch(() => {
        if (active) fail(true);
      });
    return () => {
      active = false;
    };
  }, [account.id, owner, inputs]);
  if (!report) {
    return (
      <Box sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(6), pb: uiSize(6) }}>
        {!failed && <LoadingMark size="xs" decorative />}
        <Text role="micro" tone={failed ? "warning" : "muted"}>
          {failed ? "Account totals unavailable" : "Loading observed turns…"}
        </Text>
      </Box>
    );
  }
  const selected = agentWindows(report, agent);
  const members = cards.filter((c) => Object.hasOwn(report.credentials, c.id));
  const agentValues = [
    "",
    ...(agent && !Object.hasOwn(report.agents, agent) ? [agent] : []),
    ...Object.keys(report.agents).sort(),
  ];
  const agentLabel = (id: string) =>
    id === ""
      ? "All Agents"
      : !Object.hasOwn(report.agents, id)
        ? `${id} · No turns in 30 days`
        : id;

  return (
    <Box
      sx={{
        display: "flex",
        flexDirection: "column",
        gap: uiSize(8),
        pb: uiSize(10),
        mb: uiSize(8),
        borderBottom: `1px solid ${tokens.border.subtle}`,
      }}
    >
      {failed && (
        <Notice tone="warning" compact>
          Refresh failed · Showing previous totals
        </Notice>
      )}
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          flexWrap: "wrap",
          gap: uiSize(8),
        }}
      >
        <Text role="overline" tone="muted">
          Observed usage · {account.identity?.name ?? account.title}
        </Text>
        <SettingsSelect
          name="Filter by Agent"
          values={agentValues}
          value={agent}
          minWidth={uiSize(136)}
          label={agentLabel}
          change={setAgent}
        />
      </Box>
      <UsageWindowTable selected={selected} />
      <Text role="micro" tone="muted">
        Changing Identity membership regroups history. Account totals include{" "}
        {report.unattributed.days_30.turns} unattributed turns over 30 days. Credential limits apply
        across Agents.
      </Text>
      <CredentialEvidence members={members} credentials={report.credentials} />
    </Box>
  );
}
