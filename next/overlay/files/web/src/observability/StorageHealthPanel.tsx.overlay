import { Box } from "@mui/material";
import type {
  StoreHealth,
  ObservabilityOverview,
  RuntimeStorageHealth,
} from "../api/observabilityApi";
import { CapacityMeter, MetricFacts } from "../InfoMetricVisuals";
import { ClientStorageInfoSection } from "../InfoRuntimeMetrics";
import { formatBytes } from "../machineResources";
import { Notice, Stack, StatusBadge, Text } from "../ui/primitives";
import { UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";
import { EvidenceCard } from "./DashboardPrimitives";
import { formatCount, formatTime } from "./dashboardModel";

function bytes(value: number | null | undefined): string {
  return value == null ? "Not reported" : formatBytes(value);
}

function duration(seconds: number | undefined): string {
  if (seconds === undefined) return "Not reported";
  if (seconds > 0 && seconds % 86_400 === 0) return `${seconds / 86_400}d`;
  if (seconds > 0 && seconds % 3_600 === 0) return `${seconds / 3_600}h`;
  if (seconds > 0 && seconds % 60 === 0) return `${seconds / 60}m`;
  return `${seconds}s`;
}

function StoreMeasurements({ store }: { store: StoreHealth }) {
  if (!store.available)
    return (
      <Notice tone="neutral" compact>
        Store unavailable; capacity and rotation measurements are not reported.
      </Notice>
    );
  if (store.policy === undefined)
    return (
      <Notice tone="neutral" compact>
        Size, age and limits are not reported.
      </Notice>
    );
  return (
    <>
      <CapacityMeter
        label="Bytes used"
        value={store.bytes_used}
        total={store.policy?.max_bytes}
        format={formatBytes}
      />
      <MetricFacts
        items={[
          { label: "Segments", value: formatCount(store.segment_count) },
          { label: "Segment cap", value: bytes(store.policy?.segment_bytes) },
          { label: "Retain", value: duration(store.policy?.retain_seconds) },
          { label: "Rotate every", value: duration(store.policy?.rotate_seconds) },
          { label: "Oldest record", value: formatTime(store.oldest_record_ms) },
          ...(store.evictions === undefined
            ? []
            : [{ label: "Evicted segments", value: formatCount(store.evictions) }]),
          ...(store.expired_records === undefined
            ? []
            : [{ label: "Expired records", value: formatCount(store.expired_records) }]),
          ...(store.maintained_ms === undefined
            ? []
            : [
                {
                  label: "Last maintenance",
                  value:
                    store.maintained_ms === 0
                      ? "Not yet recorded"
                      : formatTime(store.maintained_ms),
                },
              ]),
        ]}
      />
      {store.retention_limited && (
        <Notice tone="warning" compact>
          Oldest retained record is after the requested start.
        </Notice>
      )}
    </>
  );
}

function StoreCard({ title, store }: { title: string; store: StoreHealth }) {
  const health = store.health;
  const kept = store.policy === undefined ? "Available" : "Retained";
  return (
    <EvidenceCard>
      <Stack direction="row" align="center" justify="space-between" wrap>
        <Text role="body" weight={UI_WEIGHT.strong}>
          {title}
        </Text>
        <StatusBadge label={store.available ? kept : "Unavailable"} tone="neutral" />
      </Stack>
      <StoreMeasurements store={store} />
      <Text role="overline" tone="secondary">
        Process-local counters
      </Text>
      <MetricFacts
        items={[
          { label: "Accepted batches", value: formatCount(health.accepted) },
          ...(health.accepted_events === undefined
            ? []
            : [{ label: "Accepted events", value: formatCount(health.accepted_events) }]),
          { label: "Refused", value: formatCount(health.refused) },
          {
            label: "Dropped",
            value: formatCount(health.dropped),
            ...(health.dropped > 0 ? { tone: "warning" as const } : {}),
          },
          {
            label: "Write errors",
            value: formatCount(health.errors),
            ...(health.errors > 0 ? { tone: "warning" as const } : {}),
          },
          ...(health.maintenance_runs === undefined
            ? []
            : [{ label: "Maintenance runs", value: formatCount(health.maintenance_runs) }]),
          ...(health.maintenance_failures === undefined
            ? []
            : [
                {
                  label: "Maintenance failures",
                  value: formatCount(health.maintenance_failures),
                  ...(health.maintenance_failures > 0 ? { tone: "warning" as const } : {}),
                },
              ]),
        ]}
      />
      <Text role="micro" tone="secondary">
        Accepted admission is not a durability or delivery receipt.
      </Text>
    </EvidenceCard>
  );
}

function RuntimeCard({ runtime }: { runtime: RuntimeStorageHealth }) {
  return (
    <EvidenceCard>
      <Text role="body" weight={UI_WEIGHT.strong}>
        Controller runtime
      </Text>
      <CapacityMeter
        label="Database bytes"
        value={runtime.db_bytes ?? undefined}
        format={formatBytes}
      />
      <MetricFacts
        items={[
          { label: "Daemon RSS", value: bytes(runtime.daemon_rss_bytes) },
          { label: "Daemon peak RSS", value: bytes(runtime.daemon_rss_peak_bytes) },
          { label: "Cgroup memory", value: bytes(runtime.cgroup_memory_bytes) },
          { label: "Cgroup peak memory", value: bytes(runtime.cgroup_memory_peak_bytes) },
        ]}
      />
      <Text role="micro" tone="secondary">
        Measured storage and memory; no configured limit is inferred.
      </Text>
    </EvidenceCard>
  );
}

export function StorageHealthPanel({ report }: { report: ObservabilityOverview }) {
  const { storage, pilot } = report;
  return (
    <Stack gap="md">
      <EvidenceCard>
        <Stack direction="row" wrap align="center" justify="space-between">
          <Text role="body" weight={UI_WEIGHT.strong}>
            Performance pilot
          </Text>
          <StatusBadge
            label={pilot.enabled ? "Enabled" : "Disabled"}
            tone={pilot.enabled ? "info" : "neutral"}
          />
        </Stack>
        <MetricFacts
          items={[
            { label: "Collection scope", value: pilot.scope },
            {
              label: "Local scan",
              value:
                report.local_query_complete && !report.truncated && !report.ui_anomalies.truncated
                  ? "Complete"
                  : "Incomplete",
            },
            { label: "Performance coverage", value: report.coverage_status.replaceAll("_", " ") },
          ]}
        />
        <Text role="caption" tone="secondary">
          Observability settings and remediation are managed by AI via /matrix:perf and Matrix
          CLI/MCP.
        </Text>
      </EvidenceCard>
      <Box
        sx={{
          display: "grid",
          gap: uiSize(8),
          gridTemplateColumns: "minmax(0,1fr)",
          "@container observability (min-width: 620px)": {
            gridTemplateColumns: "repeat(2,minmax(0,1fr))",
          },
        }}
      >
        <StoreCard title="Frontend performance" store={storage.frontend_performance} />
        <StoreCard title="UI logs" store={storage.ui_logs} />
        <StoreCard title="Controller logs" store={storage.controller_logs} />
        <RuntimeCard runtime={storage.runtime} />
      </Box>
      <EvidenceCard>
        <Text role="body" weight={UI_WEIGHT.strong}>
          Client storage · this device
        </Text>
        <ClientStorageInfoSection />
      </EvidenceCard>
    </Stack>
  );
}
