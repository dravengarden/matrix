import { Box, Button, Chip, Stack, Typography } from "@mui/material";
import { useMemo, useState } from "react";
import {
  aggregatePassiveSpend,
  DEFAULT_USAGE_GROUP_BY,
  formatGroupApiCost,
  formatToolCharges,
  USAGE_GROUP_SWITCHES,
  type PassiveSpendEntry,
  type UsageGroupBy,
} from "./passiveSpendModel";

export interface PassiveSpendPanelProps {
  readonly entries: readonly PassiveSpendEntry[];
  readonly initialGroupBy?: UsageGroupBy;
  readonly truncated?: boolean | undefined;
  readonly totalRows?: number | undefined;
}

/**
 * Pure Layer 3 Usage view for req-v2p907 passive spend attribution.
 * Defaults to billing Account with Accounts / Providers / Models / Agents
 * switches, keeps Subscription windows separate from API USD, reconciles
 * tool charges separately from turns, and shows Unknown instead of $0.
 */
export function PassiveSpendPanel({
  entries,
  initialGroupBy = DEFAULT_USAGE_GROUP_BY,
  truncated = false,
  totalRows,
}: PassiveSpendPanelProps) {
  const [groupBy, setGroupBy] = useState<UsageGroupBy>(initialGroupBy);
  const rollup = useMemo(() => aggregatePassiveSpend(entries, groupBy), [entries, groupBy]);

  return (
    <Stack spacing={1.25} data-passive-spend-panel>
      <Stack
        direction="row"
        alignItems="center"
        justifyContent="space-between"
        flexWrap="wrap"
        gap={1}
      >
        <Box>
          <Typography variant="subtitle2">Passive spend attribution</Typography>
          <Typography variant="caption" color="text.secondary">
            Subscription windows stay separate from API USD; tool charges reconcile separately from
            turns.
          </Typography>
        </Box>
        <Stack direction="row" spacing={0.5} role="tablist" aria-label="Usage grouping">
          {USAGE_GROUP_SWITCHES.map((item) => (
            <Button
              key={item.key}
              size="small"
              role="tab"
              aria-selected={groupBy === item.key}
              variant={groupBy === item.key ? "contained" : "text"}
              onClick={() => setGroupBy(item.key)}
            >
              {item.label}
            </Button>
          ))}
        </Stack>
      </Stack>

      {truncated && (
        <Typography variant="caption" color="warning.main" data-passive-spend-truncated>
          Showing the top aggregated spend buckets
          {totalRows !== undefined ? ` across ${totalRows.toLocaleString()} ledger entries` : ""};
          older dimensions were truncated.
        </Typography>
      )}

      {rollup.groups.length === 0 ? (
        <Typography variant="caption" color="text.secondary">
          No passive spend receipts recorded yet.
        </Typography>
      ) : (
        <Stack spacing={0.75}>
          {rollup.groups.map((group) => (
            <Box
              key={group.key}
              data-passive-spend-group={group.key}
              sx={{ p: 1, border: 1, borderColor: "divider", borderRadius: 1 }}
            >
              <Stack direction="row" alignItems="center" justifyContent="space-between" gap={1}>
                <Typography variant="body2" fontWeight={600}>
                  {group.label}
                </Typography>
                <Typography variant="body2" fontFamily="monospace">
                  {formatGroupApiCost(group)}
                </Typography>
              </Stack>
              <Stack direction="row" flexWrap="wrap" gap={1} sx={{ mt: 0.5 }}>
                <Typography variant="caption" color="text.secondary">
                  API turns: {group.turns}
                </Typography>
                <Typography variant="caption" color="text.secondary">
                  Tools: {formatToolCharges(group)}
                </Typography>
                {(group.subscriptionTurns > 0 || group.subscriptionToolCalls > 0) && (
                  <Typography variant="caption" color="text.secondary">
                    Subscription window: {group.subscriptionTurns} turns ·{" "}
                    {group.subscriptionToolCalls} tool calls
                  </Typography>
                )}
              </Stack>
              {group.servingHosts.length > 0 && (
                <Stack direction="row" flexWrap="wrap" gap={0.5} sx={{ mt: 0.5 }}>
                  {group.servingHosts.map((sh) => (
                    <Chip
                      key={sh.host}
                      size="small"
                      label={`Serving Host: ${sh.host} (${sh.count})`}
                    />
                  ))}
                </Stack>
              )}
            </Box>
          ))}
        </Stack>
      )}
    </Stack>
  );
}
