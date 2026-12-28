import { Stack } from "@mui/material";
import { useServiceSettings } from "../service/useServiceSettings";
import { Text } from "../ui/primitives";
import { SettingsCard, SettingsGroup } from "./v4/SettingsCard";

export function WorkerUsage() {
  const rows = useServiceSettings("usage");
  return (
    <SettingsGroup title="Usage" shortcuts="r">
      <SettingsCard
        shortcut="R"
        initiallyOpen
        title="Codex"
        description="Last reported turn per account"
      >
        <Stack spacing={1.5}>
          {!rows?.length && (
            <Text role="body">
              {rows === null ? "Connection problem" : rows ? "No Codex accounts" : "Loading usage…"}
            </Text>
          )}
          {rows?.map(({ label, turn }) => (
            <Stack key={label}>
              <Text role="body">{label}</Text>
              {turn ? (
                <>
                  <Text role="body">
                    {turn.total.toLocaleString()} tokens · {turn.input.toLocaleString()} input ·{" "}
                    {turn.output.toLocaleString()} output
                    {turn.cached !== undefined && ` · ${turn.cached.toLocaleString()} cached`}
                    {turn.reasoning !== undefined &&
                      ` · ${turn.reasoning.toLocaleString()} reasoning`}
                  </Text>
                  <Text role="micro" tone="muted">
                    Read {new Date(turn.read_ms).toLocaleString()}
                  </Text>
                </>
              ) : (
                <Text role="body">No turn reported yet</Text>
              )}
            </Stack>
          ))}
        </Stack>
      </SettingsCard>
    </SettingsGroup>
  );
}
