import { Box } from "@mui/material";
import { ElicitationFields } from "../../ElicitationFields";
import { InstallRequestFacts } from "../../InstallRequestOverlay";
import { useInstallAnswer } from "../../installRequest";
import { ProviderIcon } from "../../ProviderIcon";
import { Text, WidgetChip, WidgetEvidence, UI_ICON, UI_SPACE, UI_WEIGHT, uiSize } from "../../ui";
import {
  DesktopApprovalDockView,
  type DesktopApprovalDockViewProps,
} from "../DesktopApprovalDockView";
import type { AttentionAnswers } from "./attentionAnswers";
import type {
  AttentionRequest,
  CallAttention,
  InstallAttention,
  PermissionAttention,
} from "./attentionRequests";
import {
  useDesktopCallApprovalController,
  useDesktopPermissionController,
} from "./useApprovalRequestController";

export interface DesktopAttentionRequestCardProps {
  request: AttentionRequest;
  answers: AttentionAnswers;
  waiting: number;
  position?: number | undefined;
  commandsActive: boolean;
  framing?: DesktopApprovalDockViewProps["framing"];
  openedOnPurpose?: boolean | undefined;
  hidden?: boolean | undefined;
  localLetters?: boolean | undefined;
  onLeave?: (() => void) | undefined;
  onOpenTask?: (() => void) | undefined;
}

export function AttentionProviderMark({ request }: { request: AttentionRequest }) {
  return request.owner.provider ? (
    <ProviderIcon
      provider={request.owner.provider}
      providerVersion={request.owner.providerVersion}
      providerDigest={request.owner.providerDigest}
      sx={{ fontSize: UI_ICON.xs, width: UI_ICON.xs, height: UI_ICON.xs, flexShrink: 0 }}
    />
  ) : null;
}

function commonProps(props: DesktopAttentionRequestCardProps) {
  const { request, waiting, position = 1 } = props;
  return {
    kind: request.kind,
    sessionId: request.owner.sessionId,
    promptKey: request.key,
    title: request.title,
    detail: request.owner.who,
    where: request.owner.where,
    waiting: waiting > 1 ? `${position} of ${waiting} waiting` : null,
    risk: request.risk,
    mark: <AttentionProviderMark request={request} />,
    commandsActive: props.commandsActive,
    framing: props.framing,
    openedOnPurpose: props.openedOnPurpose,
    hidden: props.hidden,
    localLetters: props.localLetters,
    onLeave: props.onLeave,
  };
}

function PermissionCard(
  props: DesktopAttentionRequestCardProps & { request: PermissionAttention },
) {
  const { request, answers } = props;
  const { item, owner } = request;
  const controller = useDesktopPermissionController(request, answers);
  return (
    <DesktopApprovalDockView
      {...commonProps(props)}
      approvalTarget={
        item.subagentId ? `subagent:${item.subagentId}` : `permission:${item.requestId}`
      }
      approvalRequest={`${item.requestId}:${item.seq}`}
      detail={item.subagent ? `${owner.who} · Asked by subagent ${item.subagent}` : owner.who}
      subject={item.elicitation ? undefined : request.subject}
      summary={item.elicitation || item.title === request.subject ? undefined : item.title}
      choices={controller.choices}
      {...controller.status}
      courseIndex={controller.courseIndex}
      onSendCourse={controller.onSendCourse}
      formFields={
        item.elicitation?.mode === "form" ? item.elicitation.fields.length > 0 : undefined
      }
    >
      {item.elicitation ? (
        <ElicitationFields
          desktop
          elicitation={item.elicitation}
          values={controller.form.values}
          setValue={controller.form.setValue}
          disabled={controller.status.busyId !== null}
          seenKey={request.key}
        />
      ) : controller.choices.length === 0 ? (
        <Box sx={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: uiSize(8) }}>
          <Text role="body">{request.subject}</Text>
          {props.onOpenTask ? (
            <WidgetChip onClick={props.onOpenTask}>Open task to answer</WidgetChip>
          ) : (
            <Text role="caption" tone="muted">
              The request's answer choices are not available here.
            </Text>
          )}
        </Box>
      ) : undefined}
    </DesktopApprovalDockView>
  );
}

function CallApprovalCard(props: DesktopAttentionRequestCardProps & { request: CallAttention }) {
  const controller = useDesktopCallApprovalController(props.request, props.answers);
  const { approval } = props.request;
  return (
    <DesktopApprovalDockView
      {...commonProps(props)}
      approvalTarget={`approval:${approval.request_ids?.join(",") ?? String(approval.prompt_revision ?? 0)}`}
      approvalRequest={`${approval.prompt_revision ?? 0}:${(approval.request_ids ?? []).join(",")}`}
      subject={props.request.subject}
      choices={controller.choices}
      {...controller.status}
      onSendCourse={controller.onSendCourse}
    >
      <Text role="caption" tone="secondary">
        {controller.reason} Calls use tokens.
      </Text>
      <WidgetEvidence>
        <Box
          component="ul"
          sx={{
            m: 0,
            p: 0,
            listStyle: "none",
            display: "flex",
            flexDirection: "column",
            gap: uiSize(UI_SPACE.xs),
          }}
        >
          {controller.items.map((item, index) => (
            <Box component="li" key={item.id ?? index} sx={{ minWidth: 0 }}>
              <Text role="caption" weight={UI_WEIGHT.strong} as="div">
                {item.agent}
              </Text>
              <Text
                role="caption"
                tone="secondary"
                as="div"
                sx={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}
              >
                {item.detail}
              </Text>
            </Box>
          ))}
          {controller.more > 0 ? (
            <Text role="caption" tone="muted">
              {controller.more} further calls in the presented batch
            </Text>
          ) : null}
        </Box>
      </WidgetEvidence>
    </DesktopApprovalDockView>
  );
}

function InstallCard(props: DesktopAttentionRequestCardProps & { request: InstallAttention }) {
  const { card, subject } = props.request;
  const { busy, failure, signIn, answer } = useInstallAnswer(card);
  return (
    <DesktopApprovalDockView
      {...commonProps(props)}
      approvalTarget={`install:${card.operation}`}
      approvalRequest={card.binding}
      subject={subject}
      choices={[
        {
          id: "install",
          kind: "install",
          label: "Install",
          primary: false,
          reject: false,
          run: () => answer(true),
        },
        {
          id: "refuse",
          kind: "reject_once",
          label: "Refuse",
          primary: false,
          reject: true,
          run: () => answer(false),
        },
      ]}
      busyId={busy}
      notice={failure}
      noticeTone="error"
    >
      <WidgetEvidence>
        <InstallRequestFacts card={card} signIn={signIn} />
      </WidgetEvidence>
    </DesktopApprovalDockView>
  );
}

export function DesktopAttentionRequestCard(props: DesktopAttentionRequestCardProps) {
  const request = props.request;
  if (request.kind === "call") return <CallApprovalCard {...props} request={request} />;
  if (request.kind === "install") return <InstallCard {...props} request={request} />;
  if (request.kind !== "unavailable") return <PermissionCard {...props} request={request} />;
  return (
    <DesktopApprovalDockView
      {...commonProps(props)}
      approvalTarget="unavailable"
      approvalRequest={request.key}
      choices={[]}
      busyId={null}
      notice={null}
      noticeTone="warning"
    >
      <Text role="caption">
        {request.count === 1 ? "A request is waiting" : `${request.count} requests are waiting`},
        but its answer details are not available here.
      </Text>
      {props.onOpenTask ? <WidgetChip onClick={props.onOpenTask}>Open session</WidgetChip> : null}
    </DesktopApprovalDockView>
  );
}
