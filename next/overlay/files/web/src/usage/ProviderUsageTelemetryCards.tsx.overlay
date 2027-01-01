import { uiSize } from "../ui/tokens/designTokens";
import { Box, LinearProgress, Stack, Tooltip, Typography } from "@mui/material";
import { percentLabel } from "../activityUsage";
import { InfoRow } from "../components/InfoRow";
import { type ObservabilityTimeRange, timeRangeLabel } from "../observabilityTimeRange";
import {
  usageCacheIntervalLabel,
  usageCacheMinHitLabel,
  usageCacheOptionName,
} from "../usageHostMap";
import { num, type ProviderUsage } from "../usageLimits";
import {
  agentName,
  formatCurrency,
  formatDurationMs,
  formatEstimatedCost,
  formatProtectionSpend,
  formatTokens,
  fullyPriced,
  type ProviderActivityStats,
} from "./providerUsageActivityModel";

function TelemetryOverviewSection({
  stats,
  timeRange,
}: {
  stats: ProviderActivityStats;
  timeRange: ObservabilityTimeRange;
}): React.JSX.Element {
  const {
    machineCount,
    requests,
    blockingErrors,
    blockingErrorRate,
    transientErrors,
    cache,
    summary,
  } = stats;
  return (
    <>
            <Stack spacing={0.15}>
              <Typography variant="caption" fontWeight={700}>
                Matrix telemetry · all Machines
              </Typography>
              <Typography variant="caption" color="text.secondary">
                {machineCount > 0
                  ? `${String(machineCount)} Machines reporting · `
                  : ""}
                Measured at Columbus gateways, not by Provider account
                analytics. Calls bypassing these gateways are excluded.
              </Typography>
            </Stack>
            <Box
              sx={{
                display: "grid",
                gridTemplateColumns: {
                  xs: "repeat(2, minmax(0, 1fr))",
                  sm: "repeat(4, minmax(0, 1fr))",
                },
                gap: 1,
              }}
            >
              <Box>
                <Typography variant="caption" color="text.secondary">
                  {timeRangeLabel(timeRange)} requests
                </Typography>
                <Typography variant="subtitle2" fontWeight={700}>
                  {(requests ?? 0).toLocaleString()}
                </Typography>
              </Box>
              <Box>
                <Tooltip title="Non-retryable provider request, authentication, balance, or parameter failures. Retryable network, rate-limit, cancellation, and 5xx attempts are shown separately; tool-call failures are excluded.">
                  <Typography
                    variant="caption"
                    color="text.secondary"
                    sx={{ cursor: "help", textDecoration: "underline dotted" }}
                  >
                    Blocking errors
                  </Typography>
                </Tooltip>
                <Typography
                  variant="subtitle2"
                  fontWeight={700}
                  color={(blockingErrors ?? 0) > 0 ? "error.main" : undefined}
                >
                  {formatTokens(blockingErrors)}
                </Typography>
                <Typography variant="caption" color="text.secondary">
                  {percentLabel(blockingErrorRate)} of requests ·{" "}
                  {formatTokens(transientErrors)} retryable
                </Typography>
              </Box>
              <Box>
                <Typography variant="caption" color="text.secondary">
                  Cache miss rate
                </Typography>
                <Typography variant="subtitle2" fontWeight={700}>
                  {percentLabel(cache.missRate)}
                </Typography>
                <Typography variant="caption" color="text.secondary">
                  {formatTokens(cache.missTokens)} miss tokens
                </Typography>
              </Box>
              <Box>
                <Typography variant="caption" color="text.secondary">
                  Tokens processed
                </Typography>
                <Typography variant="subtitle2" fontWeight={700}>
                  {formatTokens(
                    (num(summary?.inputTokens) ?? 0) +
                      (num(summary?.outputTokens) ?? 0),
                  )}
                </Typography>
              </Box>
            </Box>
    </>
  );
}

function CacheKeepaliveDetails({
  usage,
  stats,
}: {
  usage: ProviderUsage;
  stats: ProviderActivityStats;
}): React.JSX.Element {
  const {
    cacheKeepaliveRequests,
    cacheKeepaliveMisses,
    cacheKeepalivePartials,
    cacheKeepaliveRetryableErrors,
    cacheKeepaliveTerminalErrors,
    cacheKeepalivePreemptions,
    averageKeepaliveSourceAgeMs,
    averageKeepaliveIntervalMs,
  } = stats;
  return (
    <>
                {cacheKeepaliveRequests > 0
                  ? (
                    <>
                      <Box
                        sx={{
                          display: "grid",
                          gridTemplateColumns: {
                            xs: "repeat(2, minmax(0, 1fr))",
                            sm: "repeat(4, minmax(0, 1fr))",
                          },
                          gap: 1,
                        }}
                      >
                        <InfoRow
                          k="Miss / partial"
                          v={`${formatTokens(cacheKeepaliveMisses)} / ${
                            formatTokens(cacheKeepalivePartials)
                          }`}
                        />
                        <InfoRow
                          k="Retryable / stopped"
                          v={`${
                            formatTokens(cacheKeepaliveRetryableErrors)
                          } / ${formatTokens(cacheKeepaliveTerminalErrors)}`}
                        />
                        <InfoRow
                          k="Preempted by agents"
                          v={formatTokens(cacheKeepalivePreemptions)}
                        />
                        <InfoRow
                          k="Average source age"
                          v={averageKeepaliveSourceAgeMs === undefined
                            ? "—"
                            : formatDurationMs(averageKeepaliveSourceAgeMs)}
                        />
                      </Box>
                      <Typography variant="caption" color="text.secondary">
                        {averageKeepaliveIntervalMs === undefined
                          ? "Adaptive interval is still learning."
                          : `Average scheduled interval ${
                            formatDurationMs(averageKeepaliveIntervalMs)
                          }.`}{" "}
                        Real agent requests always preempt background
                        keepalives.
                      </Typography>
                    </>
                  )
                  : (
                    <Typography variant="caption" color="text.secondary">
                      No keepalive attempts in this window. Eligible snapshots
                      start after a verified ≥90% cache hit with at least{" "}
                      {usageCacheMinHitLabel(usage.provider)}{" "}
                      hit tokens. Protection spend is separate from agent spend.
                    </Typography>
                  )}
    </>
  );
}

function CacheProtectionSection({
  usage,
  stats,
}: {
  usage: ProviderUsage;
  stats: ProviderActivityStats;
}): React.JSX.Element {
  const {
    cacheProtectionCost,
    cacheProtection,
    pricingCurrency,
  } = stats;
  return (
    <>
            <Box
              sx={{
                borderRadius: 1.5,
                bgcolor: "action.hover",
                px: 1.1,
                py: 0.9,
              }}
            >
              <Stack spacing={0.55}>
                <Stack
                  direction="row"
                  justifyContent="space-between"
                  alignItems="baseline"
                  spacing={1}
                >
                  <Typography variant="body2" fontWeight={700}>
                    {usageCacheOptionName(usage.provider)}
                  </Typography>
                  <Typography variant="caption" color="text.secondary">
                    Auto · base {usageCacheIntervalLabel(usage.provider)}{" "}
                    · verified ≥{usageCacheMinHitLabel(usage.provider)}
                  </Typography>
                </Stack>
                <Box
                  sx={{
                    display: "grid",
                    gridTemplateColumns: {
                      xs: "repeat(2, minmax(0, 1fr))",
                      sm: "repeat(4, minmax(0, 1fr))",
                    },
                    gap: 1,
                  }}
                >
                  <Box>
                    <Tooltip title="Billed cost of background cache-protection requests in this time window. It is reported separately and is not included in agent spend.">
                      <Typography
                        variant="caption"
                        color="text.secondary"
                        sx={{
                          cursor: "help",
                          textDecoration: "underline dotted",
                        }}
                      >
                        Protection spend
                      </Typography>
                    </Tooltip>
                    <Typography variant="subtitle2" fontWeight={700}>
                      {formatProtectionSpend(
                        cacheProtectionCost,
                        cacheProtection.attempts,
                        pricingCurrency,
                      )}
                    </Typography>
                  </Box>
                  <Box>
                    <Typography variant="caption" color="text.secondary">
                      Attempts
                    </Typography>
                    <Typography variant="subtitle2" fontWeight={700}>
                      {formatTokens(cacheProtection.attempts)}
                    </Typography>
                  </Box>
                  <Box>
                    <Tooltip title="Verified hits divided by outcomes where Provider reported a hit, miss, or partial hit. Network errors and agent preemption are excluded from this rate.">
                      <Typography
                        variant="caption"
                        color="text.secondary"
                        sx={{
                          cursor: "help",
                          textDecoration: "underline dotted",
                        }}
                      >
                        Verified hit rate
                      </Typography>
                    </Tooltip>
                    <Typography variant="subtitle2" fontWeight={700}>
                      {percentLabel(cacheProtection.verifiedHitRate)}
                    </Typography>
                    <Typography variant="caption" color="text.secondary">
                      {formatTokens(cacheProtection.hits)} /{" "}
                      {formatTokens(cacheProtection.verifiedOutcomes)} outcomes
                    </Typography>
                  </Box>
                  <Box>
                    <Typography variant="caption" color="text.secondary">
                      Protected tokens
                    </Typography>
                    <Typography variant="subtitle2" fontWeight={700}>
                      {formatTokens(cacheProtection.protectedHitTokens)}
                    </Typography>
                  </Box>
                </Box>
                <CacheKeepaliveDetails usage={usage} stats={stats} />
              </Stack>
            </Box>
    </>
  );
}

function AgentLaneMetricsGrid({
  cost,
  spendShare,
  pricingCurrency,
  pricingAsOf,
}: {
  cost: ProviderActivityStats["totalCost"];
  spendShare: number | undefined;
  pricingCurrency: string | undefined;
  pricingAsOf: string | undefined;
}): React.JSX.Element {
  return (
    <>
                          <Box
                            sx={{
                              display: "grid",
                              gridTemplateColumns: "repeat(2, minmax(0, 1fr))",
                              gap: 1,
                            }}
                          >
                            <Box>
                              <Tooltip
                                title={`Provider official${
                                  pricingCurrency ? ` ${pricingCurrency}` : ""
                                } list-price snapshot${
                                  pricingAsOf ? ` dated ${pricingAsOf}` : ""
                                } × gateway-observed tokens. A ≥ value has incomplete price coverage. Models are valued separately; reasoning is already included in output tokens and is charged once.`}
                              >
                                <Typography
                                  variant="caption"
                                  color="text.secondary"
                                  sx={{
                                    cursor: "help",
                                    textDecoration: "underline dotted",
                                  }}
                                >
                                  Est. spend
                                </Typography>
                              </Tooltip>
                              <Typography variant="subtitle2" fontWeight={700}>
                                {formatEstimatedCost(cost, pricingCurrency)}
                              </Typography>
                              {cost && !fullyPriced(cost) &&
                                cost.totalTokens > 0 && (
                                <Typography
                                  variant="caption"
                                  color="warning.main"
                                >
                                  {percentLabel(cost.priceCoverageRate)} priced
                                </Typography>
                              )}
                            </Box>
                            <Box>
                              <Typography
                                variant="caption"
                                color="text.secondary"
                              >
                                Spend share
                              </Typography>
                              <Typography variant="subtitle2" fontWeight={700}>
                                {spendShare === undefined
                                  ? "—"
                                  : percentLabel(spendShare)}
                              </Typography>
                            </Box>
                            <Box>
                              <Typography
                                variant="caption"
                                color="text.secondary"
                              >
                                Miss premium
                              </Typography>
                              <Typography variant="subtitle2" fontWeight={700}>
                                {cost
                                  ? formatCurrency(
                                    cost.cacheMissPremium,
                                    pricingCurrency,
                                  )
                                  : "—"}
                              </Typography>
                            </Box>
                            <Box>
                              <Typography
                                variant="caption"
                                color="text.secondary"
                              >
                                Tokens
                              </Typography>
                              <Typography variant="subtitle2" fontWeight={700}>
                                {cost ? formatTokens(cost.totalTokens) : "—"}
                              </Typography>
                            </Box>
                          </Box>
    </>
  );
}

function AgentLaneCard({
  lane,
  usage,
  stats,
}: {
  lane: ProviderActivityStats["agentLanes"][number];
  usage: ProviderUsage;
  stats: ProviderActivityStats;
}): React.JSX.Element {
  const { agent, totals, cache, cost, avgGatewayMs } = lane;
  const { totalSpend, totalCost, pricingCurrency, pricingAsOf } = stats;

                    if (
                      !totals || !cache || (num(totals.requests) ?? 0) === 0
                    ) {
                      return (
                        <Box
                          key={agent}
                          sx={{
                            borderRadius: 1.5,
                            bgcolor: "action.hover",
                            px: 1.1,
                            py: 0.9,
                          }}
                        >
                          <Stack spacing={0.35}>
                            <Typography variant="body2" fontWeight={700}>
                              {agentName(agent, usage.provider)}
                            </Typography>
                            <Typography
                              variant="caption"
                              color="text.secondary"
                            >
                              No requests in this window
                            </Typography>
                            <Typography variant="caption" color="text.disabled">
                              Try a longer window or another model.
                            </Typography>
                          </Stack>
                        </Box>
                      );
                    }
                    const spendShare = totalSpend > 0 && cost &&
                        fullyPriced(totalCost) && fullyPriced(cost)
                      ? cost.estimatedCost * 100 / totalSpend
                      : undefined;
                    return (
                      <Box
                        key={agent}
                        sx={{
                          borderRadius: 1.5,
                          bgcolor: "action.hover",
                          px: 1.1,
                          py: 0.9,
                        }}
                      >
                        <Stack spacing={0.5}>
                          <Stack direction="row" justifyContent="space-between">
                            <Typography variant="body2" fontWeight={700}>
                              {agentName(agent, usage.provider)}
                            </Typography>
                            <Typography
                              variant="caption"
                              color="text.secondary"
                            >
                              {formatTokens(num(totals.requests))} requests
                            </Typography>
                          </Stack>
                          <AgentLaneMetricsGrid cost={cost} spendShare={spendShare} pricingCurrency={pricingCurrency} pricingAsOf={pricingAsOf} />
                          <Stack direction="row" justifyContent="space-between">
                            <Typography
                              variant="caption"
                              color="text.secondary"
                            >
                              Prompt cache
                            </Typography>
                            <Typography variant="body2" fontWeight={600}>
                              {percentLabel(cache.hitRate)}
                            </Typography>
                          </Stack>
                          <LinearProgress
                            variant="determinate"
                            value={cache.hitRate ?? 0}
                            sx={{ height: uiSize(7), borderRadius: 99 }}
                          />
                          <Typography variant="caption" color="text.secondary">
                            {formatTokens(cache.hitTokens)} hit ·{" "}
                            {formatTokens(cache.missTokens)} miss tokens
                          </Typography>
                          <Typography variant="caption" color="text.secondary">
                            Verified telemetry{" "}
                            {formatTokens(cache.measuredRequests)} /{" "}
                            {formatTokens(cache.eligibleRequests)} requests
                            {cache.coverageRate === undefined
                              ? ""
                              : ` · ${
                                percentLabel(cache.coverageRate)
                              } coverage`}
                          </Typography>
                          {cache.measuredRequests > 0 && (
                            <Typography
                              variant="caption"
                              color="text.secondary"
                            >
                              {formatTokens(cache.hotRequests)} hot (≥90%) ·
                              {" "}
                              {formatTokens(cache.coldRequests)}{" "}
                              low-hit (&lt;10%) requests
                            </Typography>
                          )}
                          {avgGatewayMs !== undefined && (
                            <Typography
                              variant="caption"
                              color="text.secondary"
                            >
                              Average gateway time{" "}
                              {formatDurationMs(avgGatewayMs)}
                            </Typography>
                          )}
                        </Stack>
                      </Box>
                    );

}

function AgentLanesSection({
  usage,
  stats,
}: {
  usage: ProviderUsage;
  stats: ProviderActivityStats;
}): React.JSX.Element {
  const { agentLanes } = stats;
  return (
    <>
            {agentLanes.length > 0 && (
              <Box
                sx={{
                  display: "grid",
                  gridTemplateColumns: {
                    xs: "1fr",
                    sm: "repeat(2, minmax(0, 1fr))",
                  },
                  gap: 1,
                }}
              >
                {agentLanes.map((lane) => (
                  <AgentLaneCard key={lane.agent} lane={lane} usage={usage} stats={stats} />
                ))}
              </Box>
            )}
    </>
  );
}

export function ProviderUsageTelemetryCards({
  usage,
  stats,
  timeRange,
}: {
  usage: ProviderUsage;
  stats: ProviderActivityStats;
  timeRange: ObservabilityTimeRange;
}): React.JSX.Element {
  return (
    <>
      <TelemetryOverviewSection stats={stats} timeRange={timeRange} />
      <CacheProtectionSection usage={usage} stats={stats} />
      <AgentLanesSection usage={usage} stats={stats} />
    </>
  );
}
