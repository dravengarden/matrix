import { uiSize } from "./ui/tokens/designTokens";
import { useCallback, useEffect, useState } from "react";
import { Alert, Box, Button, ButtonBase, Chip, Stack, Typography } from "@mui/material";
import { Refresh as RefreshIcon } from "@mui/icons-material";
import {
  fetchExperimentDetail,
  fetchExperimentMetrics,
  fetchExperiments,
  groupExperimentsByStatus,
  verdictBadgeMeta,
  type ExperimentDetailResponse,
  type ExperimentListItem,
  type ExperimentMetricsReport,
  type ExperimentsListResponse,
} from "./experimentsApi";
import { ExperimentsDetailView } from "./ExperimentsDetailView";

function ExperimentListRow({
  item,
  active,
  onSelect,
}: {
  item: ExperimentListItem;
  active: boolean;
  onSelect: (id: string) => void;
}): React.JSX.Element {
  const stateMeta = verdictBadgeMeta(item.experiment.state, item.experiment.safety_fenced);
  return (
    <ButtonBase
      data-experiment-row={item.experiment.id}
      aria-pressed={active}
      onClick={(): void => onSelect(item.experiment.id)}
      sx={{
        display: "block",
        textAlign: "left",
        width: "100%",
        p: 1.25,
        borderRadius: 1.25,
        border: 1,
        borderColor: active ? "primary.main" : "divider",
        bgcolor: active ? "action.selected" : "transparent",
      }}
    >
      <Stack direction="row" justifyContent="space-between" spacing={0.75} alignItems="center">
        <Typography variant="body2" fontWeight={700} noWrap>
          {item.experiment.name}
        </Typography>
        <Chip size="small" label={item.experiment.state} color={stateMeta.color} />
      </Stack>
      <Stack direction="row" spacing={0.75} alignItems="center" sx={{ mt: 0.5 }} flexWrap="wrap" useFlexGap>
        <Chip size="small" variant="outlined" label={item.experiment.layer} />
        <Typography variant="caption" color="text.secondary">
          Assigned {item.randomized_assigned} · Exposed {item.randomized_exposed}
        </Typography>
        {item.pending_proposals > 0 && (
          <Chip size="small" color="warning" label={`${item.pending_proposals} pending`} />
        )}
      </Stack>
      {item.spec && item.spec.arms.length > 0 && (
        <Box sx={{ mt: 0.75, display: "flex", height: uiSize(4), borderRadius: 1, overflow: "hidden", bgcolor: "action.hover" }}>
          {item.spec.arms.map((arm, idx) => (
            <Box
              key={arm.id}
              sx={{
                width: `${arm.weight_bps / 100}%`,
                bgcolor: idx === 0 ? "text.secondary" : idx === 1 ? "primary.main" : "var(--cb-accent-fg)",
              }}
            />
          ))}
        </Box>
      )}
    </ButtonBase>
  );
}

export function ExperimentsPanelView({
  data,
  selectedId,
  detail,
  metrics,
  metricsLoading,
  providerFilter,
  loading,
  error,
  compact = false,
  onSelect,
  onProviderFilterChange,
  onRefresh,
}: {
  data: ExperimentsListResponse | null;
  selectedId: string | null;
  detail: ExperimentDetailResponse | null;
  metrics: ExperimentMetricsReport | null;
  metricsLoading: boolean;
  providerFilter: string | null;
  loading: boolean;
  error: string | null;
  compact?: boolean;
  onSelect: (id: string) => void;
  onProviderFilterChange: (provider: string | null) => void;
  onRefresh: () => void;
}): React.JSX.Element {
  const groups = data ? groupExperimentsByStatus(data.experiments) : [];
  return (
    <Stack spacing={1.5} data-experiments-panel>
      <Stack direction="row" justifyContent="space-between" alignItems="center" spacing={1} flexWrap="wrap" useFlexGap>
        <Box>
          <Typography variant="subtitle2" fontWeight={700}>
            Session A/B Experiments
          </Typography>
          <Typography variant="caption" color="text.secondary">
            Read-only configuration &amp; telemetry verdicts. Author specs via Matrix MCP or{" "}
            <code>matrix experiments apply</code>.
          </Typography>
        </Box>
        <Stack direction="row" spacing={0.75} alignItems="center">
          {data && (
            <>
              <Chip size="small" variant="outlined" label={data.policy.enabled ? "Enabled" : "Disabled"} color={data.policy.enabled ? "success" : "default"} />
              <Chip size="small" variant="outlined" label={`AI: ${data.policy.ai_control_policy}`} />
            </>
          )}
          <Button size="small" variant="outlined" startIcon={<RefreshIcon fontSize="small" />} disabled={loading} onClick={onRefresh}>
            Refresh
          </Button>
        </Stack>
      </Stack>

      {error && <Alert severity="error">{error}</Alert>}

      {!loading && data && data.experiments.length === 0 ? (
        <Box data-experiments-empty sx={{ p: 2, borderRadius: 1.5, border: 1, borderColor: "divider" }}>
          <Typography variant="body2" fontWeight={600}>
            No experiments configured yet
          </Typography>
          <Typography variant="caption" color="text.secondary" display="block" sx={{ mt: 0.5 }}>
            Apply a declarative JSON or TOML spec with <code>matrix experiments apply spec.toml</code>{" "}
            or ask an agent to draft one via <code>control.experiments.create</code> (live activation
            always requires human approval).
          </Typography>
        </Box>
      ) : (
        <Box
          sx={{
            display: "grid",
            gridTemplateColumns: compact ? "1fr" : { xs: "1fr", md: "minmax(260px, 0.9fr) minmax(0, 1.4fr)" },
            gap: 1.5,
            alignItems: "start",
          }}
        >
          <Stack spacing={1.25}>
            {groups.map((group) => (
              <Stack key={group.key} spacing={0.75}>
                <Typography variant="caption" fontWeight={700} color="text.secondary">
                  {group.label.toUpperCase()} ({group.items.length})
                </Typography>
                {group.items.map((item) => (
                  <ExperimentListRow
                    key={item.experiment.id}
                    item={item}
                    active={item.experiment.id === selectedId}
                    onSelect={onSelect}
                  />
                ))}
              </Stack>
            ))}
          </Stack>
          <Box sx={{ p: 1.5, borderRadius: 1.5, border: 1, borderColor: "divider", minWidth: 0 }}>
            {detail ? (
              <ExperimentsDetailView
                detail={detail}
                metrics={metrics}
                metricsLoading={metricsLoading}
                providerFilter={providerFilter}
                onProviderFilterChange={onProviderFilterChange}
                onMutated={onRefresh}
              />
            ) : (
              <Typography variant="body2" color="text.secondary">
                {loading ? "Loading experiments…" : "Select an experiment to inspect configuration and results."}
              </Typography>
            )}
          </Box>
        </Box>
      )}
    </Stack>
  );
}

export function ExperimentsPanel({ compact = false }: { compact?: boolean }): React.JSX.Element {
  const [data, setData] = useState<ExperimentsListResponse | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<ExperimentDetailResponse | null>(null);
  const [metrics, setMetrics] = useState<ExperimentMetricsReport | null>(null);
  const [providerFilter, setProviderFilter] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [metricsLoading, setMetricsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [nonce, setNonce] = useState(0);

  const refresh = useCallback((): void => setNonce((n) => n + 1), []);

  useEffect(() => {
    const controller = new AbortController();
    setLoading(true);
    setError(null);
    void fetchExperiments(controller.signal)
      .then((resp) => {
        if (controller.signal.aborted) return;
        setData(resp);
        setSelectedId((prev) =>
          prev && resp.experiments.some((e) => e.experiment.id === prev) ? prev : (resp.experiments[0]?.experiment.id ?? null),
        );
      })
      .catch((err) => {
        if (!controller.signal.aborted) setError(err instanceof Error ? err.message : "Could not load experiments");
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoading(false);
      });
    return (): void => controller.abort();
  }, [nonce]);

  useEffect(() => {
    if (!selectedId) {
      setDetail(null);
      setMetrics(null);
      return;
    }
    const controller = new AbortController();
    void fetchExperimentDetail(selectedId, controller.signal)
      .then((resp) => {
        if (!controller.signal.aborted) setDetail(resp);
      })
      .catch(() => {
        if (!controller.signal.aborted) setDetail(null);
      });
    return (): void => controller.abort();
  }, [selectedId, nonce]);

  useEffect(() => {
    if (!selectedId) return;
    const controller = new AbortController();
    setMetricsLoading(true);
    void fetchExperimentMetrics(
      selectedId,
      { mode: providerFilter === null ? "preregistered" : "exploratory", provider: providerFilter },
      controller.signal,
    )
      .then((resp) => {
        if (!controller.signal.aborted) setMetrics(resp);
      })
      .catch(() => {
        if (!controller.signal.aborted) setMetrics(null);
      })
      .finally(() => {
        if (!controller.signal.aborted) setMetricsLoading(false);
      });
    return (): void => controller.abort();
  }, [selectedId, providerFilter, nonce]);

  return (
    <ExperimentsPanelView
      data={data}
      selectedId={selectedId}
      detail={detail}
      metrics={metrics}
      metricsLoading={metricsLoading}
      providerFilter={providerFilter}
      loading={loading}
      error={error}
      compact={compact}
      onSelect={(id): void => {
        setSelectedId(id);
        setProviderFilter(null);
      }}
      onProviderFilterChange={setProviderFilter}
      onRefresh={refresh}
    />
  );
}
