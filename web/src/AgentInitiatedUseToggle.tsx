import { FormControlLabel, Switch, Typography } from "@mui/material";
import type { AgentInitiatedUse } from "./subscriptionAccounts";

/** Owner-only switch: may agents (MCP, children, calls, automations) start
 * sessions with this Account? Owner-started sessions are never affected. The
 * Controller refuses an agent caller, so this is a person control only. */
export function AgentInitiatedUseToggle({
  accountLabel,
  value,
  disabled,
  onChange,
}: {
  accountLabel: string;
  value: AgentInitiatedUse;
  disabled: boolean;
  onChange: (value: AgentInitiatedUse) => void;
}): React.JSX.Element {
  return (
    <FormControlLabel
      sx={{ mr: 0 }}
      disabled={disabled}
      control={
        <Switch
          size="small"
          checked={value === "allow"}
          slotProps={{ input: { "aria-label": `Agents may start sessions with ${accountLabel}` } }}
          onChange={(_, checked) => onChange(checked ? "allow" : "deny")}
        />
      }
      label={<Typography variant="caption">Agents may start sessions with this account</Typography>}
    />
  );
}
