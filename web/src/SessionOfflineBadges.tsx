import { useHeldWhile } from "./sessions/useHeldWhile";
import CloudOffOutlined from "@mui/icons-material/CloudOffOutlined";
import { ButtonBase, CircularProgress, Typography } from "@mui/material";
import { useEffect, useState } from "react";
import { useSessionTailCached, useSessionObligations, useSyncStatus } from "./useSessionMetaStore";
import { desktopSize, glyphSize } from "./surface/desktopSize";
import { requestSyncSheet } from "./syncSheetRequest";
import {
  relativeAge,
  syncNoticeDelay,
  syncStatusLabel,
  syncStatusTone,
} from "./syncStatus";

// Session-list chrome for the offline-first contract
// (docs/offline-first-sync.md §User experience, "Sessions drawer"). Every
// element here sits on the Mobile swipe path, so it is paint-only: no
// transform, no shadow, no work on finger-down.

/** Pending offline sends only; held messages are handled at the next send. */
import { SessionCacheGlyphView, SessionObligationBadgeView } from "./SessionOfflineBadgesView";
export { SessionCacheGlyphView, SessionObligationBadgeView } from "./SessionOfflineBadgesView";

export function SessionObligationBadge({
  sessionId,
}: {
  sessionId: string;
}): React.JSX.Element | null {
  const { pending } = useSessionObligations(sessionId);
  return <SessionObligationBadgeView pending={pending} />;
}

export function SessionCacheGlyph({
  sessionId,
  active,
}: {
  sessionId: string;
  active: boolean;
}): React.JSX.Element | null {
  const status = useSyncStatus();
  if (active || status.phase === "live") return null;
  return <OfflineCacheGlyph sessionId={sessionId} />;
}

function OfflineCacheGlyph({ sessionId }: { sessionId: string }): React.JSX.Element | null {
  const cached = useSessionTailCached(sessionId);
  return <SessionCacheGlyphView visible={!cached} />;
}

/** The sessions drawer's own connection line while the Hub is not live: the
 * phase, when the list was last synced, and a tap into the connection sheet.
 * The floating pill hides while the drawer is open, so this is the single
 * indicator on that surface. It waits for the same notice gate, so a
 * reconnect blip never flashes it. */
export function SessionsSyncedCaption({
  hold = false,
}: {
  /** While someone reads the list below, the caption neither opens nor gives
   * up its row. */
  hold?: boolean;
}): React.JSX.Element | null {
  const status = useSyncStatus();
  const [now, setNow] = useState(() => Date.now());
  const live = status.phase === "live";
  useEffect(() => {
    if (live) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1_000);
    return () => clearInterval(timer);
  }, [live, status.since]);
  const due = syncNoticeDelay(status, now) === 0;
  const shown = useHeldWhile(hold, due);
  if (!(hold ? shown : due)) return null;
  const age = relativeAge(status.lastLiveAt, now);
  const label = syncStatusLabel(status, now) ?? "Reconnecting…";
  const tone = syncStatusTone(status.phase);
  const busy = status.phase === "connecting" || status.phase === "waiting";
  return (
    <ButtonBase
      role="status"
      aria-live="polite"
      onClick={requestSyncSheet}
      sx={{
        visibility: due ? undefined : "hidden",
        display: "flex",
        width: "100%",
        justifyContent: "flex-start",
        alignItems: "center",
        gap: 0.75,
        px: 2,
        py: 0.75,
        textAlign: "left",
        color: `${tone}.main`,
      }}
    >
      {busy ? (
        <CircularProgress size={desktopSize(12)} color="inherit" thickness={5} />
      ) : (
        <CloudOffOutlined sx={{ fontSize: glyphSize(15), flexShrink: 0 }} />
      )}
      <Typography variant="caption" sx={{ fontWeight: 600 }}>
        {label}
      </Typography>
      <Typography variant="caption" sx={{ color: "text.secondary", minWidth: 0 }} noWrap>
        {age === null ? "· list may be out of date" : `· list from ${age}`}
      </Typography>
    </ButtonBase>
  );
}
