import { joinedSession } from "../joinedSession";
import {
  CallSplitOutlined,
  ContentCopyOutlined,
  DeleteSweepOutlined,
  FormatQuoteOutlined,
  QuestionAnswerOutlined,
  Stop,
} from "@mui/icons-material";
import { Box, IconButton, InputBase, Paper, Stack, Tooltip, Typography } from "@mui/material";
import { type ReactNode, type RefObject, useLayoutEffect, useRef } from "react";
import { ScrollEdges } from "@cowboy/app-shell";
import { SendDeliveryIcon } from "../SendDeliveryIcon";
import { appendDraftText } from "../draftStore";
import { messageBubbleLayoutSx, messageBubbleSurfaceSx } from "../messageBubble";
import { TranscriptMarkdown, transcriptUserBubbleInlineSx } from "../transcript/TranscriptMarkdown";
import {
  Action,
  LoadingMark,
  Notice,
  UI_TOUCH_TARGET,
  UI_TYPE,
  uiFocusControlSx,
  uiSize,
} from "../ui";
import { BTW_UNSUPPORTED, askBtw, cancelBtw, discardBtw, promoteBtw, retryBtw } from "./btwActions";
import { type BtwState, minimizeBtw, patchBtw } from "./btwStore";
import { copyAnswer, useBtwCaps, useBtwFork } from "./useBtwSession";

export const BTW_TITLE = "Side question";
const TOUCH = UI_TOUCH_TARGET.frequent;

export interface BtwProps {
  id: string;
  state: BtwState;
  mobile?: boolean;
}

function BtwIconButton({
  label,
  mobile,
  disabled = false,
  onClick,
  children,
}: {
  label: string;
  mobile: boolean;
  disabled?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  const size = mobile ? TOUCH : uiSize(28);
  return (
    <Tooltip title={mobile ? "" : label}>
      <span>
        <IconButton
          aria-label={label}
          disabled={disabled}
          onClick={onClick}
          sx={{
            width: size,
            height: size,
            color: "text.secondary",
            "& .MuiSvgIcon-root": { fontSize: mobile ? "1.25rem" : uiSize(16) },
          }}
        >
          {children}
        </IconButton>
      </span>
    </Tooltip>
  );
}

/** Ends this side question. Nothing of it is kept. */
export function BtwClear({ id, state, mobile = false }: BtwProps) {
  if (!state.exchanges.length && !state.activeRequest && !state.failed) return null;
  return (
    <BtwIconButton
      label="Clear side question"
      mobile={mobile}
      disabled={state.promoting}
      onClick={() => discardBtw(id)}
    >
      <DeleteSweepOutlined />
    </BtwIconButton>
  );
}

function Question({ text }: { text: string }) {
  return (
    <Paper
      elevation={0}
      data-btw-question=""
      sx={(theme) => ({
        py: { xs: 1, sm: 0.875 },
        ...transcriptUserBubbleInlineSx(theme),
        ...messageBubbleLayoutSx("user"),
        ...messageBubbleSurfaceSx("user", theme),
      })}
    >
      <TranscriptMarkdown text={text} shrink invert={false} />
    </Paper>
  );
}

function AnswerActions({
  id,
  answer,
  mobile,
  fork,
}: {
  id: string;
  answer: string;
  mobile: boolean;
  fork?: { busy: boolean } | undefined;
}) {
  const quote = () => {
    const lines = answer.trim().split(/\r?\n/u);
    appendDraftText(id, lines.map((line) => "> " + line).join("\n") + "\n\n");
    minimizeBtw(id);
  };
  return (
    <Stack direction="row" sx={{ ml: mobile ? -1.5 : uiSize(-6) }}>
      <BtwIconButton label="Copy answer" mobile={mobile} onClick={() => copyAnswer(answer)}>
        <ContentCopyOutlined />
      </BtwIconButton>
      <BtwIconButton label="Quote in message" mobile={mobile} onClick={quote}>
        <FormatQuoteOutlined />
      </BtwIconButton>
      {fork && (
        <BtwIconButton
          label="Continue as a fork"
          mobile={mobile}
          disabled={fork.busy}
          onClick={() => void promoteBtw(id)}
        >
          <CallSplitOutlined />
        </BtwIconButton>
      )}
    </Stack>
  );
}

function BtwEmpty({ id }: { id: string }) {
  return (
    <Stack
      data-btw-empty=""
      sx={{ m: "auto", py: 3, px: 2, gap: 0.5, alignItems: "center", textAlign: "center" }}
    >
      <QuestionAnswerOutlined aria-hidden sx={{ fontSize: "1.75rem", color: "text.secondary" }} />
      <Typography sx={{ fontWeight: 600, fontSize: "1em" }}>Ask about this session</Typography>
      <Typography color="text.secondary" sx={{ fontSize: "0.875em", maxWidth: "18rem" }}>
        {joinedSession(id)
          ? "The service saves this exchange separately. Clearing the panel hides it on this device."
          : "The agent keeps working. Questions and answers are not saved."}
      </Typography>
    </Stack>
  );
}

export function BtwBody({
  id,
  state,
  mobile = false,
  scroll,
}: BtwProps & { scroll: RefObject<HTMLDivElement | null> }) {
  const active = state.activeRequest;
  const failed = state.failed;
  const supported = useBtwCaps(id)?.supported === true;
  const canFork = useBtwFork(id);
  const follow = useRef(true);
  useLayoutEffect(() => {
    const node = scroll.current;
    if (!node) return;
    const settle = () => {
      if (follow.current) node.scrollTop = node.scrollHeight;
    };
    settle();
    // Markdown takes its final height after this render.
    if (typeof ResizeObserver !== "function") return;
    const observer = new ResizeObserver(settle);
    observer.observe(node);
    for (const child of node.children) observer.observe(child);
    return () => observer.disconnect();
  }, [active, failed, state.exchanges, state.error, supported, scroll]);
  const empty = !state.exchanges.length && !active && !failed;
  return (
    <Stack
      data-btw-body=""
      ref={scroll}
      sx={{
        overflowY: "auto",
        overscrollBehavior: "contain",
        WebkitOverflowScrolling: "touch",
        flex: 1,
        minHeight: 0,
        overflowWrap: "anywhere",
        gap: mobile ? 1.5 : uiSize(10),
        px: mobile ? 2.25 : uiSize(12),
        py: mobile ? 1 : uiSize(8),
        fontSize: mobile ? "1rem" : UI_TYPE.lg,
        lineHeight: 1.6,
        // A flex column would otherwise squeeze its messages before it scrolls.
        "& > *": { flexShrink: 0 },
      }}
      onScroll={(e) => {
        const node = e.currentTarget;
        follow.current = node.scrollHeight - node.scrollTop - node.clientHeight < 24;
      }}
    >
      {supported && empty && <BtwEmpty id={id} />}
      {state.exchanges.map(({ question, answer }, index) => (
        <Stack key={index} sx={{ gap: "inherit" }}>
          <Question text={question} />
          <Box>
            <TranscriptMarkdown text={answer} />
            <AnswerActions
              id={id}
              answer={answer}
              mobile={mobile}
              fork={
                supported && canFork && index === state.exchanges.length - 1
                  ? { busy: state.promoting || !!active }
                  : undefined
              }
            />
          </Box>
        </Stack>
      ))}
      {active && (
        <>
          <Question text={active.question} />
          {active.streamingText && <TranscriptMarkdown text={active.streamingText} streaming />}
          <Stack
            role="status"
            direction="row"
            data-btw-pending=""
            sx={{ alignItems: "center", gap: 1, color: "text.secondary", fontSize: "0.875em" }}
          >
            <LoadingMark decorative />
            {active.status}
          </Stack>
        </>
      )}
      {failed && <Question text={failed.question} />}
      {!supported || failed?.message === BTW_UNSUPPORTED ? (
        <Notice compact tone="neutral">
          {BTW_UNSUPPORTED}
        </Notice>
      ) : (
        failed && (
          <Notice
            tone="error"
            action={
              <Action
                density={mobile ? "touch" : "compact"}
                disabled={!!active || state.promoting}
                onClick={() => retryBtw(id)}
                sx={mobile ? { "&&": { minHeight: TOUCH, fontSize: "0.9375rem" } } : undefined}
              >
                Retry
              </Action>
            }
            compact
          >
            <Box component="span" sx={mobile ? { fontSize: "0.9375rem" } : undefined}>
              {failed.message}
            </Box>
          </Notice>
        )
      )}
      {supported && state.error && <Notice tone="warning">{state.error}</Notice>}
      <ScrollEdges />
    </Stack>
  );
}

function placeholder(supported: boolean, single: boolean, followUp: boolean) {
  if (!supported) return "Not available in this session";
  if (single) return "Clear to ask another question";
  return followUp ? "Ask a follow-up" : "Ask a question";
}

export function BtwInput({
  id,
  state,
  mobile = false,
  input,
}: BtwProps & { input?: RefObject<HTMLTextAreaElement | null> }) {
  const caps = useBtwCaps(id);
  const supported = caps?.supported === true;
  const running = !!state.activeRequest;
  const single = !!state.exchanges.length && !caps?.multi_turn;
  const closed = !supported || single || state.promoting;
  const stop = supported && running && caps?.cancel === true;
  const size = mobile ? TOUCH : uiSize(30);
  return (
    <Box
      data-ui-field=""
      sx={(theme) => ({
        display: "flex",
        alignItems: "end",
        flex: 1,
        minWidth: 0,
        boxSizing: "border-box",
        border: `1px solid ${theme.palette.divider}`,
        borderRadius: mobile ? "12px" : "8px",
        bgcolor: "background.default",
        "&:focus-within": { borderColor: "transparent", ...uiFocusControlSx() },
      })}
    >
      <InputBase
        autoFocus={mobile && state.focusInput}
        {...(input && { inputRef: input })}
        multiline
        minRows={1}
        maxRows={mobile ? 4 : 6}
        fullWidth
        inputProps={{ "aria-label": BTW_TITLE }}
        placeholder={placeholder(supported, single, !!state.exchanges.length)}
        disabled={closed}
        sx={{
          pl: 1.5,
          py: mobile ? 1 : uiSize(5),
          minHeight: size,
          // iOS zooms the page into an input whose text is smaller than 16px.
          fontSize: mobile ? "max(16px, 1rem)" : UI_TYPE.lg,
        }}
        value={state.draft}
        onChange={(e) => patchBtw(id, { draft: e.target.value })}
      />
      <IconButton
        color="primary"
        aria-label={stop ? "Stop" : "Send"}
        disabled={!stop && (running || closed || !state.draft.trim())}
        sx={{
          width: size,
          height: size,
          flexShrink: 0,
          "& .MuiSvgIcon-root": { fontSize: mobile ? "1.5rem" : uiSize(18) },
        }}
        // Keep the keyboard and the button where they are until the click.
        onPointerDown={(e) => e.preventDefault()}
        onClick={() => {
          if (stop) cancelBtw(id);
          else askBtw(id, state.draft);
          input?.current?.focus();
        }}
      >
        {stop ? <Stop /> : <SendDeliveryIcon />}
      </IconButton>
    </Box>
  );
}
