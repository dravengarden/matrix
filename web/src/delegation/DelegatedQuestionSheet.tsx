import { Button, Stack, Typography } from "@mui/material";
import { useMemo } from "react";
import { ApprovalChoiceButtons } from "../ApprovalChoiceButtons";
import { UI_FONT_FAMILY } from "../ui";
import { elicitationOf, hasElicitationPayload } from "../elicitation";
import {
  elicitationChoiceOf,
  ElicitationFields,
  permissionFallbackChoices,
  useElicitationForm,
} from "../ElicitationFields";
import { haptic } from "../haptic";
import { usePermissionResponse } from "../permissionResponse";
import type { PeerWatchInput } from "../protocol";
import { Sheet } from "../Sheet";

export type QuestionInput = Extract<PeerWatchInput, { kind: "question" }>;

/** The executor's question, answered in place from the parent: the same form
 *  and choices as the child's own question card, sent to the child. It closes
 *  by itself once the child's watch row no longer lists the question. */
export function DelegatedQuestionSheet({
  input,
  task,
  onClose,
  onOpenTask,
}: {
  input: QuestionInput;
  task: string;
  onClose: () => void;
  onOpenTask: () => void;
}): React.JSX.Element {
  const toolCall = useMemo(
    () => (input.elicitation === undefined ? null : { _cowboy: { elicitation: input.elicitation } }),
    [input.elicitation],
  );
  const elicitation = useMemo(() => (toolCall ? elicitationOf(toolCall) : null), [toolCall]);
  const invalid = elicitation === null && toolCall !== null && hasElicitationPayload(toolCall);
  const response = usePermissionResponse(input.child, input.request_id);
  const respond = (optionId: string): void => {
    haptic();
    response.respond(optionId);
  };
  const form = useElicitationForm(input.child, input.request_id, elicitation, respond);
  const choices = elicitation
    ? form.choices
    : permissionFallbackChoices(
      input.options.map((option) => ({ optionId: option.id, name: option.label, kind: option.kind })),
      invalid,
      respond,
    );
  const busyChoice = elicitation ? elicitationChoiceOf(response.optionId) : response.optionId;
  return (
    <Sheet open onClose={onClose} title={`Question from ${task}`}>
      <Stack
        spacing={1.5}
        data-delegated-question={`${input.child}:${input.request_id}`}
        sx={{ pb: 1 }}
      >
        {elicitation ? (
          <ElicitationFields
            elicitation={elicitation}
            values={form.values}
            setValue={form.setValue}
            disabled={response.busy || form.closed}
            problem={form.problem}
            seenKey={`${input.child}:${input.request_id}`}
          />
        ) : (
          <Typography
            variant="body2"
            sx={{ fontFamily: UI_FONT_FAMILY.ui, whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}
          >
            {input.summary || input.title}
          </Typography>
        )}
        {choices.length > 0 ? (
          <ApprovalChoiceButtons choices={choices} busy={response.busy} busyChoice={busyChoice} />
        ) : (
          <Typography variant="body2" color="text.secondary">
            Answer this question in the task.
          </Typography>
        )}
        {response.notice && (
          <Typography
            role="alert"
            variant="body2"
            sx={{ color: response.phase === "unsent" ? "error.main" : "warning.main" }}
          >
            {response.notice}
          </Typography>
        )}
        <Button
          variant="text"
          onClick={onOpenTask}
          sx={{ alignSelf: "flex-start", textTransform: "none" }}
        >
          Open task
        </Button>
      </Stack>
    </Sheet>
  );
}
