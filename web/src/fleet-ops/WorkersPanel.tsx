import { Box } from "@mui/material";
import { EvidenceCard } from "../observability/DashboardPrimitives";
import { Stack, Text, useUiTokens } from "../ui/primitives";
import { UI_RADIUS, UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";
import {
  buildFleetStateCli,
  formatLeaseExpiry,
  jobStateTone,
  shortOid,
  type WorkerProjection,
  type WorkersViewProjection,
} from "./fleetOpsModel";
import { EmptyProjection, OpsPill, StatGrid, StatTile } from "./FleetOpsPrimitives";
import type { FleetOpsClipboardActions } from "./useFleetOpsDashboard";

function WorkerRowCard({ item }: { item: WorkerProjection }) {
  const tokens = useUiTokens();
  const { worker, activeJobs } = item;
  return (
    <EvidenceCard>
      <Stack gap="sm">
        <Stack direction="row" align="center" justify="space-between" gap="sm" wrap>
          <Stack direction="row" align="center" gap="xs" wrap>
            <Text role="mono" weight={UI_WEIGHT.strong} tone="primary">
              {worker.worker_id}
            </Text>
            <OpsPill label={`host ${worker.host_id}`} mono />
            <OpsPill label={worker.arch || "unknown arch"} mono />
            {worker.runtime_only ? (
              <OpsPill label="runtime_only · builds excluded" tone="warning" dot />
            ) : (
              <OpsPill
                label={item.leasedCount > 0 ? `${item.leasedCount} leased` : "pull-ready · idle"}
                tone={item.leasedCount > 0 ? "accent" : "success"}
                dot
              />
            )}
          </Stack>
          <Stack direction="row" align="center" gap="xs" wrap>
            <OpsPill
              label={`${worker.max_nix_jobs} nix job${worker.max_nix_jobs === 1 ? "" : "s"}`}
              mono
            />
            <OpsPill label={`${worker.max_nix_cores} cores`} mono />
            {item.heavyLeasedCount > 0 ? (
              <OpsPill label={`${item.heavyLeasedCount} heavy`} tone="warning" mono />
            ) : null}
          </Stack>
        </Stack>

        {worker.runtime_only ? (
          <Text role="caption" tone="warning">
            Excluded from CI build execution (`runtime_only=true`, e.g. OVH runtime boundary).
          </Text>
        ) : null}

        <Stack direction="row" align="center" gap="xs" wrap>
          <Text role="micro" tone="muted">
            Capabilities:
          </Text>
          {worker.capabilities.length > 0 ? (
            worker.capabilities.map((cap) => <OpsPill key={cap} label={cap} mono />)
          ) : (
            <Text role="micro" tone="secondary">
              default
            </Text>
          )}
        </Stack>

        {activeJobs.length > 0 ? (
          <Stack gap="xs">
            <Text role="micro" tone="muted">
              Active leased jobs ({activeJobs.length})
            </Text>
            {activeJobs.map((job) => (
              <Box
                key={job.job_id}
                sx={{
                  p: uiSize(8),
                  borderRadius: `${UI_RADIUS.control}px`,
                  border: `1px solid ${tokens.border.subtle}`,
                  bgcolor: tokens.surface.subtle,
                }}
              >
                <Stack direction="row" align="center" justify="space-between" gap="xs" wrap>
                  <Stack direction="row" align="center" gap="xs" wrap>
                    <OpsPill label={job.state} tone={jobStateTone(job.state)} dot mono />
                    <Text role="mono" tone="primary">
                      {job.job_id}
                    </Text>
                    <OpsPill label={`${job.repo} · ${job.target_branch}`} mono />
                    <OpsPill label={shortOid(job.candidate_oid)} mono />
                    <OpsPill label={job.kind} mono />
                    <OpsPill label={job.weight} />
                  </Stack>
                  <Text role="micro" tone="secondary" tabular>
                    {formatLeaseExpiry(job.lease_expires_at_ms)}
                  </Text>
                </Stack>
              </Box>
            ))}
          </Stack>
        ) : null}
      </Stack>
    </EvidenceCard>
  );
}

export function WorkersPanel({
  projection,
  repo,
  clipboard,
  compact,
}: {
  projection: WorkersViewProjection;
  repo: string | null;
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  return (
    <Stack gap="md" data-fleet-ops-panel="workers">
      <StatGrid>
        <StatTile label="Workers" value={projection.totals.total} />
        <StatTile label="Build-capable" value={projection.totals.buildCapable} tone="success" />
        <StatTile
          label="Runtime-only"
          value={projection.totals.runtimeOnly}
          tone={projection.totals.runtimeOnly > 0 ? "warning" : "neutral"}
        />
        <StatTile label="Nix job cap" value={projection.totals.maxNixJobs} />
        <StatTile label="Nix cores cap" value={projection.totals.maxNixCores} />
        <StatTile label="Active leases" value={projection.totals.activeLeases} tone="accent" />
      </StatGrid>
      {projection.items.length === 0 ? (
        <EmptyProjection
          title="No registered CI workers match the active filter"
          description="Pull-based CI workers register their host architecture, capabilities, Nix concurrency bounds, and runtime_only boundaries with the Controller."
          command={buildFleetStateCli(repo)}
          clipboard={clipboard}
          compact={compact}
        />
      ) : (
        <Stack gap="sm">
          {projection.items.map((item) => (
            <WorkerRowCard key={item.worker.worker_id} item={item} />
          ))}
        </Stack>
      )}
    </Stack>
  );
}
