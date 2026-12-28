import { courseKey, useCourseText } from "../courseDraft";
import { permissionVerdict } from "../permissionVerdict";
import { ScrollEdges } from "@cowboy/app-shell";
import { HelpOutlineRounded, WarningAmberRounded } from "@mui/icons-material";
import { Box, Button, Stack, Typography } from "@mui/material";
import { useEffect } from "react";
import { rpcErrorKind } from "../crashDetail";
import { TRANSCRIPT_INLINE_FOCUS_SURFACE_SX } from "../desktop/desktopFocusPrimitives";
import type { RenderItem } from "../derive";
import { reportClientLog } from "../observability";
import type { Status } from "../protocol";
import { PutBackButton } from "../PutBackButton";
import { glyphSize } from "../surface/desktopSize";
import { TRANSCRIPT_FIRST_LINE_GLYPH_SX, TRANSCRIPT_LEADING } from "./transcriptRowChrome";
import {
  BLOCKED_PROMPT_HINT,
  canContinueFailedTurn,
  isBlockedPrompt,
  isRefusedInput,
  REFUSED_INPUT_HINT,
  TURN_CONTINUATION_PROMPT,
  turnFailureTelemetry,
} from "../turnRecovery";

export function PermissionCard({
  item,
  sessionId,
}: {
  sessionId: string;
  item: Extract<RenderItem, { kind: "permission" }>;
}): React.JSX.Element {
  // The timeline keeps only a compact RECORD marker. The decision is taken in
  // the Conversation pane's approval dock on Desktop and in the Composer's
  // sticky PermissionOverlay on Mobile. Pending = an amber "Permission
  // requested · cmd" line; resolved = a subtle italic "Allowed/Rejected · cmd"
  // so a glaring card doesn't sit in the log forever.
  // One line either way: the full request is the card above the Composer (or
  // the Desktop dock), and the tool row above already names it. Repeating a
  // long question here showed the same text three times.
  const course = useCourseText(courseKey(sessionId, item.requestId + ":" + item.key));
  const question = item.requestKind === "question";
  if (item.resolved) {
    return (
      <Stack
        data-transcript-focus-surface="true"
        direction="column"
        spacing={1}
        alignItems="center"
        sx={{ alignSelf: "stretch", minWidth: 0, color: "text.secondary", ...TRANSCRIPT_INLINE_FOCUS_SURFACE_SX }}
      >
        <Typography variant="caption" noWrap sx={{ fontStyle: "italic", minWidth: 0 }}>
          {permissionVerdict(item, sessionId)} ·{" "}
          {item.subagent ? `${item.subagent}: ` : ""}
          {item.title}
        </Typography>
        {(item.answer || (item.endedUnanswered && item.questions)) && (
          <Typography variant="body2" sx={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere", userSelect: "text" }}>
            {item.answer || item.questions?.map(([, title]) => title).join("\n")}
          </Typography>
        )}
        {course && (
          <Typography variant="body2" sx={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere", userSelect: "text" }}>
            Follow-up kept on this device. Check delivery before sending again.{"\n"}{course}
          </Typography>
        )}
      </Stack>
    );
  }
  return (
    <Stack
      data-transcript-focus-surface="true"
      direction="row"
      alignItems="flex-start"
      sx={{
        alignSelf: "stretch",
        minWidth: 0,
        color: question ? "primary.main" : "warning.main",
        typography: "caption",
        gap: TRANSCRIPT_LEADING.gap,
        ...TRANSCRIPT_INLINE_FOCUS_SURFACE_SX,
      }}
    >
      <Box component="span" data-transcript-leading-glyph sx={TRANSCRIPT_FIRST_LINE_GLYPH_SX}>
        {question ? <HelpOutlineRounded /> : <WarningAmberRounded />}
      </Box>
      <Typography variant="caption" noWrap sx={{ fontWeight: 600, minWidth: 0 }}>
        {item.subagent ? `${item.subagent}: ` : ""}
        {question ? "Waiting for your answer" : `Permission requested · ${item.title}`}
      </Typography>
    </Stack>
  );
}

/** The turn died but the worker did not: state the recovery and offer it.
 *
 *  Typing the continuation by hand was the only way to resume, every time. The
 *  button sends the same thing the reader would have typed, plus the fact only
 *  Matrix knows — that the cut was the transport (turnRecovery.ts).
 *
 *  It also reports the failure once per card, because "this happens now and
 *  then" is not a number: the event is what will say whether this is worth
 *  automating, and for which Provider. */

export function TurnFailureRecoveryView({
  itemKey,
  detail,
  sessionId,
  status,
  provider,
  resume,
  onContinue,
}: {
  itemKey: string;
  detail: string | null;
  sessionId: string;
  status: Status;
  provider: string;
  /** Only a person starts this session again: the bar below has the button. */
  resume?: string | undefined;
  onContinue?: (sessionId: string, prompt: string) => void;
}): React.JSX.Element {
  const refusedInput = isRefusedInput(detail);
  const blocked = isBlockedPrompt(detail);
  const continuable =
    resume === undefined && !refusedInput && !blocked && canContinueFailedTurn(status);
  useEffect(() => {
    if (reportedTurnFailures.has(itemKey)) return;
    reportedTurnFailures.add(itemKey);
    reportClientLog(
      "warn",
      "turn_failure_surfaced",
      "A turn ended in a Provider failure",
      turnFailureTelemetry(provider, detail ? rpcErrorKind(detail) : null),
    );
  }, [detail, itemKey, provider]);
  return (
    <Stack direction="row" alignItems="center" spacing={0.75} sx={{ mt: 0.25, flexWrap: "wrap" }}>
      <Typography variant="caption" sx={{ color: "text.secondary" }}>
        {refusedInput
          ? REFUSED_INPUT_HINT
          : blocked
          ? BLOCKED_PROMPT_HINT
          : continuable
            ? "The session is still open where it stopped."
            : (resume ?? "Send a message to continue.")}
      </Typography>
      {continuable && (
        <Button
          size="small"
          variant="outlined"
          color="inherit"
          data-turn-failure-continue
          data-desktop-transcript-stop="action"
          onClick={(): void => {
            void onContinue?.(sessionId, TURN_CONTINUATION_PROMPT);
          }}
          sx={{ minHeight: 28, py: 0.1, px: 1, textTransform: "none" }}
        >
          Continue
        </Button>
      )}
      <PutBackButton sessionId={sessionId} failureKey={itemKey} primary={refusedInput || blocked} />
    </Stack>
  );
}

// One report per card, not per render: the transcript re-renders on every
// scroll threshold and the count would be meaningless.

export const reportedTurnFailures = new Set<string>();

export function ErrorDetails({ detail }: { detail: string }): React.JSX.Element {
  return (
    <Box component="details" sx={{ mt: 0.5, color: "text.secondary", fontSize: glyphSize(12) }}>
      <Box component="summary" sx={{ cursor: "pointer" }}>
        Details
      </Box>
      <Box
        component="pre"
        sx={{
          whiteSpace: "pre-wrap",
          overflowWrap: "anywhere",
          m: 0,
          mt: 0.5,
          maxHeight: "20vh",
          overflow: "auto",
        }}
      >
        {detail}
        <ScrollEdges />
      </Box>
    </Box>
  );
}
