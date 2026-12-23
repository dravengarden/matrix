import { Box } from "@mui/material";
import type { EvalsReleaseMarker, EvalsSeriesPoint, EvalsUnit } from "../api/evalsApi";
import { formatCount, formatTimestamp, formatValue, intervalLabel } from "../model";
import { useUiTokens } from "../../ui/primitives";
import {
  chartBox,
  ChartReadout,
  ChartSvg,
  FocusMark,
  ReleaseMarks,
  TimeAxis,
  useChartFocus,
  ValueAxis,
} from "./ChartParts";
import {
  bandPaths,
  isolatedIntervals,
  linear,
  linePaths,
  valueDomain,
  type ChartPoint,
  type Domain,
} from "./scale";

export function seriesPointLabel(
  point: EvalsSeriesPoint,
  unit: EvalsUnit,
  hourly: boolean,
): string {
  const when = hourly
    ? formatTimestamp(point.bucket_start_ms)
    : formatTimestamp(point.bucket_start_ms).slice(0, 10);
  const estimate = formatValue(point.estimate, unit);
  const interval = intervalLabel(point.ci, point.ci_unavailable, unit);
  return `${when}: ${estimate} ${interval}, ${formatCount(point.n_units)} sessions${point.partial ? ", partial bucket" : ""}`;
}

export function seriesDomain(points: readonly EvalsSeriesPoint[]): Domain {
  return valueDomain(points.map((p) => ({ x: p.bucket_start_ms, estimate: p.estimate, ci: p.ci })));
}

export function timeDomain(points: readonly EvalsSeriesPoint[], bucketMs: number): Domain {
  if (points.length === 0) return [0, 1];
  return [points[0]!.bucket_start_ms, points.at(-1)!.bucket_start_ms + bucketMs];
}

/** Estimate with a 95% band; null intervals are gaps, isolated intervals are
 * whiskers, and partial buckets are hollow with a dashed approach. */
export function TimeSeriesBand({
  points,
  unit,
  markers = [],
  label,
  compact = false,
  bucketMs = 86_400_000,
  yDomain,
  height,
  chartId,
}: {
  points: readonly EvalsSeriesPoint[];
  unit: EvalsUnit;
  markers?: readonly EvalsReleaseMarker[];
  label: string;
  compact?: boolean;
  bucketMs?: number;
  yDomain?: Domain;
  height?: number;
  chartId?: string;
}) {
  const tokens = useUiTokens();
  const focus = useChartFocus();
  const box = chartBox(compact, height);
  const hourly = bucketMs < 86_400_000;
  const xDomain = timeDomain(points, bucketMs);
  const yd = yDomain ?? seriesDomain(points);
  const x = linear(xDomain, [box.left, box.width - box.right]);
  const y = linear(yd, [box.height - box.bottom, box.top]);
  const center = (point: EvalsSeriesPoint) => point.bucket_start_ms + bucketMs / 2;
  const chartPoints: ChartPoint[] = points.map((p) => ({
    x: center(p),
    estimate: p.estimate,
    ci: p.ci,
    partial: p.partial,
  }));
  const complete = chartPoints.map((p) => (p.partial ? { ...p, estimate: null } : p));
  const partialLinks = chartPoints.flatMap((point, index) => {
    const previous = chartPoints[index - 1];
    return point.partial && point.estimate !== null && previous && previous.estimate !== null
      ? [
          `M${x(previous.x).toFixed(2)} ${y(previous.estimate).toFixed(2)} L${x(point.x).toFixed(2)} ${y(point.estimate).toFixed(2)}`,
        ]
      : [];
  });
  const partialBuckets = points.filter((p) => p.partial);
  const reported = points.filter((p) => p.estimate !== null).length;
  return (
    <Box sx={{ minWidth: 0 }}>
      <ChartSvg box={box} label={label} {...(chartId ? { chartId } : {})}>
        <ValueAxis box={box} domain={yd} unit={unit} y={y} />
        {partialBuckets.map((point) => (
          <rect
            key={point.bucket_start_ms}
            data-evals-partial-bucket
            x={x(point.bucket_start_ms)}
            y={box.top}
            width={Math.max(1, x(point.bucket_start_ms + bucketMs) - x(point.bucket_start_ms))}
            height={box.height - box.top - box.bottom}
            fill={tokens.chart.grid}
            opacity={0.45}
          >
            <title>Partial bucket: data still arriving</title>
          </rect>
        ))}
        <TimeAxis box={box} domain={xDomain} x={x} compact={compact} />
        {bandPaths(chartPoints, x, y).map((d) => (
          <path key={d} d={d} fill="currentColor" opacity={0.16} data-evals-ci-band />
        ))}
        {isolatedIntervals(chartPoints).map((p) => (
          <line
            key={p.x}
            x1={x(p.x)}
            x2={x(p.x)}
            y1={y(p.ci![0])}
            y2={y(p.ci![1])}
            stroke="currentColor"
            opacity={0.45}
            strokeWidth={2}
            vectorEffect="non-scaling-stroke"
          />
        ))}
        {linePaths(complete, x, y).map((d) => (
          <path
            key={d}
            d={d}
            fill="none"
            stroke="currentColor"
            strokeWidth={1.8}
            strokeLinejoin="round"
            vectorEffect="non-scaling-stroke"
          />
        ))}
        {partialLinks.map((d) => (
          <path
            key={d}
            d={d}
            fill="none"
            stroke="currentColor"
            strokeWidth={1.6}
            strokeDasharray="3 3"
            vectorEffect="non-scaling-stroke"
          />
        ))}
        <ReleaseMarks
          box={box}
          markers={markers}
          domain={xDomain}
          x={x}
          onFocus={focus.setActive}
        />
        {points.map((point) =>
          point.estimate === null ? null : (
            <FocusMark
              key={point.bucket_start_ms}
              cx={x(center(point))}
              cy={y(point.estimate)}
              hollow={point.partial || point.ci === null}
              label={seriesPointLabel(point, unit, hourly)}
              onFocus={focus.setActive}
            />
          ),
        )}
      </ChartSvg>
      <ChartReadout
        text={focus.active}
        fallback={`${reported} of ${points.length} buckets reported${partialBuckets.length ? "; shaded bucket is partial" : ""}. Hollow points have no interval.`}
      />
    </Box>
  );
}
