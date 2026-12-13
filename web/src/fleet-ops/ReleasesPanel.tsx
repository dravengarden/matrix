import { EvidenceCard } from "../observability/DashboardPrimitives";
import { Divider, Stack, Text } from "../ui/primitives";
import { UI_WEIGHT } from "../ui/tokens/designTokens";
import {
  buildFleetStateCli,
  riskTierTone,
  type ReleaseEntryProjection,
  type ReleasesViewProjection,
} from "./fleetOpsModel";
import { CopyCliSnippet, EmptyProjection, OpsPill, StatGrid, StatTile } from "./FleetOpsPrimitives";
import type { FleetOpsClipboardActions } from "./useFleetOpsDashboard";

function ReleaseTimelineCard({
  entry,
  clipboard,
  compact,
}: {
  entry: ReleaseEntryProjection;
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  return (
    <EvidenceCard>
      <Stack gap="sm">
        <Stack direction="row" align="center" justify="space-between" gap="sm" wrap>
          <Stack direction="row" align="center" gap="xs" wrap>
            <OpsPill
              label={entry.kind === "integrated_change" ? "Integrated" : "Succeeded build"}
              tone="success"
              dot
            />
            <Text role="mono" weight={UI_WEIGHT.strong} tone="primary">
              {entry.id}
            </Text>
            <OpsPill label={`${entry.repo} · ${entry.targetBranch}`} mono />
            {entry.revision !== null ? <OpsPill label={`rev ${entry.revision}`} mono /> : null}
            {entry.riskTier ? (
              <OpsPill label={entry.riskTier} tone={riskTierTone(entry.riskTier)} />
            ) : null}
          </Stack>
          <OpsPill label={entry.shortOid} tone="accent" mono />
        </Stack>

        <Text role="caption" tone="primary">
          {entry.summary}
        </Text>

        <Stack direction="row" align="center" gap="xs" wrap>
          <Text role="micro" tone="muted">
            Immutable OID:
          </Text>
          <Text role="mono" tone="secondary" sx={{ overflowWrap: "anywhere" }}>
            {entry.oid || "—"}
          </Text>
          {entry.vascoSpec ? <OpsPill label={entry.vascoSpec} mono /> : null}
        </Stack>

        {entry.relatedJobs.length > 0 ? (
          <Stack direction="row" align="center" gap="xs" wrap>
            <Text role="micro" tone="muted">
              Verified jobs:
            </Text>
            {entry.relatedJobs.map((job) => (
              <OpsPill key={job.job_id} label={`${job.job_id} (${job.kind})`} tone="success" mono />
            ))}
          </Stack>
        ) : null}

        <Divider />
        <CopyCliSnippet
          command={entry.cliVerifyCommand}
          label="Copy verify CLI"
          clipboard={clipboard}
          compact={compact}
        />
      </Stack>
    </EvidenceCard>
  );
}

export function ReleasesPanel({
  projection,
  repo,
  clipboard,
  compact,
}: {
  projection: ReleasesViewProjection;
  repo: string | null;
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  return (
    <Stack gap="md" data-fleet-ops-panel="releases">
      <StatGrid>
        <StatTile
          label="Integrated changes"
          value={projection.totals.integratedChanges}
          tone="success"
        />
        <StatTile
          label="Succeeded jobs"
          value={projection.totals.completedBuildJobs}
          tone="success"
        />
        <StatTile label="Repos in timeline" value={projection.totals.reposRepresented} />
      </StatGrid>
      {projection.items.length === 0 ? (
        <EmptyProjection
          title="No integrated releases or completed build jobs yet"
          description="Integrated immutable commits and completed build/release verification jobs appear here with exact CLI verification hints."
          command={buildFleetStateCli(repo)}
          clipboard={clipboard}
          compact={compact}
        />
      ) : (
        <Stack gap="sm">
          {projection.items.map((entry) => (
            <ReleaseTimelineCard
              key={`${entry.kind}:${entry.id}`}
              entry={entry}
              clipboard={clipboard}
              compact={compact}
            />
          ))}
        </Stack>
      )}
    </Stack>
  );
}
