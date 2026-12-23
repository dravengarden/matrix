import { Box, ButtonBase } from "@mui/material";
import type {
  EvalsFilterDim,
  EvalsFilters,
  EvalsOverview,
  EvalsOverviewMetric,
} from "./api/evalsApi";
import { EVALS_FILTER_DIMS } from "./vocabulary";
import { ChartFrame, DataTable, type FrameActions } from "./ChartFrame";
import { Sparkline } from "./charts/Sparkline";
import type { EvalsWindow } from "./deepLink";
import { EVALS_WINDOWS } from "./deepLink";
import {
  DeltaCell,
  EstimateCell,
  LifecycleTag,
  OmittedNotice,
  ReadGate,
  TogglePills,
} from "./EvalsPrimitives";
import {
  directionLabel,
  formatCount,
  formatDuration,
  freshnessLabel,
  omittedLabel,
  scorecardCsv,
} from "./model";
import type { EvalsRead } from "./useEvalsWorkspace";
import { FilterPills } from "../observability/DashboardPrimitives";
import { Notice, Stack, Text, useUiTokens } from "../ui/primitives";
import { UI_RADIUS, UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";

export const WINDOW_OPTIONS = EVALS_WINDOWS.map((value) => ({ value, label: value }));

export interface ScorecardSectionProps {
  overview: EvalsRead<EvalsOverview>;
  query: Readonly<Record<string, unknown>> | null;
  strata: Readonly<Record<string, readonly string[] | "token">> | null;
  window: EvalsWindow;
  filters: EvalsFilters;
  compact: boolean;
  frame: FrameActions;
  onWindow: (window: EvalsWindow) => void;
  onToggleFilter: (dim: EvalsFilterDim, value: string) => void;
  onOpenMetric: (metric: string) => void;
}

function metricTitle(metric: EvalsOverviewMetric): string {
  return metric.title ?? metric.metric.split("/").pop() ?? metric.metric;
}

function coverageText(metric: EvalsOverviewMetric): string {
  const lag =
    metric.coverage.projector_lag_ms === null
      ? "capture only"
      : `lag ${formatDuration(metric.coverage.projector_lag_ms)}`;
  const drop =
    metric.coverage.capture_drop_rate === null
      ? "drop n/a"
      : `drop ${(metric.coverage.capture_drop_rate * 100).toFixed(2)}% (${metric.coverage.capture_scope})`;
  return `${lag} · ${drop}`;
}

export function ScorecardFilters({
  strata,
  filters,
  window,
  compact,
  onWindow,
  onToggleFilter,
}: Pick<
  ScorecardSectionProps,
  "strata" | "filters" | "window" | "compact" | "onWindow" | "onToggleFilter"
>) {
  const dims = EVALS_FILTER_DIMS.filter((dim) => {
    const vocabulary = strata?.[dim];
    return Array.isArray(vocabulary) || (filters[dim]?.length ?? 0) > 0;
  });
  return (
    <Stack direction="row" gap="md" wrap align="flex-end">
      <FilterPills
        label="Window"
        options={WINDOW_OPTIONS}
        value={window}
        onChange={onWindow}
        compact={compact}
      />
      {dims.map((dim) => {
        const vocabulary = strata?.[dim];
        const values = [
          ...new Set([...(Array.isArray(vocabulary) ? vocabulary : []), ...(filters[dim] ?? [])]),
        ];
        return (
          <TogglePills
            key={dim}
            label={dim.replaceAll("_", " ")}
            options={values.map((value) => ({ value, label: value }))}
            selected={filters[dim] ?? []}
            onToggle={(value) => onToggleFilter(dim, value)}
            compact={compact}
          />
        );
      })}
    </Stack>
  );
}

/** Mobile: one tappable card per metric, the same facts stacked. */
function MetricCards({
  metrics,
  overview,
  onOpenMetric,
}: {
  metrics: readonly EvalsOverviewMetric[];
  overview: EvalsOverview;
  onOpenMetric: (metric: string) => void;
}) {
  const tokens = useUiTokens();
  return (
    <Stack gap="xs" sx={{ minWidth: 0 }}>
      {metrics.map((metric) => (
        <ButtonBase
          key={metric.metric}
          component="div"
          aria-label={`Open ${metricTitle(metric)} in the Metric explorer`}
          onClick={() => onOpenMetric(metric.metric)}
          sx={{
            display: "block",
            textAlign: "left",
            width: "100%",
            minHeight: 44,
            p: uiSize(10),
            border: `1px solid ${tokens.border.subtle}`,
            borderRadius: `${UI_RADIUS.control}px`,
            "&.Mui-focusVisible": {
              outline: `2px solid ${tokens.border.focus}`,
              outlineOffset: -2,
            },
          }}
        >
          <Stack gap="xs" sx={{ minWidth: 0 }}>
            <Stack direction="row" justify="space-between" align="flex-start" gap="sm">
              <Stack gap={0} sx={{ minWidth: 0 }}>
                <Stack direction="row" gap="xs" align="center" wrap>
                  <Text role="body" weight={UI_WEIGHT.strong}>
                    {metricTitle(metric)}
                  </Text>
                  <LifecycleTag lifecycle={metric.lifecycle} />
                </Stack>
                <Text role="micro" tone="secondary">
                  {metric.role} · {directionLabel(metric.direction)}
                </Text>
              </Stack>
              <Sparkline
                points={metric.sparkline ?? []}
                unit={metric.unit}
                markers={overview.release_markers}
              />
            </Stack>
            <EstimateCell
              estimate={metric.estimate}
              ci={metric.ci}
              reason={metric.ci_unavailable}
              unit={metric.unit}
            />
            <DeltaCell
              delta={metric.delta}
              unavailable={metric.delta_unavailable}
              unit={metric.unit}
            />
            <Text role="micro" tone="secondary" tabular>
              n {formatCount(metric.n_units)} / {formatCount(metric.n_events)} ·{" "}
              {coverageText(metric)}
            </Text>
          </Stack>
        </ButtonBase>
      ))}
    </Stack>
  );
}

function DomainTable({
  domain,
  overview,
  props,
}: {
  domain: EvalsOverview["domains"][number];
  overview: EvalsOverview;
  props: ScorecardSectionProps;
}) {
  const csv = scorecardCsv(overview);
  const metrics = domain.metrics;
  return (
    <ChartFrame
      id={`scorecard-${domain.domain}`}
      title={`${domain.domain[0]?.toUpperCase() ?? ""}${domain.domain.slice(1)}`}
      subtitle="Δ compares with the preceding window of equal length."
      observational
      source={{ read: "overview", query: props.query ?? {}, resolved: overview.resolved_query }}
      actions={props.frame}
      csv={{
        ...csv,
        name: `scorecard-${domain.domain}`,
        rows: csv.rows.filter((row) => row[0] === domain.domain),
      }}
      compact={props.compact}
    >
      {props.compact ? (
        <MetricCards metrics={metrics} overview={overview} onOpenMetric={props.onOpenMetric} />
      ) : (
        <DataTable
          caption={`${domain.domain} metrics, ${props.window}`}
          header={[
            "Metric",
            "Estimate · 95% CI",
            "n sessions / events",
            "Δ vs previous",
            "Coverage",
            "Trend",
          ]}
          numeric={[1, 2]}
          onRow={(index) => props.onOpenMetric(metrics[index]!.metric)}
          rowLabel={(index) => `Open ${metricTitle(metrics[index]!)} in the Metric explorer`}
          rows={metrics.map((metric) => [
            <Stack gap={0} key="title">
              <Stack direction="row" gap="xs" align="center" wrap>
                <span>{metricTitle(metric)}</span>
                <LifecycleTag lifecycle={metric.lifecycle} />
              </Stack>
              <Text role="micro" tone="secondary">
                {metric.role} · {directionLabel(metric.direction)} · v{metric.version}
              </Text>
            </Stack>,
            <EstimateCell
              key="estimate"
              estimate={metric.estimate}
              ci={metric.ci}
              reason={metric.ci_unavailable}
              unit={metric.unit}
            />,
            <Text key="n" role="caption" tabular>
              {formatCount(metric.n_units)} / {formatCount(metric.n_events)}
            </Text>,
            <DeltaCell
              key="delta"
              delta={metric.delta}
              unavailable={metric.delta_unavailable}
              unit={metric.unit}
            />,
            <Text key="coverage" role="micro" tone="secondary">
              {coverageText(metric)}
            </Text>,
            <Sparkline
              key="trend"
              points={metric.sparkline ?? []}
              unit={metric.unit}
              markers={overview.release_markers}
            />,
          ])}
        />
      )}
    </ChartFrame>
  );
}

export function ScorecardBody({
  overview,
  props,
}: {
  overview: EvalsOverview;
  props: ScorecardSectionProps;
}) {
  const resolved = overview.resolved_query;
  const exhausted = overview.budget?.exhausted ?? [];
  return (
    <Stack gap="md">
      <Text role="micro" tone="secondary" tabular>
        {freshnessLabel(resolved.complete_through_ms, resolved.as_of_ms)} ·{" "}
        {overview.release_markers.length} release
        {overview.release_markers.length === 1 ? " marker" : " markers"} · registry{" "}
        {resolved.registry_digest?.slice(0, 15) ?? "—"}
      </Text>
      {exhausted.length > 0 && (
        <Notice tone="neutral" compact title="Read budget exhausted">
          Not estimated in this response: {exhausted.join(", ")}.
        </Notice>
      )}
      <OmittedNotice text={omittedLabel(overview.omitted)} />
      {overview.domains.length === 0 && (
        <Notice tone="neutral" compact title="No metrics">
          No active metric pack contributes metrics to this window.
        </Notice>
      )}
      {overview.domains.map((domain) => (
        <DomainTable key={domain.domain} domain={domain} overview={overview} props={props} />
      ))}
    </Stack>
  );
}

export function ScorecardSection(props: ScorecardSectionProps) {
  return (
    <Box data-evals-section="scorecard" sx={{ minWidth: 0 }}>
      <Stack gap="md">
        <ScorecardFilters {...props} />
        <ReadGate read={props.overview} what="scorecard">
          {(overview) => <ScorecardBody overview={overview} props={props} />}
        </ReadGate>
        <Text role="micro" tone="secondary" weight={UI_WEIGHT.regular}>
          Estimates are observational monitoring series, not experiment results.
        </Text>
      </Stack>
    </Box>
  );
}
