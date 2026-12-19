import { RefreshRounded } from "@mui/icons-material";
import { Box, Tab, Tabs } from "@mui/material";
import { useId } from "react";
import type { ObservabilityOverview } from "../api/observabilityApi";
import { UsageLogs } from "../UsageLogs";
import { Action, Keycap, Notice, Stack, StatusGlyph, Text, useUiTokens } from "../ui/primitives";
import { UI_RADIUS, UI_TYPE, UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";
import { BugsAnomaliesPanel } from "./BugsAnomaliesPanel";
import { ClioStorageHealthPanel } from "./ClioStorageHealthPanel";
import { FilterPills } from "./DashboardPrimitives";
import {
  formatTime,
  OBSERVABILITY_TABS,
  overviewIncomplete,
  WINDOW_OPTIONS,
  type ObservabilityTab,
} from "./dashboardModel";
import { PerformanceSloPanel } from "./PerformanceSloPanel";
import { useObservabilityDashboard } from "./useObservabilityDashboard";

type DashboardController = ReturnType<typeof useObservabilityDashboard>;

function OverviewNotices({ report }: { report: ObservabilityOverview }) {
  const truncated = report.truncated || report.ui_anomalies.truncated;
  return (
    <>
      {!report.pilot.enabled && (
        <Notice tone="info" compact title="Performance pilot disabled">
          Scope: {report.pilot.scope}. Retained samples are historical evidence, not a current
          passing verdict.
        </Notice>
      )}
      {overviewIncomplete(report) && (
        <Notice
          tone="warning"
          title={truncated ? "Truncated evidence" : "Incomplete evidence"}
          compact
        >
          Passing SLOs are withheld; reported signals are not a complete window verdict.
          {report.omitted_slo_rows > 0 && ` ${report.omitted_slo_rows} SLO cohorts omitted.`}
          {report.storage.frontend_performance.retention_limited &&
            ` Performance retention starts at ${formatTime(report.storage.frontend_performance.oldest_record_ms)}.`}
          {report.issues.length > 0 && ` Issues: ${report.issues.join(", ")}.`}
        </Notice>
      )}
    </>
  );
}

function DashboardTabs({
  id,
  tab,
  onTab,
  compact,
  searchShortcuts,
}: {
  id: string;
  tab: ObservabilityTab;
  onTab: (value: ObservabilityTab) => void;
  compact: boolean;
  searchShortcuts?: readonly string[] | undefined;
}) {
  const tokens = useUiTokens();
  return (
    <Tabs
      value={tab}
      onChange={(_event, value: ObservabilityTab) => onTab(value)}
      aria-label="Observability tabs"
      variant="fullWidth"
      sx={{
        minWidth: 0,
        minHeight: 0,
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${UI_RADIUS.panel}px`,
        bgcolor: tokens.surface.subtle,
        "& .MuiTabs-list": {
          display: "grid",
          gridTemplateColumns: "repeat(2,minmax(0,1fr))",
          gap: uiSize(3),
          p: uiSize(3),
          "@container observability (min-width: 620px)": {
            gridTemplateColumns: "repeat(4,minmax(0,1fr))",
          },
        },
        "& .MuiTabs-indicator": { display: "none" },
        "& .MuiTab-root": {
          minWidth: 0,
          maxWidth: "none",
          minHeight: compact ? 44 : uiSize(32),
          px: uiSize(6),
          py: uiSize(4),
          borderRadius: `${UI_RADIUS.control}px`,
          textTransform: "none",
          fontSize: UI_TYPE.md,
          fontWeight: UI_WEIGHT.medium,
          color: tokens.text.secondary,
          "&.Mui-selected": {
            color: tokens.accent.fg,
            bgcolor: tokens.accent.softBg,
            fontWeight: UI_WEIGHT.strong,
          },
          "&.Mui-focusVisible": { outline: `2px solid ${tokens.border.focus}`, outlineOffset: -2 },
        },
      }}
    >
      {OBSERVABILITY_TABS.map(({ value, label, shortcut }) => {
        const shortcutAvailable =
          !compact && (searchShortcuts === undefined || searchShortcuts.includes(shortcut));
        return (
          <Tab
            key={value}
            value={value}
            id={`${id}-tab-${value}`}
            aria-controls={`${id}-panel`}
            aria-label={label}
            data-settings-row={!compact || undefined}
            data-settings-shortcut={shortcutAvailable ? shortcut : undefined}
            label={
              <Stack direction="row" align="center" gap="xs" justify="center" wrap>
                <span>{label}</span>
                {!compact && (
                  <Keycap
                    keys={shortcut.toUpperCase()}
                    size="xs"
                    state={shortcutAvailable ? "available" : "inactive"}
                  />
                )}
              </Stack>
            }
            wrapped
          />
        );
      })}
    </Tabs>
  );
}

function DashboardBody({
  controller: c,
  compact,
}: {
  controller: DashboardController;
  compact: boolean;
}) {
  if (c.forbidden)
    return (
      <Notice tone="neutral" title="Operator-only observability">
        This read-only dashboard is available to operators only. No diagnostic evidence is shown.
      </Notice>
    );
  const pending =
    c.overview.status === "error" ? (
      <Notice tone="warning" title="Observability unavailable">
        {c.overview.message}
      </Notice>
    ) : (
      <Stack direction="row" align="center">
        <StatusGlyph status="running" label="Reading observability overview" />
        <Text role="caption" tone="secondary">
          Reading observability overview…
        </Text>
      </Stack>
    );
  if (c.tab === "performance") {
    return (
      <PerformanceSloPanel
        report={c.report}
        summary={c.performance}
        surface={c.surface}
        engine={c.engine}
        onSurface={c.selectSurface}
        onEngine={c.selectEngine}
        compact={compact}
        handoff={c.handoff}
        fallback={pending}
      />
    );
  }
  if (!c.report || !c.domains) return pending;
  switch (c.tab) {
    case "anomalies":
      return (
        <BugsAnomaliesPanel
          report={c.report}
          domains={c.domains}
          anomalies={c.anomalies}
          domain={c.domain}
          level={c.level}
          onDomain={c.setDomain}
          onLevel={c.setLevel}
          compact={compact}
          handoff={c.handoff}
        />
      );
    case "logs":
      return (
        <Stack gap="sm">
          <Text role="caption" tone="secondary">
            Diagnostic logs have their own time range and filters.
          </Text>
          <Box
            sx={{
              minWidth: 0,
              overflowWrap: "normal",
              "& .MuiButton-root": { flexShrink: 0, whiteSpace: "nowrap" },
            }}
          >
            <UsageLogs dense={!compact} />
          </Box>
        </Stack>
      );
    case "storage":
      return <ClioStorageHealthPanel report={c.report} />;
  }
}

export function ObservabilityDashboard({
  compact = false,
  initialTab = "performance",
  searchShortcuts,
}: {
  compact?: boolean;
  initialTab?: ObservabilityTab | undefined;
  searchShortcuts?: readonly string[] | undefined;
}) {
  const c = useObservabilityDashboard(initialTab);
  const id = useId();
  const loading = c.overview.status === "loading";
  return (
    <Stack
      gap="md"
      sx={{
        minWidth: 0,
        containerType: "inline-size",
        containerName: "observability",
        overflowWrap: "anywhere",
      }}
    >
      <Box data-observability-dashboard data-observability-tab={c.tab} sx={{ minWidth: 0 }}>
        <Stack gap="md">
          <DashboardTabs
            id={id}
            tab={c.tab}
            onTab={c.setTab}
            compact={compact}
            searchShortcuts={searchShortcuts}
          />
          <Stack direction="row" align="flex-end" justify="space-between" wrap gap="sm">
            <FilterPills
              label="Evidence window"
              options={WINDOW_OPTIONS}
              value={c.window}
              onChange={c.selectWindow}
              compact={compact}
            />
            <Action
              variant="secondary"
              density={compact ? "touch" : "comfortable"}
              icon={<RefreshRounded />}
              pending={loading}
              onClick={c.refresh}
              ariaLabel="Refresh observability"
            >
              Refresh
            </Action>
          </Stack>
          {c.report && !c.forbidden && (
            <Stack gap="xs">
              <Text role="micro" tone="secondary" tabular>
                Read-only · As of {formatTime(c.report.to_ms)}
              </Text>
              <OverviewNotices report={c.report} />
            </Stack>
          )}
          <Box
            role="tabpanel"
            id={`${id}-panel`}
            aria-labelledby={`${id}-tab-${c.tab}`}
            sx={{ minWidth: 0 }}
          >
            <DashboardBody controller={c} compact={compact} />
          </Box>
        </Stack>
      </Box>
    </Stack>
  );
}
