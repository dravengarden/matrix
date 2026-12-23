import { Box } from "@mui/material";
import type {
  EvalsCompare,
  EvalsDrilldown,
  EvalsExemplars,
  EvalsMetricDecl,
  EvalsMetricResponse,
} from "./api/evalsApi";
import { ChartFrame, DataTable, type FrameActions } from "./ChartFrame";
import { ControlChart } from "./charts/ControlChart";
import { HistogramEcdf } from "./charts/HistogramEcdf";
import { SmallMultiples } from "./charts/SmallMultiples";
import { seriesPointLabel, TimeSeriesBand } from "./charts/TimeSeriesBand";
import type { EvalsCompareSpec, EvalsGranularity, EvalsViewState, EvalsWindow } from "./deepLink";
import { ComparePanel, DrilldownPanel, ExemplarsPanel } from "./ExplorerPanels";
import { OmittedNotice, ReadGate, TogglePills } from "./EvalsPrimitives";
import {
  controlCsv,
  directionLabel,
  distributionCsv,
  formatValue,
  intervalLabel,
  omittedLabel,
  reasonLabel,
  seriesCsv,
} from "./model";
import { WINDOW_OPTIONS } from "./ScorecardSection";
import type { EvalsRead } from "./useEvalsWorkspace";
import { FilterPills } from "../observability/DashboardPrimitives";
import { Notice, Stack, Text } from "../ui/primitives";

type Query = Readonly<Record<string, unknown>> | null;

export interface MetricExplorerProps {
  state: EvalsViewState;
  metrics: readonly { id: string; title: string }[];
  decl: EvalsMetricDecl | null;
  metric: EvalsRead<EvalsMetricResponse>;
  metricQuery: Query;
  dim: string | null;
  drilldown: EvalsRead<EvalsDrilldown>;
  drilldownQuery: Query;
  compare: EvalsRead<EvalsCompare>;
  compareQuery: Query;
  exemplars: EvalsRead<EvalsExemplars>;
  exemplarsQuery: Query;
  compact: boolean;
  frame: FrameActions;
  onOpenMetric: (metric: string) => void;
  onWindow: (window: EvalsWindow) => void;
  onGranularity: (granularity: EvalsGranularity) => void;
  onBy: (by: string | null) => void;
  onSharedY: (shared: boolean) => void;
  onDim: (dim: string) => void;
  onCompare: (spec: EvalsCompareSpec | null) => void;
  onOpenSession: (id: string) => void;
}

function ExplorerControls(props: MetricExplorerProps) {
  const { state, decl, compact } = props;
  const granularities = [
    { value: "auto" as const, label: "Auto" },
    ...(state.window === "28d" || state.window === "90d"
      ? []
      : [{ value: "hour" as const, label: "Hour" }]),
    { value: "day" as const, label: "Day" },
  ];
  return (
    <Stack gap="sm">
      <FilterPills
        label="Metric"
        options={props.metrics.map((metric) => ({ value: metric.id, label: metric.title }))}
        value={state.metric ?? ""}
        onChange={props.onOpenMetric}
        compact={compact}
      />
      <Stack direction="row" gap="md" wrap align="flex-end">
        <FilterPills
          label="Window"
          options={WINDOW_OPTIONS}
          value={state.window}
          onChange={props.onWindow}
          compact={compact}
        />
        <FilterPills
          label="Granularity"
          options={granularities}
          value={
            granularities.some((g) => g.value === state.granularity) ? state.granularity : "day"
          }
          onChange={props.onGranularity}
          compact={compact}
        />
        {decl && (
          <FilterPills
            label="Split by"
            options={[
              { value: "", label: "None" },
              ...decl.strata.map((value) => ({ value, label: value.replaceAll("_", " ") })),
            ]}
            value={state.by ?? ""}
            onChange={(value) => props.onBy(value === "" ? null : value)}
            compact={compact}
          />
        )}
        {state.by && (
          <TogglePills
            label="Scale"
            options={[{ value: "shared", label: "Shared y-scale" }]}
            selected={state.sharedY ? ["shared"] : []}
            onToggle={() => props.onSharedY(!state.sharedY)}
            compact={compact}
          />
        )}
      </Stack>
    </Stack>
  );
}

function SeriesFrame({ data, props }: { data: EvalsMetricResponse; props: MetricExplorerProps }) {
  const { state, compact, frame } = props;
  const unit = data.metric.unit;
  const hourly = data.resolved_query.granularity === "hour";
  const bucketMs = hourly ? 3_600_000 : 86_400_000;
  const summary = data.summary;
  const label = `${data.metric.title} over ${state.window}`;
  const single = data.series.length === 1 && data.series[0]!.stratum === null;
  return (
    <ChartFrame
      id="series"
      title={label}
      subtitle={`${formatValue(summary.estimate, unit)} ${intervalLabel(summary.ci, summary.ci_unavailable, unit)} · ${directionLabel(data.metric.direction)}`}
      observational
      source={{
        read: "metric",
        query: props.metricQuery ?? {},
        resolved: data.resolved_query,
        n: { units: summary.n_units, events: summary.n_events },
      }}
      actions={frame}
      csv={seriesCsv("series", data.series)}
      compact={compact}
      table={
        <DataTable
          caption={label}
          header={["Stratum", "Bucket"]}
          rows={data.series.flatMap((series) =>
            series.points.map((point) => [
              series.stratum ?? "all",
              seriesPointLabel(point, unit, hourly),
            ]),
          )}
        />
      }
      notes={<OmittedNotice text={omittedLabel(data.omitted)} />}
    >
      {single ? (
        <TimeSeriesBand
          points={data.series[0]!.points}
          unit={unit}
          markers={data.release_markers}
          label={label}
          compact={compact}
          bucketMs={bucketMs}
          chartId="series"
        />
      ) : (
        <SmallMultiples
          series={data.series}
          unit={unit}
          markers={data.release_markers}
          sharedY={state.sharedY}
          compact={compact}
          bucketMs={bucketMs}
          label={label}
        />
      )}
    </ChartFrame>
  );
}

function DistributionFrame({
  data,
  props,
}: {
  data: EvalsMetricResponse;
  props: MetricExplorerProps;
}) {
  const distribution = data.distribution;
  if (!distribution || data.metric.statistic !== "quantile") return null;
  const unit = data.metric.unit;
  return (
    <ChartFrame
      id="distribution"
      title="Distribution"
      subtitle={`Merged ${distribution.resolution} histogram of ${distribution.measure}; quantiles have ${distribution.resolution} resolution.`}
      source={{ read: "metric", query: props.metricQuery ?? {}, resolved: data.resolved_query }}
      actions={props.frame}
      csv={distributionCsv(distribution)}
      compact={props.compact}
      table={
        <DataTable
          caption="Histogram buckets"
          header={["Lower", "Upper", "Count", "ECDF"]}
          numeric={[0, 1, 2, 3]}
          rows={distributionCsv(distribution).rows.map((row) => [
            formatValue(row[0] as number, unit),
            formatValue(row[1] as number, unit),
            String(row[2]),
            row[3] === null ? "—" : `${((row[3] as number) * 100).toFixed(1)}%`,
          ])}
        />
      }
    >
      <HistogramEcdf
        distribution={distribution}
        unit={unit}
        label={`Distribution of ${distribution.measure}`}
        compact={props.compact}
        quantile={
          data.metric.quantile
            ? { q: data.metric.quantile, value: data.summary.estimate }
            : undefined
        }
      />
    </ChartFrame>
  );
}

function ControlFrame({ data, props }: { data: EvalsMetricResponse; props: MetricExplorerProps }) {
  const unit = data.metric.unit;
  const overall = data.series.find((series) => series.stratum === null) ?? data.series[0];
  const values = new Map(
    (overall?.points ?? []).map((point) => [point.bucket_start_ms, point.estimate]),
  );
  const control = data.control;
  return (
    <ChartFrame
      id="control"
      title="Control chart"
      subtitle="Daily values against limits from the 28 days before the window."
      observational
      source={{ read: "metric", query: props.metricQuery ?? {}, resolved: data.resolved_query }}
      actions={props.frame}
      csv={control ? controlCsv(control, values) : undefined}
      compact={props.compact}
      table={
        control ? (
          <DataTable
            caption="Control chart points"
            header={["Day", "Value", "LCL", "UCL", "Signal"]}
            numeric={[1, 2, 3]}
            rows={controlCsv(control, values).rows.map((row) => [
              String(row[0]).slice(0, 10),
              formatValue(row[1] as number | null, unit),
              formatValue(row[3] as number, unit),
              formatValue(row[4] as number, unit),
              row[5] ? "signal" : "",
            ])}
          />
        ) : undefined
      }
    >
      {control ? (
        <ControlChart
          control={control}
          values={values}
          unit={unit}
          label={`Control chart, ${control.method}`}
          compact={props.compact}
        />
      ) : (
        <Text role="caption" tone="secondary">
          No control chart: {reasonLabel(data.control_unavailable)}.
        </Text>
      )}
    </ChartFrame>
  );
}

export function MetricExplorerSection(props: MetricExplorerProps) {
  const { state, decl } = props;
  const strataValues =
    props.drilldown.status === "ready" ? props.drilldown.data.rows.map((row) => row.value) : [];
  return (
    <Box data-evals-section="explorer" sx={{ minWidth: 0 }}>
      <Stack gap="md">
        <ExplorerControls {...props} />
        {!state.metric ? (
          <Notice tone="neutral" compact title="Choose a metric">
            Pick a metric above, or open one from the Scorecard.
          </Notice>
        ) : (
          <>
            <ReadGate read={props.metric} what="metric">
              {(data) => (
                <Stack gap="md">
                  <SeriesFrame data={data} props={props} />
                  <DistributionFrame data={data} props={props} />
                  <ControlFrame data={data} props={props} />
                </Stack>
              )}
            </ReadGate>
            {decl && (
              <>
                <DrilldownPanel
                  decl={decl}
                  dim={props.dim}
                  drilldown={props.drilldown}
                  query={props.drilldownQuery}
                  compact={props.compact}
                  frame={props.frame}
                  onDim={props.onDim}
                />
                <ComparePanel
                  decl={decl}
                  window={state.window}
                  spec={state.compare}
                  strataValues={strataValues}
                  dim={props.dim}
                  compare={props.compare}
                  query={props.compareQuery}
                  compact={props.compact}
                  frame={props.frame}
                  onCompare={props.onCompare}
                />
              </>
            )}
            <ExemplarsPanel
              exemplars={props.exemplars}
              query={props.exemplarsQuery}
              compact={props.compact}
              frame={props.frame}
              onOpenSession={props.onOpenSession}
            />
          </>
        )}
      </Stack>
    </Box>
  );
}
