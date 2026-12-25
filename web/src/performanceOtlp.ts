import { type HrTime, ValueType } from "@opentelemetry/api";
import { ProtobufMetricsSerializer } from "@opentelemetry/otlp-transformer";
import { resourceFromAttributes } from "@opentelemetry/resources";
import {
  AggregationTemporality,
  DataPointType,
  type HistogramMetricData,
} from "@opentelemetry/sdk-metrics";
import type { PerformanceEngine, PerformancePlatform } from "./frontendPerformancePolicy";
import {
  type PerformanceCoverage,
  type PerformanceOperation,
  type PerformanceOperationDefinition,
  type PerformanceSample,
  type PerformanceSurface,
  foldPerformanceSamples,
  performanceBounds,
  performanceOperations,
} from "./services/performanceMonitor";
import type { PerformanceHistogram } from "./services/performanceHistograms";

export interface PerformanceIdentity {
  surface: PerformanceSurface;
  platform: PerformancePlatform;
  engine: PerformanceEngine;
  build: string;
}

export interface PerformanceDelivery {
  page: string;
  sequence: number;
  previous: PerformanceCoverage;
  current: PerformanceCoverage;
  fromMs: number;
  toMs: number;
}

function epochTime(epochMs: number): HrTime {
  return [Math.floor(epochMs / 1000), (epochMs % 1000) * 1_000_000];
}

type Point = HistogramMetricData["dataPoints"][number];

/** Encode queued samples of one operation. */
export function encodePerformanceBatch(
  operation: PerformanceOperation,
  samples: readonly PerformanceSample[],
  identity: PerformanceIdentity,
  delivery: PerformanceDelivery,
): { bytes: Uint8Array | undefined; points: number } {
  return encodePerformanceHistograms(
    operation, foldPerformanceSamples(operation, samples), identity, delivery,
  );
}

/** Form one immutable OTLP request for one operation. Histogram and delivery
 * counts share admission and the transport's retry identity. */
export function encodePerformanceHistograms(
  operation: PerformanceOperation,
  histograms: readonly PerformanceHistogram[],
  identity: PerformanceIdentity,
  delivery: PerformanceDelivery,
): { bytes: Uint8Array | undefined; points: number } {
  const definition: PerformanceOperationDefinition = performanceOperations[operation];
  const startTime = epochTime(delivery.fromMs);
  const endTime = epochTime(delivery.toMs);
  const metadata = {
    engine: identity.engine,
    build: identity.build,
    page: delivery.page,
    sequence: delivery.sequence,
    begun: delivery.current.begun,
    begun_before: delivery.previous.begun,
    ended: delivery.current.ended,
    dropped_active: delivery.current.droppedActive,
    dropped_active_before: delivery.previous.droppedActive,
    dropped_buffer: delivery.current.droppedBuffer,
    dropped_buffer_before: delivery.previous.droppedBuffer,
    pending: delivery.current.pending,
    pending_before: delivery.previous.pending,
  };
  const point = (
    milestone: string,
    row: Pick<PerformanceHistogram, "outcome" | "buckets" | "count" | "sum"> & Partial<PerformanceHistogram>,
  ): Point => ({
    startTime,
    endTime,
    attributes: {
      ...metadata, milestone, outcome: row.outcome,
      ...(row.source && { source: row.source }), ...row.stallContext, ...row.uiResponse,
    },
    value: {
      buckets: { boundaries: performanceBounds, counts: row.buckets },
      count: row.count,
      sum: row.sum,
    },
  });
  const dataPoints = histograms
    .filter((row) => row.surface === identity.surface)
    .map((row) => point(row.milestone, row));
  // Preserve coverage when every begun operation is still active or was dropped.
  if (dataPoints.length === 0) {
    const buckets = performanceBounds.map(() => 0).concat(0);
    dataPoints.push(point("coverage", { outcome: "completed", buckets, count: 0, sum: 0 }));
  }
  const metric: HistogramMetricData = {
    descriptor: { name: definition.metric, unit: "s", description: "", valueType: ValueType.DOUBLE },
    aggregationTemporality: AggregationTemporality.DELTA,
    dataPointType: DataPointType.HISTOGRAM,
    dataPoints,
  };
  return {
    bytes: ProtobufMetricsSerializer.serializeRequest({
      resource: resourceFromAttributes({
        "service.name": "cowboy-web",
        "cowboy.platform": identity.platform,
        "cowboy.surface": identity.surface,
      }),
      scopeMetrics: [{ scope: { name: "cowboy.web", version: "2" }, metrics: [metric] }],
    }),
    points: dataPoints.length,
  };
}
