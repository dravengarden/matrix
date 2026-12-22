import { Box } from "@mui/material";
import { useState } from "react";
import { Text, uiSize } from "../../ui";
import { DesktopAttentionRequestCard } from "./DesktopAttentionRequestCard";
import { useDesktopDelegatedQuestionsController } from "./useDesktopDelegatedQuestionsController";

export function DesktopDelegatedQuestions({
  sessionId,
  active = true,
  onOpenTask,
}: {
  sessionId: string;
  /** Set only while Run Config Context is actually visible. */
  active?: boolean;
  onOpenTask?: ((childId: string) => void) | undefined;
}) {
  return active ? <ConnectedQuestions sessionId={sessionId} onOpenTask={onOpenTask} /> : null;
}

function ConnectedQuestions({
  sessionId,
  onOpenTask,
}: {
  sessionId: string;
  onOpenTask?: ((childId: string) => void) | undefined;
}) {
  const controller = useDesktopDelegatedQuestionsController(sessionId);
  // A question that joins while Context is open was not asked for.
  const [opened] = useState(() => new Set(controller.rows.map(({ request }) => request.key)));
  if (controller.count === 0) return null;
  return (
    <Box
      data-ui-delegated-inputs-section=""
      sx={{
        display: "flex",
        flexDirection: "column",
        gap: uiSize(6),
        minWidth: 0,
        "& [data-desktop-approval-framing='context']": { p: 0 },
      }}
    >
      <Text role="overline" tone="warning">
        Children waiting on you · {controller.count}
      </Text>
      {controller.rows.map(({ request, answers }, index) => (
        <Box key={request.key} data-ui-delegated-input={request.identity}>
          <DesktopAttentionRequestCard
            request={request}
            answers={answers}
            waiting={controller.count}
            position={index + 1}
            framing="context"
            openedOnPurpose={opened.has(request.key)}
            localLetters
            commandsActive={false}
            onOpenTask={() => (onOpenTask ?? controller.openTask)(request.owner.sessionId)}
          />
        </Box>
      ))}
    </Box>
  );
}
