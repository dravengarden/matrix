import { useServiceSettings } from "../service/useServiceSettings";
import { ServiceGate } from "../service/ServiceGate";
import { HeldSection } from "../service/HeldSection";
import { heldReason } from "../service/serviceFunctions";
import { ServiceAccounts } from "./ServiceAccounts";
import { newServiceOnly } from "../service/serviceFunctions";
import { ChevronRightRounded, DeleteOutline, Refresh as RefreshIcon } from "@mui/icons-material";
import {
  Alert,
  Box,
  ButtonBase,
  Chip,
  IconButton,
  Paper,
  Stack,
  Tooltip,
  Typography,
  useMediaQuery,
} from "@mui/material";
import { HintTooltip } from "../HintTooltip";
import { machinePresencePresentation } from "../machinePresence";
import { MachineProjects } from "../MachineProjects";
import {
  machineConvergencePresentation,
  machineSupersessionPresentation,
  machineVersionPresentation,
} from "../machineVersions";
import { NetworkIconButton } from "../NetworkActionFeedback";
import { ProjectEnvironmentsSection } from "../projectEnvironments/ProjectEnvironmentsSection";
import { MachineProviderManagement, ProviderAuthenticationManagement } from "../ProviderManagement";
import { StatusDot } from "../SessionStatusDot";
import { ConfirmSheet } from "../Sheet";
import { openUpgradesSettings } from "../appSettings";
import { Action, StatusBadge, Text, useUiTokens } from "../ui/primitives";
import { UI_ICON, UI_RADIUS, UI_TOUCH_TARGET, UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";
import { CopyUpgradeButton, upgradeActionSx } from "../upgrades/UpgradesPrimitives";
import { useUpgradeHandoff, type UpgradeHandoff } from "../upgrades/useUpgradeHandoff";
import { useSettingsMachinesController } from "./useSettingsMachinesController";
import { machineComponentName, type ProviderSettingsIntent } from "./DesktopSettingsPrimitives";

export function ProvidersContent({
  embedded = false,
  providerIntent,
}: {
  embedded?: boolean;
  providerIntent?: ProviderSettingsIntent | undefined;
} = {}): React.JSX.Element {
  if (newServiceOnly()) return <ServiceAccounts />;
  return (
    <Stack spacing={2}>
      {!embedded && (
        <Box>
          <Typography fontWeight={760}>Providers</Typography>
          <Typography variant="caption" color="text.secondary">
            Sign in and manage provider accounts
          </Typography>
        </Box>
      )}
      <ProviderAuthenticationManagement
        focusProviderId={providerIntent?.providerId}
        autoBeginAuthentication={providerIntent?.autoBeginAuthentication}
        authenticationRequestId={providerIntent?.requestId}
      />
    </Stack>
  );
}

export function MachinesContent({
  embedded = false,
  showHeading,
  onInspectUpgrades = openUpgradesSettings,
}: {
  embedded?: boolean;
  showHeading?: boolean | undefined;
  onInspectUpgrades?: (() => void) | undefined;
} = {}): React.JSX.Element {
  const coarse = useMediaQuery("(pointer: coarse)");
  const c = useSettingsMachinesController();
  const readings = useServiceSettings("machines");
  const handoff = useUpgradeHandoff();
  const {
    machines,
    deleteTarget,
    setDeleteTarget,
    deleteError,
    deleting,
    deletingLastMachine,
    deleteMachine,
  } = c;
  const compact = embedded || coarse;
  const displayHeading = showHeading ?? !embedded;
  const maintenance = heldReason("settings.maintenance");
  if (newServiceOnly() && !readings?.length) {
    return <Text role="body">{readings === null ? "Connection problem" : readings ? "No Machines" : "Loading Machines…"}</Text>;
  }
  return (
    <Stack spacing={1.5}>
      {displayHeading && (
        <Box>
          <Typography fontWeight={760}>Machines</Typography>
          <Typography variant="caption" color="text.secondary">
            Where Matrix sessions run
          </Typography>
        </Box>
      )}
      {readings ? readings.map((row) => {
        const machine = machines.find((item) => item.id === row.machine);
        return (
          <Paper variant="outlined" key={row.machine} sx={{ p: uiSize(12), overflowWrap: "anywhere" }}>
            <Stack spacing={1}>
              {machine && (
                <MachineCardHeader
                  machine={machine}
                  presence={machinePresencePresentation(row.connected ? "online" : "offline")}
                  projectWorkspaces={machine.workspaces}
                  zedComponent={undefined}
                  compact={compact}
                  handoff={handoff}
                  onInspectUpgrades={onInspectUpgrades}
                  onDelete={undefined}
                  reading={row}
                />
              )}
              <Text role="body">
                {row.machine} · {row.connected ? "Connected" : "Away"} since{" "}
                {new Date(row.since_ms).toLocaleString()}
              </Text>
              <Text role="body">
                {row.used}{row.maximum !== undefined && ` of ${row.maximum}`} places in use
              </Text>
              <Text role="micro" tone="muted">
                {row.connected ? "Program" : "Last reported program"} · {row.version ?? "Not reported"}
              </Text>
            </Stack>
          </Paper>
        );
      }) : machines.map((machine) => (
        <MachineCardItem
          key={machine.id}
          machine={machine}
          machines={machines}
          c={c}
          handoff={handoff}
          compact={compact}
          onInspectUpgrades={onInspectUpgrades}
        />
      ))}
      {maintenance ? (
        <HeldSection title={<Text role="section">Project environments</Text>} reason={maintenance} />
      ) : <ProjectEnvironmentsSection />}
      <ConfirmSheet
        open={deleteTarget !== null}
        onClose={() => !deleting && setDeleteTarget(null)}
        title={deletingLastMachine ? "Delete the last Machine?" : "Delete this Machine?"}
        confirm={{
          label: deleting ? "Deleting" : "Delete Machine",
          color: "error",
          busy: deleting,
          onConfirm: deleteMachine,
        }}
      >
        <Stack spacing={1.5} sx={{ pt: 0.5 }}>
          <Typography variant="body2">
            {deleteTarget?.display_name} will be disconnected and removed from this Matrix Service.
          </Typography>
          {deletingLastMachine && (
            <Alert severity="warning">
              This is the last registered computer. Running sessions will disconnect, New session
              will be unavailable, and Matrix will return to Connect a computer.
            </Alert>
          )}
          <Typography variant="caption" color="text.secondary">
            Other Matrix Services and this computer&apos;s local files are not affected.
            Reconnecting here requires a new one-time code.
          </Typography>
          {deleteError && <Alert severity="error">{deleteError}</Alert>}
        </Stack>
      </ConfirmSheet>
    </Stack>
  );
}

type MachinesController = ReturnType<typeof useSettingsMachinesController>;
type MachineItem = MachinesController["machines"][number];
type MachineComponentItem = MachineItem["components"][number];

function machineComponentSections(
  machine: MachineItem,
  pending: NonNullable<MachineItem["pending_updates"]>,
) {
  const visibleComponents = machine.components.filter(
    (component) =>
      component.state !== "missing" ||
      component.id.kind === "zed_server" ||
      component.id.kind === "zed_adapter" ||
      pending.some(
        (id) => id.kind === component.id.kind && (id.slot ?? "") === (component.id.slot ?? ""),
      ),
  );
  return [
    {
      label: "Integrations",
      components: visibleComponents.filter(
        (component) =>
          component.id.kind === "zed_server" ||
          component.id.kind === "zed_adapter" ||
          component.id.kind === "code_adapter",
      ),
    },
    {
      label: "Runtime",
      components: visibleComponents.filter(
        (component) =>
          component.id.kind !== "provider_cli" &&
          component.id.kind !== "provider_adapter" &&
          component.id.kind !== "acp_runtime" &&
          component.id.kind !== "zed_server" &&
          component.id.kind !== "zed_adapter" &&
          component.id.kind !== "code_adapter",
      ),
    },
  ].filter((section) => section.components.length > 0);
}

function MachineCardItem({
  machine,
  machines,
  c,
  handoff,
  compact,
  onInspectUpgrades,
}: {
  machine: MachineItem;
  machines: MachinesController["machines"];
  c: MachinesController;
  handoff: UpgradeHandoff;
  compact: boolean;
  onInspectUpgrades: () => void;
}): React.JSX.Element {
  const {
    commandFeedback,
    expanded,
    setExpanded,
    setDeleteTarget,
    setDeleteError,
    refreshMachine,
  } = c;
  const tokens = useUiTokens();
  const open = Boolean(expanded[machine.id]);
  const pending = machine.pending_updates ?? [];
  const projectWorkspaces = machine.workspaces.filter(
    (workspace) => workspace.id !== "home" && workspace.id !== "columbus",
  );
  const zedComponent = machine.components.find((component) => component.id.kind === "zed_server");
  const componentSections = machineComponentSections(machine, pending);
  const presence = machinePresencePresentation(machine.status);
  const commandResult = commandFeedback[machine.id] ?? null;
  return (
    <Paper
      key={machine.id}
      variant="outlined"
      sx={{
        borderRadius: `${UI_RADIUS.control}px`,
        overflow: "hidden",
        bgcolor: tokens.surface.panel,
        borderColor: open ? tokens.accent.softBorder : tokens.border.subtle,
        transition: "border-color .15s",
        "& [data-provider-management-card]": {
          contentVisibility: "auto",
          containIntrinsicSize: "auto 180px",
        },
      }}
    >
      <Stack spacing={1} sx={{ p: uiSize(12) }}>
        <MachineCardHeader
          machine={machine}
          presence={presence}
          projectWorkspaces={projectWorkspaces}
          zedComponent={zedComponent}
          handoff={handoff}
          compact={compact}
          onInspectUpgrades={onInspectUpgrades}
          onDelete={() => {
            setDeleteError("");
            setDeleteTarget(machine);
          }}
        />
        <MachineProviderManagement machine={machine} />
        <Stack
          direction="row"
          alignItems="center"
          spacing={0.5}
          sx={{
            pt: uiSize(4),
            borderTop: `1px solid ${tokens.border.subtle}`,
          }}
        >
          <ButtonBase
            onClick={() => setExpanded((current) => ({ ...current, [machine.id]: !open }))}
            sx={{
              flex: 1,
              justifyContent: "flex-start",
              gap: uiSize(6),
              minHeight: compact ? `${UI_TOUCH_TARGET.frequent}px` : uiSize(28),
              px: uiSize(4),
              borderRadius: `${UI_RADIUS.inset}px`,
              color: tokens.text.secondary,
              "&:hover": { bgcolor: tokens.surface.hover, color: tokens.text.primary },
            }}
          >
            <ChevronRightRounded
              sx={{
                fontSize: UI_ICON.sm,
                transform: open ? "rotate(90deg)" : "none",
                color: tokens.text.muted,
              }}
            />
            <Text role="caption" weight={UI_WEIGHT.strong} sx={{ color: "inherit" }}>
              {open ? "Hide details" : "Details & versions"}
            </Text>
          </ButtonBase>
          <Tooltip title="Recheck projects and versions">
            <NetworkIconButton
              size="small"
              aria-label={`Refresh ${machine.display_name} inventory`}
              networkAction={() => refreshMachine(machine.id)}
            >
              <RefreshIcon fontSize="small" />
            </NetworkIconButton>
          </Tooltip>
        </Stack>
        {open && (
          <Stack spacing={1.25} sx={{ pt: 0.25 }}>
            <MachineProjects machine={machine} machines={machines} />
            {componentSections.map((section) => (
              <Stack key={section.label} spacing={0.75}>
                <Typography variant="overline" color="text.secondary">
                  {section.label}
                </Typography>
                {section.components.map((component) => (
                  <MachineComponentRow
                    key={`${component.id.kind}:${component.id.slot ?? ""}`}
                    machine={machine}
                    component={component}
                    pending={pending}
                    handoff={handoff}
                    compact={compact}
                  />
                ))}
              </Stack>
            ))}
          </Stack>
        )}
        {commandResult && (
          <Alert severity={commandResult.severity} sx={{ py: 0.25 }}>
            {commandResult.message}
          </Alert>
        )}
      </Stack>
    </Paper>
  );
}

function MachineComponentRow({
  machine,
  component,
  pending,
  handoff,
  compact,
}: {
  machine: MachineItem;
  component: MachineComponentItem;
  pending: NonNullable<MachineItem["pending_updates"]>;
  handoff: UpgradeHandoff;
  compact: boolean;
}): React.JSX.Element {
  const componentPending = pending.some(
    (id) => id.kind === component.id.kind && (id.slot ?? "") === (component.id.slot ?? ""),
  );
  // Report active convergence separately from pending releases waiting
  // on leases or a block. Neither state authorizes a GUI update.
  const convergence = (machine.convergence ?? []).find(
    (entry) =>
      entry.id.kind === component.id.kind && (entry.id.slot ?? "") === (component.id.slot ?? ""),
  );
  const converging =
    convergence !== undefined &&
    convergence.state !== "draining" &&
    convergence.state !== "blocked";
  const convergenceState = convergence && machineConvergencePresentation(convergence, Date.now());
  const update = component.update;
  const release = machineVersionPresentation(
    component.version,
    component.state,
    update,
    componentPending,
  );
  const updateTitle = update
    ? `Checked ${new Date(update.checked_at_ms).toLocaleString()} via ${update.source}`
    : "No authoritative release comparison is available";
  // An installed Plugin ships its own pinned runtime for this
  // slot, so the legacy host binary is not what sessions run.
  // Do not imply the superseded slot needs maintenance.
  const supersession =
    component.superseded_by === undefined
      ? undefined
      : machineSupersessionPresentation(component.superseded_by);
  const installableUpdate =
    update?.available === true && update.installable && supersession === undefined;
  return (
    <Stack
      key={`${component.id.kind}:${component.id.slot ?? ""}`}
      direction="row"
      spacing={1}
      alignItems="center"
      flexWrap="wrap"
      useFlexGap
      sx={{
        minWidth: 0,
        py: 0.75,
        px: 1,
        borderRadius: 1.5,
        bgcolor: "action.hover",
      }}
    >
      <Box
        sx={{
          minWidth: 0,
          flex: 1,
        }}
      >
        <Typography variant="body2" fontWeight={650}>
          {machineComponentName(component)}
        </Typography>
        <HintTooltip title={updateTitle}>
          <Typography
            variant="caption"
            color="text.secondary"
            sx={{ display: "block", overflowWrap: "anywhere" }}
          >
            {release.version}
            {component.generation ? ` · generation ${component.generation}` : ""}
          </Typography>
        </HintTooltip>
      </Box>
      {convergenceState && (
        <HintTooltip title={convergenceState.detail}>
          <Chip
            size="small"
            variant="outlined"
            color={convergenceState.tone}
            label={convergenceState.status}
          />
        </HintTooltip>
      )}
      {componentPending && !converging && (
        <Chip size="small" variant="outlined" color="warning" label="Update pending" />
      )}
      {supersession ? (
        <HintTooltip title={supersession.detail}>
          <Chip
            size="small"
            variant="outlined"
            color={supersession.tone}
            label={supersession.status}
          />
        </HintTooltip>
      ) : (
        <>
          {!componentPending && !convergenceState && (
            <HintTooltip title={updateTitle}>
              <Chip size="small" variant="outlined" color={release.tone} label={release.status} />
            </HintTooltip>
          )}
          {installableUpdate && !componentPending && (
            <Chip size="small" variant="outlined" label="Installable release" />
          )}
          {(componentPending ||
            convergenceState ||
            update?.available ||
            component.state === "failed" ||
            component.state === "draining" ||
            component.state === "missing") && (
            <CopyUpgradeButton
              target={{ kind: "component", machineId: machine.id, component: component.id }}
              handoff={handoff}
              compact={compact}
            />
          )}
        </>
      )}
    </Stack>
  );
}

function MachineCardHeader({
  machine,
  presence,
  projectWorkspaces,
  zedComponent,
  handoff,
  compact,
  onInspectUpgrades,
  onDelete,
  reading,
}: {
  machine: MachineItem;
  presence: ReturnType<typeof machinePresencePresentation>;
  projectWorkspaces: MachineItem["workspaces"];
  zedComponent: MachineComponentItem | undefined;
  handoff: UpgradeHandoff;
  compact: boolean;
  onInspectUpgrades: () => void;
  onDelete: (() => void) | undefined;
  reading?: { used: number; maximum?: number; connected: boolean };
}): React.JSX.Element {
  const tokens = useUiTokens();
  const zedTone =
    zedComponent?.state === "active"
      ? "success"
      : zedComponent?.state === "failed"
        ? "error"
        : "neutral";
  const zedLabel =
    zedComponent?.state === "active"
      ? "ready"
      : zedComponent?.state === "failed"
        ? "error"
        : "unavailable";
  return (
    <Stack
      spacing={0.75}
      sx={{ pb: uiSize(8), borderBottom: `1px solid ${tokens.border.subtle}` }}
    >
      <Stack direction="row" alignItems="center" spacing={1} flexWrap="wrap" useFlexGap>
        <Box sx={{ display: "flex", alignItems: "center", gap: uiSize(8), flex: 1, minWidth: 0 }}>
          <StatusDot status={presence.indicator} />
          <Box sx={{ minWidth: 0, flex: 1 }}>
            <Stack direction="row" spacing={0.75} alignItems="baseline" flexWrap="wrap" useFlexGap>
              <Text role="section" truncate>
                {machine.display_name}
              </Text>
              {!reading && <Text role="mono" tone="muted">
                {machine.platform} · {machine.architecture}
                {machine.local ? " · Local server" : ""}
              </Text>}
              <Text role="micro" tone="muted" tabular>
                {machine.workspaces.length} workspace{machine.workspaces.length === 1 ? "" : "s"} ·{" "}
                {reading?.used ?? machine.active_sessions}/{reading ? reading.maximum ?? "–" : machine.capacity.max_sessions} sessions
              </Text>
            </Stack>
          </Box>
        </Box>
        <Stack direction="row" spacing={0.75} alignItems="center" flexWrap="wrap" useFlexGap>
          <StatusBadge
            tone={reading ? (reading.connected ? "success" : "neutral") : machine.schedulable ? "success" : machine.capacity.draining ? "warning" : "neutral"}
            label={
              reading ? presence.label : machine.schedulable ? "Ready" : machine.capacity.draining ? "Draining" : presence.label
            }
          />
          <ServiceGate fn="settings.maintenance">
          <Tooltip title="Delete from this Matrix Service">
            <IconButton
              size="small"
              aria-label={`Delete ${machine.display_name}`}
              onClick={onDelete}
            >
              <DeleteOutline fontSize="small" />
            </IconButton>
          </Tooltip>
          </ServiceGate>
        </Stack>
      </Stack>
      <Stack direction="row" spacing={0.75} alignItems="center" flexWrap="wrap" useFlexGap>
        <HintTooltip
          title={
            projectWorkspaces.length > 0 && (
              <Stack
                component="span"
                spacing={0.5}
                sx={{ maxHeight: "50dvh", overflowY: "auto", overflowWrap: "anywhere" }}
              >
                {projectWorkspaces.map((workspace) => (
                  <Box component="span" key={workspace.id}>
                    {workspace.display_name}
                    {machine.picker_hidden_workspaces?.includes(workspace.id) && (
                      <Typography variant="caption" component="span" display="block">
                        Hidden from pickers
                      </Typography>
                    )}
                  </Box>
                ))}
              </Stack>
            )
          }
        >
          <span>
            <StatusBadge
              tone="neutral"
              label={`${projectWorkspaces.length} project${projectWorkspaces.length === 1 ? "" : "s"}`}
            />
          </span>
        </HintTooltip>
        <StatusBadge tone={zedTone} label={`Code intelligence · ${zedLabel}`} />
        <Box sx={{ flex: 1, minWidth: uiSize(8) }} />
        <ServiceGate fn="settings.upgrades">
        <Action
          variant="subtle"
          density={compact ? "touch" : "compact"}
          onClick={onInspectUpgrades}
          sx={{
            ...upgradeActionSx(compact),
            whiteSpace: "nowrap",
            maxWidth: "100%",
          }}
        >
          Inspect in Upgrades &amp; Rollouts
        </Action>
        <CopyUpgradeButton
          target={{ kind: "machine", machineId: machine.id }}
          handoff={handoff}
          compact={compact}
        />
        </ServiceGate>
      </Stack>
    </Stack>
  );
}
