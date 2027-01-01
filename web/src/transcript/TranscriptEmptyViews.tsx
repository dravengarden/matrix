import { cssTint, tokenVar, shadeVar } from "../ui/themes/variables";
import { ChatBubbleOutline, CleaningServices, Terminal, Tune } from "@mui/icons-material";
import { Box, Button, ButtonBase, Stack, Typography, keyframes } from "@mui/material";
import type { Theme } from "@mui/material/styles";

import { useEffect, useState } from "react";
import { SessionContinuedFrom } from "../SessionContextCue";
import { SessionStartSettings } from "../SessionStartSettings";
import { shortcutKey } from "../desktop/commands/imeShortcut";
import { providerPresentation } from "../providerPresentation";
import { openSessionSettings } from "../sessionSettingsOpen";
import { desktopSize, glyphSize } from "../surface/desktopSize";
import {
  CONVERSATION_SKELETON_TURNS,
  transcriptRestoreCaption,
} from "../transcriptLoadingPresentation";
import { LoadingLine, LoadingSweepBar, SkeletonConversation, UI_MOTION, UI_RADIUS } from "../ui";
import { useReliableTouchTap } from "../useReliableTouchTap";

// A discrete reveal, not a motion transition. Keeping the geometry reserved
// makes short hydrations quiet without delaying authoritative content or
// changing the reader's scroll-anchor lifecycle.
const revealLoading = keyframes`to { visibility: visible; }`;
export const delayedLoadingReveal = (delayMs: number) => ({
  visibility: "hidden",
  animation: `${revealLoading} 0ms ${delayMs}ms forwards`,
} as const);

// --- Loading primitives -----------------------------------------------------

// Chat-history skeleton shown while a session's snapshot is still in flight (the
// startup blank). Placeholder turns — assistant blocks as left-aligned prose
// lines, "mine" blocks as a right-aligned bubble — so it reads as a
// conversation, not a form. Sizes are %/maxWidth-relative and it rides inside
// the transcript's padded reading column, so the same markup gives the right
// gutter + line width on iPhone, iPad and desktop with no breakpoints.

export function TranscriptSkeleton({
  desktop,
  provider,
  providerVersion,
  providerDigest,
  onRetry,
  alreadyRevealed = false,
}: {
  desktop: boolean;
  provider: string;
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
  onRetry?: (() => void) | undefined;
  alreadyRevealed?: boolean;
}): React.JSX.Element {
  const [stalled, setStalled] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    const timer = globalThis.setTimeout(() => setStalled(true), 8_000);
    return () => globalThis.clearTimeout(timer);
  }, [attempt]);

  const agent = providerPresentation(provider, providerVersion, providerDigest).agent;

  return (
    <Stack
      data-transcript-switch-skeleton
      spacing={desktop ? 3 : 2.25}
      sx={{
        minHeight: desktop ? undefined : "100%",
        maxHeight: "100%",
        overflow: "hidden",
        py: desktop ? 2 : { xs: 2, sm: 3 },
        justifyContent: desktop ? undefined : { xs: "flex-end", sm: "flex-start" },
        ...(!alreadyRevealed && delayedLoadingReveal(UI_MOTION.asyncSpinnerDelayMs)),
      }}
      aria-busy="true"
      aria-label="Loading chat history"
    >
      <LoadingLine
        label={transcriptRestoreCaption("hydrate", agent)}
        tone="neutral"
        size="xs"
        sx={{ flexShrink: 0, ...delayedLoadingReveal(1000 - (alreadyRevealed ? UI_MOTION.asyncSpinnerDelayMs : 0)) }}
      />
      {/* The shared shapes use Desktop design px. Compact density keeps the
          outline comfortable on touch; clip surplus turns rather than
          pushing the caption or retry action out of the viewport. */}
      <SkeletonConversation turns={CONVERSATION_SKELETON_TURNS} compact={!desktop} />
      {stalled && onRetry !== undefined && (
        <Button
          size="small"
          variant="text"
          onClick={(): void => {
            setStalled(false);
            setAttempt((current) => current + 1);
            onRetry();
          }}
          sx={{ alignSelf: "flex-start", flexShrink: 0, minHeight: 36, textTransform: "none", pointerEvents: "auto" }}
        >
          Taking a while — retry
        </Button>
      )}
    </Stack>
  );
}

// During the first older-page restore, turn otherwise ambiguous unused space
// into a quiet loading outline. Never show it merely because the agent is
// working: the real status/thinking/tool rows already describe execution, and
// a restore caption over a live turn looks like history is still arriving.
// This is a FLEX filler, not
// guessed history height: it consumes only free viewport space, shrinks
// one-for-one as real rows grow, and reaches zero before the transcript
// overflows. It therefore never adds scroll range or disturbs iOS' anchor.
export function TranscriptLoadingFill({
  label,
  readable = false,
  paused = false,
  onContinue,
}: {
  label: string;
  readable?: boolean;
  paused?: boolean;
  onContinue?: (() => void) | undefined;
}): React.JSX.Element {
  return (
    <Box
      data-transcript-loading-fill
      role="status"
      aria-live="polite"
      aria-label={label}
      sx={{
        pointerEvents: paused ? "auto" : "none",
        userSelect: "none",
        WebkitUserSelect: "none",
        position: "relative",
        minHeight: 0,
        overflow: "hidden",
        display: "flex",
        flexDirection: "column",
        // Keep the live region beside the oldest readable row even when
        // those rows occupy only a small part of the phone viewport.
        justifyContent: readable ? "flex-end" : "flex-start",
      }}
    >
      <LoadingLine
        label={label}
        paused={paused}
        tone="neutral"
        size="xs"
        action={
          paused &&
          onContinue && (
            <Button
              size="small"
              variant="text"
              onClick={onContinue}
              sx={{ minHeight: 34, textTransform: "none" }}
            >
              Continue
            </Button>
          )
        }
        sx={{
          flexShrink: 0,
          px: { xs: 2.5, sm: 4 },
          pt: { xs: 1.25, sm: 1.75 },
          pb: 0.75,
          maxWidth: 760,
          mx: "auto",
          width: "100%",
        }}
      />
      {!readable && (
        <SkeletonConversation
          turns={CONVERSATION_SKELETON_TURNS}
          compact
          fadeEdge="bottom"
          paused={paused}
          sx={{
            flex: 1,
            minHeight: 0,
            px: { xs: 2.5, sm: 4 },
            pb: { xs: 1.5, sm: 2.5 },
            mx: "auto",
            width: "100%",
            maxWidth: 760,
            opacity: paused ? 0.48 : 0.78,
          }}
        />
      )}
    </Box>
  );
}

// In ordinary scrollback the unloaded area belongs at the visual top of the
// transcript, not in a floating overlay. This bounded in-flow outline is
// replaced from its lower edge by real older rows; column-reverse keeps the
// reader's current item anchored while the history grows above it.
const SCROLLBACK_SKELETON_TURNS = CONVERSATION_SKELETON_TURNS.slice(0, 5);

export function ScrollbackLoadingSkeleton({
  height,
  loading,
  failed,
  onRetry,
}: {
  height: number;
  loading: boolean;
  failed: boolean;
  onRetry: () => void;
}): React.JSX.Element {
  return (
    <Box
      data-transcript-scrollback-fill
      role="status"
      aria-live="polite"
      aria-label={transcriptRestoreCaption("backfill")}
      sx={{
        height: `${Math.max(0, height)}px`,
        minHeight: 0,
        overflow: "hidden",
        pointerEvents: failed ? "auto" : "none",
        userSelect: "none",
        WebkitUserSelect: "none",
        transition: `opacity ${UI_MOTION.fast}`,
        "@media (prefers-reduced-motion: reduce)": { transition: "none" },
        opacity: failed ? 1 : loading ? 0.72 : 0.42,
      }}
    >
      {failed ? (
        <Button
          size="small"
          variant="text"
          onClick={onRetry}
          sx={{
            width: "100%",
            height: "100%",
            minHeight: 32,
            textTransform: "none",
            color: "text.secondary",
          }}
        >
          Retry earlier messages
        </Button>
      ) : (
        <SkeletonConversation
          turns={SCROLLBACK_SKELETON_TURNS}
          compact
          fadeEdge="top"
          paused
          sx={{ height: "100%", py: 0.75 }}
        />
      )}
    </Box>
  );
}

// Empty conversations are usable workspaces, including before the first worker
// starts. Keep configuration reachable without requiring a throwaway message.

export type ConversationEmptyKind = "preparing" | "blocked" | "ready" | "cleared";

export interface ConversationEmptyContext {
  provider: string;
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
  project: string | null;
  machine: string | null;
  model: string | null;
  reasoning: string | null;
}

/** The empty-state context of a transcript whose host supplied none. */
export function fallbackConversationContext(input: {
  provider: string;
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
  cwd: string | null | undefined;
}): ConversationEmptyContext {
  const { cwd, ...provider } = input;
  return {
    ...provider,
    project: cwd ? (cwd.replace(/\/+$/, "").split("/").at(-1) ?? null) : null,
    machine: null,
    model: null,
    reasoning: null,
  };
}

export function focusPrimaryComposer(): void {
  document
    .querySelector<HTMLElement>(
      "[data-mobile-primary-composer] [data-mobile-editor-area] textarea, " +
        "[data-mobile-primary-composer] [data-mobile-editor-area] [contenteditable='true'], " +
        "[data-desktop-region='prompt.composer'] [contenteditable='true']",
    )
    ?.focus();
}

function ConversationEmptyHero({
  kind,
  title,
  preparing,
  detail,
}: {
  kind: ConversationEmptyKind;
  title: string;
  preparing: boolean;
  detail: string;
}): React.JSX.Element {
  return (
    <Stack spacing={1.1} alignItems="center" sx={{ width: "100%", maxWidth: 360 }}>
      <Box
        sx={(theme) => ({
          width: glyphSize(40),
          height: glyphSize(40),
          borderRadius: "12px",
          flexShrink: 0,
          display: "grid",
          placeItems: "center",
          color: "primary.main",
          bgcolor: cssTint(tokenVar("accent.solid"), theme.palette.mode === "dark" ? 0.16 : 0.1),
        })}
      >
        {kind === "preparing" ? (
          <Terminal sx={{ fontSize: glyphSize(20) }} />
        ) : kind === "cleared" ? (
          <CleaningServices sx={{ fontSize: glyphSize(20) }} />
        ) : (
          <ChatBubbleOutline sx={{ fontSize: glyphSize(20) }} />
        )}
      </Box>
      <Typography
        variant="body1"
        sx={{ fontWeight: 600, fontSize: glyphSize(17), color: "text.primary", lineHeight: 1.3 }}
      >
        {title}
      </Typography>
      {preparing && (
        <Typography variant="body2" color="text.secondary" sx={{ maxWidth: 320, lineHeight: 1.5 }}>
          {detail}
        </Typography>
      )}
      {preparing && <LoadingSweepBar sx={{ width: "min(260px, 100%)", mt: 0.5 }} />}
    </Stack>
  );
}

function ConversationEmptySettingsButton({
  facts,
  settingsTap,
}: {
  facts: string[];
  settingsTap: ReturnType<typeof useReliableTouchTap<HTMLButtonElement>>;
}): React.JSX.Element {
  return (
    <ButtonBase
      data-conversation-empty-settings
      title="Session settings"
      aria-label={
        facts.length ? `Change session settings: ${facts.join(", ")}` : "Session settings"
      }
      aria-keyshortcuts="Enter Space"
      {...settingsTap}
      onPointerDown={(event): void => {
        event.stopPropagation();
        settingsTap.onPointerDown(event);
      }}
      onPointerUp={(event): void => {
        event.stopPropagation();
        settingsTap.onPointerUp(event);
      }}
      onClick={(event): void => {
        event.stopPropagation();
        settingsTap.onClick(event);
      }}
      sx={(theme) => ({
        maxWidth: "100%",
        minHeight: desktopSize(34),
        justifyContent: "center",
        px: 1.5,
        py: 0.5,
        borderRadius: `${UI_RADIUS.control}px`,
        bgcolor: cssTint(tokenVar("text.primary"), theme.palette.mode === "dark" ? 0.065 : 0.045),
        cursor: "pointer",
        transition: "background-color 150ms ease",
        "&:hover": {
          bgcolor: cssTint(tokenVar("text.primary"), theme.palette.mode === "dark" ? 0.11 : 0.075),
        },
        "&:active": { bgcolor: "action.selected" },
        "&:focus-visible": {
          outline: "2px solid",
          outlineColor: "primary.main",
          outlineOffset: 2,
        },
      })}
    >
      <Stack
        direction="row"
        useFlexGap
        flexWrap="wrap"
        justifyContent="center"
        alignItems="center"
        gap={0.75}
      >
        <Typography variant="body2" sx={{ color: "text.secondary", overflowWrap: "anywhere" }}>
          {facts.join(" · ") || "Session settings"}
        </Typography>
        <Tune
          aria-hidden
          sx={{ fontSize: glyphSize(16), color: "text.secondary", opacity: 0.78 }}
        />
      </Stack>
    </ButtonBase>
  );
}

function buildEmptyStateCopy(
  kind: ConversationEmptyKind,
  preparing: boolean,
  sleeping: boolean,
  committed: boolean,
  agent: string,
  location: string,
): { title: string; detail: string } {
  const title =
    kind === "preparing"
      ? "Preparing session"
      : kind === "cleared"
        ? "New conversation"
        : "Start a conversation";
  // A cleared session restarts its agent: saying "is ready with a fresh context"
  // while the process is still spinning up is the contradiction this modifier
  // removes. Typing is still invited — a prompt written now is queued and the
  // daemon drains it on the Running edge.
  const readiness = preparing ? "is starting" : "is ready";
  // Once a first message is on its way there is nothing left to set up before
  // it: the page only has to say the wait is working, not offer a form.
  const detail =
    kind === "preparing"
      ? `${
          location
            ? `Creating an isolated workspace for ${location}.`
            : "Creating an isolated workspace."
        }${committed ? " Your message goes out as soon as it's ready." : ""}`
      : sleeping
        ? kind === "cleared"
          ? "Context cleared. Settings are saved; the agent starts when you send."
          : "The agent starts when you send."
        : kind === "cleared"
          ? `Previous context was cleared. ${agent} ${readiness} with a fresh context.`
          : location
            ? `${agent} ${readiness} in ${location}.`
            : preparing
              ? `${agent} is starting — you can write your first message now.`
              : `${agent} is ready for your first message.`;
  return { title, detail };
}

function emptyCardSx(theme: Theme, kind: ConversationEmptyKind): Record<string, unknown> {
  if (kind !== "preparing") return { width: "100%", maxWidth: 380 };
  const dark = theme.palette.mode === "dark";
  return {
    width: "100%",
    maxWidth: 380,
    px: 2.5,
    py: 2.5,
    borderRadius: "16px",
    border: "1px solid",
    borderColor: cssTint(tokenVar("text.primary"), dark ? 0.1 : 0.08),
    bgcolor: theme.palette.background.paper,
    boxShadow: dark
      ? `0 8px 28px ${cssTint(shadeVar(theme.palette.mode), 0.28)}, inset 0 1px 0 var(--cb-border-specular)`
      : `0 6px 24px ${cssTint(tokenVar("text.primary"), 0.05)}, 0 1px 3px ${cssTint(tokenVar("text.primary"), 0.04)}`,
  };
}

export function ConversationEmptyView({
  sessionId,
  kind,
  preparing,
  sleeping = false,
  crashDetail = null,
  context,
  desktop,
  emptyMode = "plain",
}: {
  sessionId: string;
  kind: ConversationEmptyKind;
  // The agent is still booting (session status "starting"). For `kind ===
  // "preparing"` that IS the state; for cleared / fresh it is a modifier that
  // withdraws the readiness claim and adds the sweep bar. See
  // conversationEmptyPresentation.
  preparing: boolean;
  sleeping?: boolean;
  /** Why a `blocked` startup stopped. */
  crashDetail?: string | null;
  context: ConversationEmptyContext;
  desktop: boolean;
  emptyMode?: "lineage" | "committed" | "plain";
}): React.JSX.Element {
  const agent = providerPresentation(
    context.provider,
    context.providerVersion,
    context.providerDigest,
  ).agent;
  const location = [context.project, context.machine].filter(Boolean).join(" on ");
  const committed = emptyMode === "committed";
  const { title, detail } = buildEmptyStateCopy(
    kind,
    preparing,
    sleeping,
    committed,
    agent,
    location,
  );
  const facts = [agent, context.project, context.machine].filter(
    (value, index, values): value is string => Boolean(value) && values.indexOf(value) === index,
  );
  // Every empty state is a writing surface now: a prompt typed while the agent
  // boots is QUEUED (the daemon drains it on the Running edge), so tapping the
  // empty transcript (Enter on Desktop) to focus the composer is valid during
  // startup too. Only the
  // live-region role still distinguishes them — the startup state is an
  // announcement, the others are landmarks.
  const announces = kind === "preparing";
  const settingsTap = useReliableTouchTap<HTMLButtonElement>(() => {
    openSessionSettings("agent", sessionId);
  });
  const writeFromEmpty = (event: { target: EventTarget | null }): boolean => {
    if (!(event.target instanceof Element)) return true;
    return (
      event.target.closest(
        "[data-conversation-empty-settings], [data-session-start-settings], [data-session-handoff]",
      ) === null
    );
  };
  if (kind === "blocked" && crashDetail) {
    return (
      <Stack
        data-conversation-empty-state="blocked"
        spacing={1}
        sx={{ p: 3, alignItems: "center", textAlign: "center" }}
      >
        <Typography variant="subtitle1" fontWeight={700} color="error.main">
          Session startup blocked
        </Typography>
        <Typography variant="body2" color="text.secondary">
          {crashDetail}
        </Typography>
      </Stack>
    );
  }
  return (
    <Stack
      data-conversation-empty-state={kind}
      role={announces ? "status" : "region"}
      tabIndex={0}
      aria-live="polite"
      aria-label={preparing ? `${title}. ${detail}` : title}
      onClick={(event): void => {
        // On Desktop a press lights the pane it lands in. Sending the click on
        // to the composer would take that highlight away again on release.
        if (desktop || !writeFromEmpty(event)) return;
        focusPrimaryComposer();
      }}
      onKeyDown={(event): void => {
        const key = shortcutKey(event.nativeEvent);
        if (key !== "Enter" && key !== " ") return;
        if (!writeFromEmpty(event)) return;
        event.preventDefault();
        focusPrimaryComposer();
      }}
      sx={{
        // Preparing states center cleanly in the viewport so they never leave a
        // huge blank void above a cramped footer. Ready/cleared mobile views
        // keep start settings anchored beside the composer.
        flex: desktop || kind === "preparing" ? "1 1 0 !important" : "0 0 auto !important",
        minHeight: desktop ? 220 : kind === "preparing" ? 180 : 0,
        width: "100%",
        px: { xs: 2.5, sm: 3 },
        py: { xs: 2, sm: 3 },
        alignItems: "center",
        justifyContent: "safe center",
        overflowY: desktop ? "auto" : "visible",
        overscrollBehavior: "contain",
        "& > *": { flexShrink: 0 },
        textAlign: "center",
        gap: 1.25,
        color: "text.secondary",
        cursor: desktop ? "default" : "text",
        userSelect: "none",
        WebkitUserSelect: "none",
        outline: "none",
        borderRadius: `${UI_RADIUS.panel}px`,
        transition: "background-color 180ms ease",
        "&:focus-visible": {
          bgcolor: cssTint(tokenVar("accent.solid"), 0.045),
        },
      }}
    >
      <Stack spacing={1.5} alignItems="center" sx={(theme) => emptyCardSx(theme, kind)}>
        {kind !== "cleared" && <SessionContinuedFrom sessionId={sessionId} />}
        <ConversationEmptyHero kind={kind} title={title} preparing={preparing} detail={detail} />
        {!committed && <ConversationEmptySettingsButton facts={facts} settingsTap={settingsTap} />}
        {!committed && <SessionStartSettings key={sessionId} sessionId={sessionId} desktop={desktop} />}
      </Stack>
    </Stack>
  );
}
