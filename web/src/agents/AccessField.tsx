import { useState } from "react";
import { MenuItem, TextField } from "@mui/material";
import type { Agent } from "../api/agents";

/** What a new session may do without asking. Only a server that names the
 * modes of an Agent has this choice; the form is unchanged without it. */
export function useAccessMode(open: boolean, agent: Agent | undefined) {
  const [picked, select] = useState<{ agent: string; value: string }>();
  // Each opening starts again from the default.
  const [shown, setShown] = useState(open);
  if (shown !== open) {
    setShown(open);
    select(undefined);
  }
  const modes = agent?.access_modes ?? [];
  const current = picked?.agent === agent?.id ? picked?.value : undefined;
  const value =
    modes.find((mode) => mode.value === current)?.value ??
    modes.find((mode) => mode.default)?.value;
  return {
    modes,
    value,
    payload: value === undefined ? {} : { mode: value },
    select: (next: string) => agent && select({ agent: agent.id, value: next }),
  };
}

export function AccessField({
  state,
  disabled,
}: {
  state: ReturnType<typeof useAccessMode>;
  disabled: boolean;
}) {
  if (state.value === undefined) return null;
  return (
    <TextField
      select
      fullWidth
      size="small"
      label="Access"
      value={state.value}
      disabled={disabled}
      onChange={(event) => state.select(event.target.value)}
    >
      {state.modes.map((mode) => (
        <MenuItem key={mode.value} value={mode.value}>
          {mode.name}
        </MenuItem>
      ))}
    </TextField>
  );
}
