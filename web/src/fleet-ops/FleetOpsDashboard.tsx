import { RefreshRounded, SearchRounded } from "@mui/icons-material";
import { Box, Tab, Tabs } from "@mui/material";
import { useId } from "react";
import { FilterPills } from "../observability/DashboardPrimitives";
import { Action, Notice, Stack, StatusGlyph, Text, useUiTokens } from "../ui/primitives";
import {
  UI_FONT_FAMILY,
  UI_ICON,
  UI_RADIUS,
  UI_TYPE,
  UI_WEIGHT,
  uiSize,
} from "../ui/tokens/designTokens";
import { ChangesPanel } from "./ChangesPanel";
import { FleetPanel } from "./FleetPanel";
import { CopyCliSnippet, OpsPill } from "./FleetOpsPrimitives";
import {
  buildFleetStateCli,
  FLEET_OPS_TABS,
  formatTimestamp,
  type FleetOpsTab,
  type FleetOpsTabCounts,
} from "./fleetOpsModel";
import { IncidentsApprovalsPanel } from "./IncidentsApprovalsPanel";
import { ReleasesPanel } from "./ReleasesPanel";
import { TrainPanel } from "./TrainPanel";
import { useFleetOpsDashboard, type FleetOpsController } from "./useFleetOpsDashboard";
import { WorkersPanel } from "./WorkersPanel";

function FleetOpsTabs({
  id,
  tab,
  counts,
  onTab,
  compact,
}: {
  id: string;
  tab: FleetOpsTab;
  counts: FleetOpsTabCounts | null;
  onTab: (next: FleetOpsTab) => void;
  compact: boolean;
}) {
  const tokens = useUiTokens();
  return (
    <Tabs
      value={tab}
      onChange={(_event, value: FleetOpsTab) => onTab(value)}
      aria-label="Fleet CI/CD Ops views"
      variant="fullWidth"
      sx={{
        minWidth: 0,
        minHeight: 0,
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${UI_RADIUS.panel}px`,
        bgcolor: tokens.surface.subtle,
        "& .MuiTabs-list": {
          display: "grid",
          gridTemplateColumns: "repeat(2, minmax(0, 1fr))",
          gap: uiSize(3),
          p: uiSize(3),
          "@container fleet-ops (min-width: 560px)": {
            gridTemplateColumns: "repeat(3, minmax(0, 1fr))",
          },
          "@container fleet-ops (min-width: 860px)": {
            gridTemplateColumns: "repeat(6, minmax(0, 1fr))",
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
          fontSize: UI_TYPE.sm,
          fontWeight: UI_WEIGHT.medium,
          color: tokens.text.secondary,
          "&.Mui-selected": {
            color: tokens.accent.fg,
            bgcolor: tokens.accent.softBg,
            fontWeight: UI_WEIGHT.strong,
          },
          "&.Mui-focusVisible": {
            outline: `2px solid ${tokens.border.focus}`,
            outlineOffset: -2,
          },
        },
      }}
    >
      {FLEET_OPS_TABS.map(({ value, label }) => {
        const count = counts ? counts[value] : null;
        const alertCount = value === "incidents" && count !== null && count > 0;
        return (
          <Tab
            key={value}
            value={value}
            id={`${id}-tab-${value}`}
            aria-controls={`${id}-panel`}
            aria-label={count !== null ? `${label} (${count})` : label}
            label={
              <Stack direction="row" align="center" justify="center" gap="xs" wrap>
                <span>{label}</span>
                {count !== null ? (
                  <OpsPill label={String(count)} tone={alertCount ? "warning" : "neutral"} mono />
                ) : null}
              </Stack>
            }
            wrapped
          />
        );
      })}
    </Tabs>
  );
}

function FleetOpsSearchInput({
  value,
  onChange,
  compact,
}: {
  value: string;
  onChange: (next: string) => void;
  compact: boolean;
}) {
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        display: "flex",
        alignItems: "center",
        gap: uiSize(6),
        minHeight: compact ? 44 : uiSize(30),
        px: uiSize(8),
        borderRadius: `${UI_RADIUS.control}px`,
        border: `1px solid ${tokens.border.subtle}`,
        bgcolor: tokens.surface.panel,
        minWidth: 0,
        flex: "1 1 220px",
        maxWidth: "100%",
        "&:focus-within": {
          borderColor: tokens.border.focus,
        },
      }}
    >
      <SearchRounded sx={{ fontSize: UI_ICON.sm, color: tokens.text.muted, flexShrink: 0 }} />
      <Box
        component="input"
        type="search"
        value={value}
        placeholder="Filter changes, OIDs, hosts, workers, reason codes"
        aria-label="Filter Fleet CI/CD projection"
        data-desktop-vim="off"
        onChange={(event: React.ChangeEvent<HTMLInputElement>) => onChange(event.target.value)}
        sx={{
          flex: 1,
          minWidth: 0,
          border: 0,
          outline: "none",
          p: 0,
          bgcolor: "transparent",
          color: tokens.text.primary,
          fontFamily: UI_FONT_FAMILY.ui,
          fontSize: UI_TYPE.sm,
          "&::placeholder": { color: tokens.text.muted, opacity: 1 },
        }}
      />
    </Box>
  );
}

function FleetOpsBody({
  controller: c,
  compact,
}: {
  controller: FleetOpsController;
  compact: boolean;
}) {
  if (c.read.status === "forbidden") {
    return (
      <Notice tone="warning" title="Operators only">
        Fleet CI/CD Ops projection is available to authorized operators only.
      </Notice>
    );
  }
  if (c.read.status === "unavailable") {
    return (
      <Stack gap="sm">
        <Notice tone="neutral" title="Fleet CI/CD projection unavailable">
          The Controller did not serve /api/ci/fleet/state (CI store unavailable or older Controller
          revision). Try Refresh or inspect via Matrix CLI.
        </Notice>
        <CopyCliSnippet
          command={buildFleetStateCli(c.repo)}
          label="Copy CLI"
          clipboard={c.cliClipboard}
          compact={compact}
        />
      </Stack>
    );
  }
  if (c.read.status === "error") {
    return (
      <Notice tone="error" title="Could not read Fleet CI/CD state">
        {c.read.message}
      </Notice>
    );
  }
  if (!c.projections) {
    return (
      <Stack direction="row" align="center" gap="xs">
        <StatusGlyph status="running" label="Reading Fleet CI/CD state" />
        <Text role="caption" tone="secondary">
          Reading Fleet CI/CD projection…
        </Text>
      </Stack>
    );
  }
  switch (c.tab) {
    case "changes":
      return (
        <ChangesPanel
          projection={c.projections.changes}
          repo={c.repo}
          changeState={c.changeState}
          riskTier={c.riskTier}
          selectedChangeId={c.selectedChangeId}
          onChangeState={c.setChangeState}
          onRiskTier={c.setRiskTier}
          onToggleDetail={c.toggleChangeDetail}
          clipboard={c.cliClipboard}
          compact={compact}
        />
      );
    case "train":
      return (
        <TrainPanel
          projection={c.projections.train}
          repo={c.repo}
          clipboard={c.cliClipboard}
          compact={compact}
        />
      );
    case "workers":
      return (
        <WorkersPanel
          projection={c.projections.workers}
          repo={c.repo}
          clipboard={c.cliClipboard}
          compact={compact}
        />
      );
    case "releases":
      return (
        <ReleasesPanel
          projection={c.projections.releases}
          repo={c.repo}
          clipboard={c.cliClipboard}
          compact={compact}
        />
      );
    case "fleet":
      return (
        <FleetPanel
          projection={c.projections.fleet}
          repo={c.repo}
          clipboard={c.cliClipboard}
          compact={compact}
        />
      );
    case "incidents":
      return (
        <IncidentsApprovalsPanel
          projection={c.projections.incidents}
          repo={c.repo}
          clipboard={c.cliClipboard}
          compact={compact}
        />
      );
  }
}

export function FleetOpsDashboardView({
  controller: c,
  compact = false,
}: {
  controller: FleetOpsController;
  compact?: boolean;
}) {
  const id = useId();
  const loading = c.read.status === "loading";
  const repoOptions: readonly { value: string; label: string }[] = [
    { value: "", label: "All repos" },
    ...c.knownRepos.map((name) => ({ value: name, label: name })),
  ];

  return (
    <Box
      data-fleet-ops-dashboard
      data-fleet-ops-tab={c.tab}
      data-fleet-ops-read={c.read.status}
      aria-busy={loading}
      sx={{
        minWidth: 0,
        containerType: "inline-size",
        containerName: "fleet-ops",
        overflowWrap: "anywhere",
      }}
    >
      <Stack gap="md">
        <Stack gap="xs">
          <Stack direction="row" align="flex-start" justify="space-between" gap="sm" wrap>
            <Stack gap="xs" sx={{ minWidth: 0 }}>
              <Stack direction="row" align="center" gap="xs" wrap>
                <Text role="title" as="h2" sx={{ m: 0 }}>
                  Fleet CI/CD Ops
                </Text>
                <OpsPill label="Read-Only Projection" tone="accent" dot />
              </Stack>
              <Text role="caption" tone="secondary">
                Strictly read-only SQLite CI projection. Use Matrix CLI or Cardea for changes and
                approvals.
              </Text>
            </Stack>
            <Action
              variant="secondary"
              density={compact ? "touch" : "comfortable"}
              icon={<RefreshRounded />}
              pending={loading}
              onClick={c.refresh}
              ariaLabel="Refresh Fleet CI/CD state"
            >
              Refresh
            </Action>
          </Stack>
          <Text role="micro" tone="secondary" tabular>
            {loading
              ? c.snapshot
                ? "Refreshing · showing previous snapshot"
                : "Loading /api/ci/fleet/state…"
              : c.fetchedAtMs !== null
                ? `Snapshot as of ${formatTimestamp(c.fetchedAtMs)} · limit ${c.snapshot?.limit ?? 500}`
                : "No snapshot loaded"}
          </Text>
        </Stack>

        {c.truncation.truncated ? (
          <Notice tone="warning" compact title="Truncated fleet state projection">
            One or more sections hit the Controller row cap ({c.truncation.limit}):{" "}
            {c.truncation.sections.join(", ")}. Narrow by repository or inspect full state with{" "}
            {buildFleetStateCli(c.repo)}.
          </Notice>
        ) : null}

        <FleetOpsTabs
          id={id}
          tab={c.tab}
          counts={c.projections?.tabCounts ?? null}
          onTab={c.setTab}
          compact={compact}
        />

        <Stack direction="row" align="flex-end" justify="space-between" gap="sm" wrap>
          <FilterPills
            label="Repository"
            options={repoOptions}
            value={c.repo ?? ""}
            onChange={(value) => c.setRepo(value ? value : null)}
            compact={compact}
            disabled={loading && !c.snapshot}
          />
          <FleetOpsSearchInput value={c.search} onChange={c.setSearch} compact={compact} />
        </Stack>

        <CopyCliSnippet
          command={buildFleetStateCli(c.repo)}
          label="Copy fleet CLI"
          clipboard={c.cliClipboard}
          compact={compact}
        />

        <Box
          role="tabpanel"
          id={`${id}-panel`}
          aria-labelledby={`${id}-tab-${c.tab}`}
          sx={{ minWidth: 0 }}
        >
          <FleetOpsBody controller={c} compact={compact} />
        </Box>
      </Stack>
    </Box>
  );
}

export function FleetOpsDashboard({
  compact = false,
  initialTab = "changes",
}: {
  compact?: boolean;
  initialTab?: FleetOpsTab;
}) {
  const controller = useFleetOpsDashboard(initialTab);
  return <FleetOpsDashboardView controller={controller} compact={compact} />;
}
