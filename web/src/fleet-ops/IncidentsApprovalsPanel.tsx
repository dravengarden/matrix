import { EvidenceCard } from "../observability/DashboardPrimitives";
import { Divider, Notice, Stack, Text } from "../ui/primitives";
import { UI_WEIGHT } from "../ui/tokens/designTokens";
import {
  buildFleetStateCli,
  changeStateTone,
  jobStateTone,
  riskTierTone,
  type FailedJobIncident,
  type IncidentsViewProjection,
  type IsolatedChangeIncident,
  type PendingApprovalIncident,
} from "./fleetOpsModel";
import { CopyCliSnippet, OpsPill, SectionHeading, StatGrid, StatTile } from "./FleetOpsPrimitives";
import type { FleetOpsClipboardActions } from "./useFleetOpsDashboard";

function PendingApprovalsSection({
  items,
  clipboard,
  compact,
}: {
  items: readonly PendingApprovalIncident[];
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  return (
    <Stack gap="sm" data-fleet-ops-section="pending-approvals">
      <SectionHeading
        title="Pending Cardea HITL approvals"
        count={items.length}
        subtitle="High and Critical risk tier changes remain isolated until Cardea records human approval."
      />
      {items.map((item) => (
        <EvidenceCard key={item.change.change_id}>
          <Stack gap="sm">
            <Stack direction="row" align="center" justify="space-between" gap="xs" wrap>
              <Stack direction="row" align="center" gap="xs" wrap>
                <OpsPill
                  label={item.change.risk_tier}
                  tone={riskTierTone(item.change.risk_tier)}
                  dot
                />
                <OpsPill label={item.change.state} tone={changeStateTone(item.change.state)} />
                <Text role="mono" weight={UI_WEIGHT.strong} tone="primary">
                  {item.change.change_id}
                </Text>
                <OpsPill label={`${item.change.repo} · ${item.change.target_branch}`} mono />
                <OpsPill label={item.shortOid} mono />
              </Stack>
              <OpsPill label="Cardea HITL required" tone="warning" dot />
            </Stack>
            <Text role="caption" tone="primary">
              {item.change.intent || "Untitled change"}
            </Text>
            <Text role="micro" tone="secondary">
              Inspect Cardea approval state for this change before merge train admission.
              {item.change.vasco_spec ? ` Spec: ${item.change.vasco_spec}.` : ""}
            </Text>
            <Divider />
            <CopyCliSnippet
              command={item.cliStatusCommand}
              label="Copy status CLI"
              clipboard={clipboard}
              compact={compact}
            />
          </Stack>
        </EvidenceCard>
      ))}
    </Stack>
  );
}

function IsolatedChangesSection({
  items,
  clipboard,
  compact,
}: {
  items: readonly IsolatedChangeIncident[];
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  return (
    <Stack gap="sm" data-fleet-ops-section="isolated-changes">
      <SectionHeading
        title="Holding & Blocked changes"
        count={items.length}
        subtitle="Changes isolated from the speculative merge train due to approval hold, dependency lock, or gate failure."
      />
      {items.map((item) => (
        <EvidenceCard key={item.change.change_id}>
          <Stack gap="sm">
            <Stack direction="row" align="center" gap="xs" wrap>
              <OpsPill label={item.change.state} tone={changeStateTone(item.change.state)} dot />
              <OpsPill label={item.change.risk_tier} tone={riskTierTone(item.change.risk_tier)} />
              <Text role="mono" weight={UI_WEIGHT.strong} tone="primary">
                {item.change.change_id}
              </Text>
              <OpsPill label={`${item.change.repo} · ${item.change.target_branch}`} mono />
              <OpsPill label={`rev ${item.change.current_revision} · ${item.shortOid}`} mono />
              {item.change.depends_on.length > 0 ? (
                <OpsPill label={`depends_on: ${item.change.depends_on.length}`} mono />
              ) : null}
              {item.needsCardeaApproval ? <OpsPill label="Awaiting Cardea" tone="warning" /> : null}
            </Stack>
            <Text role="caption" tone="primary">
              {item.change.intent || "Untitled change"}
            </Text>
            <CopyCliSnippet
              command={item.cliStatusCommand}
              label="Copy status CLI"
              clipboard={clipboard}
              compact={compact}
            />
          </Stack>
        </EvidenceCard>
      ))}
    </Stack>
  );
}

function FailedJobsSection({
  items,
  clipboard,
  compact,
}: {
  items: readonly FailedJobIncident[];
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  return (
    <Stack gap="sm" data-fleet-ops-section="failed-jobs">
      <SectionHeading
        title="Failed & reason-coded CI jobs"
        count={items.length}
        subtitle="Jobs with failed state or scheduler reason codes."
      />
      {items.map((item) => (
        <EvidenceCard key={item.job.job_id}>
          <Stack gap="sm">
            <Stack direction="row" align="center" gap="xs" wrap>
              <OpsPill label={item.job.state} tone={jobStateTone(item.job.state)} dot mono />
              {item.job.reason_code ? (
                <OpsPill label={item.job.reason_code} tone="error" mono />
              ) : null}
              <Text role="mono" weight={UI_WEIGHT.strong} tone="primary">
                {item.job.job_id}
              </Text>
              <OpsPill label={`${item.job.repo} · ${item.job.target_branch}`} mono />
              <OpsPill label={item.shortOid} mono />
              <OpsPill label={item.job.kind} mono />
              {item.job.worker_id ? <OpsPill label={`worker ${item.job.worker_id}`} mono /> : null}
            </Stack>
            <Text role="caption" tone="secondary">
              {item.reasonSummary}
            </Text>
            <CopyCliSnippet
              command={item.cliInspectCommand}
              label="Copy fleet CLI"
              clipboard={clipboard}
              compact={compact}
            />
          </Stack>
        </EvidenceCard>
      ))}
    </Stack>
  );
}

export function IncidentsApprovalsPanel({
  projection,
  repo,
  clipboard,
  compact,
}: {
  projection: IncidentsViewProjection;
  repo: string | null;
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  const { pendingApprovals, isolatedChanges, failedJobs, counts } = projection;
  return (
    <Stack gap="md" data-fleet-ops-panel="incidents">
      <StatGrid>
        <StatTile
          label="Total attention"
          value={counts.total}
          tone={counts.total > 0 ? "warning" : "success"}
        />
        <StatTile
          label="Cardea HITL pending"
          value={counts.pendingApprovals}
          tone={counts.pendingApprovals > 0 ? "warning" : "neutral"}
        />
        <StatTile
          label="Holding / Blocked"
          value={counts.isolatedChanges}
          tone={counts.isolatedChanges > 0 ? "error" : "neutral"}
        />
        <StatTile
          label="Failed / reason jobs"
          value={counts.failedJobs}
          tone={counts.failedJobs > 0 ? "error" : "neutral"}
        />
      </StatGrid>

      <Notice tone="neutral" compact title="Read-only governance boundary">
        High and Critical changes require explicit Cardea HITL approval outside this view. Inspect
        state via Matrix CLI or Cardea; no approval or mutation controls exist here.
      </Notice>

      {counts.total === 0 ? (
        <EvidenceCard>
          <Stack gap="sm">
            <Text role="body" weight={UI_WEIGHT.strong} tone="success">
              No active incidents, holds, or pending Cardea approvals
            </Text>
            <Text role="caption" tone="secondary">
              All visible changes and CI jobs are clear of Holding/Blocked isolation, unapproved
              High/Critical gates, and scheduler reason codes.
            </Text>
            <CopyCliSnippet
              command={buildFleetStateCli(repo)}
              label="Copy fleet CLI"
              clipboard={clipboard}
              compact={compact}
            />
          </Stack>
        </EvidenceCard>
      ) : (
        <Stack gap="lg">
          {pendingApprovals.length > 0 ? (
            <PendingApprovalsSection
              items={pendingApprovals}
              clipboard={clipboard}
              compact={compact}
            />
          ) : null}
          {isolatedChanges.length > 0 ? (
            <IsolatedChangesSection
              items={isolatedChanges}
              clipboard={clipboard}
              compact={compact}
            />
          ) : null}
          {failedJobs.length > 0 ? (
            <FailedJobsSection items={failedJobs} clipboard={clipboard} compact={compact} />
          ) : null}
        </Stack>
      )}
    </Stack>
  );
}
