import { cssTint, paletteToneVar } from "../ui/themes/variables";
import { Box, Button, CircularProgress, Stack, Typography } from "@mui/material";
import AccountTree from "@mui/icons-material/AccountTree";
import HelpOutlineRounded from "@mui/icons-material/HelpOutlineRounded";
import NorthEastRounded from "@mui/icons-material/NorthEastRounded";
import WarningAmberRounded from "@mui/icons-material/WarningAmberRounded";
import { useContext, useMemo, useState } from "react";
import { agentLabel } from "../agentTools";
import { approvalButtonSx } from "../approvalCardStyle";
import { callApprovalPresetLabel, useCallApprovalAnswer } from "../callApproval";
import { DelegatedQuestionSheet } from "../delegation/DelegatedQuestionSheet";
import {
  type CallApprovalInput,
  type DelegatedChoice,
  type DelegatedInput,
  delegatedCallApproval,
  delegatedCallChoices,
  delegatedInputDetail,
  delegatedInputKindLabel,
  delegatedPermissionChoices,
} from "../delegation/delegatedInputsModel";
import { haptic } from "../haptic";
import { usePermissionResponse } from "../permissionResponse";
import { SurfaceContext } from "../surface/SurfaceProfile";
import { RequestKindGlyph } from "../desktop/attention/RequestKindGlyph";
import { attentionOwner, callAttention } from "../desktop/attention/attentionRequests";
import { classifyApprovalRisk } from "../desktop/attention/approvalRisk";
import {
  Notice,
  Text,
  WidgetChip,
  WidgetEvidence,
  UI_BORDER,
  UI_RADIUS,
  UI_FONT_FAMILY,
  UI_SPACE,
  UI_WEIGHT,
  uiFocusItemSx,
  uiSize,
  useUiTokens,
} from "../ui";
import { desktopSize, glyphSize } from "../surface/desktopSize";

// Pending owner inputs of a parent's delegated executors (design D11.3): one
// row per request, under the delegated-task line and in the composer's strip.
// Every answer addresses the child exactly as its own overlay would, so no
// authority is added and the parent agent is not woken.

export interface DelegatedRowChoice extends DelegatedChoice {
  run: () => void;
}

export type DelegatedRowVariant = "card" | "flat";

const MONO = "ui-monospace, SFMono-Regular, Menlo, monospace";

function relationGlyph(relation: DelegatedInput["relation"]): string {
  return relation === "forked" ? "⑂" : "↳";
}

function accentOf(input: DelegatedInput["input"]): "warning" | "primary" {
  return input.kind === "permission" ? "warning" : "primary";
}

function KindIcon({ input }: { input: DelegatedInput["input"] }): React.JSX.Element {
  const sx = { fontSize: glyphSize(18), flexShrink: 0 };
  if (input.kind === "question") return <HelpOutlineRounded sx={sx} />;
  if (input.kind === "call_approval") return <AccountTree sx={sx} />;
  return <WarningAmberRounded sx={sx} />;
}

function CallItems({ input }: { input: CallApprovalInput }): React.JSX.Element {
  const shown = input.items.slice(0, 3);
  const more = Math.max(0, input.request_ids.length - shown.length);
  return (
    <Stack component="ul" spacing={0.25} sx={{ m: 0, p: 0, listStyle: "none", minWidth: 0 }}>
      {shown.map((item, index) => (
        <Box
          component="li"
          key={item.approval_request_id ?? index}
          sx={{ display: "flex", gap: 0.75, minWidth: 0, typography: "body2" }}
        >
          <Box component="span" sx={{ fontWeight: 650, flexShrink: 0 }}>
            {agentLabel(item.agent)}
            {item.preset ? ` · ${callApprovalPresetLabel(item.preset) ?? item.preset}` : ""}
          </Box>
          <Box
            component="span"
            sx={{
              color: "text.secondary",
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
            }}
          >
            {item.purpose.replace("_", " ")} · {item.summary}
          </Box>
        </Box>
      ))}
      {more > 0 && (
        <Box component="li" sx={{ color: "text.secondary", typography: "caption" }}>
          +{more} more
        </Box>
      )}
    </Stack>
  );
}

function DelegatedInputHeader({
  entry,
  accent,
  kindLabel,
  onOpenTask,
}: {
  entry: DelegatedInput;
  accent: "warning" | "primary";
  kindLabel: string;
  onOpenTask: () => void;
}): React.JSX.Element {
  return (
    <Stack
      direction="row"
      alignItems="center"
      spacing={0.75}
      sx={{ minWidth: 0, color: `${accent}.main` }}
    >
      <KindIcon input={entry.input} />
      <Typography variant="caption" noWrap sx={{ fontWeight: 700, flexShrink: 0 }}>
        {kindLabel}
      </Typography>
      <Typography
        variant="caption"
        noWrap
        color="text.secondary"
        data-delegated-input-relation={entry.relation ?? "delegation"}
        sx={{ minWidth: 0, flex: 1 }}
      >
        ·{" "}
        <Box component="span" aria-hidden sx={{ fontFamily: MONO, fontWeight: 650, mr: "3px" }}>
          {relationGlyph(entry.relation)}
        </Box>
        {entry.task}
      </Typography>
      <Button
        size="small"
        variant="text"
        data-delegated-input-open
        endIcon={<NorthEastRounded />}
        onClick={onOpenTask}
        sx={{
          flexShrink: 0,
          minWidth: 0,
          minHeight: { xs: 36, sm: 28 },
          my: { xs: -0.75, sm: -0.5 },
          mr: -0.75,
          px: 0.75,
          textTransform: "none",
          fontSize: glyphSize(13),
          fontWeight: 600,
          color: "text.secondary",
          "& .MuiButton-endIcon": { ml: 0.25 },
          "& .MuiButton-endIcon.MuiButton-icon > :nth-of-type(1)": { fontSize: glyphSize(14) },
        }}
      >
        Open task
      </Button>
    </Stack>
  );
}

interface DelegatedInputRowViewProps {
  entry: DelegatedInput;
  choices: readonly DelegatedRowChoice[];
  busy: boolean;
  busyChoice: string | null;
  notice: string | null;
  noticeTone?: "warning" | "error";
  focused?: boolean;
  variant?: DelegatedRowVariant;
  desktop?: boolean | undefined;
  onOpenTask: () => void;
}

function DesktopCallItems({ input }: { input: CallApprovalInput }) {
  const shown = input.items.slice(0, 3);
  const more = Math.max(0, input.request_ids.length - shown.length);
  return (
    <WidgetEvidence>
      {shown.map((item, index) => (
        <Box key={item.approval_request_id ?? index}>
          <Text role="caption" as="div" weight={UI_WEIGHT.strong}>
            {agentLabel(item.agent)}
            {item.preset ? ` · ${callApprovalPresetLabel(item.preset) ?? item.preset}` : ""}
          </Text>
          <Text role="caption" as="div" tone="secondary" sx={{ overflowWrap: "anywhere" }}>
            {item.purpose.replace("_", " ")} · {item.summary}
          </Text>
        </Box>
      ))}
      {more > 0 ? (
        <Text role="caption" tone="muted">
          +{more} more
        </Text>
      ) : null}
    </WidgetEvidence>
  );
}

function DesktopDelegatedRow({
  entry,
  choices,
  busy,
  busyChoice,
  notice,
  noticeTone = "warning",
  focused = false,
  variant = "card",
  onOpenTask,
}: DelegatedInputRowViewProps) {
  const tokens = useUiTokens();
  const { input } = entry;
  const kindLabel = delegatedInputKindLabel(input);
  const detail = delegatedInputDetail(input);
  const risk =
    input.kind === "call_approval"
      ? callAttention(attentionOwner(input.child), delegatedCallApproval(input)).risk
      : input.kind === "permission"
        ? classifyApprovalRisk(detail ?? input.title)
        : "write";
  const firstAllow = choices.findIndex((choice) => !choice.reject);
  return (
    <Box
      data-delegated-input={entry.key}
      data-delegated-input-kind={input.kind}
      data-delegated-input-focused={focused ? "true" : undefined}
      role="group"
      aria-label={`${entry.task}: ${kindLabel}`}
      sx={{
        display: "flex",
        flexDirection: "column",
        minWidth: 0,
        gap: uiSize(UI_SPACE.xs),
        px: uiSize(UI_SPACE.sm),
        py: uiSize(UI_SPACE.xs),
        ...(variant === "card"
          ? {
              border: UI_BORDER.subtle,
              borderRadius: `${UI_RADIUS.control}px`,
              bgcolor: tokens.surface.panel,
            }
          : {}),
        ...(focused ? uiFocusItemSx(true) : {}),
      }}
    >
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          gap: uiSize(UI_SPACE.xs),
          minHeight: uiSize(28),
          minWidth: 0,
        }}
      >
        <RequestKindGlyph kind={input.kind === "call_approval" ? "call" : input.kind} risk={risk} />
        <Text role="caption" weight={UI_WEIGHT.strong}>
          {kindLabel}
        </Text>
        <Box
          data-delegated-input-relation={entry.relation ?? "delegation"}
          sx={{ flex: 1, minWidth: 0 }}
        >
          <Text role="caption" truncate tone="muted">
            <Box component="span" aria-hidden sx={{ fontFamily: UI_FONT_FAMILY.mono }}>
              {relationGlyph(entry.relation)}{" "}
            </Box>
            {entry.task}
          </Text>
        </Box>
        <WidgetChip
          variant="ghost"
          data-delegated-input-open=""
          trailingIcon={<NorthEastRounded />}
          onClick={onOpenTask}
        >
          Open task
        </WidgetChip>
      </Box>
      <Text role="body" weight={UI_WEIGHT.strong} sx={{ overflowWrap: "anywhere" }}>
        {input.title}
      </Text>
      {detail ? <WidgetEvidence mono={input.kind === "permission"}>{detail}</WidgetEvidence> : null}
      {input.kind === "call_approval" ? <DesktopCallItems input={input} /> : null}
      {choices.length > 0 ? (
        <Box sx={{ display: "flex", flexWrap: "wrap", gap: uiSize(UI_SPACE.xs) }}>
          {choices.map((choice, index) => (
            <WidgetChip
              key={choice.id}
              data-delegated-input-choice={choice.id}
              variant={choice.reject ? "danger" : index === firstAllow ? "primary" : "secondary"}
              disabled={busy}
              busy={busy && busyChoice === choice.id}
              onClick={choice.run}
            >
              {choice.label}
            </WidgetChip>
          ))}
        </Box>
      ) : null}
      {notice ? (
        <Notice compact tone={noticeTone}>
          {notice}
        </Notice>
      ) : null}
    </Box>
  );
}

/** One pending input. `card` sits in the transcript; `flat` is a row of the
 *  composer strip, whose frame separates the rows. */
export function DelegatedInputRowView(props: DelegatedInputRowViewProps): React.JSX.Element {
  const surface = useContext(SurfaceContext);
  const desktop = props.desktop ?? surface?.kind === "desktop";
  return desktop ? <DesktopDelegatedRow {...props} /> : <MobileDelegatedRow {...props} />;
}

function MobileDelegatedRow({
  entry,
  choices,
  busy,
  busyChoice,
  notice,
  noticeTone = "warning",
  focused = false,
  variant = "card",
  onOpenTask,
}: DelegatedInputRowViewProps): React.JSX.Element {
  const { input } = entry;
  const accent = accentOf(input);
  const kindLabel = delegatedInputKindLabel(input);
  const detail = delegatedInputDetail(input);
  const firstAllow = choices.findIndex((choice) => !choice.reject);
  return (
    <Box
      data-delegated-input={entry.key}
      data-delegated-input-kind={input.kind}
      data-delegated-input-focused={focused ? "true" : undefined}
      role="group"
      aria-label={`${entry.task}: ${kindLabel}`}
      sx={(t) => ({
        display: "flex",
        flexDirection: "column",
        gap: 0.75,
        minWidth: 0,
        ...(variant === "card"
          ? {
              p: 1.25,
              borderRadius: 2,
              border: 1,
              borderColor: cssTint(paletteToneVar(accent), t.palette.mode === "dark" ? 0.45 : 0.35),
              bgcolor: cssTint(paletteToneVar(accent), t.palette.mode === "dark" ? 0.1 : 0.05),
            }
          : { px: 1.25, py: 1 }),
        ...(focused && {
          outline: `2px solid ${t.palette[accent].main}`,
          outlineOffset: variant === "card" ? 2 : -2,
          animation: "delegated-input-focus 1.2s ease-out 2",
          "@keyframes delegated-input-focus": {
            "0%": { backgroundColor: cssTint(paletteToneVar(accent), 0.28) },
            "100%": {
              backgroundColor: cssTint(
                paletteToneVar(accent),
                t.palette.mode === "dark" ? 0.1 : 0.05,
              ),
            },
          },
          "@media (prefers-reduced-motion: reduce)": { animation: "none" },
        }),
      })}
    >
      <DelegatedInputHeader
        entry={entry}
        accent={accent}
        kindLabel={kindLabel}
        onOpenTask={onOpenTask}
      />
      <Typography variant="body2" sx={{ fontWeight: 600, overflowWrap: "anywhere" }}>
        {input.title}
      </Typography>
      {detail && (
        <Box
          component="pre"
          sx={{
            m: 0,
            px: 1,
            py: 0.5,
            borderRadius: 1,
            bgcolor: "action.hover",
            fontFamily: MONO,
            fontSize: glyphSize(13),
            whiteSpace: "pre-wrap",
            wordBreak: "break-all",
          }}
        >
          {detail}
        </Box>
      )}
      {input.kind === "call_approval" && <CallItems input={input} />}
      {choices.length > 0 && (
        <Stack direction="row" flexWrap="wrap" sx={{ gap: 1, pt: 0.25, maxWidth: 560 }}>
          {choices.map((choice, index) => (
            <Button
              key={choice.id}
              disableElevation
              size="small"
              data-delegated-input-choice={choice.id}
              disabled={busy}
              variant={!choice.reject && index === firstAllow ? "contained" : "outlined"}
              color={choice.reject ? "error" : "primary"}
              startIcon={
                busy && busyChoice === choice.id ? (
                  <CircularProgress size={desktopSize(14)} thickness={5} color="inherit" />
                ) : undefined
              }
              onClick={choice.run}
              sx={{ ...approvalButtonSx, flex: "1 1 auto", px: 1.25, fontSize: glyphSize(14) }}
            >
              {choice.label}
            </Button>
          ))}
        </Stack>
      )}
      {notice && (
        <Typography role="alert" variant="caption" sx={{ color: `${noticeTone}.main` }}>
          {notice}
        </Typography>
      )}
    </Box>
  );
}

interface RowProps {
  entry: DelegatedInput;
  focused: boolean;
  variant: DelegatedRowVariant;
  desktop?: boolean | undefined;
  onOpenTask: (child: string) => void;
}

function PermissionRow({
  entry,
  focused,
  variant,
  desktop,
  onOpenTask,
}: RowProps): React.JSX.Element {
  const input = entry.input as Extract<DelegatedInput["input"], { kind: "permission" }>;
  const response = usePermissionResponse(input.child, input.request_id, input.seq);
  const choices = delegatedPermissionChoices(input.options).map((choice) => ({
    ...choice,
    run: (): void => {
      haptic();
      response.respond(choice.id);
    },
  }));
  return (
    <DelegatedInputRowView
      entry={entry}
      choices={choices}
      busy={response.busy}
      busyChoice={response.optionId}
      notice={response.notice}
      noticeTone={response.phase === "unsent" ? "error" : "warning"}
      focused={focused}
      variant={variant}
      desktop={desktop}
      onOpenTask={(): void => onOpenTask(input.child)}
    />
  );
}

function CallApprovalRow({
  entry,
  focused,
  variant,
  desktop,
  onOpenTask,
}: RowProps): React.JSX.Element {
  const input = entry.input as CallApprovalInput;
  const approval = useMemo(() => delegatedCallApproval(input), [input]);
  const { busy, failure, answer } = useCallApprovalAnswer(input.child, approval);
  const choices = delegatedCallChoices(input).map((choice) => ({
    ...choice,
    run: (): void => {
      haptic();
      answer(choice.id);
    },
  }));
  return (
    <DelegatedInputRowView
      entry={entry}
      choices={choices}
      busy={busy !== null}
      busyChoice={busy}
      notice={failure}
      noticeTone="error"
      focused={focused}
      variant={variant}
      desktop={desktop}
      onOpenTask={(): void => onOpenTask(input.child)}
    />
  );
}

function QuestionRow({
  entry,
  focused,
  variant,
  desktop,
  onOpenTask,
}: RowProps): React.JSX.Element {
  const input = entry.input as Extract<DelegatedInput["input"], { kind: "question" }>;
  const [open, setOpen] = useState(false);
  return (
    <>
      <DelegatedInputRowView
        entry={entry}
        choices={[{ id: "answer", label: "Answer", reject: false, run: () => setOpen(true) }]}
        busy={false}
        busyChoice={null}
        notice={null}
        focused={focused}
        variant={variant}
        desktop={desktop}
        onOpenTask={(): void => onOpenTask(input.child)}
      />
      {open && (
        <DelegatedQuestionSheet
          input={input}
          task={entry.task}
          onClose={(): void => setOpen(false)}
          onOpenTask={(): void => {
            setOpen(false);
            onOpenTask(input.child);
          }}
        />
      )}
    </>
  );
}

/** Live rows for `inputs`; each answers its child directly. */
export function DelegatedInputRows({
  inputs,
  focusedKey = null,
  variant = "card",
  desktop,
  onOpenTask,
}: {
  inputs: readonly DelegatedInput[];
  focusedKey?: string | null;
  variant?: DelegatedRowVariant;
  desktop?: boolean | undefined;
  onOpenTask: (child: string) => void;
}): React.JSX.Element | null {
  if (inputs.length === 0) return null;
  return (
    <Stack
      data-delegated-inputs
      spacing={variant === "card" ? 1 : 0}
      sx={
        variant === "flat" ? { "& > * + *": { borderTop: 1, borderColor: "divider" } } : undefined
      }
    >
      {inputs.map((entry) => {
        const props: RowProps = {
          entry,
          focused: entry.key === focusedKey,
          variant,
          desktop,
          onOpenTask,
        };
        if (entry.input.kind === "question") return <QuestionRow key={entry.key} {...props} />;
        if (entry.input.kind === "call_approval") {
          return <CallApprovalRow key={`${entry.input.child}:call`} {...props} />;
        }
        return <PermissionRow key={entry.key} {...props} />;
      })}
    </Stack>
  );
}
