import { Stack, Typography } from "@mui/material";
import type React from "react";
import { askedDetail, askedTitle, useAskedState } from "./askedSession";

/** Stands where the transcript would be while no list has the session. */
export function AskedSessionNotice({
  sessionId,
  topInset,
  bottomInset,
}: {
  sessionId: string;
  topInset?: string;
  bottomInset?: string;
}): React.JSX.Element {
  const asked = useAskedState(sessionId);
  const state = asked === "ready" ? "opening" : asked;
  return (
    <Stack
      role="status"
      sx={{
        flex: 1,
        minHeight: 0,
        alignItems: "center",
        justifyContent: "center",
        gap: 1,
        px: 3,
        pt: topInset,
        pb: bottomInset,
        textAlign: "center",
      }}
    >
      <Typography variant="subtitle1">{askedTitle[state]}</Typography>
      <Typography variant="body2" color="text.secondary">
        {askedDetail[state]}
      </Typography>
    </Stack>
  );
}
