import { DeleteOutline, ExpandLess, ExpandMore, Refresh as RefreshIcon } from "@mui/icons-material";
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
import { Action } from "../ui/primitives";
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
  onInspectUpgrades = openUpgradesSettings,
}: {
  embedded?: boolean;
  onInspectUpgrades?: (() => void) | undefined;
} = {}): React.JSX.Element {
  const c = useSettingsMachinesController();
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
  return (
    <Stack spacing={2}>
      {!embedded && (
        <Box>
          <Typography fontWeight={760}>Machines</Typography>
          <Typography variant="caption" color="text.secondary">
            Where Matrix sessions run
          </Typography>
        </Box>
      )}
      {machines.map((machine) => (
        <MachineCardItem
          key={machine.id}
          machine={machine}
          machines={machines}
          c={c}
          handoff={handoff}
          compact={embedded}
          onInspectUpgrades={onInspectUpgrades}
        />
      ))}
      <ProjectEnvironmentsSection />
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
        borderRadius: 1.5,
        overflow: "hidden",
        borderColor: open ? "primary.main" : "divider",
        transition: "border-color .2s",
        "& [data-provider-management-card]": {
          contentVisibility: "auto",
          containIntrinsicSize: "auto 220px",
        },
      }}
    >
      <Stack spacing={1.25} sx={{ p: 1.5 }}>
        <MachineCardHeader
          machine={machine}
          presence={presence}
          projectWorkspaces={projectWorkspaces}
          zedComponent={zedComponent}
          onDelete={() => {
            setDeleteError("");
            setDeleteTarget(machine);
          }}
        />
        <Stack direction="row" flexWrap="wrap" useFlexGap spacing={1} alignItems="flex-start">
          <Action
            density={compact ? "touch" : "comfortable"}
            onClick={onInspectUpgrades}
            sx={{
              ...upgradeActionSx(compact),
              height: "auto",
              whiteSpace: "normal",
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
        </Stack>
        <MachineProviderManagement machine={machine} />
        <Stack direction="row" alignItems="center" spacing={0.5}>
          <ButtonBase
            onClick={() => setExpanded((current) => ({ ...current, [machine.id]: !open }))}
            sx={{
              flex: 1,
              justifyContent: "space-between",
              minHeight: 40,
              px: 0.5,
              borderRadius: 1.5,
              color: "text.secondary",
            }}
          >
            <Typography variant="body2" fontWeight={650}>
              {open ? "Hide details" : "Details & versions"}
            </Typography>
            {open ? <ExpandLess fontSize="small" /> : <ExpandMore fontSize="small" />}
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
  onDelete,
}: {
  machine: MachineItem;
  presence: ReturnType<typeof machinePresencePresentation>;
  projectWorkspaces: MachineItem["workspaces"];
  zedComponent: MachineComponentItem | undefined;
  onDelete: () => void;
}): React.JSX.Element {
  return (
    <>
      <Stack direction="row" alignItems="center" spacing={1.25}>
        <StatusDot status={presence.indicator} />
        <Box sx={{ minWidth: 0, flex: 1 }}>
          <Stack direction="row" spacing={0.75} alignItems="baseline" flexWrap="wrap" useFlexGap>
            <Typography fontWeight={740}>{machine.display_name}</Typography>
            <Typography variant="caption" color="text.secondary">
              {machine.platform} · {machine.architecture}
              {machine.local ? " · Local server" : ""}
            </Typography>
          </Stack>
          <Typography variant="caption" color="text.secondary" sx={{ display: "block", mt: 0.1 }}>
            {machine.workspaces.length} workspace
            {machine.workspaces.length === 1 ? "" : "s"} · {machine.active_sessions} active session
            {machine.active_sessions === 1 ? "" : "s"}
            {` · ${machine.capacity.max_sessions} max`}
          </Typography>
        </Box>
        <Tooltip title="Delete from this Matrix Service">
          <IconButton size="small" aria-label={`Delete ${machine.display_name}`} onClick={onDelete}>
            <DeleteOutline fontSize="small" />
          </IconButton>
        </Tooltip>
        <Chip
          size="small"
          label={
            machine.schedulable ? "Ready" : machine.capacity.draining ? "Draining" : presence.label
          }
          color={machine.schedulable ? "success" : "default"}
          sx={{ fontWeight: 650 }}
        />
      </Stack>
      <Stack spacing={0.75}>
        <Stack direction="row" spacing={1} alignItems="center">
          <Typography variant="overline" color="text.secondary" sx={{ width: 72, flexShrink: 0 }}>
            Projects
          </Typography>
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
            <Chip
              size="small"
              variant="outlined"
              label={`${projectWorkspaces.length} project${projectWorkspaces.length === 1 ? "" : "s"}`}
            />
          </HintTooltip>
        </Stack>
        <Stack direction="row" spacing={1} alignItems="center">
          <Typography variant="overline" color="text.secondary" sx={{ width: 72, flexShrink: 0 }}>
            Integrations
          </Typography>
          <Chip
            size="small"
            variant="outlined"
            color={
              zedComponent?.state === "active"
                ? "success"
                : zedComponent?.state === "failed"
                  ? "error"
                  : "default"
            }
            label={`Code intelligence · ${zedComponent?.state === "active" ? "ready" : zedComponent?.state === "failed" ? "error" : "unavailable"}`}
          />
        </Stack>
      </Stack>
    </>
  );
}
