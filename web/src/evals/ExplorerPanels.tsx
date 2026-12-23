// Metric explorer panels that read their own endpoints: drilldown (Pareto,
// raw vs shrunk), compare (two windows or two strata) and exemplar sessions.
import { OpenInNewRounded } from "@mui/icons-material";
import type {
  EvalsCompare,
  EvalsDrilldown,
  EvalsExemplars,
  EvalsMetricDecl,
  EvalsUnit,
} from "./api/evalsApi";
import { ChartFrame, DataTable, type FrameActions } from "./ChartFrame";
import { ParetoBars } from "./charts/ParetoBars";
import { EVALS_WINDOWS, type EvalsCompareSpec, type EvalsWindow } from "./deepLink";
import { ReadGate } from "./EvalsPrimitives";
import {
  compareCsv,
  differenceInterval,
  drilldownCsv,
  exemplarsCsv,
  formatCount,
  formatDifference,
  formatRelative,
  formatTimestamp,
  formatValue,
  intervalLabel,
  omittedLabel,
  reasonLabel,
  relativeInterval,
} from "./model";
import type { EvalsRead } from "./useEvalsWorkspace";
import { FilterPills } from "../observability/DashboardPrimitives";
import { Action, Stack, Text } from "../ui/primitives";

type Query = Readonly<Record<string, unknown>> | null;

export function DrilldownPanel({
  decl,
  dim,
  drilldown,
  query,
  compact,
  frame,
  onDim,
}: {
  decl: EvalsMetricDecl;
  dim: string | null;
  drilldown: EvalsRead<EvalsDrilldown>;
  query: Query;
  compact: boolean;
  frame: FrameActions;
  onDim: (dim: string) => void;
}) {
  if (!dim) return null;
  const unit = decl.unit;
  const resolved = drilldown.status === "ready" ? drilldown.data.resolved_query : undefined;
  const rows = drilldown.status === "ready" ? drilldown.data.rows : [];
  return (
    <ChartFrame
      id="drilldown"
      title={`Drilldown by ${dim.replaceAll("_", " ")}`}
      subtitle="Raw estimates with 95% intervals; shrunk estimates pull small strata toward the overall rate."
      observational
      source={{ read: "drilldown", query: query ?? {}, resolved }}
      actions={frame}
      csv={drilldown.status === "ready" ? drilldownCsv(dim, rows) : undefined}
      compact={compact}
      table={
        <DataTable
          caption={`Strata by ${dim}`}
          header={["Value", "Raw · 95% CI", "Shrunk", "n sessions / events", "Excess share"]}
          numeric={[3, 4]}
          rows={rows.map((row) => [
            row.value,
            `${formatValue(row.estimate, unit)} ${intervalLabel(row.ci, row.ci ? null : "insufficient_units", unit)}`,
            row.shrunk === null
              ? `— (${reasonLabel(row.shrunk_unavailable)})`
              : formatValue(row.shrunk, unit),
            `${formatCount(row.n_units)} / ${formatCount(row.n_events)}`,
            row.excess_share === null ? "—" : `${(row.excess_share * 100).toFixed(1)}%`,
          ])}
        />
      }
    >
      <FilterPills
        label="Stratum"
        options={decl.strata.map((value) => ({ value, label: value.replaceAll("_", " ") }))}
        value={dim}
        onChange={onDim}
        compact={compact}
      />
      <ReadGate read={drilldown} what="drilldown">
        {(data) => (
          <>
            {data.rows.length === 0 ? (
              <Text role="caption" tone="secondary">
                No strata reported for this window.
              </Text>
            ) : (
              <ParetoBars
                rows={data.rows}
                unit={unit}
                label={`Drilldown by ${dim}`}
                compact={compact}
              />
            )}
            {omittedLabel(data.omitted) && (
              <Text role="micro" tone="secondary">
                {omittedLabel(data.omitted)}
              </Text>
            )}
          </>
        )}
      </ReadGate>
    </ChartFrame>
  );
}

function CompareResult({ result, unit }: { result: EvalsCompare; unit: EvalsUnit }) {
  const side = (name: string, s: EvalsCompare["a"]) => [
    name,
    formatValue(s.estimate, unit),
    intervalLabel(s.ci, s.ci ? null : "insufficient_units", unit),
    `${formatCount(s.n_units)} / ${formatCount(s.n_events)}`,
  ];
  return (
    <Stack gap="sm">
      <DataTable
        caption="Compared sides"
        header={["Side", "Estimate", "95% CI", "n sessions / events"]}
        numeric={[1, 3]}
        rows={[side("A", result.a), side("B", result.b)]}
      />
      <Text role="body" tabular>
        Difference (A − B): {formatDifference(result.difference.estimate, unit)}{" "}
        {differenceInterval(result.difference.ci, unit) ??
          `(No CI: ${reasonLabel(result.difference.ci_unavailable)})`}
      </Text>
      {result.relative && (
        <Text role="caption" tone="secondary" tabular>
          Relative: {formatRelative(result.relative.estimate)}{" "}
          {relativeInterval(result.relative.ci) ?? ""}
        </Text>
      )}
      <Text role="micro" tone="secondary" tabular>
        {formatCount(result.shared_units)} sessions appear on both sides; the interval accounts for
        them.
      </Text>
    </Stack>
  );
}

const COMPARE_MODES = [
  { value: "off", label: "Off" },
  { value: "windows", label: "Two windows" },
  { value: "strata", label: "Two strata" },
] as const;

export function ComparePanel({
  decl,
  window,
  spec,
  strataValues,
  dim,
  compare,
  query,
  compact,
  frame,
  onCompare,
}: {
  decl: EvalsMetricDecl;
  window: EvalsWindow;
  spec: EvalsCompareSpec | null;
  strataValues: readonly string[];
  dim: string | null;
  compare: EvalsRead<EvalsCompare>;
  query: Query;
  compact: boolean;
  frame: FrameActions;
  onCompare: (spec: EvalsCompareSpec | null) => void;
}) {
  const mode = spec?.mode ?? "off";
  const windowOptions = EVALS_WINDOWS.map((value) => ({ value, label: value }));
  const values = strataValues.map((value) => ({ value, label: value }));
  const choose = (next: (typeof COMPARE_MODES)[number]["value"]) => {
    if (next === "off") onCompare(null);
    else if (next === "windows")
      onCompare({ mode: "windows", a_window: "7d", b_window: window === "7d" ? "28d" : window });
    else if (dim && strataValues.length >= 2)
      onCompare({ mode: "strata", dim, a: strataValues[0]!, b: strataValues[1]! });
  };
  return (
    <ChartFrame
      id="compare"
      title="Compare"
      subtitle="Two windows of this metric, or two values of one stratum in the current window."
      observational
      source={{
        read: "compare",
        query: query ?? {},
        resolved: compare.status === "ready" ? compare.data.resolved_query : undefined,
      }}
      actions={frame}
      csv={compare.status === "ready" ? compareCsv(compare.data) : undefined}
      compact={compact}
    >
      <Stack direction="row" gap="md" wrap align="flex-end">
        <FilterPills
          label="Mode"
          options={COMPARE_MODES}
          value={mode}
          onChange={choose}
          compact={compact}
        />
        {spec?.mode === "windows" && (
          <>
            <FilterPills
              label="A"
              options={windowOptions}
              value={spec.a_window}
              onChange={(a_window) => onCompare({ ...spec, a_window })}
              compact={compact}
            />
            <FilterPills
              label="B"
              options={windowOptions}
              value={spec.b_window}
              onChange={(b_window) => onCompare({ ...spec, b_window })}
              compact={compact}
            />
          </>
        )}
        {spec?.mode === "strata" && (
          <>
            <FilterPills
              label={`A (${spec.dim})`}
              options={values}
              value={spec.a}
              onChange={(a) => onCompare({ ...spec, a })}
              compact={compact}
            />
            <FilterPills
              label={`B (${spec.dim})`}
              options={values}
              value={spec.b}
              onChange={(b) => onCompare({ ...spec, b })}
              compact={compact}
            />
          </>
        )}
      </Stack>
      {mode === "strata" && strataValues.length < 2 && (
        <Text role="caption" tone="secondary">
          Two strata need a drilldown with at least two values.
        </Text>
      )}
      {spec && (
        <ReadGate read={compare} what="comparison">
          {(result) => <CompareResult result={result} unit={decl.unit} />}
        </ReadGate>
      )}
    </ChartFrame>
  );
}

export function ExemplarsPanel({
  exemplars,
  query,
  compact,
  frame,
  onOpenSession,
}: {
  exemplars: EvalsRead<EvalsExemplars>;
  query: Query;
  compact: boolean;
  frame: FrameActions;
  onOpenSession: (id: string) => void;
}) {
  const sessions = exemplars.status === "ready" ? exemplars.data.sessions : [];
  return (
    <ChartFrame
      id="exemplars"
      title="Exemplar sessions"
      subtitle="Sessions contributing to the numerator, sampled deterministically from the newest facts. Identifiers only."
      source={{
        read: "exemplars",
        query: query ?? {},
        resolved: exemplars.status === "ready" ? exemplars.data.resolved_query : undefined,
      }}
      actions={frame}
      csv={exemplars.status === "ready" ? exemplarsCsv(sessions) : undefined}
      compact={compact}
    >
      <ReadGate read={exemplars} what="exemplars">
        {(data) => (
          <Stack gap="sm">
            {data.sessions.length === 0 ? (
              <Text role="caption" tone="secondary">
                No sessions you can see contribute to this window.
              </Text>
            ) : (
              <DataTable
                caption="Exemplar sessions"
                header={["Session", "Events", "First", "Last", ""]}
                numeric={[1]}
                rows={data.sessions.map((session) => [
                  session.session_id,
                  formatCount(session.events),
                  formatTimestamp(session.first_at_ms),
                  formatTimestamp(session.last_at_ms),
                  <Action
                    key="open"
                    variant="subtle"
                    density={compact ? "touch" : "comfortable"}
                    icon={<OpenInNewRounded />}
                    ariaLabel={`Open session ${session.session_id}`}
                    onClick={() => onOpenSession(session.session_id)}
                  >
                    Open
                  </Action>,
                ])}
              />
            )}
          </Stack>
        )}
      </ReadGate>
    </ChartFrame>
  );
}
