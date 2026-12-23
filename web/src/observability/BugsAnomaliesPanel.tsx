import { Box } from "@mui/material";
import type {
  ObservabilityOverview,
  RuntimeIncident,
  UiAnomaly,
  UiAnomalyReport,
  UiCoverage,
} from "../api/observabilityApi";
import { Notice, Stack, StatusBadge, StatusGlyph, Text, useUiTokens } from "../ui/primitives";
import { UI_RADIUS, UI_TYPE, UI_WEIGHT, uiSize, type UiTone } from "../ui/tokens/designTokens";
import { CopyPerfButton, FilterPills } from "./DashboardPrimitives";
import {
  formatCount,
  formatTime,
  LEVEL_OPTIONS,
  type AnomalyDomainFilter,
  type AnomalyLevelFilter,
  type anomalyDomainOptions,
} from "./dashboardModel";
import type { EvidenceRead, HandoffActions } from "./useObservabilityDashboard";

function severityTone(severity: string): UiTone {
  return severity === "critical" || severity === "error"
    ? "error"
    : severity === "warning"
      ? "warning"
      : "neutral";
}

function Severity({ level }: { level: string }) {
  return <StatusBadge label={`${level} severity`} tone={severityTone(level)} />;
}

function TraceBadge({ trace }: { trace: string | null | undefined }) {
  const tokens = useUiTokens();
  if (!trace)
    return (
      <Text role="micro" tone="secondary">
        Trace ID not reported
      </Text>
    );
  return (
    <Box
      sx={{
        maxWidth: "100%",
        alignSelf: "flex-start",
        minWidth: 0,
        px: uiSize(6),
        py: uiSize(3),
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${UI_RADIUS.inset}px`,
        bgcolor: tokens.surface.subtle,
      }}
    >
      <Text role="mono" tone="secondary" sx={{ fontSize: UI_TYPE.xs, overflowWrap: "anywhere" }}>
        Trace · {trace}
      </Text>
    </Box>
  );
}

function RetentionNotice({ coverage }: { coverage: UiCoverage }) {
  if (!coverage.retention_limited && !coverage.truncated && !coverage.issues.length) return null;
  return (
    <Notice
      compact
      tone="warning"
      title={
        coverage.retention_limited ? "Retention-limited UI evidence" : "Incomplete UI evidence"
      }
    >
      Oldest retained record: {formatTime(coverage.oldest_record_ms)}.
      {coverage.truncated && " Read truncated; missing records are not a clean result."}
      {coverage.issues.length > 0 && ` Issues: ${coverage.issues.join(", ")}.`}
    </Notice>
  );
}

function ItemShell({ children }: { children: React.ReactNode }) {
  const tokens = useUiTokens();
  return (
    <Box
      component="li"
      sx={{
        listStyle: "none",
        minWidth: 0,
        p: uiSize(10),
        borderBottom: `1px solid ${tokens.border.subtle}`,
        overflowWrap: "anywhere",
        "&:last-child": { borderBottom: 0 },
      }}
    >
      {children}
    </Box>
  );
}

function AnomalyRow({
  row,
  compact,
  handoff,
}: {
  row: UiAnomaly;
  compact: boolean;
  handoff: HandoffActions;
}) {
  return (
    <ItemShell>
      <Stack gap="sm">
        <Stack direction="row" align="center" justify="space-between" wrap>
          <Severity level={row.level} />
          <Text role="micro" tone="secondary" tabular>
            {formatTime(row.ts_ms)}
          </Text>
        </Stack>
        <Text role="body" weight={UI_WEIGHT.strong}>
          {row.code}
        </Text>
        <Text role="caption" tone="secondary">
          {row.domain} · {row.surface} · {row.build}
        </Text>
        <Text role="body">{row.summary}</Text>
        <Stack direction="row" align="center" justify="space-between" wrap>
          <TraceBadge trace={row.trace_id} />
          <CopyPerfButton target={{ kind: "anomaly", row }} handoff={handoff} compact={compact} />
        </Stack>
      </Stack>
    </ItemShell>
  );
}

function IncidentRow({
  row,
  compact,
  handoff,
}: {
  row: RuntimeIncident;
  compact: boolean;
  handoff: HandoffActions;
}) {
  return (
    <ItemShell>
      <Stack gap="sm">
        <Stack direction="row" align="center" justify="space-between" wrap>
          <Severity level={row.severity} />
          <Text role="micro" tone="secondary" tabular>
            {formatTime(row.occurred_at_ms)}
          </Text>
        </Stack>
        <Text role="body" weight={UI_WEIGHT.strong}>
          {row.classification}
        </Text>
        <Text role="caption" tone="secondary">
          State: {row.state}
          {row.session_id && ` · Session: ${row.session_id}`}
        </Text>
        <Text role="body">{row.summary}</Text>
        <Stack direction="row" align="center" justify="space-between" wrap>
          <TraceBadge trace={row.trace_id} />
          <CopyPerfButton target={{ kind: "incident", row }} handoff={handoff} compact={compact} />
        </Stack>
      </Stack>
    </ItemShell>
  );
}

function EvidenceList({ children, label }: { label: string; children: React.ReactNode }) {
  const tokens = useUiTokens();
  return (
    <Box
      component="ul"
      aria-label={label}
      sx={{
        m: 0,
        p: 0,
        minWidth: 0,
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${UI_RADIUS.panel}px`,
        bgcolor: tokens.surface.panel,
      }}
    >
      {children}
    </Box>
  );
}

function UiAnomalyList({
  anomalies,
  compact,
  handoff,
}: {
  anomalies: EvidenceRead<UiAnomalyReport>;
  compact: boolean;
  handoff: HandoffActions;
}) {
  if (anomalies.status === "error") return <Notice tone="warning">{anomalies.message}</Notice>;
  if (anomalies.status !== "ready")
    return (
      <Stack direction="row" align="center">
        <StatusGlyph status="running" label="Reading UI anomalies" />
        <Text role="caption" tone="secondary">
          Reading UI anomalies…
        </Text>
      </Stack>
    );
  const result = anomalies.data;
  return (
    <Stack gap="sm">
      <RetentionNotice coverage={result} />
      <Text role="caption" tone="secondary">
        {formatCount(result.items.length)} recent UI anomalies shown ·{" "}
        {formatCount(result.omitted_items)} omitted by response limits
      </Text>
      {result.items.length === 0 ? (
        <Notice tone="neutral">
          No matching anomalies in the retained read. This does not establish absence of bugs.
        </Notice>
      ) : (
        <EvidenceList label="Recent UI anomalies">
          {result.items.map((row, index) => (
            <AnomalyRow
              key={`${row.ts_ms}:${row.code}:${row.trace_id ?? ""}:${index}`}
              row={row}
              compact={compact}
              handoff={handoff}
            />
          ))}
        </EvidenceList>
      )}
    </Stack>
  );
}

function RuntimeIncidentList({
  report,
  level,
  compact,
  handoff,
}: {
  report: ObservabilityOverview;
  level: AnomalyLevelFilter;
  compact: boolean;
  handoff: HandoffActions;
}) {
  const rows = report.runtime_incidents.filter((row) => level === "all" || row.severity === level);
  return (
    <Stack gap="sm">
      <Text role="caption" tone="secondary">
        {formatCount(rows.length)} matching · {formatCount(report.runtime_incidents.length)}{" "}
        returned runtime incidents (up to 10, not a total).
        {!!report.omitted_runtime_incidents &&
          ` ${formatCount(report.omitted_runtime_incidents)} omitted by response cap.`}
      </Text>
      {rows.length === 0 ? (
        <Notice tone="neutral">No matching runtime incidents in this bounded overview.</Notice>
      ) : (
        <EvidenceList label="Runtime incidents">
          {rows.map((row, index) => (
            <IncidentRow
              key={`${row.occurred_at_ms}:${row.classification}:${row.trace_id ?? ""}:${index}`}
              row={row}
              compact={compact}
              handoff={handoff}
            />
          ))}
        </EvidenceList>
      )}
    </Stack>
  );
}

export function BugsAnomaliesPanel({
  report,
  domains,
  anomalies,
  domain,
  level,
  onDomain,
  onLevel,
  compact,
  handoff,
}: {
  report: ObservabilityOverview;
  domains: ReturnType<typeof anomalyDomainOptions>;
  anomalies: EvidenceRead<UiAnomalyReport>;
  domain: AnomalyDomainFilter;
  level: AnomalyLevelFilter;
  onDomain: (value: AnomalyDomainFilter) => void;
  onLevel: (value: AnomalyLevelFilter) => void;
  compact: boolean;
  handoff: HandoffActions;
}) {
  return (
    <Stack gap="md">
      <FilterPills
        label="Domain"
        options={domains.options}
        value={domain}
        onChange={onDomain}
        compact={compact}
      />
      <Text role="micro" tone="secondary">
        Counts group returned UI rollups across severities.
        {domains.partial
          ? " Partial evidence: ≥ counts are lower bounds; — means unknown."
          : " From the retained overview."}
        {!!report.omitted_anomaly_rollups &&
          ` ${formatCount(report.omitted_anomaly_rollups)} rollups omitted.`}
      </Text>
      <FilterPills
        label="Severity"
        options={LEVEL_OPTIONS}
        value={level}
        onChange={onLevel}
        compact={compact}
      />
      {domain === "incidents" ? (
        <RuntimeIncidentList report={report} level={level} compact={compact} handoff={handoff} />
      ) : (
        <>
          {anomalies.status !== "ready" && <RetentionNotice coverage={report.ui_anomalies} />}
          <UiAnomalyList anomalies={anomalies} compact={compact} handoff={handoff} />
        </>
      )}
    </Stack>
  );
}
