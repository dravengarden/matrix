import WarningAmberRounded from "@mui/icons-material/WarningAmberRounded";
import { Stack, Typography } from "@mui/material";
import { useEffect } from "react";
import { type ManagedCallSummary, refreshCalls, useManagedCalls } from "./managedCalls";
import { displayTitle } from "./managedCalls/CallBadges";
import { mobileComposerPanelHeaderMinHeight } from "./mobileComposerPrimitives";
import type { Status } from "./protocol";
import { desktopSize, glyphSize } from "./surface/desktopSize";

export function missingResultText(calls: readonly ManagedCallSummary[]): string | null {
  const missing = calls.filter((call) => call.result_may_be_missing);
  const [first] = missing;
  if (!first) return null;
  const which =
    missing.length === 1
      ? `the result of “${displayTitle(first)}”`
      : `the results of ${missing.length} tasks`;
  return `The agent may not have received ${which}. Send a message to continue.`;
}

/** The composer's line for a result that nothing sends again: only a person can let
 * the session go on. */
export function MissingResultStatus({
  sessionId,
  status,
  desktop,
}: {
  sessionId: string;
  status: Status;
  desktop: boolean;
}): React.JSX.Element | null {
  const { calls } = useManagedCalls(sessionId);
  // A turn ends or begins: whether somebody wrote may have changed.
  useEffect(() => refreshCalls(sessionId), [sessionId, status]);
  const text = missingResultText(calls);
  if (!text || status === "busy" || status === "starting") return null;
  return <MissingResultRow text={text} desktop={desktop} />;
}

export function MissingResultRow({
  text,
  desktop,
}: {
  text: string;
  desktop: boolean;
}): React.JSX.Element {
  return (
    <Stack
      data-missing-result
      data-composer-stack-slot="quota"
      role="status"
      aria-live="polite"
      direction="row"
      alignItems="center"
      spacing={0.75}
      sx={{
        flexShrink: 0,
        width: "100%",
        minWidth: 0,
        boxSizing: "border-box",
        px: desktop ? 1 : 1.5,
        minHeight: desktop ? desktopSize(28) : mobileComposerPanelHeaderMinHeight,
        ...(desktop && { borderBottom: 1, borderColor: "divider" }),
      }}
    >
      <WarningAmberRounded sx={{ fontSize: glyphSize(16), flexShrink: 0, color: "warning.main" }} />
      <Typography
        variant="caption"
        component="span"
        sx={{ flex: 1, minWidth: 0, color: "text.secondary", overflowWrap: "anywhere" }}
      >
        {text}
      </Typography>
    </Stack>
  );
}
