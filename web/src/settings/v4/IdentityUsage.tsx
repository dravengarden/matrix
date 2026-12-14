import { MenuItem, Select } from "@mui/material";
import { useEffect, useState } from "react";
import { readControllerJson } from "../../networkRecovery";
import { productSyncPrincipal } from "../../productSyncIdentity";
import type { SubscriptionSnapshot } from "../../subscriptionAccounts";
import { type UsageAccountCard } from "../../usageAccounts";
import { usageLimits } from "../../usageLimits";
import { Text } from "../../ui/primitives";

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
  if (!report)
    return (
      <Text role="micro">{failed ? "Account totals unavailable" : "Loading observed turns…"}</Text>
    );
  const selected = agentWindows(report, agent);
  const members = cards.filter((c) => Object.hasOwn(report.credentials, c.id));
  return (
    <>
      {failed && <Text role="micro">Refresh failed · Showing previous totals</Text>}
      <div>
        Account usage · {account.identity?.name ?? account.title}{" "}
        <Select
          size="small"
          displayEmpty
          inputProps={{ "aria-label": "Filter by Agent" }}
          value={agent}
          onChange={(e) => setAgent(e.target.value)}
        >
          <MenuItem value="">All Agents</MenuItem>
          {agent && !Object.hasOwn(report.agents, agent) && (
            <MenuItem value={agent}>{agent} · No turns in 30 days</MenuItem>
          )}
          {Object.keys(report.agents)
            .sort()
            .map((id) => (
              <MenuItem key={id} value={id}>
                {id}
              </MenuItem>
            ))}
        </Select>
      </div>
      <Text role="micro">
        Changing Identity membership regroups history. Account totals include{" "}
        {report.unattributed.days_30.turns} unattributed turns over 30 days.
      </Text>
      {(
        [
          ["today", "Today (UTC)"],
          ["days_7", "Trailing 7 days"],
          ["days_30", "Trailing 30 days"],
        ] as const
      ).map(([key, label]) => {
        const t = selected[key];
        return (
          <Text role="micro" key={key}>
            {label} · {t.turns} turns ·{" "}
            {t.input !== undefined && t.output !== undefined
              ? (t.input + t.output).toLocaleString()
              : "—"}{" "}
            tokens · {t.cache_share_pct !== undefined ? t.cache_share_pct.toFixed(1) + "%" : "—"}{" "}
            cached ·{" "}
            {t.estimated_usd !== undefined
              ? "est. $" + t.estimated_usd.toFixed(4)
              : "Estimate unavailable"}
          </Text>
        );
      })}
      <Text role="micro">Credential limits apply across Agents</Text>
      {observedWindows(members).map((w, i) => (
        <Text role="micro" key={i}>
          {w.credentials.length > 1 ? "Shared · " : ""}
          {w.credentials.join(", ")} · {w.label} · {w.remaining}% left
        </Text>
      ))}
      {members.map((c) => {
        const evidence = report.credentials[c.id]!;
        return (
          <div key={c.id}>
            {Object.entries(evidence.rate_limit?.headers ?? {}).map(([name, value]) => (
              <Text role="micro" key={name}>
                {c.title} · {c.id} · {name} · {value} · {evidence.rate_limit?.observed_at}
              </Text>
            ))}
            {evidence.last_429 && (
              <Text role="micro">
                {c.title} · {c.id} · Last 429 · {evidence.last_429.observed_at}{" "}
                {evidence.last_429.retry_after}
              </Text>
            )}
          </div>
        );
      })}
    </>
  );
}
