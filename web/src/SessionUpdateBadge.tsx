import { cssTint, tokenVar } from "./ui/themes/variables";
import { uiSize, UI_TYPE } from "./ui/tokens/designTokens";
import Chip from "@mui/material/Chip";
import Schedule from "@mui/icons-material/Schedule";
import Upgrade from "@mui/icons-material/Upgrade";

import type { SessionMeta } from "./protocol";
import { sessionProviderUpdate } from "./providerUpdateOffer";
import { resourceWaitLabel, resourceWaitReason } from "./resourceWait";
import { HintTooltip } from "./HintTooltip";
import { StatusDiagnosticWidget } from "./ui/tooltip";

/** Session-list notice that a newer Provider release waits for this session.
 *  Passive: a tap opens the session, whose sheet or top bar offers the update. */
export function SessionUpdateBadge({ session }: { session: SessionMeta }) {
  const offer = sessionProviderUpdate(session);
  const waiting = resourceWaitReason(session);
  const turn = waiting !== undefined && session.resource_wait_kind === "start_turn";
  const stopped = waiting !== undefined && session.resource_wait_kind === "stopped";
  const reload = waiting !== undefined && session.resource_wait_action === "reload";
  if (!offer && !waiting) return null;
  const queued = Boolean(waiting) || offer?.when_idle === true;
  const description = waiting
    ? resourceWaitLabel(session)
    : queued
      ? `Updates to ${offer?.version ?? ""} after the current turn`
      : `Provider update available: ${session.provider_version ?? ""} → ${offer?.version ?? ""}`;
  return (
    <HintTooltip
      title={description}
      density="card"
      widget={
        <StatusDiagnosticWidget
          title={
            turn
              ? "Waiting to start"
              : stopped || reload
                ? "Waiting for you"
                : waiting
                  ? "Waiting for resources"
                  : "Provider update available"
          }
          tone={waiting && !turn ? "warning" : "info"}
          node={session.machine_id ?? "local"}
          reason={waiting || undefined}
          timing={
            turn
              ? "Starts by itself"
              : stopped
                ? "When you send the message"
                : reload
                  ? "When you reload the session runtime"
                  : waiting
                    ? "When resources permit"
                    : queued
                      ? "After the current turn"
                      : "Available now"
          }
          rows={[
            { label: "Provider", value: session.provider },
            ...(session.provider_version
              ? [{ label: "Current version", value: session.provider_version, mono: true }]
              : []),
            ...(offer ? [{ label: "Available version", value: offer.version, mono: true }] : []),
          ]}
        />
      }
    >
      <Chip
        data-session-update-badge
        data-session-update-queued={queued || undefined}
        size="small"
        variant="filled"
        color="primary"
        label={waiting ? (offer ? `Waiting · ${offer.version}` : "Waiting") : offer?.version}
        aria-label={description}
        icon={queued ? <Schedule /> : <Upgrade />}
        sx={{
          height: uiSize(18),
          flexShrink: 0,
          fontSize: UI_TYPE.xs,
          fontVariantNumeric: "tabular-nums",
          border: "1px solid transparent",
          color: tokenVar("accent.fg"),
          bgcolor: (theme) =>
            cssTint(tokenVar("accent.solid"), theme.palette.mode === "dark" ? 0.22 : 0.14),
          "& .MuiChip-icon": {
            fontSize: uiSize(12),
            ml: uiSize(4),
            mr: uiSize(-3),
            color: "inherit",
          },
          // A version is short and meaningless when cut; never ellipsize it.
          maxWidth: "none",
          "& .MuiChip-label": { px: uiSize(6), overflow: "visible" },
        }}
      />
    </HintTooltip>
  );
}
