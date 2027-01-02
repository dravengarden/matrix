import { Stack, Typography } from "@mui/material";
import { useEffect, useRef, useState } from "react";
import { providerPresentation } from "../providerPresentation";
import { ProviderRuntimeSurface } from "../ProviderSurface";
import { LegacyProviderActivity } from "../providerSurface/ProviderActivity";
import { TRANSCRIPT_LEADING } from "./transcriptRowChrome";
import { commandActivityLabel, commandStartedAt } from "../openCommand";
import { waitingActivityLabel } from "../turnWaiting";

const THINKING_FALLBACK = <LegacyProviderActivity />;

export function ThinkingIndicator({
  provider,
  providerVersion,
  providerDigest,
  activityKey,
  sessionId,
  runningCommand,
}: {
  provider: string;
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
  activityKey: string;
  sessionId?: string | undefined;
  /** Tool call ID of the command this turn still has open. */
  runningCommand?: string | undefined;
}): React.JSX.Element {
  const agentName = providerPresentation(provider, providerVersion, providerDigest).agent;
  return (
    <Stack spacing={0.25} sx={{ alignSelf: "flex-start", px: TRANSCRIPT_LEADING.inset, minWidth: 0, maxWidth: "100%", "& [data-agent-waiting-label]": { pl: TRANSCRIPT_LEADING.textOffset } }}>
      <ProviderRuntimeSurface
        provider={provider}
        providerVersion={providerVersion}
        providerDigest={providerDigest}
        slot="loading"
        fallback={THINKING_FALLBACK}
      />
      {runningCommand !== undefined && sessionId !== undefined
        ? <RunningCommandCaption sessionId={sessionId} command={runningCommand} />
        : <WaitingElapsedCaption agentName={agentName} activityKey={activityKey} />}
    </Stack>
  );
}

function RunningCommandCaption({
  sessionId,
  command,
}: {
  sessionId: string;
  command: string;
}): React.JSX.Element {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = globalThis.setInterval(() => setNow(Date.now()), 1_000);
    return () => globalThis.clearInterval(timer);
  }, []);
  const startedAt = commandStartedAt(sessionId, command);
  return (
    <Typography data-agent-waiting-label variant="caption" color="text.secondary">
      {commandActivityLabel(startedAt === undefined ? undefined : now - startedAt)}
    </Typography>
  );
}

export function WaitingElapsedCaption({
  agentName,
  activityKey,
}: {
  agentName: string;
  activityKey: string;
}): React.JSX.Element {
  const startedAtRef = useRef(Date.now());
  const [elapsedSeconds, setElapsedSeconds] = useState(0);
  useEffect(() => {
    startedAtRef.current = Date.now();
    setElapsedSeconds(0);
    const timer = globalThis.setInterval(() => {
      setElapsedSeconds(Math.max(0, Math.floor((Date.now() - startedAtRef.current) / 1_000)));
    }, 1_000);
    return () => globalThis.clearInterval(timer);
  }, [activityKey]);
  return (
    <Typography data-agent-waiting-label variant="caption" color="text.secondary">
      {waitingActivityLabel(agentName, elapsedSeconds)}
    </Typography>
  );
}
