import { questionKey, restoreQuestion, saveQuestion } from "./questionDraft";
import { ScrollEdges } from "@cowboy/app-shell";
import { type Ref, useCallback, useEffect, useState } from "react";
import { Box, Button, Typography } from "@mui/material";
import { EditNoteOutlined, OpenInNew, TimerOutlined } from "@mui/icons-material";
import {
  OptionList,
  Text,
  WidgetChip,
  WidgetField,
  UI_FONT_FAMILY,
  UI_ICON,
  UI_SPACE,
  UI_TOUCH_TARGET,
  UI_WEIGHT,
  uiSize,
  useUiTokens,
  type WidgetOption,
} from "./ui";
import { handleOptionListKey } from "./desktop/commands/widgetFormKeys";
import {
  asksSecret,
  autoResolutionSecondsLeft,
  type Elicitation,
  ELICITATION_ACCEPT,
  ELICITATION_DECLINE,
  elicitationAnswer,
  elicitationComplete,
  type ElicitationField,
  formatCountdown,
  type ElicitationValue,
  type ElicitationValues,
  initialElicitationValues,
  joinedAnswerProblem,
} from "./elicitation";

export interface ElicitationChoiceButton {
  /** The option id this button answers with; the form's is computed. */
  id: string;
  label: string;
  reject: boolean;
  disabled: boolean;
  run: () => void;
}

/** Form state for one elicitation, and the Submit/Decline (or Done/Decline)
 *  choices each approval surface draws with its own buttons. Surfaces are
 *  reused across requests, so the answers reset when the request changes. */
export function useElicitationForm(
  sessionId: string,
  requestId: string,
  elicitation: Elicitation | null,
  respond: (optionId: string) => void,
  sequence?: number,
): {
  values: ElicitationValues;
  setValue: (id: string, value: ElicitationValue) => void;
  choices: ElicitationChoiceButton[];
  /** Why this form cannot be submitted here. */
  problem: string | null;
  /** The form takes no input at all. */
  closed: boolean;
} {
  const fields = elicitation?.mode === "form" ? elicitation.fields : [];
  const key = questionKey(sessionId, requestId, sequence, fields);
  const identity = key ?? JSON.stringify([sessionId, requestId, sequence]);
  const initial = () => ({ ...initialElicitationValues(fields), ...restoreQuestion(key, fields) });
  const [state, setState] = useState(() => ({ identity, values: initial() }));
  const values = state.identity === identity ? state.values : initial();
  const setValue = useCallback(
    (id: string, value: ElicitationValue): void => {
      const next = { ...values, [id]: value };
      saveQuestion(key, next);
      setState({ identity, values: next });
    },
    [identity, key, values],
  );
  if (!elicitation) return { values, setValue, choices: [], problem: null, closed: false };
  const problem = joinedAnswerProblem(sessionId, fields, values);
  const complete = problem === null && elicitationComplete(fields, values);
  const choices: ElicitationChoiceButton[] = [
    {
      id: ELICITATION_ACCEPT,
      label: elicitation.mode === "url" ? "Done" : "Submit",
      reject: false,
      disabled: !complete,
      run: () => {
        if (!complete) return;
        respond(
          elicitation.mode === "url" ? ELICITATION_ACCEPT : elicitationAnswer(fields, values),
        );
      },
    },
    {
      id: ELICITATION_DECLINE,
      label: "Decline",
      reject: true,
      disabled: false,
      run: () => respond(ELICITATION_DECLINE),
    },
  ];
  return { values, setValue, choices, problem, closed: asksSecret(sessionId, fields) };
}

/** Choices for a non-elicitation permission or an invalid/unrenderable
 *  elicitation (which exposes only Decline, never raw Submit/accept). */
export function permissionFallbackChoices(
  options: readonly { optionId: string; name: string; kind: string }[],
  invalidElicitation: boolean | undefined,
  respond: (optionId: string) => void,
): ElicitationChoiceButton[] {
  if (invalidElicitation) {
    const decline = options.find((o) => o.kind.toLowerCase().startsWith("reject"));
    const id = decline?.optionId ?? ELICITATION_DECLINE;
    return [
      {
        id,
        label: decline?.name ?? "Decline",
        reject: true,
        disabled: false,
        run: () => respond(id),
      },
    ];
  }
  return options.map((option) => ({
    id: option.optionId,
    label: option.name,
    reject: option.kind.toLowerCase().startsWith("reject"),
    disabled: false,
    run: () => respond(option.optionId),
  }));
}

/** The answer an approval surface marks busy: a form answer carries content
 *  after the `accept` option id. */
export function elicitationChoiceOf(optionId: string | null): string | null {
  if (optionId === null) return null;
  return optionId.startsWith(`${ELICITATION_ACCEPT}:`) ? ELICITATION_ACCEPT : optionId;
}

function RequiredMark() {
  const tokens = useUiTokens();
  return (
    <Box component="span" aria-hidden sx={{ color: tokens.tones.error.fg, ml: uiSize(2) }}>
      *
    </Box>
  );
}

function RequiredTitle({ field }: { field: ElicitationField }) {
  return (
    <>
      {field.title}
      {field.required ? <RequiredMark /> : null}
    </>
  );
}

function FieldHeading({ field }: { field: ElicitationField }) {
  return (
    <Box sx={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
      <Text role="caption" weight={UI_WEIGHT.strong}>
        <RequiredTitle field={field} />
      </Text>
      {field.description ? (
        <Text role="caption" tone="muted">
          {field.description}
        </Text>
      ) : null}
    </Box>
  );
}

/** When this client first saw each auto-resolving request. The worker sends
 *  no timestamp, so a reload restarts the count from the reload; the agent's
 *  own timer is authoritative and its resolution removes the form. */
const firstSeenAt = new Map<string, number>();
const FIRST_SEEN_LIMIT = 256;

function firstSeen(key: string, now: number): number {
  const known = firstSeenAt.get(key);
  if (known !== undefined) return known;
  if (firstSeenAt.size >= FIRST_SEEN_LIMIT) {
    const oldest = firstSeenAt.keys().next().value;
    if (oldest !== undefined) firstSeenAt.delete(oldest);
  }
  firstSeenAt.set(key, now);
  return now;
}

/** "Continues without your answer in 42s": the agent answers on its own. */
function AutoResolutionCountdown({
  seenKey,
  autoResolutionMs,
}: {
  seenKey: string;
  autoResolutionMs: number;
}): React.JSX.Element {
  const [now, setNow] = useState(() => Date.now());
  const since = firstSeen(seenKey, now);
  const left = autoResolutionSecondsLeft(autoResolutionMs, since, now);
  const due = left === 0;
  useEffect(() => {
    if (due) return undefined;
    const timer = globalThis.setInterval(() => setNow(Date.now()), 1000);
    return (): void => globalThis.clearInterval(timer);
  }, [due]);
  return (
    <Box
      role="timer"
      data-elicitation-countdown={left}
      sx={{ display: "flex", alignItems: "center", gap: uiSize(UI_SPACE.xs) }}
    >
      <Text
        role="caption"
        tone={left <= 10 ? "warning" : "muted"}
        sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(UI_SPACE.xs) }}
      >
        <TimerOutlined sx={{ fontSize: UI_ICON.xs }} />
        {due
          ? "Continuing without your answer…"
          : `Continues without your answer in ${formatCountdown(left)}`}
      </Text>
    </Box>
  );
}

type FieldProps = {
  field: ElicitationField;
  value: ElicitationValue | undefined;
  disabled: boolean;
  desktop: boolean;
  focusDefault?: boolean | undefined;
  onChange: (value: ElicitationValue) => void;
};

function TextAnswer({
  field,
  value,
  disabled,
  desktop,
  focusDefault,
  onChange,
  note = false,
}: FieldProps & { note?: boolean }) {
  return (
    <WidgetField
      density={desktop ? "compact" : "touch"}
      ariaLabel={field.title}
      disabled={disabled}
      value={typeof value === "string" ? value : ""}
      onChange={(event) => onChange(event.target.value)}
      type={
        field.secret
          ? "password"
          : field.kind === "number" || field.kind === "integer"
            ? "number"
            : "text"
      }
      multiline={field.kind === "text" && !field.secret}
      minRows={1}
      maxRows={note ? 4 : 6}
      placeholder={note ? [field.title, field.description].filter(Boolean).join(" — ") : undefined}
      // A note has no heading, so a required one carries its mark itself.
      endAdornment={note && field.required ? <RequiredMark /> : undefined}
      inputProps={{
        ...(field.required ? { "aria-required": true } : {}),
        ...(desktop ? { "data-desktop-vim": "off" } : {}),
        ...(focusDefault ? { "data-desktop-focus-default": "" } : {}),
      }}
    />
  );
}

function NoteRow(props: FieldProps) {
  const tokens = useUiTokens();
  const { desktop } = props;
  return (
    <Box
      data-widget-note-row=""
      sx={{
        display: "grid",
        gridTemplateColumns: `${desktop ? UI_ICON.sm : "18px"} minmax(0, 1fr)`,
        alignItems: "start",
        gap: desktop ? uiSize(UI_SPACE.sm) : "10px",
        px: desktop ? uiSize(6) : "12px",
        py: desktop ? uiSize(2) : "4px",
        border: "1px solid transparent",
      }}
    >
      <EditNoteOutlined
        aria-hidden
        sx={{ fontSize: desktop ? UI_ICON.sm : "18px", mt: uiSize(6), color: tokens.text.muted }}
      />
      <TextAnswer {...props} note />
    </Box>
  );
}

function ChoiceAnswer({
  field,
  value,
  disabled,
  desktop,
  focusDefault,
  onChange,
  after,
}: FieldProps & { after?: React.ReactNode }) {
  const options: WidgetOption[] =
    field.kind === "boolean"
      ? [
          {
            value: "yes",
            title: <RequiredTitle field={field} />,
            description: field.description,
            data: { "data-elicitation-choice": "" },
          },
        ]
      : field.choices.map((choice) => ({
          value: choice.value,
          title: choice.title,
          description: choice.description,
          preview: choice.preview,
          data: { "data-elicitation-choice": "" },
        }));
  const picked =
    field.kind === "boolean"
      ? value === true
        ? ["yes"]
        : []
      : Array.isArray(value)
        ? value
        : typeof value === "string"
          ? [value]
          : [];
  const toggle = (id: string) => {
    if (disabled) return;
    if (field.kind === "boolean") onChange(value !== true);
    else if (field.kind === "multi")
      onChange(picked.includes(id) ? picked.filter((item) => item !== id) : [...picked, id]);
    else onChange(id);
  };
  const selectionTarget = options.find((option) => picked.includes(option.value)) ?? options[0];
  return (
    <OptionList
      ariaLabel={field.title}
      options={options}
      selected={picked}
      multiple={field.kind !== "single"}
      disabled={disabled}
      density={desktop ? "compact" : "touch"}
      focusDefault={focusDefault ? selectionTarget?.value : undefined}
      after={after}
      onToggle={toggle}
      onKeyDown={(event) => {
        if (
          handleOptionListKey(event.nativeEvent, event.currentTarget, {
            onPick: (index) => {
              const option = options[index];
              if (option) toggle(option.value);
            },
          })
        ) {
          event.preventDefault();
          event.stopPropagation();
        }
      }}
    />
  );
}

function isChoice(field: ElicitationField): boolean {
  return field.kind === "single" || field.kind === "multi" || field.kind === "boolean";
}

function fieldAnswered(field: ElicitationField, values: ElicitationValues): boolean {
  // Reuse the encoding's validity test even for optional fields. An empty
  // optional answer is submit-valid, but still has no chosen value.
  return elicitationComplete([{ ...field, required: true }], values);
}

function FormFields({
  fields,
  values,
  setValue,
  disabled,
  desktop,
}: {
  fields: readonly ElicitationField[];
  values: ElicitationValues;
  setValue: (id: string, value: ElicitationValue) => void;
  disabled: boolean;
  desktop: boolean;
}) {
  const questionIds = new Set(fields.filter(isChoice).map((field) => field.id));
  const isNote = (field: ElicitationField) =>
    field.noteFor !== null && field.noteFor !== field.id && questionIds.has(field.noteFor);
  const shown = fields.filter((field) => !isNote(field));
  const target = shown.find((field) => !fieldAnswered(field, values)) ?? shown[0];
  const propsFor = (field: ElicitationField): FieldProps => ({
    field,
    value: Object.hasOwn(values, field.id) ? values[field.id] : undefined,
    disabled,
    desktop,
    focusDefault: desktop && !disabled && target?.id === field.id,
    onChange: (value) => setValue(field.id, value),
  });
  return (
    <>
      {shown.map((field) => (
        <Box
          key={field.id}
          data-widget-question-answered={String(fieldAnswered(field, values))}
          sx={{ display: "flex", flexDirection: "column", gap: uiSize(UI_SPACE.xs), minWidth: 0 }}
        >
          {field.kind !== "boolean" ? <FieldHeading field={field} /> : null}
          {isChoice(field) ? (
            <ChoiceAnswer
              {...propsFor(field)}
              after={fields
                .filter((note) => isNote(note) && note.noteFor === field.id)
                .map((note) => <NoteRow key={note.id} {...propsFor(note)} />)}
            />
          ) : (
            <TextAnswer {...propsFor(field)} />
          )}
        </Box>
      ))}
    </>
  );
}

function UrlAnswer({ url, desktop }: { url: string; desktop: boolean }) {
  const link = { href: url, target: "_blank", rel: "noopener noreferrer" };
  return (
    <Box
      sx={{
        display: "flex",
        flexDirection: "column",
        alignItems: "flex-start",
        gap: uiSize(UI_SPACE.xs),
      }}
    >
      {desktop ? (
        <WidgetChip {...link} trailingIcon={<OpenInNew />}>
          {new URL(url).host}
        </WidgetChip>
      ) : (
        <Button
          {...link}
          size="small"
          variant="outlined"
          endIcon={<OpenInNew sx={{ fontSize: UI_ICON.xs }} />}
          sx={{
            textTransform: "none",
            maxWidth: "100%",
            minHeight: UI_TOUCH_TARGET.frequent,
            "@media (pointer: coarse)": { minHeight: UI_TOUCH_TARGET.frequent },
            overflowWrap: "anywhere",
          }}
        >
          {new URL(url).host}
        </Button>
      )}
      <Text role="caption" tone="muted">
        Open the link, finish there, then choose Done.
      </Text>
    </Box>
  );
}

/** The same form and encoding on both surfaces; only density and Desktop
 * cursor grammar differ. The surrounding request owns the actual answer. */
export function ElicitationFields({
  elicitation,
  values,
  setValue,
  disabled,
  problem = null,
  seenKey,
  shrinkable = false,
  desktop = false,
  formRef,
}: {
  elicitation: Elicitation;
  values: ElicitationValues;
  setValue: (id: string, value: ElicitationValue) => void;
  disabled: boolean;
  problem?: string | null | undefined;
  seenKey?: string | undefined;
  shrinkable?: boolean | undefined;
  desktop?: boolean | undefined;
  formRef?: Ref<HTMLDivElement> | undefined;
}) {
  const prose = {
    whiteSpace: "pre-wrap",
    overflowWrap: "anywhere",
    maxWidth: uiSize(760),
  } as const;
  return (
    <Box
      ref={formRef}
      data-elicitation={elicitation.mode}
      // Desktop: the card's one shrinkable body, so a long form scrolls here
      // and the action bar stays visible under the card's height bound.
      {...(desktop ? { "data-widget-scroll-body": "" } : {})}
      sx={{
        display: "flex",
        flexDirection: "column",
        minWidth: 0,
        gap: uiSize(UI_SPACE.sm),
        fontFamily: UI_FONT_FAMILY.ui,
        ...(desktop
          ? { flex: "0 1 auto", minHeight: 0, maxHeight: "min(50vh, 420px)", overflowY: "auto" }
          : {
              maxHeight: shrinkable
                ? "min(420px, max(120px, calc((100dvh - var(--kb-inset, 0px)) / 2)))"
                : "min(50vh, 420px)",
              overflow: "auto",
              pr: uiSize(UI_SPACE.xs),
              ...(shrinkable
                ? {
                    flex: "1 1 auto",
                    minHeight: 0,
                    "[data-answer-keyboard='true'] &": { maxHeight: "none" },
                  }
                : {}),
            }),
      }}
    >
      {desktop ? (
        <Text role="body" as="div" sx={prose}>
          {elicitation.message}
        </Text>
      ) : (
        <Typography variant="body2" sx={{ ...prose, fontFamily: UI_FONT_FAMILY.ui }}>
          {elicitation.message}
        </Typography>
      )}
      {elicitation.mode === "form" &&
      elicitation.autoResolutionMs !== null &&
      seenKey !== undefined ? (
        <AutoResolutionCountdown
          seenKey={seenKey}
          autoResolutionMs={elicitation.autoResolutionMs}
        />
      ) : null}
      {elicitation.mode === "url" ? (
        <UrlAnswer url={elicitation.url} desktop={desktop} />
      ) : (
        <FormFields
          fields={elicitation.fields}
          values={values}
          setValue={setValue}
          disabled={disabled}
          desktop={desktop}
        />
      )}
      {problem === null ? null : (
        <Box role="alert" data-elicitation-problem="">
          <Text role="caption" tone="warning">
            {problem}
          </Text>
        </Box>
      )}
      <ScrollEdges />
    </Box>
  );
}
