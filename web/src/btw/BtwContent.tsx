import { Box, Button, InputBase } from "@mui/material";
import { type RefObject, useLayoutEffect, useRef } from "react";
import { useBtwCaps, useBtwFork, copyAnswer } from "./useBtwSession";
import { appendDraftText } from "../draftStore";
import { Markdown } from "../Markdown";
import { askBtw, cancelBtw, discardBtw, promoteBtw } from "./btwActions";
import { type BtwState, minimizeBtw, patchBtw } from "./btwStore";

export interface BtwProps {
  id: string;
  state: BtwState;
  mobile?: boolean;
}

function AnswerActions({ id, answer, mobile }: { id: string; answer: string; mobile: boolean }) {
  const sx = { minHeight: mobile ? 44 : 30, minWidth: 0 };
  return (
    <>
      <Button size="small" sx={sx} onClick={() => copyAnswer(answer)}>
        Copy
      </Button>
      <Button
        size="small"
        sx={sx}
        onClick={() => {
          appendDraftText(
            id,
            answer
              .trim()
              .split(/\r?\n/u)
              .map((line) => "> " + line)
              .join("\n") + "\n\n",
          );
          minimizeBtw(id);
        }}
      >
        Quote → Prompt
      </Button>
    </>
  );
}

export function BtwActions({ id, state, mobile = false }: BtwProps) {
  const fork = useBtwFork(id);
  const latest = state.exchanges.at(-1);
  const sx = { minWidth: 0, minHeight: mobile ? 44 : 30 };
  return (
    <>
      {!mobile && latest && <AnswerActions id={id} answer={latest.answer} mobile={false} />}
      {latest && fork && (
        <Button
          size="small"
          sx={sx}
          disabled={state.promoting || !!state.activeRequest}
          onClick={() => void promoteBtw(id)}
        >
          {state.promoting ? "Promoting…" : mobile ? "Promote" : "Promote → Fork"}
        </Button>
      )}
      <Button
        size="small"
        sx={sx}
        color="inherit"
        disabled={state.promoting}
        onClick={() => discardBtw(id)}
      >
        Discard
      </Button>
    </>
  );
}

export function BtwBody({
  id,
  state,
  mobile = false,
  scroll,
}: BtwProps & { scroll: RefObject<HTMLDivElement | null> }) {
  const active = state.activeRequest;
  const follow = useRef(true);
  useLayoutEffect(() => {
    const node = scroll.current;
    if (node && follow.current) node.scrollTop = node.scrollHeight;
  }, [active, state.exchanges, state.error, scroll]);
  return (
    <Box
      data-btw-body=""
      ref={scroll}
      sx={{
        overflowY: "auto",
        overscrollBehavior: "contain",
        flex: 1,
        minHeight: 0,
        overflowWrap: "anywhere",
        px: 1.5,
        fontSize: "0.9rem",
      }}
      onScroll={(e) => {
        const node = e.currentTarget;
        follow.current = node.scrollHeight - node.scrollTop - node.clientHeight < 24;
      }}
    >
      {!state.exchanges.length && !active && (
        <Box sx={{ color: "text.secondary", py: 1 }}>
          Ask a side question without interrupting the main conversation. Answers disappear on
          refresh.
        </Box>
      )}
      {state.exchanges.map(({ question, answer }, index) => (
        <Box key={index} sx={{ mb: 1.5 }}>
          <Box sx={{ fontWeight: 600, whiteSpace: "pre-wrap", mb: 0.5 }}>{question}</Box>
          <Markdown text={answer} />
          {mobile && <AnswerActions id={id} answer={answer} mobile />}
        </Box>
      ))}
      {active && (
        <>
          <Box sx={{ fontWeight: 600, whiteSpace: "pre-wrap" }}>{active.question}</Box>
          <Markdown text={active.streamingText} streaming />
        </>
      )}
      {state.error && (
        <Box role="alert" sx={{ color: "error.main" }}>
          {state.error}
        </Box>
      )}
    </Box>
  );
}

export function BtwInput({
  id,
  state,
  mobile = false,
  input,
}: BtwProps & { input?: RefObject<HTMLTextAreaElement | null> }) {
  const caps = useBtwCaps(id);
  const running = !!state.activeRequest;
  const single = !!state.exchanges.length && !caps?.multi_turn;
  return (
    <Box
      sx={{
        display: "flex",
        gap: 1,
        alignItems: "end",
        width: "100%",
        p: 1,
        boxSizing: "border-box",
      }}
    >
      <InputBase
        autoFocus={mobile && state.focusInput}
        inputRef={input}
        multiline
        minRows={1}
        maxRows={4}
        fullWidth
        inputProps={{ "aria-label": "BTW question" }}
        placeholder={
          single
            ? "Discard to start again"
            : state.exchanges.length
              ? "Ask a follow-up…"
              : "Ask BTW…"
        }
        disabled={single || state.promoting}
        sx={{ px: 1, minHeight: mobile ? 44 : 34, bgcolor: "action.hover", borderRadius: 1 }}
        value={state.draft}
        onChange={(e) => patchBtw(id, { draft: e.target.value })}
      />
      <Button
        variant="contained"
        size="small"
        sx={{ minWidth: 50, minHeight: mobile ? 44 : 34 }}
        disabled={running ? !caps?.cancel : single || state.promoting || !state.draft.trim()}
        onClick={() => {
          if (running) cancelBtw(id);
          else askBtw(id, state.draft);
          input?.current?.focus();
        }}
      >
        {running ? "Stop" : "Send"}
      </Button>
    </Box>
  );
}
