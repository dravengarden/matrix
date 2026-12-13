import { Box } from "@mui/material";
import { EvidenceCard } from "../observability/DashboardPrimitives";
import { Stack, Text, useUiTokens } from "../ui/primitives";
import { UI_RADIUS, UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";
import {
  buildFleetStateCli,
  type FleetViewProjection,
  type HostPostureProjection,
} from "./fleetOpsModel";
import { EmptyProjection, OpsPill, StatGrid, StatTile } from "./FleetOpsPrimitives";
import type { FleetOpsClipboardActions } from "./useFleetOpsDashboard";

function HeadroomPolicyStrip({ host }: { host: HostPostureProjection }) {
  const tokens = useUiTokens();
  if (!host.policy) {
    return (
      <Text role="micro" tone="muted">
        Headroom policy: not reported
      </Text>
    );
  }
  const { policy } = host;
  const cpuPct = Math.round(policy.min_cpu_free_ratio * 100);
  const metrics = [
    { label: "Min CPU free", value: `${cpuPct}%` },
    { label: "Min mem free", value: `${policy.min_mem_available_gib} GiB` },
    { label: "Max IO PSI10", value: String(policy.max_io_psi_avg10) },
    {
      label: "Heavy job cap",
      value: `${host.heavyLeasedJobs}/${policy.max_concurrent_heavy_jobs}`,
    },
  ];
  return (
    <Box
      sx={{
        display: "grid",
        gridTemplateColumns: "repeat(2, minmax(0, 1fr))",
        gap: uiSize(6),
        "@container fleet-ops (min-width: 580px)": {
          gridTemplateColumns: "repeat(4, minmax(0, 1fr))",
        },
      }}
    >
      {metrics.map((metric) => (
        <Box
          key={metric.label}
          sx={{
            px: uiSize(8),
            py: uiSize(6),
            borderRadius: `${UI_RADIUS.control}px`,
            border: `1px solid ${tokens.border.subtle}`,
            bgcolor: tokens.surface.subtle,
          }}
        >
          <Text role="micro" tone="muted" truncate>
            {metric.label}
          </Text>
          <Text role="mono" tone="primary" tabular>
            {metric.value}
          </Text>
        </Box>
      ))}
    </Box>
  );
}

function HostPostureCard({ host }: { host: HostPostureProjection }) {
  return (
    <EvidenceCard>
      <Stack gap="sm" data-fleet-ops-host={host.hostId}>
        <Stack direction="row" align="center" justify="space-between" gap="sm" wrap>
          <Stack direction="row" align="center" gap="xs" wrap>
            <Text role="title" as="h3" sx={{ m: 0 }}>
              {host.hostId}
            </Text>
            {host.runtimeOnly ? (
              <OpsPill label="runtime_only · CI builds excluded" tone="warning" dot />
            ) : host.posture === "build_host" ? (
              <OpsPill label="Build-capable host" tone="success" dot />
            ) : (
              <OpsPill label="Worker-only registration" tone="neutral" />
            )}
          </Stack>
          <Stack direction="row" align="center" gap="xs" wrap>
            <OpsPill
              label={`${host.workerCount} worker${host.workerCount === 1 ? "" : "s"}`}
              mono
            />
            <OpsPill label={`${host.maxNixJobs} nix jobs`} mono />
            <OpsPill label={`${host.maxNixCores} cores`} mono />
            <OpsPill
              label={`${host.activeLeasedJobs} active lease${host.activeLeasedJobs === 1 ? "" : "s"}`}
              tone={host.activeLeasedJobs > 0 ? "accent" : "neutral"}
              mono
            />
          </Stack>
        </Stack>

        {host.runtimeOnly ? (
          <Text role="caption" tone="warning">
            Runtime-only boundary active: CI scheduler never dispatches Nix builds or gate slices to
            this host.
          </Text>
        ) : (
          <Text role="caption" tone="secondary">
            Argus headroom gate guards interactive latency before admitting heavy Nix builds.
          </Text>
        )}

        <HeadroomPolicyStrip host={host} />

        {host.workers.length > 0 ? (
          <Stack direction="row" align="center" gap="xs" wrap>
            <Text role="micro" tone="muted" weight={UI_WEIGHT.medium}>
              Registered workers:
            </Text>
            {host.workers.map((worker) => (
              <OpsPill
                key={worker.worker_id}
                label={`${worker.worker_id} (${worker.arch || "any"})`}
                tone={worker.runtime_only ? "warning" : "neutral"}
                mono
              />
            ))}
          </Stack>
        ) : null}
      </Stack>
    </EvidenceCard>
  );
}

export function FleetPanel({
  projection,
  repo,
  clipboard,
  compact,
}: {
  projection: FleetViewProjection;
  repo: string | null;
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  return (
    <Stack gap="md" data-fleet-ops-panel="fleet">
      <StatGrid>
        <StatTile label="Hosts" value={projection.totals.totalHosts} />
        <StatTile label="Build hosts" value={projection.totals.buildHosts} tone="success" />
        <StatTile
          label="Runtime-only"
          value={projection.totals.runtimeOnlyHosts}
          tone={projection.totals.runtimeOnlyHosts > 0 ? "warning" : "neutral"}
        />
        <StatTile label="Fleet Nix jobs" value={projection.totals.totalNixJobs} />
        <StatTile label="Fleet Nix cores" value={projection.totals.totalNixCores} />
        <StatTile label="Active leases" value={projection.totals.activeLeases} tone="accent" />
      </StatGrid>
      {projection.hosts.length === 0 ? (
        <EmptyProjection
          title="No registered fleet hosts in snapshot"
          description="Host headroom policies and runtime_only boundaries (Hawk, Falcon, OVH) appear here once CI workers register."
          command={buildFleetStateCli(repo)}
          clipboard={clipboard}
          compact={compact}
        />
      ) : (
        <Stack gap="sm">
          {projection.hosts.map((host) => (
            <HostPostureCard key={host.hostId} host={host} />
          ))}
        </Stack>
      )}
    </Stack>
  );
}
