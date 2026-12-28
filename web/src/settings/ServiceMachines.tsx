import { Paper, Stack } from "@mui/material";
import { useServiceSettings } from "../service/useServiceSettings";
import { Text } from "../ui/primitives";

export function ServiceMachines() {
  const rows = useServiceSettings("machines");
  if (!rows?.length)
    return (
      <Text role="body">
        {rows === null ? "Connection problem" : rows ? "No Machines" : "Loading Machines…"}
      </Text>
    );
  return (
    <Stack spacing={1.5}>
      {rows.map((row) => (
        <Paper variant="outlined" key={row.machine} sx={{ p: 1.5, overflowWrap: "anywhere" }}>
          <Stack spacing={0.75}>
            <Text role="body">
              {row.machine} · {row.connected ? "Connected" : "Away"} since{" "}
              {new Date(row.since_ms).toLocaleString()}
            </Text>
            <Text role="body">
              {row.used}
              {row.maximum !== undefined && ` of ${row.maximum}`} places in use
            </Text>
            <Text role="micro" tone="muted">
              {row.connected ? "Program" : "Last reported program"} ·{" "}
              {row.version ?? "Not reported"}
            </Text>
          </Stack>
        </Paper>
      ))}
    </Stack>
  );
}
