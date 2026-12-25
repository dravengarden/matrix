import { forgetPerformanceAggregationCapability } from "./auth/authTypes";
import { startUiResponseCapture } from "./uiResponseCapture";
import type { PerformanceEngine, PerformancePlatform } from "./frontendPerformancePolicy";
import { startFrontendPerformanceSignals } from "./frontendPerformanceSignals";
import { OtlpTransport } from "./otelTransport";
import { PERFORMANCE_TRANSPORT_MAX_AGE_MS } from "./performanceIdle";
import { newUuid } from "./uuid";
import { startPerformanceDrain } from "./performanceDrain";
import {
  type BufferedPerformanceMonitor,
  type PerformanceOperation,
  type PerformanceSurface,
  performanceOperations,
} from "./services/performanceMonitor";
import { isUiTelemetryBusy } from "./uiTelemetry";

const OPERATIONS = Object.keys(performanceOperations) as PerformanceOperation[];

interface CaptureOptions {
  monitor: BufferedPerformanceMonitor;
  uiResponse?: boolean;
  surface: PerformanceSurface;
  platform: PerformancePlatform;
  engine: PerformanceEngine;
  scheduleCheck?: (check: () => boolean) => () => void;
  transport?: OtlpTransport;
  interactionBusy?: () => boolean;
  onRefused?: () => void;
}

/** An explicitly enabled collector owns its own transport. The ordinary
 * telemetry timer and page-exit beacon never flush this queue. */
export function startPerformanceCapture({
  monitor,
  uiResponse = false,
  surface,
  platform,
  engine,
  transport: suppliedTransport,
  onRefused,
  interactionBusy = isUiTelemetryBusy,
  scheduleCheck,
}: CaptureOptions): { stop(): void; readonly droppedSamples: number } {
  if (!monitor.enabled) {
    return { stop() {}, droppedSamples: 0 };
  }
  const transport =
    suppliedTransport ??
    new OtlpTransport(
      async (url, init) => {
        const response = await globalThis.fetch(url, init);
        if (response.status === 403 && !init?.signal?.aborted) {
          drain.stop();
          onRefused?.();
        } else if (response.status === 400 && monitor.aggregated) {
          // The owner replaces this collector with a queued one.
          forgetPerformanceAggregationCapability();
        }
        return response;
      },
      Date.now,
      newUuid,
      PERFORMANCE_TRANSPORT_MAX_AGE_MS,
    );
  const stopUiResponse = uiResponse ? startUiResponseCapture(monitor, surface) : () => {};
  const stopSignals = startFrontendPerformanceSignals(monitor, surface, engine, uiResponse);
  const drain = startPerformanceDrain({
    monitor,
    operations: OPERATIONS,
    surface,
    platform,
    engine,
    interactionBusy,
    transport,
    ...(scheduleCheck && { scheduleCheck }),
    onStop() {
      stopSignals();
      stopUiResponse();
    },
  });
  return drain;
}
