import { uiSize } from "./ui/tokens/designTokens";
import { cssTint, tokenVar, shadeVar } from "./ui/themes/variables";
import { useState } from "react";
import { Alert, Box, Button, CircularProgress, Paper, Stack, Typography } from "@mui/material";

import { ErrorOutline } from "@mui/icons-material";
import { SessionContinuedFrom } from "./SessionContextCue";
import { prettifyCrashDetail } from "./crashDetail";
import { reloadSession } from "./sessionReload";
import { SessionHandoffCancel } from "./SessionHandoffCancel";
import { bottomEdgeLoadingSx } from "./thoughtSurface";
import { usePreparingHandoffOperation } from "./useTranscriptAuxStore";

/** Startup status for a session whose first message is already on its way.
 *  The queued messages themselves live only in the Composer's Queue panel,
 *  which can edit, delete or send them; repeating them here showed the same
 *  text twice. A continuation whose first message still waits for its agent
 *  keeps the one action the panel cannot offer: taking the switch back.
 *  A `blocked` startup stopped before its first turn: the same page says why
 *  in place and offers Retry, and queued messages stay where they were. */
export function PreparingConversation({ sessionId, location, blocked }: {
  sessionId: string;
  location: string;
  blocked?: { detail: string | null } | undefined;
}): React.JSX.Element {
  const operation = usePreparingHandoffOperation(sessionId);
  return (
    <Stack
      data-conversation-empty-state={blocked ? "blocked" : "preparing"}
      spacing={2.5}
      sx={{
        flex: "1 1 0 !important",
        minHeight: 180,
        width: "100%",
        px: 2,
        py: 3,
        minWidth: 0,
        alignItems: "center",
        justifyContent: "safe center",
      }}
    >
      <Paper
        elevation={0}
        sx={(theme) => ({
          position: "relative",
          overflow: "hidden",
          width: "100%",
          maxWidth: blocked ? "28rem" : "24rem",
          px: 2.5,
          py: 2.5,
          borderRadius: "16px",
          border: 1,
          borderColor: blocked
            ? cssTint(tokenVar("status.error.solid"), theme.palette.mode === "dark" ? 0.36 : 0.24)
            : cssTint(tokenVar("text.primary"), theme.palette.mode === "dark" ? 0.1 : 0.08),
          bgcolor: theme.palette.background.paper,
          boxShadow: theme.palette.mode === "dark"
            ? `0 8px 28px ${cssTint(shadeVar(theme.palette.mode), 0.28)}, inset 0 1px 0 var(--cb-border-specular)`
            : `0 6px 24px ${cssTint(tokenVar("text.primary"), 0.05)}, 0 1px 3px ${cssTint(tokenVar("text.primary"), 0.04)}`,
          ...(!blocked && {
            "&::after": bottomEdgeLoadingSx(
              tokenVar("accent.solid"),
              tokenVar("accent.solidHover"),
              theme.palette.mode === "dark",
            ),
          }),
        })}
      >
        <Stack spacing={1.75} alignItems="center" sx={{ width: "100%", textAlign: "center", position: "relative", zIndex: 1 }}>
          {blocked ? (
            <BlockedStartup sessionId={sessionId} location={location} detail={blocked.detail} />
          ) : (
            <Stack role="status" spacing={1} alignItems="center">
              <Box
                aria-hidden
                sx={(theme) => ({
                  width: uiSize(38),
                  height: uiSize(38),
                  borderRadius: "11px",
                  display: "grid",
                  placeItems: "center",
                  bgcolor: cssTint(tokenVar("accent.solid"), theme.palette.mode === "dark" ? 0.16 : 0.1),
                })}
              >
                <CircularProgress size="1.1rem" thickness={3.8} sx={{ color: "primary.main" }} />
              </Box>
              <Typography sx={{ fontSize: "1rem", fontWeight: 600 }}>Preparing session</Typography>
              {location && (
                <Typography
                  variant="caption"
                  color="text.secondary"
                  sx={(theme) => ({
                    px: 1.1,
                    py: 0.3,
                    borderRadius: 999,
                    bgcolor: cssTint(tokenVar("text.primary"), theme.palette.mode === "dark" ? 0.075 : 0.05),
                  })}
                >
                  {location}
                </Typography>
              )}
            </Stack>
          )}
          <Box sx={{ width: "100%", display: "flex", justifyContent: "center" }}>
            <SessionContinuedFrom sessionId={sessionId} />
          </Box>
          {operation !== undefined && <SessionHandoffCancel sessionId={sessionId} operation={operation} />}
        </Stack>
      </Paper>
    </Stack>
  );
}

function BlockedStartup({ sessionId, location, detail }: {
  sessionId: string;
  location: string;
  detail: string | null;
}): React.JSX.Element {
  const [retrying, setRetrying] = useState(false);
  const [error, setError] = useState("");
  const retry = (): void => {
    setRetrying(true);
    setError("");
    void reloadSession(sessionId)
      .catch((failure: unknown) => setError(failure instanceof Error ? failure.message : "Retry did not start"))
      .finally(() => setRetrying(false));
  };
  return (
    <Stack role="alert" spacing={1} alignItems="center" sx={{ width: "100%" }}>
      <Stack direction="row" spacing={1} alignItems="center">
        <ErrorOutline fontSize="small" color="error" />
        <Typography sx={{ fontSize: "1rem", fontWeight: 600 }}>Session didn't start</Typography>
      </Stack>
      {location && <Typography variant="caption" color="text.secondary">{location}</Typography>}
      <Typography variant="body2" color="text.secondary" sx={{ overflowWrap: "anywhere" }}>
        {detail ? prettifyCrashDetail(detail) : "The agent stopped before its first turn."}
      </Typography>
      <Button data-session-start-retry variant="contained" size="small" disableElevation disabled={retrying} onClick={retry}>
        {retrying ? "Retrying…" : "Retry"}
      </Button>
      {error && <Alert severity="error" sx={{ width: "100%", textAlign: "left" }}>{error}</Alert>}
    </Stack>
  );
}
