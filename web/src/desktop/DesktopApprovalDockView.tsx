import { courseKey } from "../courseDraft";
import { Box } from "@mui/material";
import { ScrollEdges } from "@cowboy/app-shell";
import { KeyboardRounded } from "@mui/icons-material";
import { type ReactNode, useRef } from "react";
import {
  ChromeAction,
  KeyLayerGate,
  KeyScope,
  Notice,
  Text,
  WidgetFrame,
  WidgetHeader,
  UI_BORDER,
  UI_FONT_FAMILY,
  UI_HIT_TARGET,
  UI_SPACE,
  UI_TYPE,
  UI_FOCUS,
  uiFocusRegionSx,
  uiSize,
  useUiTokens,
} from "../ui";
import { useArrivalPressGuard } from "../arrivalPressGuard";
import { type DesktopApprovalChoice } from "./DesktopApprovalCommands";
import {
  ApprovalChoiceButton,
  ApprovalEvidence,
  ApprovalMetadata,
  ApprovalUnfold,
  ChangeCourseField,
} from "./attention/ApprovalCardParts";
import { RequestKindGlyph, approvalRiskLabel } from "./attention/RequestKindGlyph";
import { type ApprovalRisk, classifyApprovalRisk } from "./attention/approvalRisk";
import {
  useApprovalCardController,
  useCompactApprovalRow,
} from "./attention/useApprovalCardController";
import { useAttentionLayerLive } from "./attention/useAttentionLayerLive";
import { useWidgetFormKeys, WIDGET_FORM_CLAIMS } from "./commands/widgetFormKeys";

export interface DesktopApprovalDockChoice extends DesktopApprovalChoice {
  id: string;
  reject: boolean;
  primary: boolean;
}

export interface DesktopApprovalDockViewProps {
  kind: "permission" | "call" | "question" | "unavailable";
  sessionId: string;
  approvalTarget: string;
  approvalRequest: string;
  region?: string | undefined;
  promptKey: string;
  /** Legacy callers can supply the previous tone/icon; risk drives v4. */
  tone?: "warning" | "primary" | undefined;
  icon?: ReactNode;
  mark?: ReactNode;
  title: string;
  detail: string | null;
  where?: string | undefined;
  waiting?: string | null | undefined;
  summary?: string | undefined;
  subject?: string | undefined;
  risk?: ApprovalRisk | undefined;
  choices: readonly DesktopApprovalDockChoice[];
  busyId: string | null;
  notice: string | null;
  noticeTone: "error" | "warning";
  children?: ReactNode;
  /** Full card in Peek (and non-shell forms). */
  framing?: "dock" | "peek" | "context" | undefined;
  /** The person opened this card. A dock card never is: it appears by itself. */
  openedOnPurpose?: boolean | undefined;
  /** The one surface whose letters are actually registered in the hub. */
  commandsActive?: boolean | undefined;
  /** The banner keeps a request's controller mounted before opening Peek. */
  hidden?: boolean | undefined;
  /** Run Config Context: letters are local to the focused question, not a
   * second globally registered Answer group under an exclusive modal. */
  localLetters?: boolean | undefined;
  /** Undefined for non-forms; false for a form that has no editable fields. */
  formFields?: boolean | undefined;
  onLeave?: (() => void) | undefined;
  courseIndex?: number | undefined;
  onSendCourse?: ((text: string) => void) | undefined;
}

function ApprovalFooter({
  choices,
  paths,
  busyId,
  keysLive,
  compact,
  localLetters,
  formFields,
}: {
  choices: readonly DesktopApprovalDockChoice[];
  paths: readonly (string | null)[];
  busyId: string | null;
  keysLive: boolean;
  compact: boolean;
  localLetters: boolean;
  formFields: boolean;
}) {
  const slots = choices.map((choice, index) => ({
    choice,
    button: (
      <ApprovalChoiceButton
        key={choice.id}
        choice={choice}
        index={index}
        path={paths[index] ?? null}
        available={keysLive}
        busyId={busyId}
        localLetters={localLetters}
        formFields={formFields}
      />
    ),
  }));
  if (!slots.length) return null;
  return (
    <Box
      sx={{
        display: "flex",
        alignItems: "center",
        gap: uiSize(UI_SPACE.xs),
        flexWrap: compact ? "nowrap" : "wrap",
        flexShrink: 0,
        minWidth: 0,
        ...(compact ? {} : { borderTop: UI_BORDER.subtle, pt: uiSize(UI_SPACE.sm) }),
      }}
    >
      {slots.filter(({ choice }) => !choice.reject && choice.primary).map(({ button }) => button)}
      {slots.filter(({ choice }) => !choice.reject && !choice.primary).map(({ button }) => button)}
      {!compact && slots.some(({ choice }) => choice.reject) ? <Box sx={{ flex: 1 }} /> : null}
      {slots.filter(({ choice }) => choice.reject).map(({ button }) => button)}
    </Box>
  );
}

/** Shared card for the pane, Peek and Run Configuration Context. */
export function DesktopApprovalDockView(
  props: DesktopApprovalDockViewProps,
): React.JSX.Element | null {
  const risk = props.risk ?? classifyApprovalRisk(props.subject ?? "");
  const full = props.framing === "peek" || props.framing === "context";
  const canCompact =
    !!props.subject && ((props.kind === "permission" && !props.children) || props.kind === "call");
  const formFields = props.kind === "question" && props.formFields === true;
  const busy = props.busyId !== null;
  const card = useRef<HTMLDivElement>(null);
  const focusForm = () => {
    const target = card.current?.querySelector<HTMLElement>(
      "[data-desktop-focus-default]:not(:disabled)",
    );
    target?.focus({ preventScroll: true });
    target?.scrollIntoView({ block: "nearest" });
  };
  const controls = useApprovalCardController({
    promptKey: props.promptKey,
    choices: props.choices,
    risk,
    busy,
    hidden: props.hidden === true,
    full,
    commandsActive: props.commandsActive !== false,
    localLetters: props.localLetters === true,
    canCompact,
    onSendCourse: props.onSendCourse,
    courseIndex: props.courseIndex,
    formFields,
    focusForm,
  });
  const compactCandidate =
    !full &&
    canCompact &&
    risk === "read" &&
    !controls.expanded &&
    props.notice === null &&
    !props.hidden;
  const layout = useCompactApprovalRow(
    compactCandidate,
    JSON.stringify(controls.choiceRows.map((c) => c.label)),
  );
  const layerLive = useAttentionLayerLive(layout.frame);
  const onFormKeyDown = useWidgetFormKeys({
    onLeave: props.onLeave,
    onSubmit: () => {
      if (
        props.kind !== "question" ||
        props.formFields === undefined ||
        busy ||
        controls.courseOpen
      )
        return false;
      const submit = props.choices.find((choice) => choice.id === "accept");
      if (!submit || submit.disabled) return false;
      submit.run();
      return true;
    },
  });
  if (props.hidden) return null;
  const mark = props.mark ?? props.icon;
  const footer = (
    <ApprovalFooter
      choices={controls.choiceRows}
      paths={controls.paths}
      busyId={props.busyId}
      keysLive={controls.keysLive}
      compact={layout.compact}
      localLetters={props.localLetters === true}
      formFields={formFields}
    />
  );
  const toggle =
    !props.localLetters && controls.canExpand ? (
      <ApprovalUnfold
        expanded={!layout.compact}
        available={controls.keysLive}
        disabled={busy}
        onToggle={controls.toggle}
      />
    ) : null;
  const formChip =
    formFields && props.commandsActive !== false && !props.localLetters ? (
      <Box data-desktop-claims="Space">
        <ChromeAction
          label="Answer in the form"
          icon={<KeyboardRounded />}
          shortcut="␣AF"
          appearance="ghost"
          disabled={busy || controls.courseOpen}
          inScope={controls.keysLive}
          onClick={focusForm}
        />
      </Box>
    ) : null;
  return (
    <KeyLayerGate live={layerLive}>
      <KeyScope focused={controls.keysLive}>
        <ApprovalDockFrame
          props={props}
          risk={risk}
          layout={layout}
          card={card}
          controls={controls}
          onKeyDown={(event) => {
            onFormKeyDown(event);
            controls.onLocalKeyDown(event);
          }}
        >
          {layout.compact ? (
            <CompactApprovalContent
              kind={props.kind}
              risk={risk}
              mark={mark}
              subject={props.subject}
              subjectRef={layout.subject}
              waiting={props.waiting}
              toggle={toggle}
              footer={footer}
            />
          ) : (
            <>
              <ApprovalCardBody
                props={props}
                risk={risk}
                mark={mark}
                footer={footer}
                controls={controls}
                trailing={
                  formChip || toggle ? (
                    <>
                      {formChip}
                      {toggle}
                    </>
                  ) : undefined
                }
              />
            </>
          )}
        </ApprovalDockFrame>
      </KeyScope>
    </KeyLayerGate>
  );
}

function ApprovalCardBody({
  props,
  risk,
  mark,
  footer,
  controls,
  trailing,
}: {
  props: DesktopApprovalDockViewProps;
  risk: ApprovalRisk;
  mark?: ReactNode;
  footer: ReactNode;
  controls: ReturnType<typeof useApprovalCardController>;
  trailing: ReactNode;
}) {
  return (
    <>
      <ApprovalCardHeader {...props} risk={risk} mark={mark} trailing={trailing} />
      {props.children ??
        (props.subject ? (
          <ApprovalEvidence subject={props.subject} shell={props.kind === "permission"} />
        ) : null)}
      {controls.courseOpen && props.onSendCourse ? (
        <ChangeCourseField
          draftKey={props.kind === "permission" ? courseKey(props.sessionId, props.approvalRequest) : undefined}
          busy={props.busyId !== null}
          onSend={props.onSendCourse}
          onBack={controls.closeCourse}
        />
      ) : (
        footer
      )}
      {props.notice ? (
        <Notice compact tone={props.noticeTone}>
          {props.notice}
        </Notice>
      ) : null}
      <ScrollEdges />
    </>
  );
}

function ApprovalDockFrame({
  props,
  risk,
  layout,
  card,
  controls,
  onKeyDown,
  children,
}: {
  props: DesktopApprovalDockViewProps;
  risk: ApprovalRisk;
  layout: ReturnType<typeof useCompactApprovalRow>;
  card: React.RefObject<HTMLDivElement | null>;
  controls: ReturnType<typeof useApprovalCardController>;
  onKeyDown: React.KeyboardEventHandler<HTMLElement>;
  children: ReactNode;
}) {
  const full = props.framing === "peek" || props.framing === "context";
  const onPurpose = props.openedOnPurpose ?? full;
  const pressGuard = useArrivalPressGuard(onPurpose ? null : props.promptKey);
  return (
    <Box
      ref={layout.frame}
      data-desktop-approval-framing={props.framing ?? "dock"}
      {...pressGuard}
      sx={{
        flexShrink: 0,
        minWidth: 0,
        px: uiSize(UI_SPACE.sm),
        pb: uiSize(UI_SPACE.sm),
        pt: uiSize(full ? 0 : UI_SPACE.xs),
      }}
    >
      <WidgetFrame
        variant="request"
        ref={layout.compact ? layout.row : card}
        role="group"
        aria-label={props.title}
        data-desktop-approval-dock={props.kind}
        data-desktop-approval-risk={risk}
        data-desktop-approval-layout={layout.compact ? "row" : "card"}
        data-approval-session={props.sessionId}
        data-approval-target={props.approvalTarget}
        data-approval-request={props.approvalRequest}
        data-desktop-attention-request-key={props.promptKey}
        data-desktop-region={props.region ?? "conversation.approval"}
        data-desktop-keys="own"
        data-desktop-claims={WIDGET_FORM_CLAIMS}
        tabIndex={-1}
        {...controls.focusProps}
        onKeyDown={onKeyDown}
        sx={{
          outline: "none",
          transition: UI_FOCUS.transition,
          maxWidth: props.framing === "context" ? "100%" : uiSize(760),
          "&:focus-within:not([data-desktop-focused='true'])": uiFocusRegionSx(),
          ...(layout.compact
            ? {
                flexDirection: "row",
                alignItems: "center",
                minHeight: uiSize(UI_HIT_TARGET.row),
                py: 0,
                overflow: "hidden",
                gap: uiSize(6),
              }
            : {
                maxHeight: "min(58vh, 520px)",
                overflowY: "auto",
                // Only a marked body (a long form) shrinks and scrolls inside
                // the bound; header, evidence and the action bar keep their size.
                "& > :not([data-widget-scroll-body])": { flexShrink: 0 },
              }),
        }}
      >
        {children}
      </WidgetFrame>
    </Box>
  );
}

function CompactApprovalContent({
  kind,
  risk,
  mark,
  subject,
  subjectRef,
  waiting,
  toggle,
  footer,
}: {
  kind: DesktopApprovalDockViewProps["kind"];
  risk: ApprovalRisk;
  mark?: ReactNode;
  subject?: string | undefined;
  subjectRef: React.RefObject<HTMLSpanElement | null>;
  waiting?: string | null | undefined;
  toggle: ReactNode;
  footer: ReactNode;
}) {
  const tokens = useUiTokens();
  return (
    <>
      <RequestKindGlyph kind={kind} risk={risk} />
      {mark}
      <Box
        component="span"
        ref={subjectRef}
        data-desktop-approval-subject=""
        title={subject}
        sx={{
          flex: 1,
          minWidth: 0,
          overflow: "hidden",
          textOverflow: "ellipsis",
          whiteSpace: "nowrap",
          fontFamily: kind === "permission" ? UI_FONT_FAMILY.mono : UI_FONT_FAMILY.ui,
          fontSize: UI_TYPE.md,
          color: tokens.text.primary,
        }}
      >
        {subject?.replace(/\s+/g, " ")}
      </Box>
      {waiting ? (
        <Text role="micro" tone="muted" sx={{ flexShrink: 0 }}>
          <span data-desktop-approval-waiting="">{waiting}</span>
        </Text>
      ) : null}
      {toggle}
      {footer}
    </>
  );
}

function ApprovalCardHeader({
  kind,
  title,
  summary,
  detail,
  mark,
  where,
  waiting,
  risk,
  trailing,
}: DesktopApprovalDockViewProps & { risk: ApprovalRisk; trailing: ReactNode }) {
  return (
    <WidgetHeader
      glyph={<RequestKindGlyph kind={kind} risk={risk} />}
      title={
        kind === "question"
          ? "Answer needed"
          : kind === "unavailable"
            ? "Input needed"
            : summary || title
      }
      identity={
        <ApprovalMetadata
          mark={mark}
          detail={detail}
          where={where}
          waiting={waiting}
          riskLabel={kind === "permission" || kind === "call" ? approvalRiskLabel(risk) : undefined}
        />
      }
      trailing={trailing}
    />
  );
}
