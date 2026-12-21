import { useEffect, useState } from "react";
import { retrySyncNow, useSyncStatus } from "./useDesktopStoreControllers";
import { SYNC_RECOVERED_FLASH_MS, syncNoticeDelay } from "../syncStatus";
import {
  desktopConnectionPresentation,
  type DesktopConnectionPresentation,
  isDesktopConnectionOutage,
  shellConnectionNotice,
} from "./shell/resilienceModel";
import { ConnectionNoticeStrip } from "./ConnectionNoticeStrip";

/** A brief reconnect stays in the status line. Once an outage has earned
 * its card, keep that same ToastSurface through every attempt, backoff and
 * the short success flash. */
export function DesktopConnectionNotice(): React.JSX.Element | null {
  const status = useSyncStatus();
  const [previous, setPrevious] = useState<DesktopConnectionPresentation>(null);
  const [, tick] = useState(0);
  const now = Date.now();
  const presented = desktopConnectionPresentation(status, previous, now);
  // Track visibility without a frame showing null on phase transitions
  // or depending on a timer from the previous phase.
  if (previous !== presented) setPrevious(presented);

  useEffect(() => {
    const update = () => tick((value) => value + 1);
    if (!isDesktopConnectionOutage(status.phase) && presented !== "recovered") return;
    if (presented === null || presented === "recovered") {
      const deadline =
        presented === null
          ? syncNoticeDelay(status, Date.now())
          : Math.max(0, status.since + SYNC_RECOVERED_FLASH_MS - Date.now());
      // Another failed retry, not time, decides: its status re-renders this.
      if (deadline === null) return;
      const timer = globalThis.setTimeout(update, deadline);
      return () => globalThis.clearTimeout(timer);
    }
    // A visible countdown ticks even when no sync frames arrive. Its retry
    // deadline gets an exact update as well as the once-per-second detail.
    const interval = globalThis.setInterval(update, 1000);
    const deadline =
      status.retryAt !== undefined && status.retryAt > Date.now()
        ? globalThis.setTimeout(update, status.retryAt - Date.now())
        : undefined;
    return () => {
      globalThis.clearInterval(interval);
      globalThis.clearTimeout(deadline);
    };
  }, [presented, status]);

  const notice = shellConnectionNotice(status, presented, now);
  if (notice === null) return null;
  return (
    <ConnectionNoticeStrip notice={notice} fenced={presented === "fenced"} onRetry={retrySyncNow} />
  );
}
