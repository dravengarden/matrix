import { Stack } from "@mui/material";
import { useServiceSettings } from "../service/useServiceSettings";
import { Text } from "../ui/primitives";

export function ServiceCapacity() {
  const rows = useServiceSettings("capacity");
  if (!rows?.length)
    return (
      <Text role="body">
        {rows === null ? "Connection problem" : rows ? "No accounts" : "Loading session capacity…"}
      </Text>
    );
  return (
    <Stack spacing={1.5} sx={{ overflowWrap: "anywhere" }}>
      {rows.map((row) => (
        <Stack key={row.label} spacing={0.5}>
          <Text role="body">
            {row.label} · {row.machine}
          </Text>
          <Text role="body">
            {row.holders.length} of {row.maximum} places in use
          </Text>
          {row.holders.map((session) => (
            <Text role="caption" key={session}>
              {session}
            </Text>
          ))}
        </Stack>
      ))}
    </Stack>
  );
}
