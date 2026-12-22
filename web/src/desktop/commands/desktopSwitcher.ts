import type { OrderedAttention } from "../attention/attentionRequests";
import { DESKTOP_RECENT_SHOWN, type DesktopRecentItem } from "../sessionVisits";

/** Waiting rows never crowd out the recent ones: nine rows have digits. */
export const SWITCHER_WAITING_SHOWN = 5;

export interface DesktopSwitcherList {
  readonly items: readonly DesktopRecentItem[];
  /** The previous item, wherever it landed: Enter is always Alt-Tab. */
  readonly initial: number;
}

function waitingLabel(request: Pick<OrderedAttention, "kind">): string {
  if (request.kind === "question") return "Question";
  if (request.kind === "unavailable") return "Needs you";
  return "Approval";
}

/** Shift Shift: sessions waiting for the user (longest first), then Recent. */
export function desktopSwitcherItems(
  waiting: readonly Pick<OrderedAttention, "kind" | "owner" | "sinceMs">[],
  recent: readonly DesktopRecentItem[],
): DesktopSwitcherList {
  const rows = new Map<string, DesktopRecentItem>();
  for (const request of waiting) {
    if (rows.size >= SWITCHER_WAITING_SHOWN) break;
    const { sessionId, sessionLabel, where, provider } = request.owner;
    if (rows.has(sessionId)) continue;
    rows.set(sessionId, {
      key: sessionId,
      kind: "session",
      title: sessionLabel,
      detail: where,
      at: request.sinceMs,
      provider,
      waiting: waitingLabel(request),
    });
  }
  for (const item of recent) {
    if (rows.size >= DESKTOP_RECENT_SHOWN) break;
    if (!rows.has(item.key)) rows.set(item.key, item);
  }
  const items = [...rows.values()];
  const previous = recent[0]?.key;
  return {
    items,
    initial: Math.max(
      0,
      items.findIndex((item) => item.key === previous),
    ),
  };
}
