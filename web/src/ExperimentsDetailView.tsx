import { useState } from "react";
import { Alert, Box, Button, Chip, Divider, Stack, Typography } from "@mui/material";
import {
  approveExperimentProposal,
  fenceExperiment,
  formatArmOverrideSummary,
  formatMetricNumber,
  formatPercent,
  pauseExperiment,
  rejectExperimentProposal,
  verdictBadgeMeta,
  type ExperimentDetailResponse,
  type ExperimentMetricsReport,
  type ExperimentProposal,
} from "./experimentsApi";
import { SegmentedTabs } from "./SegmentedTabs";

function PendingProposalBanner({
  proposal,
  busyAction,
  onRunAction,
}: {
  proposal: ExperimentProposal;
  busyAction: string | null;
  onRunAction: (key: string, fn: () => Promise<void>) => void;
}): React.JSX.Element {
  return (
    <Alert
      severity="warning"
      data-experiment-pending-proposal={proposal.proposal_id}
      action={
        <Stack direction="row" spacing={0.75}>
          <Button
            size="small"
            variant="contained"
            color="primary"
            disabled={busyAction !== null}
            onClick={(): void =>
              onRunAction(`approve:${proposal.proposal_id}`, () =>
                approveExperimentProposal(proposal.proposal_id),
              )
            }
          >
            Approve
          </Button>
          <Button
            size="small"
            variant="outlined"
            color="inherit"
            disabled={busyAction !== null}
            onClick={(): void =>
              onRunAction(`reject:${proposal.proposal_id}`, () =>
                rejectExperimentProposal(proposal.proposal_id),
              )
            }
          >
            Reject
          </Button>
        </Stack>
      }
    >
      <Typography variant="body2" fontWeight={600}>
        Pending approval: {proposal.transition_action} (r{proposal.expected_revision})
      </Typography>
      <Typography variant="caption" display="block" sx={{ fontFamily: "monospace" }}>
        sha256:{proposal.spec_sha256.slice(0, 16)} · proposer: {proposal.proposer_kind}
        {proposal.proposer_session_id ? ` (${proposal.proposer_session_id})` : ""}
      </Typography>
    </Alert>
  );
}

function ExperimentResultsTab({
  providers,
  providerFilter,
  metrics,
  metricsLoading,
  safetyFenced,
  onProviderFilterChange,
}: {
  providers: string[];
  providerFilter: string | null;
  metrics: ExperimentMetricsReport | null;
  metricsLoading: boolean;
  safetyFenced: boolean;
  onProviderFilterChange: (provider: string | null) => void;
}): React.JSX.Element {
  const verdict = verdictBadgeMeta(metrics?.decision?.decision, safetyFenced);
  return (
    <Stack spacing={1.5} data-experiment-results-tab>
      {providers.length > 0 && (
        <Stack direction="row" spacing={0.75} alignItems="center" flexWrap="wrap" useFlexGap>
          <Typography variant="caption" color="text.secondary">
            Slice:
          </Typography>
          <Chip
            size="small"
            label="Preregistered (All)"
            color={providerFilter === null ? "primary" : "default"}
            variant={providerFilter === null ? "filled" : "outlined"}
            onClick={(): void => onProviderFilterChange(null)}
          />
          {providers.map((provider) => (
            <Chip
              key={provider}
              size="small"
              label={provider}
              color={providerFilter === provider ? "warning" : "default"}
              variant={providerFilter === provider ? "filled" : "outlined"}
              onClick={(): void => onProviderFilterChange(provider)}
            />
          ))}
          {providerFilter !== null && (
            <Chip
              size="small"
              color="warning"
              data-exploratory-non-promotional
              label="Exploratory — Non-Promotional"
            />
          )}
        </Stack>
      )}
      {metricsLoading && !metrics ? (
        <Typography variant="body2" color="text.secondary">
          Loading telemetry report…
        </Typography>
      ) : metrics ? (
        <>
          <Box sx={{ p: 1.5, borderRadius: 1.5, border: 1, borderColor: "divider", bgcolor: "action.hover" }}>
            <Stack direction="row" spacing={1} alignItems="center" flexWrap="wrap" useFlexGap>
              <Chip size="small" color={verdict.color} data-experiment-verdict={verdict.label} label={`Verdict: ${verdict.label}`} />
              <Chip size="small" variant="outlined" label={metrics.analysis_version} />
              <Typography variant="caption" color="text.secondary">
                Elapsed {metrics.elapsed_days.toFixed(1)}d · Coverage {formatPercent(metrics.telemetry_coverage)} · SRM p=
                {metrics.decision.srm?.min_p_value != null ? metrics.decision.srm.min_p_value.toFixed(4) : "—"} · Guardrail{" "}
                {metrics.guardrail.tripped ? "BREACHED" : "Healthy"}
              </Typography>
            </Stack>
            {(metrics.decision.reasons ?? []).length > 0 && (
              <Typography variant="caption" color="text.secondary" display="block" sx={{ mt: 0.5 }}>
                Reasons: {(metrics.decision.reasons ?? []).join(", ")}
              </Typography>
            )}
          </Box>
          <Stack spacing={0.75}>
            <Typography variant="caption" fontWeight={700} color="text.secondary">
              KPI COMPARISON BY ARM
            </Typography>
            {Object.entries(metrics.arms).map(([armId, stats]) => (
              <Box key={armId} sx={{ p: 1.25, borderRadius: 1.25, border: 1, borderColor: "divider" }}>
                <Stack direction="row" justifyContent="space-between" alignItems="center" flexWrap="wrap" useFlexGap>
                  <Typography variant="body2" fontWeight={700}>
                    {armId} {stats.role ? `(${stats.role})` : ""}
                  </Typography>
                  <Typography variant="caption" color="text.secondary">
                    Assigned {stats.assigned_total ?? 0} · Exposed {stats.exposed ?? 0} · Calls {stats.total_calls ?? 0}
                  </Typography>
                </Stack>
                <Typography variant="caption" color="text.secondary" display="block" sx={{ mt: 0.4 }}>
                  Error: {formatPercent(stats.error_rate)} · Repeat help: {formatPercent(stats.repeat_help_rate)} · Paginated:{" "}
                  {formatPercent(stats.calls_result_pagination_rate)} · Tokens/turn: {formatMetricNumber(stats.tokens_per_turn, 0)} · p95:{" "}
                  {stats.p95_latency_ms != null ? `${Math.round(stats.p95_latency_ms)}ms` : "—"}
                </Typography>
              </Box>
            ))}
          </Stack>
          <Typography variant="caption" color="text.secondary">
            Subagent summary: {metrics.subagent_summary.total_calls ?? 0} calls ·{" "}
            {metrics.subagent_summary.error_calls ?? 0} errors · Confirmed safety breaches: {metrics.confirmed_safety_breaches}
          </Typography>
        </>
      ) : (
        <Typography variant="body2" color="text.secondary">
          No telemetry report available yet.
        </Typography>
      )}
    </Stack>
  );
}

function ExperimentSpecTab({ detail }: { detail: ExperimentDetailResponse }): React.JSX.Element {
  const { experiment: exp, spec, audit_log: auditLog } = detail;
  return (
    <Stack spacing={1.25} data-experiment-spec-tab>
      {spec && (
        <>
          <Typography variant="caption" fontWeight={700} color="text.secondary">
            ARMS &amp; TRAFFIC SPLIT
          </Typography>
          <Stack spacing={0.5}>
            {spec.arms.map((arm) => (
              <Box
                key={arm.id}
                sx={{
                  px: 1.25,
                  py: 0.75,
                  borderRadius: 1,
                  border: 1,
                  borderColor: "divider",
                  display: "flex",
                  justifyContent: "space-between",
                  gap: 1,
                  flexWrap: "wrap",
                }}
              >
                <Typography variant="body2" fontWeight={600}>
                  {arm.id} ({arm.role}) — {(arm.weight_bps / 100).toFixed(1)}%
                </Typography>
                <Typography variant="caption" sx={{ fontFamily: "monospace" }} color="text.secondary">
                  {formatArmOverrideSummary(arm)}
                </Typography>
              </Box>
            ))}
          </Stack>
          <Divider />
          <Typography variant="caption" fontWeight={700} color="text.secondary">
            PREREGISTRATION &amp; TARGETING
          </Typography>
          <Typography variant="caption" color="text.secondary">
            Primary metric: <strong>{spec.preregistration.primary_metric}</strong> ({spec.preregistration.primary_direction}, min gain{" "}
            {formatPercent(spec.preregistration.min_relative_gain)}) · Horizon {spec.preregistration.horizon_days}d · Min/arm{" "}
            {spec.preregistration.min_sessions_per_arm} · Providers:{" "}
            {spec.targeting.providers.length > 0 ? spec.targeting.providers.join(", ") : "All"}
          </Typography>
        </>
      )}
      <Divider />
      <Typography variant="caption" fontWeight={700} color="text.secondary">
        CLI &amp; MCP CONFIGURATION (READ-ONLY UI)
      </Typography>
      <Box component="pre" sx={{ m: 0, p: 1, borderRadius: 1, bgcolor: "action.hover", fontSize: "0.75rem", overflowX: "auto" }}>
        {`matrix experiments show ${exp.id}\nmatrix experiments report ${exp.id} --mode preregistered\nmatrix experiments apply ./experiment.toml`}
      </Box>
      {auditLog.length > 0 && (
        <>
          <Divider />
          <Typography variant="caption" fontWeight={700} color="text.secondary">
            RECENT AUDIT LOG
          </Typography>
          <Stack spacing={0.5}>
            {auditLog.slice(0, 8).map((entry) => (
              <Typography key={entry.id} variant="caption" color="text.secondary">
                r{entry.after_revision} · {entry.action} · {entry.actor_kind}
                {entry.reason ? ` — ${entry.reason}` : ""}
              </Typography>
            ))}
          </Stack>
        </>
      )}
    </Stack>
  );
}

export function ExperimentsDetailView({
  detail,
  metrics,
  metricsLoading,
  providerFilter,
  onProviderFilterChange,
  onMutated,
}: {
  detail: ExperimentDetailResponse;
  metrics: ExperimentMetricsReport | null;
  metricsLoading: boolean;
  providerFilter: string | null;
  onProviderFilterChange: (provider: string | null) => void;
  onMutated: () => void;
}): React.JSX.Element {
  const [subTab, setSubTab] = useState<"results" | "spec">("results");
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const exp = detail.experiment;
  const pendingProposals = detail.proposals.filter((p) => p.state === "pending");
  const verdict = verdictBadgeMeta(metrics?.decision?.decision, exp.safety_fenced);
  const providers = Array.from(
    new Set((detail.spec?.preregistration.planned_cells ?? []).map((c) => c.provider).filter((p) => p && p !== "*")),
  );

  const runAction = (key: string, fn: () => Promise<void>): void => {
    setBusyAction(key);
    setActionError(null);
    void fn()
      .then(() => onMutated())
      .catch((err) => setActionError(err instanceof Error ? err.message : "Action failed"))
      .finally(() => setBusyAction(null));
  };

  return (
    <Stack spacing={1.75} data-experiment-detail={exp.id}>
      <Stack direction={{ xs: "column", sm: "row" }} justifyContent="space-between" alignItems={{ xs: "flex-start", sm: "center" }} spacing={1}>
        <Box sx={{ minWidth: 0 }}>
          <Stack direction="row" spacing={0.75} alignItems="center" flexWrap="wrap" useFlexGap>
            <Typography variant="subtitle1" fontWeight={700}>{exp.name}</Typography>
            <Chip size="small" label={exp.layer} variant="outlined" />
            <Chip size="small" label={exp.state} color={verdict.color} />
            <Typography variant="caption" color="text.secondary" sx={{ fontFamily: "monospace" }}>
              {exp.id} · r{exp.revision}
            </Typography>
          </Stack>
          {exp.description && <Typography variant="caption" color="text.secondary">{exp.description}</Typography>}
        </Box>
        {exp.state === "running" && (
          <Stack direction="row" spacing={0.75}>
            <Button size="small" variant="outlined" color="warning" disabled={busyAction !== null} onClick={(): void => runAction("pause", () => pauseExperiment(exp.id))}>
              {busyAction === "pause" ? "Pausing…" : "Pause"}
            </Button>
            <Button size="small" variant="contained" color="error" disabled={busyAction !== null} onClick={(): void => runAction("fence", () => fenceExperiment(exp.id))}>
              {busyAction === "fence" ? "Fencing…" : "Safety Fence"}
            </Button>
          </Stack>
        )}
      </Stack>
      {actionError && <Alert severity="error">{actionError}</Alert>}
      {exp.safety_fenced && (
        <Alert severity="error" data-experiment-safety-banner>
          Safety fence is active across enrolled sessions ({exp.halt_reason ?? "safety_fenced"}). Clear via operator CLI (`matrix experiments clear-fence {exp.id}`) after root-cause audit.
        </Alert>
      )}
      {pendingProposals.map((proposal) => (
        <PendingProposalBanner key={proposal.proposal_id} proposal={proposal} busyAction={busyAction} onRunAction={runAction} />
      ))}
      <SegmentedTabs
        value={subTab}
        onChange={setSubTab}
        fullWidth={false}
        aria-label="Experiment detail tabs"
        options={[
          { value: "results", label: "Results & Telemetry" },
          { value: "spec", label: "Spec & Config (Read-Only)" },
        ]}
      />
      {subTab === "results" ? (
        <ExperimentResultsTab
          providers={providers}
          providerFilter={providerFilter}
          metrics={metrics}
          metricsLoading={metricsLoading}
          safetyFenced={exp.safety_fenced}
          onProviderFilterChange={onProviderFilterChange}
        />
      ) : (
        <ExperimentSpecTab detail={detail} />
      )}
    </Stack>
  );
}
