import {
  Alert,
  Box,
  Button,
  Divider,
  FormControlLabel,
  Stack,
  Switch,
  Typography,
} from "@mui/material";
import { orderedItems } from "./aboutPreferences";
import { MachineResourceOverview } from "./MachineResourceOverview";
import { machineResourcesCaption } from "./machineResources";
import {
  type CrashedWorker,
  type MaintenanceMachine,
  type MaintenancePolicy,
  type MaintenanceSwitch,
  useSessionMaintenanceController,
} from "./useSessionMaintenanceController";

export type { CrashedWorker, MaintenanceMachine, MaintenancePolicy };

function attachedFor(ms: number): string {
  const minutes = Math.floor(ms / 60_000);
  return minutes < 120 ? `${minutes} min` : `${Math.floor(minutes / 60)} h`;
}

/** What holds for the places of idle sessions. Unset is not the same as off. */
function placeRule({
  reclaim_on_capacity: on,
  reclaim_rest_ms: rest = 0,
}: MaintenancePolicy): string {
  if (on === undefined) return "Not set: idle sessions give their place at once.";
  if (!on) return "Idle sessions keep their place. Messages wait.";
  const minutes = Math.ceil(rest / 60_000);
  const [count, unit] =
    minutes > 0 && minutes % 60 === 0 ? [minutes / 60, "hour"] : [minutes, "minute"];
  return `Idle sessions give their place after ${count} ${unit}${count === 1 ? "" : "s"} of rest.`;
}

/** Under the switch of a service with the third state. */
function PlaceRule(props: {
  policy: MaintenancePolicy;
  label: string;
  disabled: boolean;
  reset: () => void;
}): React.JSX.Element {
  return (
    <Stack
      direction="row"
      data-place-rule
      sx={{ alignItems: "center", justifyContent: "space-between", gap: 1 }}
    >
      <Typography variant="caption" color="text.secondary">
        {placeRule(props.policy)}
      </Typography>
      {props.policy.reclaim_on_capacity !== undefined && (
        <Button
          size="small"
          aria-label={`Reset: ${props.label}`}
          disabled={props.disabled}
          onClick={props.reset}
        >
          Reset
        </Button>
      )}
    </Stack>
  );
}

const controls: [MaintenanceSwitch, string][] = [
  ["memory_reclaim", "Sleep idle sessions at low memory"],
  ["reclaim_on_capacity", "Free idle workers for queued messages"],
  ["auto_update_idle_sessions", "Update idle Providers automatically"],
];

export function SessionMaintenancePanel({
  order = [],
}: {
  order?: string[];
} = {}): React.JSX.Element {
  const { rows, loaded, error, pending, now, update } = useSessionMaintenanceController();

  return (
    <Stack spacing={1.5} data-session-maintenance>
      <Typography variant="caption" color="text.secondary">
        Session history has no worker limit. Workers start only when needed. Sleeping sessions adopt
        updates without starting a worker.
      </Typography>
      {error && <Alert severity="error">{error}</Alert>}
      {!rows.length && !error && (
        <Typography variant="body2">{loaded ? "No Machines enrolled." : "Loading…"}</Typography>
      )}
      <Box
        sx={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 320px), 1fr))",
          gap: 1.5,
          alignItems: "start",
        }}
      >
        {orderedItems(rows, order, (row) => row.machine.id).map((row) => (
          <Stack
            key={row.machine.id}
            spacing={1.25}
            data-machine-resources={row.machine.id}
            sx={{ border: 1, borderColor: "divider", borderRadius: 1.5, p: 1.5, minWidth: 0 }}
          >
            <Box>
              <Typography variant="body2" fontWeight={650} sx={{ overflowWrap: "anywhere" }}>
                {row.machine.display_name}
              </Typography>
              <Typography variant="caption" color="text.secondary">
                {machineResourcesCaption(row.machine, now)}
              </Typography>
              {row.machine.resources &&
                (now - row.machine.resources.observed_at_ms > 60_000 || !row.machine.connected) && (
                  <Typography variant="caption" color="text.secondary" display="block">
                    Last reported resources · not a live reading
                  </Typography>
                )}
            </Box>
            <MachineResourceOverview row={row} />
            {row.waiting.length > 0 && (
              <Box sx={{ borderLeft: 2, borderColor: "warning.main", pl: 1 }}>
                <Typography variant="caption" fontWeight={650}>
                  {row.waiting.length} queued sessions
                </Typography>
                {row.waiting.map((item) => (
                  <Typography
                    key={item.id}
                    variant="caption"
                    color="text.secondary"
                    display="block"
                    sx={{ overflowWrap: "anywhere" }}
                  >
                    {item.title}: {item.paused ? "Queue paused" : item.reason}.
                  </Typography>
                ))}
                <Typography variant="caption" color="text.secondary">
                  Pause or cancel in the session queue.
                </Typography>
              </Box>
            )}
            {(row.crashed_workers?.length ?? 0) > 0 && (
              <Box data-crashed-workers sx={{ borderLeft: 2, borderColor: "error.main", pl: 1 }}>
                <Typography variant="caption" fontWeight={650}>
                  {row.crashed_workers!.length} crashed sessions may still hold a worker
                </Typography>
                {row.crashed_workers!.map((item) => (
                  <Typography
                    key={item.id}
                    variant="caption"
                    color="text.secondary"
                    display="block"
                    sx={{ overflowWrap: "anywhere" }}
                  >
                    {item.title} · {item.provider} ({item.account} account) ·{" "}
                    {attachedFor(item.attached_for_ms)}
                    {item.worker_pid ? ` · pid ${item.worker_pid}` : ""}
                  </Typography>
                ))}
                <Typography variant="caption" color="text.secondary">
                  Last reported state, may be stale. Nothing stops these automatically; verify the
                  process before an operator stops it (Machine operations guide).
                </Typography>
              </Box>
            )}
            <Divider />
            <Box>
              <Typography variant="caption" fontWeight={650} color="text.secondary">
                Automatic maintenance
              </Typography>
              {controls.map(([key, label]) => (
                <Box key={key}>
                  <FormControlLabel
                    label={label}
                    slotProps={{ typography: { variant: "body2" } }}
                    sx={{
                      m: 0,
                      display: "flex",
                      justifyContent: "space-between",
                      minHeight: 44,
                      gap: 1,
                    }}
                    labelPlacement="start"
                    control={
                      <Switch
                        size="small"
                        checked={row.policy[key] === true}
                        disabled={!row.can_configure || pending !== undefined}
                        onChange={(_, checked) => {
                          void update(row, key, checked);
                        }}
                      />
                    }
                  />
                  {key === "reclaim_on_capacity" && row.policy.reclaim_rest_ms !== undefined && (
                    <PlaceRule
                      policy={row.policy}
                      label={label}
                      disabled={!row.can_configure || pending !== undefined}
                      reset={() => {
                        void update(row, key, null);
                      }}
                    />
                  )}
                </Box>
              ))}
            </Box>
          </Stack>
        ))}
      </Box>
    </Stack>
  );
}
