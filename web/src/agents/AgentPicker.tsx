import { Alert, Box, Button, MenuItem, Stack, TextField, Typography } from "@mui/material";
import type { Agent } from "../api/agents";
import { ServiceGate } from "../service/ServiceGate";
import { heldReason } from "../service/serviceFunctions";
import { agentProvider, refreshAgents, type useAgentChoice } from "./useAgents";

import type { ProviderCatalogEntry } from "@cowboy/provider-ui";
import { ProviderIcon } from "../ProviderIcon";
import { providerPresentationEntry, useProviderCatalog } from "../providerCatalog";

type Placement = {
  derived?: boolean;
  loading?: boolean;
  preview?: import("./useCreationPlacement").Preview | undefined;
  retry?: () => void;
  agentInstallation(
    provider: string,
  ): { machine: { display_name: string }; entry: ProviderCatalogEntry } | undefined;
  machineName(id: string): string;
  installations?: readonly { provider: string; runtime_machine_id: string; value: string }[];
  installation?: { value: string } | undefined;
  selectInstallation?(value: string): void;
};

function presetLabel(agent: Agent, entry?: ProviderCatalogEntry) {
  const presets = entry?.manifest.configuration.presets ?? [];
  const preset = presets.find((p) => {
    if (agent.preset) return agent.preset === agentProvider(agent) + "/" + p.id;
    if (!agent.model && !agent.effort) return p.is_default;
    const v = p.values;
    return (
      (v.model ?? null) === agent.model &&
      (v.reasoning_effort ?? v.effort ?? v.thought_level ?? null) === agent.effort
    );
  });
  return preset?.name ?? (agent.model || agent.effort ? "Unknown preset" : "Runtime default");
}

function AgentRow({ agent, placement }: { agent: Agent; placement?: Placement | undefined }) {
  const provider = agentProvider(agent);
  const installation = placement?.agentInstallation(provider);
  const { catalog } = useProviderCatalog(!installation);
  const entry =
    installation?.entry ?? providerPresentationEntry(catalog?.providers ?? [], provider);
  const display = entry?.manifest.display.name ?? provider;
  const pin = agent.runtime_machine_pin;
  const machine = pin
    ? (pin.toLowerCase() === "ovh" ? "OVH" : (placement?.machineName(pin) ?? pin)) + " only"
    : installation?.machine.display_name;
  const reason = agent.archived
    ? "Archived"
    : !agent.usable
      ? agent.unusable_reason?.replaceAll("_", " ") || "Unavailable"
      : "";
  const detail = [
    display.toLowerCase() === agent.name.toLowerCase() ? "" : display,
    presetLabel(agent, entry),
    agent.account_label || "Missing account",
    machine,
  ]
    .filter(Boolean)
    .join(" · ");
  return (
    <Stack direction="row" spacing={1.25} alignItems="center" sx={{ minWidth: 0, width: "100%" }}>
      <ProviderIcon
        provider={provider}
        installedEntry={entry}
        providerVersion={entry?.provider_version}
        providerDigest={entry?.artifact_digest ?? undefined}
        fontSize="small"
        sx={{ flexShrink: 0 }}
      />
      <Box sx={{ minWidth: 0, whiteSpace: "normal", overflowWrap: "anywhere" }}>
        <Typography component="span" display="block">
          {agent.slug ? agent.slug + " · " + agent.name : agent.name}
        </Typography>
        <Typography component="span" display="block" variant="body2" color="text.secondary">
          {detail}
        </Typography>
        {reason && (
          <Typography component="span" display="block" variant="body2">
            {reason}
          </Typography>
        )}
      </Box>
    </Stack>
  );
}

export function AgentPicker({
  placement,
  agents,
  value,
  onChange,
  disabled = false,
}: {
  placement?: Placement | undefined;
  agents: Agent[];
  value: string;
  onChange: (id: string) => void;
  disabled?: boolean;
}) {
  const reference = agents.find((a) => a.id === value);
  const selected = agents.find((a) => a.id === (reference?.variant_of ?? value));
  return (
    <TextField
      select
      fullWidth
      size="small"
      label="Agent"
      value={selected?.id ?? ""}
      slotProps={{
        select: {
          renderValue: () => selected && <AgentRow agent={selected} placement={placement} />,
        },
      }}
      disabled={disabled}
      error={Boolean(value && (!selected?.usable || selected.archived))}
      helperText={
        !value
          ? "Choose an available Agent."
          : value && !selected
            ? "Agent unavailable. Choose another Agent."
            : selected?.archived
              ? "Archived"
              : selected?.unusable_reason
      }
      onChange={(e) => onChange(e.target.value)}
    >
      {agents
        .filter((a) => !a.variant_of && !a.alias_of)
        .map((a) => (
          <MenuItem key={a.id} value={a.id} disabled={!a.usable || a.archived}>
            <AgentRow agent={a} placement={placement} />
          </MenuItem>
        ))}
    </TextField>
  );
}
export function RunsOn({
  agent,
  placement,
  disabled,
}: {
  agent: Agent;
  placement: Placement;
  disabled?: boolean;
}) {
  const pin = agent.runtime_machine_pin;
  const choices =
    placement.installations?.filter(
      (item) => item.provider === agentProvider(agent) && (!pin || pin === item.runtime_machine_id),
    ) ?? [];
  const pinned =
    pin && (pin.toLowerCase() === "ovh" ? "OVH" : placement.machineName(pin)) + " only";
  return (
    <TextField
      select
      fullWidth
      size="small"
      label="Runs on"
      disabled={disabled || Boolean(pin) || choices.length < 2}
      value={pinned || placement.installation?.value || ""}
      onChange={(event) => placement.selectInstallation?.(event.target.value)}
    >
      {pinned ? (
        <MenuItem value={pinned}>{pinned}</MenuItem>
      ) : (
        choices.map((item) => (
          <MenuItem key={item.value} value={item.value}>
            {placement.machineName(item.runtime_machine_id)}
          </MenuItem>
        ))
      )}
    </TextField>
  );
}

export function PlacementSummary({ placement }: { placement: Placement }) {
  const p = placement.preview;
  if (!p)
    return (
      <Typography role="status">
        {placement.loading ? "Checking placement…" : "Choose a workspace to check placement."}
      </Typography>
    );
  const runtime = p.runtime_machine_id;
  const workspace = p.machine_id;
  return (
    <Stack spacing={1}>
      {workspace && runtime && (
        <Typography role="status">
          {workspace === runtime ? "Colocated" : "Split"} · Workspace{" "}
          {placement.machineName(workspace)} · Runtime {placement.machineName(runtime)}
        </Typography>
      )}
      {!p.ready && (
        <Alert severity="warning" action={<Button onClick={placement.retry}>Retry</Button>}>
          {p.reason?.replaceAll("_", " ")}. Choose another Agent or workspace.
        </Alert>
      )}
    </Stack>
  );
}
export function AgentFields({
  placement,
  choice,
  disabled = false,
  unavailable = false,
  children,
}: {
  placement?: Placement;
  choice: ReturnType<typeof useAgentChoice>;
  disabled?: boolean;
  unavailable?: boolean;
  children: React.ReactNode;
}) {
  if (choice.legacy)
    return placement?.derived ? (
      <Alert severity="info">Create an Agent in Settings to start a session.</Alert>
    ) : (
      <>{children}</>
    );
  if (choice.error)
    return (
      <Alert severity="error" action={<Button onClick={refreshAgents}>Retry</Button>}>
        {choice.error}
      </Alert>
    );
  if (!choice.agents) return <span role="status">Loading Agents…</span>;
  const { agents, id, select, models, model, effort, agent } = choice;
  const optionsHeld = heldReason("create.options") !== undefined;
  return (
    <Stack spacing={1}>
      <AgentPicker
        placement={placement}
        agents={agents}
        value={id}
        onChange={(next) => {
          placement?.selectInstallation?.("");
          select(next);
        }}
        disabled={disabled}
      />
      {choice.invalidVariant && (
        <Alert severity="warning">
          The saved model or effort is unavailable. Choose an Agent explicitly.
        </Alert>
      )}
      {placement?.derived && agent && !choice.invalidVariant && (
        <PlacementSummary placement={placement} />
      )}
      {agent && !placement?.derived && placement?.installations && (
        <RunsOn agent={agent} placement={placement} disabled={disabled} />
      )}
      {unavailable && !placement?.derived && choice.selection && (
        <Alert severity="warning">
          This Agent cannot run on the selected project. Choose another Agent or project.
        </Alert>
      )}
      {models?.length && agent ? (
        <ServiceGate fn="create.options" block>
        <Stack direction="row" spacing={1}>
          <TextField
            select
            size="small"
            fullWidth
            label="Model"
            slotProps={{ select: { displayEmpty: true }, inputLabel: { shrink: true } }}
            disabled={disabled || optionsHeld}
            value={model?.model ?? ""}
            onChange={(e) => select(id, e.target.value)}
          >
            {models.map((m) => (
              <MenuItem key={m.model} value={m.model}>
                {m.model || "Default model"}
              </MenuItem>
            ))}
          </TextField>
          <TextField
            select
            size="small"
            fullWidth
            label="Effort"
            disabled={disabled || optionsHeld}
            value={effort || ""}
            onChange={(e) => select(id, model?.model, e.target.value)}
            slotProps={{ select: { displayEmpty: true }, inputLabel: { shrink: true } }}
          >
            {model?.efforts.map((e) => (
              <MenuItem key={e} value={e}>
                {e || "Auto"}
                {e === (agent.effort ?? "") ? " · Default" : ""}
              </MenuItem>
            ))}
          </TextField>
        </Stack>
        </ServiceGate>
      ) : null}
    </Stack>
  );
}
