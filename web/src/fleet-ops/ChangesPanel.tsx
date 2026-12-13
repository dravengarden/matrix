import { ExpandLessRounded, ExpandMoreRounded } from "@mui/icons-material";
import { Box } from "@mui/material";
import { EvidenceCard, FilterPills } from "../observability/DashboardPrimitives";
import { Action, Divider, Stack, Text, useUiTokens } from "../ui/primitives";
import { UI_RADIUS, UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";
import type { ChangeState, RiskTier } from "./fleetOpsApi";
import {
  buildFleetStateCli,
  changeStateTone,
  jobStateTone,
  riskTierTone,
  shortOid,
  type ChangeProjection,
  type ChangesViewProjection,
} from "./fleetOpsModel";
import { CopyCliSnippet, EmptyProjection, OpsPill, StatGrid, StatTile } from "./FleetOpsPrimitives";
import type { FleetOpsClipboardActions } from "./useFleetOpsDashboard";

const STATE_OPTIONS: readonly { value: ChangeState | "all"; label: string }[] = [
  { value: "all", label: "All states" },
  { value: "Holding", label: "Holding" },
  { value: "Blocked", label: "Blocked" },
  { value: "Queued", label: "Queued" },
  { value: "Testing", label: "Testing" },
  { value: "Submitted", label: "Submitted" },
  { value: "Draft", label: "Draft" },
  { value: "Integrated", label: "Integrated" },
  { value: "Withdrawn", label: "Withdrawn" },
];

const RISK_OPTIONS: readonly { value: RiskTier | "all"; label: string }[] = [
  { value: "all", label: "All tiers" },
  { value: "Critical", label: "Critical" },
  { value: "High", label: "High" },
  { value: "Routine", label: "Routine" },
];

function ChangeDetailDrawer({
  item,
  clipboard,
  compact,
}: {
  item: ChangeProjection;
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  const tokens = useUiTokens();
  const { change, linkedJobs } = item;
  return (
    <Box
      data-fleet-ops-change-detail={change.change_id}
      sx={{
        p: uiSize(10),
        borderRadius: `${UI_RADIUS.control}px`,
        border: `1px solid ${tokens.border.subtle}`,
        bgcolor: tokens.surface.subtle,
      }}
    >
      <Stack gap="sm">
        <Stack gap="xs">
          <Text role="micro" tone="secondary" weight={UI_WEIGHT.medium}>
            Intent
          </Text>
          <Text role="caption" tone="primary">
            {change.intent || "No intent recorded."}
          </Text>
        </Stack>
        <Box
          sx={{
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(180px, 1fr))",
            gap: uiSize(8),
          }}
        >
          <Stack gap={0}>
            <Text role="micro" tone="muted">
              Immutable revision OID
            </Text>
            <Text role="mono" tone="primary" sx={{ overflowWrap: "anywhere" }}>
              {change.revision_oid || "—"}
            </Text>
          </Stack>
          <Stack gap={0}>
            <Text role="micro" tone="muted">
              Approval gate
            </Text>
            <Text role="caption" tone={item.needsCardeaApproval ? "warning" : "primary"}>
              {change.risk_tier === "Routine"
                ? "Routine (no HITL approval required)"
                : change.approved
                  ? "Approved via Cardea"
                  : "Awaiting Cardea HITL approval"}
            </Text>
          </Stack>
          <Stack gap={0}>
            <Text role="micro" tone="muted">
              Vasco spec
            </Text>
            <Text role="mono" tone="secondary">
              {change.vasco_spec ?? "—"}
            </Text>
          </Stack>
          <Stack gap={0}>
            <Text role="micro" tone="muted">
              Owner session
            </Text>
            <Text role="mono" tone="secondary">
              {change.owner_session_id ?? "—"}
            </Text>
          </Stack>
        </Box>
        {change.depends_on.length > 0 ? (
          <Stack gap="xs">
            <Text role="micro" tone="muted">
              Depends on ({change.depends_on.length})
            </Text>
            <Stack direction="row" wrap gap="xs">
              {change.depends_on.map((dep) => (
                <OpsPill key={dep} label={dep} mono />
              ))}
            </Stack>
          </Stack>
        ) : null}
        {linkedJobs.length > 0 ? (
          <Stack gap="xs">
            <Text role="micro" tone="muted">
              Linked CI jobs ({linkedJobs.length})
            </Text>
            <Stack gap="xs">
              {linkedJobs.map((job) => (
                <Stack key={job.job_id} direction="row" align="center" gap="xs" wrap>
                  <OpsPill label={job.state} tone={jobStateTone(job.state)} dot mono />
                  <Text role="mono" tone="primary">
                    {job.job_id}
                  </Text>
                  <OpsPill label={job.kind} mono />
                  <OpsPill label={job.weight} />
                  {job.worker_id ? (
                    <Text role="micro" tone="secondary">
                      worker {job.worker_id}
                    </Text>
                  ) : null}
                  {job.reason_code ? <OpsPill label={job.reason_code} tone="error" mono /> : null}
                </Stack>
              ))}
            </Stack>
          </Stack>
        ) : null}
        <Divider />
        <Stack gap="xs">
          <Text role="micro" tone="muted">
            Read-only CLI inspection
          </Text>
          <CopyCliSnippet
            command={item.cliStatusCommand}
            label="Copy status CLI"
            clipboard={clipboard}
            compact={compact}
          />
          <CopyCliSnippet
            command={item.cliWaitCommand}
            label="Copy wait CLI"
            clipboard={clipboard}
            compact={compact}
          />
        </Stack>
      </Stack>
    </Box>
  );
}

function ChangeRowCard({
  item,
  expanded,
  onToggle,
  clipboard,
  compact,
}: {
  item: ChangeProjection;
  expanded: boolean;
  onToggle: () => void;
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  const { change } = item;
  return (
    <EvidenceCard>
      <Stack gap="sm" sx={{ minWidth: 0 }}>
        <Stack direction="row" align="center" justify="space-between" gap="sm" wrap>
          <Stack direction="row" align="center" gap="xs" wrap sx={{ minWidth: 0 }}>
            <Text role="mono" weight={UI_WEIGHT.strong} tone="primary">
              {change.change_id}
            </Text>
            <OpsPill label={change.state} tone={changeStateTone(change.state)} dot />
            <OpsPill label={change.risk_tier} tone={riskTierTone(change.risk_tier)} />
            {item.needsCardeaApproval ? (
              <OpsPill label="Cardea approval required" tone="warning" dot />
            ) : change.risk_tier !== "Routine" && change.approved ? (
              <OpsPill label="Cardea approved" tone="success" />
            ) : null}
          </Stack>
          <Action
            variant="subtle"
            density={compact ? "touch" : "compact"}
            icon={expanded ? <ExpandLessRounded /> : <ExpandMoreRounded />}
            ariaLabel={`${expanded ? "Hide" : "Inspect"} change ${change.change_id}`}
            onClick={onToggle}
          >
            {expanded ? "Hide details" : "Inspect"}
          </Action>
        </Stack>
        <Text role="caption" tone="primary">
          {change.intent || "Untitled change"}
        </Text>
        <Stack direction="row" align="center" gap="xs" wrap>
          <OpsPill label={`${change.repo} · ${change.target_branch}`} mono />
          <OpsPill label={`rev ${change.current_revision} · ${item.shortOid}`} mono />
          <OpsPill
            label={`depends_on: ${item.dependsOnCount}`}
            tone={item.dependsOnCount > 0 ? "accent" : "neutral"}
            mono
          />
          {change.vasco_spec ? <OpsPill label={change.vasco_spec} mono /> : null}
          {item.linkedJobs.length > 0 ? (
            <OpsPill
              label={`${item.linkedJobs.length} job${item.linkedJobs.length === 1 ? "" : "s"}`}
              mono
            />
          ) : null}
          {change.revision_oid ? (
            <Text role="micro" tone="muted" tabular>
              oid {shortOid(change.revision_oid)}
            </Text>
          ) : null}
        </Stack>
        {expanded ? (
          <ChangeDetailDrawer item={item} clipboard={clipboard} compact={compact} />
        ) : null}
      </Stack>
    </EvidenceCard>
  );
}

export function ChangesPanel({
  projection,
  repo,
  changeState,
  riskTier,
  selectedChangeId,
  onChangeState,
  onRiskTier,
  onToggleDetail,
  clipboard,
  compact,
}: {
  projection: ChangesViewProjection;
  repo: string | null;
  changeState: ChangeState | "all";
  riskTier: RiskTier | "all";
  selectedChangeId: string | null;
  onChangeState: (state: ChangeState | "all") => void;
  onRiskTier: (tier: RiskTier | "all") => void;
  onToggleDetail: (changeId: string) => void;
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  return (
    <Stack gap="md" data-fleet-ops-panel="changes">
      <StatGrid>
        <StatTile label="Total changes" value={projection.counts.total} />
        <StatTile label="Active" value={projection.counts.active} tone="accent" />
        <StatTile
          label="Holding"
          value={projection.counts.holding}
          tone={projection.counts.holding > 0 ? "warning" : "neutral"}
        />
        <StatTile
          label="Blocked"
          value={projection.counts.blocked}
          tone={projection.counts.blocked > 0 ? "error" : "neutral"}
        />
        <StatTile label="Integrated" value={projection.counts.integrated} tone="success" />
        <StatTile
          label="Awaiting Cardea"
          value={projection.counts.pendingApproval}
          tone={projection.counts.pendingApproval > 0 ? "warning" : "neutral"}
        />
      </StatGrid>
      <Stack gap="sm">
        <FilterPills
          label="Change state"
          options={STATE_OPTIONS}
          value={changeState}
          onChange={onChangeState}
          compact={compact}
        />
        <FilterPills
          label="Risk tier"
          options={RISK_OPTIONS}
          value={riskTier}
          onChange={onRiskTier}
          compact={compact}
        />
      </Stack>
      {projection.items.length === 0 ? (
        <EmptyProjection
          title="No changes match the active projection filters"
          description="This surface is strictly read-only. Submit or inspect immutable revisions through Matrix CLI."
          command={buildFleetStateCli(repo)}
          clipboard={clipboard}
          compact={compact}
        />
      ) : (
        <Stack gap="sm">
          {projection.items.map((item) => (
            <ChangeRowCard
              key={item.change.change_id}
              item={item}
              expanded={selectedChangeId === item.change.change_id}
              onToggle={() => onToggleDetail(item.change.change_id)}
              clipboard={clipboard}
              compact={compact}
            />
          ))}
        </Stack>
      )}
    </Stack>
  );
}
