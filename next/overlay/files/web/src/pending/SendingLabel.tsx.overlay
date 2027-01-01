import { Box, Button } from "@mui/material";
import { useSyncExternalStore } from "react";

type UploadFile = {
  name: string;
  bytes: number;
  state: "queued" | "waiting" | "confirmed";
  retry?: () => void;
};
type Uploads = {
  matrixUploadProgress?: (session: string, operation: string) => readonly UploadFile[] | undefined;
};

function subscribe(update: () => void) {
  window.addEventListener("matrix-upload-progress", update);
  return () => window.removeEventListener("matrix-upload-progress", update);
}

/** A transfer can wait for a receipt after every byte has left the phone. */
export function SendingLabel({
  session,
  operation,
}: {
  session: string;
  operation: string | undefined;
}) {
  const files = useSyncExternalStore(
    subscribe,
    () => operation && (globalThis as Uploads).matrixUploadProgress?.(session, operation),
    () => undefined,
  );
  if (!files) return "Sending…";
  const done = files.filter((file) => file.state === "confirmed").length;
  return (
    <Box component="span" sx={{ display: "block", overflowWrap: "anywhere" }}>
      {files.length === 1
        ? "Uploading attachment…"
        : `Uploading attachments… · ${done} of ${files.length} confirmed`}
      {files.map(({ name, bytes, state, retry }, index) => (
        <Box component="span" key={index} sx={{ display: "block" }}>
          <span>{name} · {state === "confirmed" ? bytes : 0} of {bytes} bytes confirmed</span>
          {state === "queued" && " · Queued"}
          {retry && (
            <>
              {" · Still waiting "}
              <Button size="small" aria-label={`Retry ${name}`} onClick={retry}>
                Retry
              </Button>
            </>
          )}
        </Box>
      ))}
    </Box>
  );
}
