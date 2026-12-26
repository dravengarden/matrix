import type { UpgradeOverview } from "../api/upgradesApi";
import { Action, Keycap, Notice, Stack, Surface, Text } from "../ui/primitives";
import { uiSize } from "../ui/tokens/designTokens";
import { FleetOverviewPanel } from "./FleetOverviewPanel";
import { PluginsMatrixPanel } from "./PluginsMatrixPanel";
import { RolloutsTimelinePanel } from "./RolloutsTimelinePanel";
import { RuntimeWorkersPanel } from "./RuntimeWorkersPanel";
import {
  CopyUpgradeButton,
  FilterPills,
  type HandoffProps,
  upgradeActionSx,
} from "./UpgradesPrimitives";
import { formatTime, machineOptions, UPGRADE_TABS, type UpgradesTab } from "./upgradesModel";
import { useUpgradesDashboard } from "./useUpgradesDashboard";

type DashboardController = ReturnType<typeof useUpgradesDashboard>;

function UpgradeTabs({
  tab,
  onTab,
  compact,
  searchShortcuts,
}: {
  tab: UpgradesTab;
  onTab: (tab: UpgradesTab) => void;
  compact: boolean;
  searchShortcuts?: readonly string[] | undefined;
}) {
  return (
    <div role="group" aria-label="Upgrade tabs">
      <Surface variant="subtle" padding="xs">
        <Stack
          gap="xs"
          sx={{
            display: "grid",
            gridTemplateColumns: "repeat(2, minmax(0, 1fr))",
            "@container upgrades (min-width: 620px)": {
              gridTemplateColumns: "repeat(4, minmax(0, 1fr))",
            },
          }}
        >
          {UPGRADE_TABS.map(({ value, label, shortcut }) => {
            const shortcutAvailable =
              !compact && (searchShortcuts === undefined || searchShortcuts.includes(shortcut));
            return (
              <div
                key={value}
                data-upgrades-tab-button={value}
                data-settings-row={!compact || undefined}
                data-settings-shortcut={shortcutAvailable ? shortcut : undefined}
                // Settings' existing router focuses its marked row on F/P/R/T.
                // Forward that focus to the actual Action (no extra tab stop).
                tabIndex={compact ? undefined : -1}
                onFocus={(event) => {
                  if (event.target === event.currentTarget)
                    event.currentTarget.querySelector("button")?.focus({ preventScroll: true });
                }}
                style={{ minWidth: 0 }}
              >
                <Action
                  variant="subtle"
                  active={tab === value}
                  density={compact ? "touch" : "comfortable"}
                  fullWidth
                  ariaLabel={label}
                  trailingIcon={
                    !compact && (
                      <Keycap
                        keys={shortcut.toUpperCase()}
                        size="xs"
                        state={shortcutAvailable ? "available" : "inactive"}
                      />
                    )
                  }
                  onClick={() => onTab(value)}
                  sx={{
                    height: "100%",
                    ...upgradeActionSx(compact, 32),
                    whiteSpace: "normal",
                    py: uiSize(4),
                  }}
                >
                  {label}
                </Action>
              </div>
            );
          })}
        </Stack>
      </Surface>
    </div>
  );
}

function OverviewNotices({ report, handoff, compact }: HandoffProps & { report: UpgradeOverview }) {
  const freeze = report.service.convergence_freeze;
  const coverage = report.service.catalog_coverage;
  const errors = report.service.desired_manifest_errors;
  const incomplete =
    coverage.covered < coverage.expected || errors.components !== null || errors.plugins !== null;
  return (
    <>
      {(freeze.frozen || incomplete) && (
        <Stack
          sx={{
            display: "grid",
            gridTemplateColumns: "minmax(0, 1fr)",
            "@container upgrades (min-width: 620px)": {
              gridTemplateColumns:
                freeze.frozen && incomplete ? "repeat(2, minmax(0, 1fr))" : "minmax(0, 1fr)",
            },
          }}
        >
          {freeze.frozen && (
            <Notice tone="warning" title="Service convergence frozen">
              <Stack gap="xs">
                <Text role="caption">
                  {freeze.reason ?? "No reason reported"} · Since {formatTime(freeze.frozen_at_ms)}
                </Text>
                <CopyUpgradeButton
                  target={{ kind: "freeze" }}
                  handoff={handoff}
                  compact={compact}
                />
              </Stack>
            </Notice>
          )}
          {incomplete && (
            <Notice tone="warning" title="Incomplete Catalog / desired state">
              <Stack gap="xs">
                <Text role="caption">
                  {coverage.covered}/{coverage.expected} expected releases covered.{" "}
                  {coverage.missing_plugin_ids.length > 0 &&
                    `Missing: ${coverage.missing_plugin_ids.join(", ")}.`}
                </Text>
                {errors.components !== null && (
                  <Text role="caption">Component manifest: {errors.components}</Text>
                )}
                {errors.plugins !== null && (
                  <Text role="caption">Plugin manifest: {errors.plugins}</Text>
                )}
                <CopyUpgradeButton
                  target={{ kind: "catalog" }}
                  handoff={handoff}
                  compact={compact}
                />
              </Stack>
            </Notice>
          )}
        </Stack>
      )}
      {report.truncated && (
        <Notice tone="warning" compact title="Incomplete evidence">
          Omitted{" "}
          {Object.entries(report.omitted)
            .filter(([, count]) => count > 0)
            .map(([key, count]) => `${count} ${key.replaceAll("_", " ")}`)
            .join(", ") || "rows"}
          . Shown rows are not a complete fleet verdict.
        </Notice>
      )}
    </>
  );
}

function DashboardBody({ c, compact }: { c: DashboardController; compact: boolean }) {
  if (c.read.status === "forbidden")
    return (
      <Notice tone="warning" title="Operators only">
        Upgrade &amp; rollout evidence is available to operators only.
      </Notice>
    );
  if (c.read.status === "controller_unavailable")
    return (
      <Notice tone="neutral" title="Controller unavailable">
        This Controller does not serve the upgrade overview yet. It may be older or rolling back.
        Try Refresh after activation.
      </Notice>
    );
  if (c.read.status === "error")
    return (
      <Notice tone="error" title="Could not read upgrade evidence">
        {c.read.message}
      </Notice>
    );
  if (!c.report && c.read.status === "busy") return null;
  if (!c.report)
    return (
      <Surface padding="lg" variant="subtle">
        <Text role="caption" tone="secondary">
          Waiting for fleet evidence…
        </Text>
      </Surface>
    );
  const props = { report: c.report, filters: c.filters, handoff: c.handoff, compact };
  switch (c.tab) {
    case "fleet":
      return <FleetOverviewPanel {...props} onInspect={c.inspectMachine} />;
    case "plugins":
      return <PluginsMatrixPanel {...props} />;
    case "runtime":
      return <RuntimeWorkersPanel {...props} webBundle={c.webBundle} />;
    case "timeline":
      return <RolloutsTimelinePanel {...props} />;
  }
}

export function UpgradesDashboardView({
  controller: c,
  compact,
  searchShortcuts,
}: {
  controller: DashboardController;
  compact: boolean;
  searchShortcuts?: readonly string[] | undefined;
}) {
  const loading = c.read.status === "loading";
  return (
    <div
      data-upgrades-dashboard
      data-upgrades-tab={c.tab}
      data-upgrades-read={c.read.status}
      aria-busy={loading}
    >
      <Stack
        gap="md"
        sx={{
          containerType: "inline-size",
          containerName: "upgrades",
          minWidth: 0,
          overflowWrap: "anywhere",
        }}
      >
        <Stack gap="xs">
          <Stack
            sx={{
              "@container upgrades (min-width: 620px)": {
                flexDirection: "row",
                alignItems: "flex-start",
                justifyContent: "space-between",
              },
            }}
          >
            <Stack gap="xs">
              <Text role="title" as="h2" sx={{ m: 0 }}>
                Upgrades &amp; Rollouts
              </Text>
              <Text role="caption" tone="secondary">
                Read-only evidence · paste a handoff into an AI session to audit and plan changes.
              </Text>
            </Stack>
            <Stack direction="row" wrap align="flex-start" gap="sm">
              <CopyUpgradeButton target={{ kind: "fleet" }} handoff={c.handoff} compact={compact} />
              <Action
                density={compact ? "touch" : "comfortable"}
                ariaLabel="Refresh upgrades"
                disabled={loading}
                onClick={c.refresh}
                sx={upgradeActionSx(compact)}
              >
                Refresh
              </Action>
            </Stack>
          </Stack>
          <div
            role="status"
            data-upgrades-refresh-feedback
            style={{ height: uiSize(18), overflow: "hidden" }}
          >
            <Text role="caption" tone="secondary" truncate>
              {c.read.status === "busy"
                ? c.report
                  ? "Busy · press Refresh · previous snapshot"
                  : "Busy · press Refresh"
                : loading
                  ? c.report
                    ? "Refreshing · showing previous snapshot"
                    : "Reading upgrade evidence…"
                  : c.report
                    ? `As of ${formatTime(c.report.generated_at_ms)}`
                    : "No snapshot available"}
            </Text>
          </div>
          {c.report?.rules && (
            <Text role="caption" tone="secondary">
              {c.report.rules.source === "rust" ? (
                "Built-in Rust rules"
              ) : (
                <>
                  Rules release {c.report.rules.number} ·{" "}
                  <code style={{ overflowWrap: "anywhere" }}>{c.report.rules.commit}</code>
                </>
              )}
            </Text>
          )}
        </Stack>
        {c.report?.rules?.source === "rust" && c.report.rules.fallback && (
          <Notice tone="warning" title="Signed view unavailable">
            Showing the built-in upgrade overview. Press Refresh to try again.
          </Notice>
        )}
        {c.report && <OverviewNotices report={c.report} handoff={c.handoff} compact={compact} />}
        <UpgradeTabs
          tab={c.tab}
          onTab={c.setTab}
          compact={compact}
          searchShortcuts={searchShortcuts}
        />
        {c.report && (
          <Stack
            gap="sm"
            sx={{
              "@container upgrades (min-width: 620px)": {
                display: "grid",
                gridTemplateColumns: "auto minmax(0, 1fr)",
                alignItems: "start",
              },
            }}
          >
            <FilterPills
              label="Status"
              options={
                [
                  { value: "attention", label: "Attention only" },
                  { value: "all", label: "All" },
                ] as const
              }
              value={c.filters.status}
              onChange={c.selectStatus}
              compact={compact}
            />
            <FilterPills
              label="Machine"
              options={[
                { value: null, label: "All Machines" },
                ...machineOptions(c.report).map(({ id, label }) => ({ value: id, label })),
              ]}
              value={c.filters.machineId}
              onChange={c.selectMachine}
              compact={compact}
            />
          </Stack>
        )}
        <div role="region" aria-label={UPGRADE_TABS.find(({ value }) => value === c.tab)?.label}>
          <DashboardBody c={c} compact={compact} />
        </div>
      </Stack>
    </div>
  );
}

export function UpgradesDashboard({
  compact = false,
  initialTab = "fleet",
  searchShortcuts,
}: {
  compact?: boolean;
  initialTab?: UpgradesTab;
  searchShortcuts?: readonly string[] | undefined;
}) {
  const controller = useUpgradesDashboard(initialTab);
  return (
    <UpgradesDashboardView
      controller={controller}
      compact={compact}
      searchShortcuts={searchShortcuts}
    />
  );
}
