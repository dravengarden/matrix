import { ServiceAbout } from "../ServiceAbout";
import { WorkerUsage } from "../WorkerUsage";
import { newServiceOnly } from "../../service/serviceFunctions";
import { heldReason } from "../../service/serviceFunctions";
import {
  AutoAwesomeOutlined,
  BuildOutlined,
  ComputerOutlined,
  MonitorHeartOutlined,
  NotificationsOutlined,
  RateReviewOutlined,
  ScienceOutlined,
  SmartToyOutlined,
  StorageOutlined,
  TerminalOutlined,
} from "@mui/icons-material";
import { Box, Link, Paper, Stack } from "@mui/material";
import { useContext, useState } from "react";
import { Action, Text } from "../../ui/primitives";
import { AgentToolsSettings } from "../../AgentToolsPanel";
import { NotificationSettingsContent } from "../../NotificationSettings";
import { MatrixIntegrationSettings } from "../../integration/CowboyIntegrationSettings";
import { MachinesContent } from "../SettingsMachinesPanel";
import { ExperimentsPanel } from "../../ExperimentsPanel";
import { SessionMaintenancePanel } from "../../SessionMaintenancePanel";
import { TelemetryBindingPanel } from "../../TelemetryBindingPanel";
import { CodeBufferCleanupPanel } from "../../CodeBufferCleanupPanel";
import { CodeBufferNavigationPanel } from "../../CodeBufferNavigationPanel";
import { CodeBufferSynchronizationPanel } from "../../CodeBufferSynchronizationPanel";
import { ClientStorageInfoSection, ServiceStorageInfoSection } from "../../InfoRuntimeMetrics";
import { ProductSyncDataNotice } from "../../ProductSyncDataNotice";
import { ReviewRoutingTable } from "./ReviewRoutingTable";
import { SettingsCard, SettingsGroup } from "./SettingsCard";
import { Section8Account } from "./Section8Account";
import { UsageQuotasSection } from "./UsageQuotasSection";
import { ObservabilityDashboard } from "../../observability/ObservabilityDashboard";
import { OpenEvalsLink } from "../../evals/EvalsLazy";
import { UpgradesDashboard } from "../../upgrades/UpgradesDashboard";
import { UPGRADE_TABS } from "../../upgrades/upgradesModel";
import { OBSERVABILITY_TABS, type ObservabilityTab } from "../../observability/dashboardModel";
import { SettingsSearchScope } from "../DesktopSettingsPrimitives";
import { matchingSettingsRows } from "./settingsSearch";

export function Notifications() {
  return (
    <SettingsGroup title="Delivery & alerts" shortcuts="a">
      <SettingsCard
        title="Notification preferences"
        shortcut="A"
        description="System permission, categories, sound and vibration"
        icon={<NotificationsOutlined />}
        initiallyOpen
      >
        <NotificationSettingsContent embedded />
      </SettingsCard>
    </SettingsGroup>
  );
}
export function AgentsSkills({ section }: { section?: "agents" | "skills" | undefined } = {}) {
  return (
    <SettingsGroup
      title="Agent capabilities"
      shortcuts={section === "skills" ? "a" : section === "agents" ? "tr" : "atr"}
    >
      {section !== "agents" && (
        <SettingsCard
          title="Skills directory and configuration"
          shortcut="A"
          description="Installed Matrix skills and their configuration"
          icon={<AutoAwesomeOutlined />}
          initiallyOpen
        >
          <MatrixIntegrationSettings />
        </SettingsCard>
      )}
      {section !== "skills" && (
        <>
          <SettingsCard
            title="Agent tools and context rollover"
            shortcut="T"
            description="Call defaults, memory and context renewal"
            icon={<SmartToyOutlined />}
          >
            <AgentToolsSettings />
          </SettingsCard>
          <SettingsCard
            title="Review routing"
            shortcut="R"
            description="Automatic reviewer by Provider and risk tier"
            icon={<RateReviewOutlined />}
          >
            <ReviewRoutingTable />
          </SettingsCard>
        </>
      )}
    </SettingsGroup>
  );
}
export function MachinesPlacement({
  onInspectUpgrades,
}: {
  onInspectUpgrades?: (() => void) | undefined;
}) {
  return (
    <SettingsGroup title="Connected Machines" shortcuts="a">
      <SettingsCard
        title="Machine inventory and projects"
        shortcut="A"
        description="Placement and read-only inventory"
        icon={<ComputerOutlined />}
        initiallyOpen
      >
        <MachinesContent showHeading={false} onInspectUpgrades={onInspectUpgrades} />
      </SettingsCard>
    </SettingsGroup>
  );
}
export function UsageQuotas() {
  if (newServiceOnly()) return <WorkerUsage />;
  return <UsageQuotasSection />;
}

export function ObservabilityPerformance({ initialTab }: { initialTab: ObservabilityTab }) {
  const scope = useContext(SettingsSearchScope);
  const shortcuts = scope
    ? matchingSettingsRows(scope.section, scope.query, scope.localOwner, undefined, scope.ready)
    : undefined;
  const match = scope?.query.trim()
    ? OBSERVABILITY_TABS.find(({ shortcut }) => shortcuts?.includes(shortcut))
    : undefined;
  const tab = match?.value ?? initialTab;
  // A legacy deep link or a settings search opens the actual matching tab.
  return (
    <Stack spacing={1.5}>
      <OpenEvalsLink />
      <ObservabilityDashboard key={tab} initialTab={tab} searchShortcuts={shortcuts} />
    </Stack>
  );
}
export function FleetHandoff() {
  return (
    <Paper variant="outlined" sx={{ p: 2 }}>
      <Stack spacing={1} alignItems="flex-start">
        <Link href="https://fleet.stormbird.xyz" target="_blank" rel="noopener noreferrer">
          Fleet CI/CD Ops ↗
        </Link>
        <Text role="body">
          Open Fleet in a new tab to inspect jobs and manage CI/CD. From a terminal, use the
          standalone <code>fleet</code> CLI. For agent sessions, use <code>fleet-mcp</code>.
        </Text>
      </Stack>
    </Paper>
  );
}

export function UpgradesRollouts() {
  const scope = useContext(SettingsSearchScope);
  const [surface, setSurface] = useState<"upgrades" | "fleet-ops">("upgrades");
  const shortcuts = scope
    ? matchingSettingsRows(scope.section, scope.query, scope.localOwner, undefined, scope.ready)
    : undefined;
  const match = scope?.query.trim()
    ? UPGRADE_TABS.find(({ shortcut }) => shortcuts?.includes(shortcut))
    : undefined;
  const tab = match?.value ?? "fleet";
  const activeSurface = scope?.query.trim() ? "upgrades" : surface;
  return (
    <Stack spacing={1.5}>
      <Box
        role="group"
        aria-label="Operational fleet surface"
        data-operational-fleet-switcher
        sx={{ display: "flex", flexWrap: "wrap", gap: 0.75 }}
      >
        <Action
          variant="subtle"
          active={activeSurface === "upgrades"}
          onClick={() => setSurface("upgrades")}
        >
          Upgrades &amp; Rollouts
        </Action>
        <Action
          variant="subtle"
          active={activeSurface === "fleet-ops"}
          onClick={() => setSurface("fleet-ops")}
        >
          Fleet CI/CD Ops
        </Action>
      </Box>
      {activeSurface === "fleet-ops" ? (
        <FleetHandoff />
      ) : (
        <UpgradesDashboard key={tab} initialTab={tab} searchShortcuts={shortcuts} />
      )}
    </Stack>
  );
}

export function AccountDiagnostics({ experiments }: { experiments: boolean }) {
  const held = heldReason("settings.maintenance");
  return (
    <Stack spacing={1}>
      <Section8Account />
      <SettingsGroup title="Diagnostics & maintenance" shortcuts="eamtc">
        <SettingsCard
          title="Experiments"
          shortcut="E"
          held={heldReason("settings.experiments")}
          description="Experiment status and details"
          icon={<ScienceOutlined />}
          initiallyOpen={experiments}
        >
          <ExperimentsPanel />
        </SettingsCard>
        <SettingsCard
          title="Runtime metrics and About"
          shortcut="A"
          held={heldReason("settings.about")}
          description={newServiceOnly() && !heldReason("settings.about") ? "Page and service versions" : "Service and client storage, synchronization"}
          icon={<StorageOutlined />}
        >
          {newServiceOnly() ? <ServiceAbout /> : <>
          <ServiceStorageInfoSection />
          <ClientStorageInfoSection />
          <ProductSyncDataNotice />
          <Text role="caption">cowboy · Provider-driven multi-agent workspace</Text>
          </>}
        </SettingsCard>
        <SettingsCard
          title="Session maintenance"
          shortcut="M"
          held={held}
          description="Inspect and maintain session data"
          icon={<BuildOutlined />}
        >
          <SessionMaintenancePanel />
        </SettingsCard>
        <SettingsCard
          title="Telemetry binding"
          shortcut="T"
          held={held}
          description="Client diagnostics and telemetry connection"
          icon={<MonitorHeartOutlined />}
        >
          <TelemetryBindingPanel desktop />
        </SettingsCard>
        <SettingsCard
          title="Code buffers"
          shortcut="C"
          held={held}
          description="Cleanup, synchronization and navigation"
          icon={<TerminalOutlined />}
        >
          <CodeBufferCleanupPanel />
          <CodeBufferSynchronizationPanel />
          <CodeBufferNavigationPanel />
        </SettingsCard>
      </SettingsGroup>
    </Stack>
  );
}
