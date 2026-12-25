import { useLayoutEffect, useState } from "react";
import { Box, Typography } from "@mui/material";
import preview from "../../../.storybook/preview";
import { DesktopBtwPanel } from "@cowboy/web/btw/DesktopBtwPanel";
import { MobileBtwButton, MobileBtwSheet } from "@cowboy/web/btw/MobileBtwSheet";
import { type BtwState, forgetBtw, patchBtw, showBtw } from "@cowboy/web/btw/btwStore";
import type { SessionMeta } from "@cowboy/web/protocol";
import { rt, setState } from "@cowboy/web/store/state";
import { SurfaceScope, type SurfaceProfile } from "@cowboy/web/surface/SurfaceProfile";

const ID = "side-question-story";
const SESSION = {
  id: ID,
  title: "Tidy the export screen",
  provider: "codex",
  cwd: "/",
  status: "busy",
  btw: { supported: true, multi_turn: true, cancel: true, streaming: true, promote_native: false },
} as SessionMeta;

const TOUCH: SurfaceProfile = {
  kind: "mobile",
  input: "touch",
  touchCapable: true,
  finePointer: false,
  hover: false,
};
const DESKTOP: SurfaceProfile = {
  kind: "desktop",
  input: "keyboard-pointer",
  touchCapable: false,
  finePointer: true,
  hover: true,
};

const TRANSCRIPT = [
  "The export screen now keeps the chosen format when you leave it.",
  "I am moving the date range into the same row, then I will run the tests.",
  "The old screen read the format twice, once for the label and once for the file name.",
];
const ANSWER =
  "It reads the format from `settings.export`, so the label and the file name always agree.";
const LONG_ANSWER = Array.from(
  { length: 6 },
  (_, index) =>
    `**Step ${String(index + 1)}.** The screen loads the saved format first and shows it at once. ` +
    "The file name is built from the same value when you press Export, so a late change is never lost.",
).join("\n\n");

interface StageProps {
  readonly state?: Partial<BtwState> & Record<string, unknown>;
  readonly desktop?: boolean;
  readonly keyboard?: boolean;
  readonly unsupported?: boolean;
}

/** The sheet with the button that opens it again after a close. */
function MobilePanel() {
  return (
    <>
      <Box sx={{ position: "absolute", right: 16, bottom: 40, bgcolor: "background.paper" }}>
        <MobileBtwButton id={ID} beforeOpen={() => {}} />
      </Box>
      <MobileBtwSheet id={ID} />
    </>
  );
}

/** The panel over a conversation, with its store set by hand. Nothing is sent. */
function Stage({ state, desktop = false, keyboard = false, unsupported = false }: StageProps) {
  const [ready, setReady] = useState(false);
  useLayoutEffect(() => {
    const { btw: _btw, ...withoutBtw } = SESSION;
    const session = (unsupported ? withoutBtw : SESSION) as SessionMeta;
    setState({ ...rt.state, sessions: [session], sessionsById: new Map([[ID, session]]) });
    showBtw(ID);
    if (state) patchBtw(ID, state as Partial<BtwState>);
    const root = document.documentElement.style;
    if (keyboard) root.setProperty("--kb-inset", "336px");
    setReady(true);
    return () => {
      root.removeProperty("--kb-inset");
      forgetBtw(ID);
    };
  }, [state, keyboard, unsupported]);
  return (
    <SurfaceScope profile={desktop ? DESKTOP : TOUCH}>
      <Box sx={{ position: "relative", height: "100dvh", overflow: "hidden", p: 2, pt: 10 }}>
        {[...TRANSCRIPT, ...TRANSCRIPT, ...TRANSCRIPT].map((line, index) => (
          <Typography key={index} variant="body1" sx={{ mb: 2, maxWidth: 720 }}>
            {line}
          </Typography>
        ))}
        {ready && (desktop ? <DesktopBtwPanel id={ID} /> : <MobilePanel />)}
      </Box>
      {keyboard && (
        <Box
          aria-hidden
          sx={{
            position: "fixed",
            inset: "auto 0 0 0",
            height: 336,
            bgcolor: "background.default",
            zIndex: 1299,
          }}
        />
      )}
    </SurfaceScope>
  );
}

const meta = preview.meta({ title: "Matrix/Side question", component: Stage });
export default meta;

const phone = {
  parameters: { appleDevice: { defaults: { device: "iphone18Pro", chrome: true } } },
};
const EMPTY = {};
const PENDING = {
  activeRequest: {
    requestId: "r",
    question: "Where does the file name come from?",
    status: "Thinking…",
    streamingText: "",
  },
};
const ANSWERED = {
  exchanges: [{ question: "Where does the file name come from?", answer: ANSWER }],
};
const LONG = {
  exchanges: [
    { question: "Where does the file name come from?", answer: ANSWER },
    { question: "Walk me through it from the start.", answer: LONG_ANSWER },
  ],
};
const FAILED = {
  failed: {
    question: "Where does the file name come from?",
    message: "The usage limit is reached. Try again later.",
  },
};
const UNSUPPORTED = {
  draft: "Which setting controls it?",
  failed: { ...FAILED.failed, message: "Side question failed" },
};
const FOLLOW_UP_FAILED = { ...ANSWERED, ...FAILED };

export const Empty = meta.story({ ...phone, args: { state: EMPTY } });
export const Pending = meta.story({ ...phone, args: { state: PENDING } });
export const Answer = meta.story({ ...phone, args: { state: ANSWERED } });
export const LongAnswer = meta.story({ ...phone, args: { state: LONG } });
export const Failed = meta.story({ ...phone, args: { state: FAILED } });
export const FollowUpFailed = meta.story({ ...phone, args: { state: FOLLOW_UP_FAILED } });
export const KeyboardOpen = meta.story({
  ...phone,
  args: { state: { draft: "Where does the file name come from?" }, keyboard: true },
});
export const NotSupported = meta.story({
  ...phone,
  args: { state: UNSUPPORTED, unsupported: true },
});
export const DesktopEmpty = meta.story({ args: { state: EMPTY, desktop: true } });
export const DesktopPending = meta.story({ args: { state: PENDING, desktop: true } });
export const DesktopAnswer = meta.story({ args: { state: LONG, desktop: true } });
export const DesktopFailed = meta.story({ args: { state: FAILED, desktop: true } });
export const DesktopNotSupported = meta.story({
  args: { state: UNSUPPORTED, desktop: true, unsupported: true },
});
