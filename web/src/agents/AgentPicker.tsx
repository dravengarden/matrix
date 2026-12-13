import { Alert, Button, MenuItem, Stack, TextField } from "@mui/material";
import type { Agent } from "../api/agents";
import { refreshAgents, type useAgentChoice } from "./useAgents";

export function AgentPicker({
  agents,
  value,
  onChange,
  disabled = false,
}: {
  agents: Agent[];
  value: string;
  onChange: (id: string) => void;
  disabled?: boolean;
}) {
  const selected = agents.find((a) => a.id === value);
  return (
    <TextField
      select
      fullWidth
      size="small"
      label="Agent"
      value={selected?.id ?? ""}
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
        .filter((a) => !a.archived || a.id === value)
        .map((a) => (
          <MenuItem key={a.id} value={a.id} disabled={!a.usable || a.archived}>
            {a.name} · {a.runtime} · {a.model || "Default model"} ·{" "}
            {a.account_label || "Missing account"}
            {!a.usable ? " · Unavailable" : ""}
          </MenuItem>
        ))}
    </TextField>
  );
}
export function AgentFields({
  choice,
  disabled = false,
  unavailable = false,
  children,
}: {
  choice: ReturnType<typeof useAgentChoice>;
  disabled?: boolean;
  unavailable?: boolean;
  children: React.ReactNode;
}) {
  if (choice.legacy) return <>{children}</>;
  if (choice.error)
    return (
      <Alert severity="error" action={<Button onClick={refreshAgents}>Retry</Button>}>
        {choice.error}
      </Alert>
    );
  if (!choice.agents) return <span role="status">Loading Agents…</span>;
  const { agents, id, select, models, model, effort, agent } = choice;
  return (
    <Stack spacing={1}>
      <AgentPicker agents={agents} value={id} onChange={select} disabled={disabled} />
      {unavailable && choice.selection && (
        <Alert severity="warning">
          This Agent cannot run on the selected project. Choose another Agent or project.
        </Alert>
      )}
      {models?.length && agent ? (
        <Stack direction="row" spacing={1}>
          <TextField
            select
            size="small"
            fullWidth
            label="Model"
            slotProps={{ select: { displayEmpty: true }, inputLabel: { shrink: true } }}
            disabled={disabled}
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
            disabled={disabled}
            value={effort || ""}
            onChange={(e) => select(id, model?.model, e.target.value)}
            slotProps={{ select: { displayEmpty: true }, inputLabel: { shrink: true } }}
          >
            {model?.efforts
              .filter((e) => e || !agent.effort)
              .map((e) => (
                <MenuItem key={e} value={e}>
                  {e || "Auto"}
                  {e === (agent.effort ?? "") ? " · Default" : ""}
                </MenuItem>
              ))}
          </TextField>
        </Stack>
      ) : null}
    </Stack>
  );
}
