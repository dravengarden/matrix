import { Box } from "@mui/material";
import { EvidenceCard } from "../observability/DashboardPrimitives";
import { Divider, Stack, Text, useUiTokens } from "../ui/primitives";
import { UI_RADIUS, UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";
import {
  buildFleetStateCli,
  changeStateTone,
  jobStateTone,
  riskTierTone,
  shortOid,
  type SpeculativeChainNode,
  type TrainLaneProjection,
  type TrainViewProjection,
} from "./fleetOpsModel";
import { CopyCliSnippet, EmptyProjection, OpsPill, StatGrid, StatTile } from "./FleetOpsPrimitives";
import type { FleetOpsClipboardActions } from "./useFleetOpsDashboard";

function SpeculativeChainBranch({ node }: { node: SpeculativeChainNode }) {
  const tokens = useUiTokens();
  const { job } = node;
  return (
    <Box
      sx={{
        pl: node.depth > 0 ? uiSize(14) : 0,
        borderLeft: node.depth > 0 ? `1px solid ${tokens.border.strong}` : "none",
      }}
    >
      <Stack gap="xs">
        <Box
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
              <Text role="mono" weight={UI_WEIGHT.strong} tone="primary">
                {job.job_id}
              </Text>
              <OpsPill label={node.shortOid} mono />
              <OpsPill label={job.kind} mono />
              <OpsPill label={job.weight} />
              {job.speculation_parent_job_id ? (
                <OpsPill
                  label={`speculates on ${job.speculation_parent_job_id}`}
                  tone="accent"
                  mono
                />
              ) : (
                <OpsPill label="lane head" tone="neutral" />
              )}
            </Stack>
            <Stack direction="row" align="center" gap="xs" wrap>
              {job.worker_id ? <OpsPill label={`worker ${job.worker_id}`} mono /> : null}
              {job.reason_code ? <OpsPill label={job.reason_code} tone="error" mono /> : null}
            </Stack>
          </Stack>
        </Box>
        {node.children.map((child) => (
          <SpeculativeChainBranch key={child.job.job_id} node={child} />
        ))}
      </Stack>
    </Box>
  );
}

function TrainLaneCard({
  lane,
  clipboard,
  compact,
}: {
  lane: TrainLaneProjection;
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  return (
    <EvidenceCard>
      <Stack gap="sm">
        <Stack direction="row" align="center" justify="space-between" gap="sm" wrap>
          <Stack direction="row" align="center" gap="xs" wrap>
            <Text role="mono" weight={UI_WEIGHT.strong} tone="primary">
              {lane.repo}
            </Text>
            <OpsPill label={lane.targetBranch} tone="accent" mono />
            <OpsPill
              label={`active depth ${lane.activeDepth}`}
              tone={lane.activeDepth > 0 ? "accent" : "neutral"}
              mono
            />
          </Stack>
          <Stack direction="row" align="center" gap="xs" wrap>
            <OpsPill
              label={`Holding isolation: ${lane.holdingCount}`}
              tone={lane.holdingCount > 0 ? "warning" : "neutral"}
              dot={lane.holdingCount > 0}
              mono
            />
            {lane.blockedCount > 0 ? (
              <OpsPill label={`Blocked: ${lane.blockedCount}`} tone="error" dot mono />
            ) : null}
          </Stack>
        </Stack>

        <Stack direction="row" align="center" gap="xs" wrap>
          <OpsPill label={`queued ${lane.queuedCount}`} tone="accent" mono />
          <OpsPill label={`leased ${lane.leasedCount}`} tone="accent" mono />
          <OpsPill label={`succeeded ${lane.succeededCount}`} tone="success" mono />
          <OpsPill
            label={`failed ${lane.failedCount}`}
            tone={lane.failedCount > 0 ? "error" : "neutral"}
            mono
          />
          <OpsPill
            label={`superseded ${lane.cancelledCount}`}
            tone={lane.cancelledCount > 0 ? "warning" : "neutral"}
            mono
          />
        </Stack>

        {lane.activeChanges.length > 0 ? (
          <Stack gap="xs">
            <Text role="micro" tone="muted">
              Queued &amp; testing changes ({lane.activeChanges.length})
            </Text>
            <Stack gap="xs">
              {lane.activeChanges.map((change) => (
                <Stack key={change.change_id} direction="row" align="center" gap="xs" wrap>
                  <OpsPill label={change.state} tone={changeStateTone(change.state)} dot />
                  <Text role="mono" tone="primary">
                    {change.change_id}
                  </Text>
                  <OpsPill label={shortOid(change.revision_oid)} mono />
                  <OpsPill label={change.risk_tier} tone={riskTierTone(change.risk_tier)} />
                  <Text role="caption" tone="secondary">
                    {change.intent}
                  </Text>
                </Stack>
              ))}
            </Stack>
          </Stack>
        ) : null}

        {lane.speculativeChains.length > 0 ? (
          <Stack gap="xs">
            <Text role="micro" tone="muted">
              Speculative job chains
            </Text>
            <Stack gap="xs">
              {lane.speculativeChains.map((root) => (
                <SpeculativeChainBranch key={root.job.job_id} node={root} />
              ))}
            </Stack>
          </Stack>
        ) : null}

        <Divider />
        <CopyCliSnippet
          command={lane.cliInspectCommand}
          label="Copy lane CLI"
          clipboard={clipboard}
          compact={compact}
        />
      </Stack>
    </EvidenceCard>
  );
}

export function TrainPanel({
  projection,
  repo,
  clipboard,
  compact,
}: {
  projection: TrainViewProjection;
  repo: string | null;
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  return (
    <Stack gap="md" data-fleet-ops-panel="train">
      <StatGrid>
        <StatTile label="Merge lanes" value={projection.totals.lanes} />
        <StatTile label="Active queue/leased" value={projection.totals.activeJobs} tone="accent" />
        <StatTile
          label="Holding isolation"
          value={projection.totals.holdingChanges}
          tone={projection.totals.holdingChanges > 0 ? "warning" : "neutral"}
        />
        <StatTile
          label="Speculative links"
          value={projection.totals.speculativeJobs}
          tone="accent"
        />
      </StatGrid>
      {projection.lanes.length === 0 ? (
        <EmptyProjection
          title="No active or historical Merge Train lanes"
          description="Durable CI job buckets and speculative chains appear here by (repo, target_branch) once changes enter verification."
          command={buildFleetStateCli(repo)}
          clipboard={clipboard}
          compact={compact}
        />
      ) : (
        <Stack gap="sm">
          {projection.lanes.map((lane) => (
            <TrainLaneCard key={lane.laneKey} lane={lane} clipboard={clipboard} compact={compact} />
          ))}
        </Stack>
      )}
    </Stack>
  );
}
