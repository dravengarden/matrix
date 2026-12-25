import { Alert, Box, Button, Stack, Typography } from "@mui/material";
import PauseCircleOutlineRounded from "@mui/icons-material/PauseCircleOutlineRounded";
import { useRef, useState } from "react";
import { sessionAccountIdentity } from "./accountIdentity";
import { type HeldPrompts, releaseHeldPrompts, useDeliveryOptions } from "./deliveryPolicy";
import { mobileComposerPanelHeaderMinHeight } from "./mobileComposerPrimitives";
import type { SessionMeta } from "./protocol";
import { providerName } from "./providerPresentation";
import { ConfirmSheet } from "./Sheet";
import { useSubscriptionAccounts } from "./subscriptionAccounts";
import { desktopSize, glyphSize } from "./surface/desktopSize";
import { useComposerQueue } from "./composer/useComposerDraftController";
import { useSessionByIdFromList } from "./useSessionMetaStore";

function since(ms: number): string {
  const at = new Date(ms);
  const time = at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  if (at.toDateString() === new Date().toDateString()) return time;
  return `${at.toLocaleDateString([], { day: "numeric", month: "short" })}, ${time}`;
}

/** What waits, why and since when. `account` names the account. */
export function heldPromptsText(held: HeldPrompts, account: string) {
  const all = held.holds.some((hold) => hold.account);
  const time = since(Math.min(...held.holds.map((hold) => hold.since_ms)));
  const which = `${held.claude ? "Claude account" : "account"}${account ? ` ${account}` : ""}`;
  return {
    title: `Automatic prompts wait since ${time}`,
    reason: all
      ? `The sessions on the ${which} sent too many by themselves.`
      : `This session sent too many by itself${held.claude ? `, on the ${which}` : ""}.`,
    effect: all
      ? `The automatic prompts of all sessions on the ${which} go on.`
      : `The automatic prompts of this session go on${held.claude ? `, on the ${which}` : ""}.`,
  };
}

/** The composer's line while the storm guard holds a session's automatic prompts.
 * Only what waits in the queue can be held, so an empty queue asks nothing. */
export function HeldPromptsStatus({
  sessionId,
  desktop,
}: {
  sessionId: string;
  desktop: boolean;
}): React.JSX.Element | null {
  const session = useSessionByIdFromList(sessionId);
  const rows = useComposerQueue(sessionId);
  // A hold of the account comes without any change of this queue. The session says so.
  const held_since = session?.prompts_held_since_ms ?? "";
  const when = `${session?.status ?? ""} ${held_since} ${rows.map((row) => row.id).join(" ")}`;
  const { options } = useDeliveryOptions(sessionId, rows.length > 0, when);
  const held = rows.length > 0 ? options?.automatic_prompts : null;
  if (!session || !held?.holds.length) return null;
  return <HeldPromptsRow session={session} held={held} desktop={desktop} />;
}

function HeldPromptsRow({
  session,
  held,
  desktop,
}: {
  session: SessionMeta;
  held: HeldPrompts;
  desktop: boolean;
}): React.JSX.Element {
  const { data } = useSubscriptionAccounts();
  const [asked, setAsked] = useState<readonly number[] | null>(null);
  const [busy, setBusy] = useState(false);
  const asking = useRef(false);
  const [error, setError] = useState("");
  const label = sessionAccountIdentity(data, session)?.label;
  const account =
    (label && `“${label}”`) ??
    (held.claude
      ? ""
      : `for ${providerName(session.provider, session.provider_version, session.provider_generation_digest)}`);
  const text = heldPromptsText(held, account);
  async function release(holds: readonly number[]): Promise<void> {
    // A second press comes before the button is drawn as busy.
    if (asking.current) return;
    asking.current = true;
    setBusy(true);
    setError("");
    try {
      await releaseHeldPrompts(session.id, holds);
      setAsked(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "The prompts still wait.");
    } finally {
      asking.current = false;
      setBusy(false);
    }
  }
  return (
    <Stack
      data-held-prompts
      data-composer-stack-slot="quota"
      role="status"
      aria-live="polite"
      direction="row"
      alignItems="center"
      spacing={0.75}
      sx={{
        flexShrink: 0,
        width: "100%",
        minWidth: 0,
        boxSizing: "border-box",
        px: desktop ? 1 : 1.5,
        // The words of the button do not fit beside the reason on a phone.
        ...(desktop ? { py: 0.5 } : { pt: 0.5, flexWrap: "wrap", justifyContent: "flex-end" }),
        minHeight: desktop ? desktopSize(28) : mobileComposerPanelHeaderMinHeight,
        ...(desktop && { borderBottom: 1, borderColor: "divider" }),
      }}
    >
      <PauseCircleOutlineRounded
        sx={{ fontSize: glyphSize(16), flexShrink: 0, color: "warning.main" }}
      />
      <Typography
        variant="caption"
        component="span"
        sx={{ flex: desktop ? 1 : "1 1 80%", minWidth: 0, color: "text.secondary", overflowWrap: "anywhere" }}
      >
        <Box component="span" sx={{ color: "text.primary", fontWeight: 650 }}>
          {text.title}
        </Box>
        {" · "}
        {text.reason} Your own prompts still go.
      </Typography>
      <Button
        size={desktop ? "small" : "medium"}
        sx={{ flexShrink: 0, textTransform: "none", ...(!desktop && { minHeight: 46 }) }}
        onClick={() => {
          setError("");
          setAsked(held.holds.map((hold) => hold.id));
        }}
        data-held-prompts-release
      >
        Let automatic prompts go on
      </Button>
      <ConfirmSheet
        open={asked !== null}
        onClose={() => setAsked(null)}
        title="Let automatic prompts go on?"
        confirm={{
          label: "Let them go on",
          busy,
          onConfirm: () => release(asked ?? []),
          confirmProps: { "data-held-prompts-confirm": "true" },
        }}
      >
        <Stack spacing={1}>
          <Typography variant="body2">
            {text.reason} First check that nothing here repeats itself.
          </Typography>
          <Typography variant="body2">
            {text.effect} They leave one after another. A prompt that may have arrived already is
            not sent again.
          </Typography>
          {error && <Alert severity="warning">{error}</Alert>}
        </Stack>
      </ConfirmSheet>
    </Stack>
  );
}
