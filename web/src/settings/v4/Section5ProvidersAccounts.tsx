import { ServiceAccounts } from "../ServiceAccounts";
import { newServiceOnly } from "../../service/serviceFunctions";
import {
  ComputerOutlined,
  ExtensionOutlined,
  ManageAccountsOutlined,
  RefreshRounded,
} from "@mui/icons-material";
import { Box, Stack, Typography } from "@mui/material";
import { projectAgentPluginInventory } from "@cowboy/provider-ui";
import { openUpgradesSettings } from "../../appSettings";
import { useMemo } from "react";
import { useMachineBrowserMachines } from "../../machineBrowser/useMachineBrowserMachines";
import { latestProviderEntries, useProviderCatalog } from "../../providerCatalog";
import { ProviderAuthenticationManagement } from "../../ProviderManagement";
import type { ProviderSettingsIntent } from "../../SettingsShell";
import { Action, Notice, StatusBadge, useUiTokens } from "../../ui/primitives";
import { UI_TYPE, UI_WEIGHT, uiSize } from "../../ui/tokens/designTokens";
import { SettingsCard, SettingsGroup } from "./SettingsCard";
import { SupplySetupPanel, type SupplySetupPanelProps } from "../../supply/SupplySetupPanel";
import { useSupplyController } from "./useSupplyController";

function ProviderCatalogSummary(): React.JSX.Element {
  const { catalog, error, refresh } = useProviderCatalog();
  const tokens = useUiTokens();
  const entries = useMemo(() => latestProviderEntries(catalog?.providers ?? []), [catalog]);
  return (
    <Stack spacing={1.25} data-section-5-catalog>
      <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={1}>
        <Typography variant="caption" color="text.secondary">
          Signed Provider releases published by this Matrix Service.
        </Typography>
        <Action
          variant="subtle"
          icon={<RefreshRounded fontSize="inherit" />}
          onClick={() => void refresh()}
        >
          Refresh catalog
        </Action>
      </Stack>
      {error && (
        <Notice tone="error" compact>
          {error}
        </Notice>
      )}
      {!catalog && !error && (
        <Typography variant="caption" color="text.secondary">
          Loading Provider catalog…
        </Typography>
      )}
      {entries.length > 0 && (
        <Box
          sx={{
            display: "flex",
            flexDirection: "column",
            gap: "2px",
          }}
        >
          {entries.map((entry) => {
            const ready = entry.release_state === "ready" && entry.artifact_digest !== null;
            return (
              <Box
                key={`${entry.provider_id}:${entry.provider_version}`}
                data-catalog-provider={entry.provider_id}
                sx={{
                  px: uiSize(8),
                  py: uiSize(7),
                  borderBottom: `1px solid ${tokens.border.subtle}`,
                  "&:last-child": { borderBottom: 0 },
                  display: "flex",
                  flexDirection: "column",
                  gap: uiSize(4),
                  minWidth: 0,
                }}
              >
                <Stack direction="row" alignItems="center" justifyContent="space-between" gap={1}>
                  <Box
                    sx={{
                      fontSize: UI_TYPE.md,
                      fontWeight: UI_WEIGHT.strong,
                      color: tokens.text.primary,
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                  >
                    {entry.manifest.display.name}
                  </Box>
                  <StatusBadge
                    tone={ready ? "success" : "warning"}
                    label={ready ? `v${entry.provider_version}` : entry.release_state}
                  />
                </Stack>
                <Box
                  sx={{
                    fontSize: UI_TYPE.sm,
                    color: tokens.text.secondary,
                    overflowWrap: "anywhere",
                  }}
                >
                  {entry.manifest.display.summary}
                </Box>
                <Box sx={{ fontSize: UI_TYPE.xs, color: tokens.text.muted }}>
                  {entry.manifest.authentication.required
                    ? `Auth scope · ${entry.authentication_scope}`
                    : "No sign-in required"}
                </Box>
              </Box>
            );
          })}
        </Box>
      )}
    </Stack>
  );
}

function MachineProviderInstallations({
  onInspectUpgrades,
}: {
  onInspectUpgrades: () => void;
}): React.JSX.Element {
  const machines = useMachineBrowserMachines();
  const tokens = useUiTokens();
  if (machines.length === 0) {
    return (
      <Notice tone="neutral" compact>
        No enrolled Machines are connected. Inspect fleet coverage in Upgrades &amp; Rollouts.
        <Action onClick={onInspectUpgrades}>Inspect in Upgrades &amp; Rollouts</Action>
      </Notice>
    );
  }
  return (
    <Stack spacing={1.5} data-section-5-installations>
      <Typography variant="caption" color="text.secondary">
        Read-only Provider inventory. Software lifecycle is managed by AI via /matrix:upgrade.
      </Typography>
      <Action onClick={onInspectUpgrades}>Inspect in Upgrades &amp; Rollouts</Action>
      {machines.map((machine) => (
        <Box
          key={machine.id}
          data-provider-machine-group={machine.id}
          sx={{
            py: uiSize(8),
            borderBottom: `1px solid ${tokens.border.subtle}`,
            "&:last-child": { borderBottom: 0 },
          }}
        >
          <Stack spacing={1}>
            <Stack direction="row" alignItems="center" justifyContent="space-between" gap={1}>
              <Box sx={{ minWidth: 0 }}>
                <Box
                  sx={{
                    fontSize: UI_TYPE.md,
                    fontWeight: UI_WEIGHT.strong,
                    color: tokens.text.primary,
                  }}
                >
                  {machine.display_name}
                </Box>
                <Box sx={{ fontSize: UI_TYPE.xs, color: tokens.text.secondary }}>
                  {machine.platform} · {machine.architecture}
                </Box>
              </Box>
              <StatusBadge
                tone={machine.plugin_lifecycle === "managed" ? "info" : "neutral"}
                label={machine.plugin_lifecycle === "managed" ? "Service-managed" : "Manual"}
              />
            </Stack>
            <Typography variant="caption" color="text.secondary">
              {
                projectAgentPluginInventory(machine.plugins).filter(
                  (plugin) => plugin.state === "active",
                ).length
              }{" "}
              active Provider runtimes
            </Typography>
          </Stack>
        </Box>
      ))}
    </Stack>
  );
}

export function Section5ProvidersAccounts({
  providerIntent,
  onInspectUpgrades = openUpgradesSettings,
  supplyProps,
  supplyStatus,
}: {
  providerIntent?: ProviderSettingsIntent | undefined;
  onInspectUpgrades?: (() => void) | undefined;
  supplyProps?: SupplySetupPanelProps | undefined;
  supplyStatus?:
    | {
        readonly loading: boolean;
        readonly loadError: string | null;
        readonly refresh: () => Promise<unknown> | void;
      }
    | undefined;
}): React.JSX.Element {
  const managed = !newServiceOnly() && supplyProps === undefined && supplyStatus === undefined;
  const supplyController = useSupplyController({ enabled: managed });
  const resolvedSupplyProps = supplyProps ?? supplyController.supplyProps;
  const supplyLoading = supplyStatus ? supplyStatus.loading : supplyController.loading;
  const supplyLoadError = supplyStatus ? supplyStatus.loadError : supplyController.loadError;
  const supplyRefresh = supplyStatus ? supplyStatus.refresh : supplyController.refresh;
  if (newServiceOnly()) return <ServiceAccounts />;
  return (
    <Stack spacing={0} data-section-5-providers-accounts>
      <SettingsGroup title="Accounts" shortcuts="as">
        <SettingsCard
          title="Accounts & sign-in"
          shortcut="A"
          description="Provider identity, access and authentication"
          icon={<ManageAccountsOutlined />}
          initiallyOpen
        >
          <Notice tone="neutral" compact>
            Manage multi-account OAuth, device-code, and API key sign-in, shared browser groups,
            admission controls, and two-phase revocation. Provider placement and account-browser
            isolation rules are enforced by the Service.
          </Notice>
          <ProviderAuthenticationManagement
            focusProviderId={providerIntent?.providerId}
            autoBeginAuthentication={providerIntent?.autoBeginAuthentication}
            authenticationRequestId={providerIntent?.requestId}
          />
        </SettingsCard>
        <SettingsCard
          title="Model supply & endpoints"
          shortcut="S"
          description="Provider presets, OpenRouter Serving Hosts, Relace grants and Custom Endpoints"
          icon={<ExtensionOutlined />}
          initiallyOpen={Boolean(supplyLoadError && !resolvedSupplyProps)}
        >
          {supplyLoading && !resolvedSupplyProps && (
            <Typography variant="caption" color="text.secondary" data-supply-loading>
              Loading model supply overview…
            </Typography>
          )}
          {supplyLoadError && !resolvedSupplyProps && (
            <Notice
              tone="error"
              compact
              action={
                <Action variant="subtle" onClick={() => void supplyRefresh()}>
                  Retry
                </Action>
              }
            >
              <Box component="span" data-supply-load-error>
                {supplyLoadError}
              </Box>
            </Notice>
          )}
          {supplyLoadError && resolvedSupplyProps && (
            <Notice
              tone="warning"
              compact
              action={
                <Action variant="subtle" onClick={() => void supplyRefresh()}>
                  Retry
                </Action>
              }
            >
              <Box component="span" data-supply-stale-warning>
                Model supply data may be stale ({supplyLoadError}). Retry before saving changes.
              </Box>
            </Notice>
          )}
          {resolvedSupplyProps && (
            <SupplySetupPanel
              {...resolvedSupplyProps}
              mutationsLocked={Boolean(resolvedSupplyProps.mutationsLocked || supplyLoadError)}
            />
          )}
        </SettingsCard>
      </SettingsGroup>
      <SettingsGroup title="Provider software" shortcuts="cm">
        <SettingsCard
          title="Provider catalog & releases"
          shortcut="C"
          description="Signed releases published by this Service"
          icon={<ExtensionOutlined />}
        >
          <ProviderCatalogSummary />
        </SettingsCard>
        <SettingsCard
          title="Machine plugin installations"
          shortcut="M"
          description="Read-only status; inspect lifecycle drift in Upgrades & Rollouts"
          icon={<ComputerOutlined />}
        >
          <MachineProviderInstallations onInspectUpgrades={onInspectUpgrades} />
        </SettingsCard>
      </SettingsGroup>
    </Stack>
  );
}
