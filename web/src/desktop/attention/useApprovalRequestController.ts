import {
  callApprovalDecisions,
  callApprovalReason,
  callApprovalPresetLabel,
} from "../../callApproval";
import { agentLabel } from "../../agentTools";
import { permissionFallbackChoices, useElicitationForm } from "../../ElicitationFields";
import type { DesktopApprovalDockChoice } from "../DesktopApprovalDockView";
import type { AttentionAnswers } from "./attentionAnswers";
import type { CallAttention, PermissionAttention } from "./attentionRequests";
import { useAttentionAnswerStatus } from "./useAttentionAnswers";

export function useDesktopPermissionController(
  request: PermissionAttention,
  answers: AttentionAnswers,
) {
  const item = request.item;
  const status = useAttentionAnswerStatus(answers, request.key);
  const respond = (optionId: string) => answers.answerPermission(request, optionId);
  const form = useElicitationForm(
    request.owner.sessionId,
    item.requestId,
    item.elicitation,
    respond,
    item.seq,
  );
  const raw = item.elicitation
    ? form.choices
    : permissionFallbackChoices(item.options, item.invalidElicitation, respond);
  const course =
    item.requestKind === "permission" && !item.invalidElicitation && !item.elicitation
      ? (item.options.find((option) => option.kind.toLowerCase() === "change_course") ??
        item.options.find((option) => option.kind.toLowerCase() === "reject_once"))
      : undefined;
  const firstAllow =
    raw.find(
      (choice) =>
        !choice.reject &&
        item.options.some(
          (option) => option.optionId === choice.id && option.kind.toLowerCase() === "allow_once",
        ),
    )?.id ?? raw.find((choice) => !choice.reject)?.id;
  const choices: DesktopApprovalDockChoice[] = raw.flatMap((choice) => {
    const kind =
      item.elicitation || item.invalidElicitation
        ? choice.reject
          ? "reject_once"
          : "allow_once"
        : (item.options.find((option) => option.optionId === choice.id)?.kind ?? "unknown");
    if (course && kind.toLowerCase() === "change_course") return [];
    return [
      {
        ...choice,
        kind: kind.toLowerCase(),
        primary: !choice.reject && choice.id === firstAllow,
      },
    ];
  });
  return {
    status,
    form,
    choices,
    courseIndex:
      course?.kind.toLowerCase() === "change_course" ? item.options.indexOf(course) : undefined,
    onSendCourse: course
      ? (text: string) => answers.answerPermission(request, course.optionId, text)
      : undefined,
  };
}

export function useDesktopCallApprovalController(
  request: CallAttention,
  answers: AttentionAnswers,
) {
  const status = useAttentionAnswerStatus(answers, request.key);
  const { approval } = request;
  const choices: DesktopApprovalDockChoice[] = callApprovalDecisions(approval).map((decision) => ({
    id: decision,
    kind:
      decision === "once" ? "allow_once" : decision === "session" ? "allow_always" : "reject_once",
    primary: decision === "once",
    reject: decision === "decline",
    label:
      decision === "once"
        ? approval.requests === 1
          ? "Allow once"
          : "Allow these calls"
        : decision === "session"
          ? "Allow for this session"
          : approval.reason === "launch_waiting"
            ? "Cancel"
            : "Decline",
    run: () => answers.answerCall(request, decision),
  }));
  return {
    status,
    choices,
    reason: callApprovalReason(approval),
    items: approval.items.map((item) => ({
      agent: [agentLabel(item.agent), callApprovalPresetLabel(item.preset)]
        .filter(Boolean)
        .join(" · "),
      detail: `${String(item.purpose).replaceAll("_", " ")} · ${item.summary}`,
      id: item.approval_request_id,
    })),
    more: Math.max(0, approval.requests - approval.items.length),
    onSendCourse: (text: string) => answers.answerCall(request, "decline", text),
  };
}
