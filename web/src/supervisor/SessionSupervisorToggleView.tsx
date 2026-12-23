import { Stack, Switch, Typography } from "@mui/material";
import { supervisorToggleCaption, type SupervisorToggleState } from "./format";

export interface SessionSupervisorToggleViewProps {
  readonly state: SupervisorToggleState;
  readonly saving?: boolean | undefined;
  readonly error?: string | undefined;
  readonly desktop?: boolean | undefined;
  readonly onChange: (enabled: boolean) => void;
}

/**
 * Small opt-in toggle for per-session observation-only supervision.
 * Matches ContextRolloverSettings compactness on Desktop and touch safety on Phone.
 */
export function SessionSupervisorToggleView({
  state,
  saving = false,
  error = "",
  desktop = false,
  onChange,
}: SessionSupervisorToggleViewProps): React.JSX.Element {
  const interactive = state.globalEnabled && state.eligible && !saving;
  const captionColor = !state.globalEnabled
    ? "text.secondary"
    : state.enabled && (!state.packAvailable || state.status === "unavailable")
      ? "warning.main"
      : state.status === "blocked"
        ? "warning.main"
        : "text.secondary";

  return (
    <Stack
      spacing={0.25}
      data-session-supervisor-settings
      data-supervisor-status={state.status}
      sx={desktop ? { pt: 0.5 } : { pt: 0.75, pb: 1 }}
    >
      <Stack
        direction="row"
        alignItems="center"
        justifyContent="space-between"
        spacing={1}
        sx={{ minHeight: desktop ? 28 : 40 }}
      >
        <Typography variant="body2" color={state.globalEnabled && state.eligible ? "text.primary" : "text.secondary"}>
          Session supervisor
        </Typography>
        <Switch
          size="small"
          checked={state.enabled}
          disabled={!interactive}
          onChange={(_, checked): void => onChange(checked)}
          inputProps={{ "aria-label": "Session supervisor" }}
        />
      </Stack>
      <Typography variant="caption" color={captionColor}>
        {supervisorToggleCaption(state)}
      </Typography>
      {error !== "" && (
        <Typography variant="caption" color="error.main" role="alert">
          {error}
        </Typography>
      )}
    </Stack>
  );
}
