import type { PaneSlotId } from "../stage/tilingStore";
import type { AttentionRequest, OrderedAttention } from "./attentionRequests";

export const ATTENTION_SNOOZE_MS = 10 * 60_000;

export interface VisibleAttentionPane {
  readonly sessionId: string;
  readonly paneId: PaneSlotId | null;
}

export interface AttentionSelection {
  readonly selectedBannerKey: string | null;
  readonly peekKey: string | null;
}

export const EMPTY_SELECTION: AttentionSelection = { selectedBannerKey: null, peekKey: null };

export type SnoozedAttention = ReadonlyMap<string, number>;

/** Live order belongs to the observer: permission seq is per session, not
 * a wall clock. Keep the first observation across call refreshes; do not
 * re-age on focus, a new pane, snooze, or stream updates. */
export function createAttentionOrder() {
  let sequence = 0;
  let previous: OrderedAttention[] = [];
  return (requests: readonly AttentionRequest[], now: number): OrderedAttention[] => {
    const byKey = new Map(previous.map((request) => [request.key, request]));
    const rows = requests.map((request) => {
      const exact = byKey.get(request.key);
      // Hydration can supply details for an already waiting session. Do not
      // put that older request behind a new live arrival just because its
      // transcript was cold. The same holds for a call batch that grows.
      const older =
        exact ??
        previous.find(
          (old) =>
            old.owner.sessionId === request.owner.sessionId &&
            (old.kind === "unavailable" ||
              (old.kind === "call" &&
                request.kind === "call" &&
                old.approval.request_ids?.some((id) =>
                  request.approval.request_ids?.includes(id),
                ))),
        );
      const sinceMs = older?.sinceMs ?? now;
      const order = older?.order ?? sequence++;
      return { ...request, sinceMs, order };
    });
    previous = rows.sort((a, b) => a.order - b.order);
    return previous;
  };
}

function preferredPresentation(a: OrderedAttention, b: OrderedAttention): OrderedAttention {
  if (a.kind === "call" && b.kind === "call") {
    const revised = (b.approval.prompt_revision ?? 0) - (a.approval.prompt_revision ?? 0);
    if (revised !== 0) return revised > 0 ? b : a;
    return a.source === "live" ? a : b;
  }
  if (
    a.kind === "unavailable" ||
    b.kind === "unavailable" ||
    a.kind === "call" ||
    b.kind === "call" ||
    a.kind === "install" ||
    b.kind === "install"
  )
    return a;
  if (a.source !== b.source) return a.source === "timeline" ? a : b;
  return b.item.seq > a.item.seq ? b : a;
}

/** One owner slot per session, even if two stage views happen to show that
 * session. A snooze removes only the foreign banner, never its on-screen dock. */
export function partitionAttention(
  requests: readonly OrderedAttention[],
  visible: readonly VisibleAttentionPane[],
  snoozed: SnoozedAttention,
  selection: AttentionSelection,
  now: number,
  inContext: ReadonlySet<string> = new Set(),
  visitedRequestKey?: string | null,
) {
  const docks = new Map<string, { paneId: PaneSlotId | null; requests: OrderedAttention[] }>();
  for (const pane of visible) {
    if (!docks.has(pane.sessionId))
      docks.set(pane.sessionId, { paneId: pane.paneId, requests: [] });
  }
  const banner: OrderedAttention[] = [];
  const available: OrderedAttention[] = [];
  let count = 0;
  let snoozedCount = 0;
  const unique = new Map<string, OrderedAttention>();
  for (const request of requests) {
    const known = unique.get(request.identity);
    unique.set(request.identity, known ? preferredPresentation(known, request) : request);
  }
  for (const request of [...unique.values()].sort((a, b) => a.order - b.order)) {
    count += request.count;
    if (inContext.has(request.identity)) continue;
    const dock = docks.get(request.owner.sessionId);
    if (dock) dock.requests.push(request);
    else if ((snoozed.get(request.key) ?? 0) > now) {
      snoozedCount += request.count;
      continue;
    } else banner.push(request);
    available.push(request);
  }
  const selected = banner.find((request) => request.key === selection.selectedBannerKey);
  const currentBanner = selected ?? banner[0] ?? null;
  // Go explicitly focused this presented request in its session's dock.
  // Keep that target through the jump; a new explicit banner selection
  // still wins, and manual navigation clears the armed jumplist visit.
  const visited = available.find(
    (request) => request.key === visitedRequestKey && docks.has(request.owner.sessionId),
  );
  return {
    docks,
    banner,
    currentBanner,
    target: selected ?? visited ?? available[0] ?? null,
    peek: currentBanner !== null && currentBanner.key === selection.peekKey,
    count,
    snoozedCount,
  };
}

export type AttentionPartition = ReturnType<typeof partitionAttention>;

export function stepAttentionBanner(
  partition: AttentionPartition,
  delta: -1 | 1,
): AttentionSelection {
  if (!partition.currentBanner || partition.banner.length === 0) return EMPTY_SELECTION;
  const index = partition.banner.indexOf(partition.currentBanner);
  const next =
    partition.banner[(index + delta + partition.banner.length) % partition.banner.length]!;
  return { selectedBannerKey: next.key, peekKey: partition.peek ? next.key : null };
}

export function snoozeAttention(
  state: SnoozedAttention,
  requestKey: string,
  now: number,
): SnoozedAttention {
  return new Map(state).set(requestKey, now + ATTENTION_SNOOZE_MS);
}

export function pruneAttentionSnoozes(state: SnoozedAttention, now: number): SnoozedAttention {
  const next = new Map([...state].filter(([, until]) => until > now));
  return next.size === state.size ? state : next;
}
