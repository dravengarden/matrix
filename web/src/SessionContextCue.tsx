import { cssTint, tokenVar } from "./ui/themes/variables";
import { useState } from "react";
import { Alert, Box, Button, ButtonBase, Chip, keyframes, Stack, Typography } from "@mui/material";

import { HintTooltip } from "./HintTooltip";
import LinkOutlined from "@mui/icons-material/LinkOutlined";
import CallSplitOutlined from "@mui/icons-material/CallSplitOutlined";
import LinkOffOutlined from "@mui/icons-material/LinkOffOutlined";
import ExpandMore from "@mui/icons-material/ExpandMore";
import ChevronRightRounded from "@mui/icons-material/ChevronRightRounded";
import { glyphSize } from "./surface/desktopSize";
import { mobileComposerPanelFrameSx, mobileComposerPanelHeaderMinHeight } from "./mobileComposerPrimitives";
import { ProviderIcon } from "./ProviderIcon";
import { NextAgentCue } from "./NextAgentCue";
import {
  continueHere,
  openContextDestination,
  saveSessionContext,
  withoutAgentSwitch,
} from "./sessionContext";
import { requestPickSession } from "./sessionPickRequest";
import { requestNewFrom } from "./sessionSettingsOpen";
import { useContinuation } from "./sessionHistory";
import { useSubscriptionAccounts } from "./subscriptionAccounts";
import { accountIdentity, sessionAccountIdentity } from "./accountIdentity";
import { contextCue } from "./contextCue";
import { trashSingleSession, useAnnouncedSessionContext, useSessionCueStoreState, useSessionEntry, useSessionLinks, useSessionOrTrashedEntry } from "./useSessionContextCueController";
import { SESSION_LINK_LABEL, type SessionLinkRow } from "./sessionLinks";
import { openSessionLink, SessionHandoffSource, useRestoreSession } from "./SessionHandoffSource";
import { SessionHistoryPeek } from "./SessionHistoryPeek";
import { hibernateAvailability, hibernateSession } from "./sessionHibernate";

export { useAnnouncedSessionContext };

/** Where a context cue renders. A pending choice changes the next send, so
 *  it stays on the Composer. Where the work continued stays in Session
 *  Settings with its actions. */
export type SessionContextCuePlacement = "composer" | "end";

const arrive = keyframes`
  from { opacity: 0; transform: translateY(6px); }
  to { opacity: 1; transform: none; }
`;

function cuePlacement(kind: string): SessionContextCuePlacement {
  return kind === "continued_in" ? "end" : "composer";
}

/** What the next message does (above the Composer), or where this
 *  conversation continued (Session Settings). Ordinary sessions render
 *  nothing and fetch nothing. */
export function SessionContextCue(
  { sessionId, desktop = false, placement = "composer" }: {
    sessionId: string;
    desktop?: boolean;
    placement?: SessionContextCuePlacement;
  },
): React.JSX.Element | null {
  const context = useAnnouncedSessionContext(sessionId);
  const { data: accounts } = useSubscriptionAccounts();
  const [busy, setBusy] = useState(false);
  const [hibernateError, setHibernateError] = useState("");
  const { session, machines } = useSessionCueStoreState(sessionId);
  const cue = contextCue(
    sessionId,
    context,
    (provider, account) => accountIdentity(accounts, provider, account).label,
  );
  if (!cue || !context || cuePlacement(cue.kind) !== placement) return null;
  // The original agent usually goes idle after a handoff; offer to free its
  // worker without stopping anything automatically.
  const canHibernate = cue.kind === "continued_in" && session !== undefined &&
    hibernateAvailability(session, machines) === "ready";
  const pending = cue.kind === "pending_agent" || cue.kind === "pending_links";
  const text = cue.kind === "pending_agent"
    ? `Your next message starts a new agent · ${cue.label}`
    : cue.kind === "pending_links"
    ? `Your next message links ${cue.count} session${
      cue.count === 1 ? "" : "s"
    } as context`
    : "Continued in a new agent";
  const action = pending
    ? {
      label: busy ? "Cancelling…" : "Cancel",
      run: () => {
        setBusy(true);
        void saveSessionContext(sessionId, {
          revision: context.revision,
          ...(cue.kind === "pending_agent"
            ? withoutAgentSwitch(context, sessionId)
            : { sources: [], next_agent: null }),
        }).catch(() => undefined).finally(() => setBusy(false));
      },
    }
    : {
      label: "Open",
      run: () => {
        if (context.delivery) openContextDestination(context.delivery, sessionId, { sourceHandoffResumed: Boolean(context.handoff_resumed || session?.handoff_resumed) });
      },
    };
  const hibernate = (): void => {
    setBusy(true);
    setHibernateError("");
    void hibernateSession(sessionId)
      .catch((error: unknown) =>
        setHibernateError(
          error instanceof Error ? error.message : "Could not hibernate",
        )
      )
      .finally(() => setBusy(false));
  };
  if (placement !== "composer") {
    // One quiet provenance row in Session Settings.
    return (
      <Box
        role="status"
        data-session-context-cue={cue.kind}
        data-session-provenance={placement}
        sx={{ display: "flex", alignItems: "center", minWidth: 0, color: "text.secondary" }}
      >
        <Stack
          direction="row"
          alignItems="center"
          spacing={0.5}
          sx={{ minWidth: 0, maxWidth: "100%" }}
        >
          <LinkOutlined
            sx={{ fontSize: glyphSize(16), flexShrink: 0, color: "primary.main" }}
          />
          <Typography
            variant="caption"
            noWrap
            sx={{ minWidth: 0 }}
            title={hibernateError || text}
          >
            {hibernateError || text}
          </Typography>
          <Button
            size="small"
            disabled={busy}
            onClick={action.run}
            sx={{ flexShrink: 0, minWidth: 0, px: 0.75, textTransform: "none" }}
          >
            {action.label}
          </Button>
          {canHibernate && (
            <Button
              size="small"
              disabled={busy}
              data-context-cue-hibernate
              title="Free this agent's memory; it resumes when you send here again"
              onClick={hibernate}
              sx={{ flexShrink: 0, minWidth: 0, px: 0.75, textTransform: "none" }}
            >
              Hibernate
            </Button>
          )}
        </Stack>
      </Box>
    );
  }
  // One more row of the Prompt stack: it borrows the Plan panel's frame and
  // label grammar, and sits on the Composer whose next send it changes.
  return (
    <Box
      role="status"
      aria-live="polite"
      aria-label={text}
      data-session-context-cue={cue.kind}
      data-composer-stack-slot="context"
      sx={{
        display: "flex",
        alignItems: "center",
        gap: 1,
        minWidth: 0,
        boxSizing: "border-box",
        animation: `${arrive} 180ms ease-out`,
        "@media (prefers-reduced-motion: reduce)": { animation: "none" },
        ...(desktop
          ? {
            flexShrink: 0,
            px: 1,
            borderBottom: 1,
            borderColor: "divider",
          }
          : {
            ...mobileComposerPanelFrameSx,
            bgcolor: "background.default",
            pl: 1.25,
            pr: 0.5,
            minHeight: mobileComposerPanelHeaderMinHeight,
          }),
      }}
    >
      {cue.kind === "pending_agent"
        ? <ProviderIcon provider={cue.provider} sx={{ fontSize: glyphSize(18), flexShrink: 0 }} />
        : <LinkOutlined sx={{ fontSize: glyphSize(18), flexShrink: 0, color: "primary.main" }} />}
      <Typography
        variant={desktop ? "caption" : "overline"}
        sx={{ flexShrink: 0, lineHeight: 1.4, ...(desktop && { fontWeight: 600 }) }}
      >
        Next message
      </Typography>
      {cue.kind === "pending_agent" ? (
        <NextAgentCue sessionId={sessionId} revision={context.revision} label={cue.label} />
      ) : (
        <Typography variant="caption" noWrap color="text.secondary" title={text} sx={{ flex: 1, minWidth: 0 }}>
          {cue.kind === "pending_links"
            ? `Links ${cue.count} session${cue.count === 1 ? "" : "s"} as context`
            : text}
        </Typography>
      )}
      <Button
        size="small"
        color="inherit"
        disabled={busy}
        onClick={action.run}
        sx={{ flexShrink: 0, minWidth: 0, color: "text.secondary", textTransform: "none" }}
      >
        {action.label}
      </Button>
    </Box>
  );
}

/** The Sessions-row form of the Composer cue: a staged next message is easy
 *  to forget once you leave the session, so its row keeps saying so. Rows of
 *  ordinary sessions fetch nothing. */
export function SessionNextMessageBadge(
  { sessionId }: { sessionId: string },
): React.JSX.Element | null {
  const context = useAnnouncedSessionContext(sessionId);
  const { data: accounts } = useSubscriptionAccounts();
  const cue = contextCue(
    sessionId,
    context,
    (provider, account) => accountIdentity(accounts, provider, account).short,
  );
  if (!cue || cue.kind === "continued_in") return null;
  const agent = cue.kind === "pending_agent";
  const label = agent ? `Next · ${cue.label}` : `Next · +${cue.count} context`;
  const description = agent
    ? `Your next message starts a new agent · ${cue.label}`
    : `Your next message links ${cue.count} session${cue.count === 1 ? "" : "s"} as context`;
  return (
    <HintTooltip title={description}>
      <Chip
        data-session-next-message={cue.kind}
        size="small"
        label={label}
        aria-label={description}
        icon={agent
          ? <ProviderIcon provider={cue.provider} sx={{ fontSize: "0.875rem !important" }} />
          : <LinkOutlined sx={{ fontSize: "0.875rem !important" }} />}
        sx={{
          height: "1.25rem", maxWidth: "10rem", minWidth: 0, flexShrink: 0,
          fontSize: "0.6875rem", fontWeight: 600, boxShadow: "none",
          color: "primary.main",
          border: "1px solid",
          borderColor: cssTint(tokenVar("accent.solid"), 0.45),
          bgcolor: (theme) => cssTint(tokenVar("accent.solid"), theme.palette.mode === "dark" ? 0.2 : 0.1),
          "& .MuiChip-icon": { ml: "0.375rem", mr: "-0.125rem", color: "inherit" },
          "& .MuiChip-label": { px: "0.5rem", overflow: "hidden", textOverflow: "ellipsis" },
        }}
      />
    </HintTooltip>
  );
}

/** The first thing a continuation or fork shows: one link back to where its
 *  work came from. Live sources open at the handoff point or preview in place;
 *  trashed sources open read-only without forcing Restore. */
export function SessionContinuedFrom(
  { sessionId }: { sessionId: string },
): React.JSX.Element | null {
  const links = useSessionLinks(sessionId);
  const source = links.find((link) => link.kind === "continued" || link.kind === "forked");
  if (!source) return null;
  return (
    <Box data-session-handoff="start" sx={{ alignSelf: "center", maxWidth: "100%", minWidth: 0 }}>
      <SessionHandoffSource link={source} />
    </Box>
  );
}

/** Replaces the Composer of a handed-off session. Writing here would silently
 *  split one piece of work in two, so the dock offers what can still happen:
 *  go to the session that took over, branch this agent with chosen options,
 *  deliberately keep working here as a second line, or clear this history. */
export function SessionHandedOffDock(
  { sessionId, desktop = false }: { sessionId: string; desktop?: boolean },
): React.JSX.Element | null {
  const session = useSessionEntry(sessionId);
  const latest = useContinuation(sessionId);
  const context = useAnnouncedSessionContext(sessionId, latest !== undefined);
  // A source kept open and handed off again names its current continuation.
  const continuation = useContinuation(sessionId, context?.delivery?.session_id);
  const { data: accounts } = useSubscriptionAccounts();
  const [busy, setBusy] = useState<"resume" | "trash" | null>(null);
  const [error, setError] = useState("");
  if (!session || !continuation || session.handoff_resumed) return null;
  const openContinuation = (): void => requestPickSession(continuation.id, continuation);
  const run = (kind: "resume" | "trash", action: () => Promise<void>): void => {
    setBusy(kind);
    setError("");
    void action()
      .catch((failure: unknown) =>
        setError(failure instanceof Error ? failure.message : "That did not work")
      )
      .finally(() => setBusy(null));
  };
  const account = sessionAccountIdentity(accounts, continuation).short;
  // Only this session's own handoff explains why it stayed out of Trash.
  const kept = context?.delivery?.session_id === continuation.id
    ? context.delivery.source_kept
    : undefined;
  return (
    <Box
      data-session-handed-off
      data-composer-stack-slot="handed-off"
      sx={{
        display: "flex",
        flexDirection: "column",
        gap: 1,
        minWidth: 0,
        boxSizing: "border-box",
        p: desktop ? 1.5 : 1.25,
        ...(desktop
          ? { flexShrink: 0 }
          : { ...mobileComposerPanelFrameSx, bgcolor: "background.default" }),
      }}
    >
      <Box sx={{ minWidth: 0 }}>
        <Typography variant="body2" noWrap sx={{ fontWeight: 600 }}>
          Continued in {continuation.title || "a new agent"} · {account}
        </Typography>
        <Typography variant="caption" color="text.secondary" sx={{ display: "block" }}>
          {kept ? `Kept as read-only history. ${kept}` : "This session is read-only history."}
        </Typography>
      </Box>
      {error && <Alert severity="error">{error}</Alert>}
      <Stack direction="row" spacing={0.5} useFlexGap flexWrap="wrap" alignItems="center">
        <Button
          variant="contained"
          disableElevation
          disabled={busy !== null}
          onClick={openContinuation}
          sx={{ flex: "1 1 6rem", minWidth: 0, textTransform: "none" }}
        >
          Open
        </Button>
        <Button
          disabled={busy !== null}
          data-session-handed-off-fork
          title="Choose the agent, subscription and options for a separate session from this conversation"
          onClick={() => requestNewFrom(sessionId)}
          sx={{ flexShrink: 0, textTransform: "none" }}
        >
          Fork…
        </Button>
        <Button
          disabled={busy !== null}
          data-session-handed-off-resume
          title="Keep writing here as well. This session and its continuation become two separate lines of work."
          onClick={() => run("resume", () => continueHere(sessionId))}
          sx={{ flexShrink: 0, textTransform: "none" }}
        >
          {busy === "resume" ? "Reopening…" : "Continue here"}
        </Button>
        <Button
          color="inherit"
          disabled={busy !== null}
          title="The continuation can read this history until Trash retention ends"
          onClick={() =>
            run("trash", async () => {
              await trashSingleSession(sessionId);
              openContinuation();
            })}
          sx={{ flexShrink: 0, color: "text.secondary", textTransform: "none" }}
        >
          {busy === "trash" ? "Moving…" : "Move to Trash"}
        </Button>
      </Stack>
    </Box>
  );
}

/** One session this conversation came from or read. Open while it exists;
 *  a source in Trash can come back, a deleted one stays as a named record. */
function SessionLink({ link }: { link: SessionLinkRow }): React.JSX.Element {
  const { session, trashedSession } = useSessionOrTrashedEntry(link.id);
  const meta = session ?? trashedSession;
  const { data: accounts } = useSubscriptionAccounts();
  const { busy, failure, restore } = useRestoreSession(link.id);
  const [peekOpen, setPeekOpen] = useState(false);
  const note = link.state === "trash" ? "In Trash" : link.state === "deleted" ? "Deleted" : "";
  const detail = [
    SESSION_LINK_LABEL[link.kind],
    meta && sessionAccountIdentity(accounts, meta).short,
    note,
  ].filter(Boolean).join(" · ");
  const open = link.state === "open";
  const peekable = link.state === "open" || link.state === "trash";
  const Icon = link.state === "deleted"
    ? LinkOffOutlined
    : link.kind === "forked"
    ? CallSplitOutlined
    : LinkOutlined;
  return (
    <>
      <Stack direction="row" alignItems="center" spacing={0.5} sx={{ minWidth: 0, maxWidth: "100%" }}>
        <ButtonBase
          data-session-link={link.state}
          disabled={!peekable}
          title={
            open
              ? "Open at the point it was linked"
              : link.state === "trash"
              ? "Preview conversation without restoring"
              : link.title
          }
          onClick={(): void => {
            if (open) openSessionLink(link, session);
            else if (link.state === "trash") setPeekOpen(true);
          }}
          sx={{
            flex: 1,
            minWidth: 0,
            minHeight: 44,
            gap: 1,
            px: 0.5,
            borderRadius: 1,
            justifyContent: "flex-start",
            textAlign: "left",
          }}
        >
          <Icon
            sx={{
              fontSize: glyphSize(18),
              flexShrink: 0,
              color: peekable ? "primary.main" : "text.disabled",
            }}
          />
          <Box sx={{ flex: 1, minWidth: 0 }}>
            <Typography variant="body2" noWrap color={peekable ? "text.primary" : "text.secondary"}>
              {link.title}
            </Typography>
            {(failure || detail) && <Typography
              variant="caption"
              noWrap
              color={failure ? "error" : "text.secondary"}
              sx={{ display: "block" }}
            >
              {failure || detail}
            </Typography>}
          </Box>
          {peekable && (
            <ChevronRightRounded
              sx={{ fontSize: glyphSize(18), flexShrink: 0, color: "text.secondary" }}
            />
          )}
        </ButtonBase>
        {link.state === "trash" && (
          <Button
            size="small"
            disabled={busy}
            onClick={restore}
            sx={{ flexShrink: 0, minWidth: 0, minHeight: 44, textTransform: "none" }}
          >
            Restore
          </Button>
        )}
      </Stack>
      {peekable && peekOpen && (
        <SessionHistoryPeek
          open={peekOpen}
          onClose={(): void => setPeekOpen(false)}
          link={link}
          session={session}
          onOpenSession={open ? (): void => openSessionLink(link, session) : undefined}
          onRestore={link.state === "trash" ? restore : undefined}
          restoring={busy}
        />
      )}
    </>
  );
}

/** Every link of this session, and where it continued, for Session Settings.
 *  Renders nothing for an ordinary session. */
export function SessionProvenance(
  { sessionId }: { sessionId: string },
): React.JSX.Element | null {
  const links = useSessionLinks(sessionId);
  const context = useAnnouncedSessionContext(sessionId);
  const { data: accounts } = useSubscriptionAccounts();
  const cue = contextCue(
    sessionId,
    context,
    (provider, account) => accountIdentity(accounts, provider, account).label,
  );
  const continued = cue?.kind === "continued_in";
  const [expanded, setExpanded] = useState(false);
  if (links.length === 0 && !continued) return null;
  return (
    <Stack data-session-provenance-list spacing={0.5} sx={{ minWidth: 0, pb: 1.5 }}>
      {links.length > 0 && (
        <ButtonBase
          data-session-links-toggle
          aria-expanded={expanded}
          onClick={(): void => setExpanded((value) => !value)}
          sx={{
            alignSelf: "flex-start",
            gap: 0.25,
            minHeight: 32,
            borderRadius: 1,
            color: "text.secondary",
          }}
        >
          <Typography variant="caption">
            {links.length === 1 ? "1 link" : `${links.length} links`}
          </Typography>
          <ExpandMore
            sx={{
              fontSize: glyphSize(16),
              transform: expanded ? "rotate(180deg)" : undefined,
            }}
          />
        </ButtonBase>
      )}
      {expanded && links.map((link) => <SessionLink key={link.id} link={link} />)}
      <SessionContextCue sessionId={sessionId} placement="end" />
    </Stack>
  );
}
