import { InfoContent as OriginalInfo } from "../InfoSheet";
import { newServiceOnly } from "../service/serviceFunctions";
import { Stack } from "@mui/material";
import { useServiceSettings } from "../service/useServiceSettings";
import { Text } from "../ui/primitives";

export function ServiceAbout() {
  const service = useServiceSettings("about");
  const page = document.querySelector<HTMLMetaElement>('meta[name="cowboy-web-build"]')?.content;
  return (
    <Stack spacing={1}>
      <Text role="body">Page · {page || "Version unavailable"}</Text>
      <Text role="body">
        Service · {service === null ? "Connection problem" : (service ?? "Loading…")}
      </Text>
    </Stack>
  );
}

export function InfoContent() {
  return newServiceOnly() ? <ServiceAbout /> : <OriginalInfo />;
}
