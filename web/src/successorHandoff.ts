import type { CachedAncestorSegment, LineageHop, SessionLineageResponse } from "./ancestorHistory";
import { linkTimeline } from "./derive";
import type { ContentBlock, Envelope, SessionMeta } from "./protocol";
import { fromWire } from "./queueWire";
import { clearOptTimers, rt, setInteractiveState } from "./store/state";
import { INACTIVE_HISTORY_TAIL } from "./store/types";
import { retainedEventCountForRows } from "./timelineRetention";

/** What the device that sent a Replace or Fork already knows about it. */
export interface SuccessorHandoff {
  /** The first message, shown until the successor echoes it. */
  readonly message?: { operation: string; text: string; content: unknown[] } | undefined;
  /** Exclusive cutoff of a fork taken from an earlier turn. */
  readonly beforeSeq?: number | undefined;
  readonly sourceTrashed?: boolean | undefined;
}

interface FreshSuccessor {
  readonly child: SessionMeta;
  readonly sourceId: string;
  beforeSeq: number | undefined;
  sourceTrashed: boolean;
  inherited?: InheritedLineage | null;
}

export interface InheritedLineage {
  readonly lineage: SessionLineageResponse;
  readonly segment: CachedAncestorSegment;
}

/** Covers the slowest hydration worth smoothing; afterwards the Controller's
 * lineage and the ordinary caches are the only sources. */
const FRESH_SUCCESSOR_MS = 60_000;
/** A bubble without an echo or queue row by then no longer describes anything. */
const HANDOFF_BUBBLE_MS = 30_000;
const INHERITED_ROWS = 60;
const fresh = new Map<string, FreshSuccessor>();

/** A successor created moments ago from a session whose history this device
 * holds. Its reader shows that history at once and never a loading state. */
export function hasInheritedHistory(sessionId: string): boolean {
  return inheritedLineage(sessionId) !== undefined;
}

export function forgetSuccessor(sessionId?: string): void {
  if (sessionId === undefined) {
    fresh.clear();
    return;
  }
  for (const [id, entry] of fresh) {
    if (id === sessionId || entry.sourceId === sessionId) fresh.delete(id);
  }
}

function sourceMeta(sourceId: string): SessionMeta | undefined {
  return (
    rt.state.sessionsById.get(sourceId) ?? rt.rawSessions.find((session) => session.id === sourceId)
  );
}

/** The newest contiguous run of the source, strictly below the cutoff. */
function inheritedSegment(
  sourceId: string,
  beforeSeq: number | undefined,
): CachedAncestorSegment | null {
  const timeline = rt.state.timelines.get(sourceId);
  const paging = rt.state.pagination.get(sourceId);
  if (!timeline || !paging) return null;
  // Retained checkpoints (Plan, permissions) may precede the loaded run.
  const start = paging.reachedStart ? 0 : (paging.beforeSeq ?? 0);
  const run = timeline.filter(
    (event) => event.seq >= start && (beforeSeq === undefined || event.seq < beforeSeq),
  );
  if (run.length === 0) return null;
  const retain = retainedEventCountForRows(run, INACTIVE_HISTORY_TAIL, INHERITED_ROWS);
  const trimmed = retain < run.length;
  const events: Envelope[] = linkTimeline(trimmed ? run.slice(-retain) : run, timeline);
  const reachedStart = paging.reachedStart && !trimmed;
  return {
    events,
    reachedStart,
    nextBeforeSeq: reachedStart ? null : events[0]!.seq,
    // The Controller's frozen prefix still has to confirm this copy.
    isSealed: false,
  };
}

/** The lineage a just-created successor starts with, read from the source this
 * device was showing. Computed once, at the switch, because leaving the source
 * releases its history. `fetchSessionLineage` then confirms it in place. */
export function inheritedLineage(sessionId: string): InheritedLineage | undefined {
  const entry = fresh.get(sessionId);
  if (!entry) return undefined;
  if (entry.inherited === undefined) {
    const { child, sourceId } = entry;
    const segment = inheritedSegment(sourceId, entry.beforeSeq);
    const source = sourceMeta(sourceId);
    if (!segment) {
      entry.inherited = null;
    } else {
      const trashed = entry.sourceTrashed || source?.trashed_at_ms != null;
      const hop: LineageHop = {
        depth: 1,
        session_id: sourceId,
        child_session_id: sessionId,
        kind: child.continued_from === sourceId ? "replace" : "linked_fork",
        before_seq: entry.beforeSeq ?? segment.events.at(-1)!.seq + 1,
        title: source?.title ?? child.title ?? "",
        provider: source?.provider ?? child.provider,
        parent_state: trashed ? "trashed" : "live",
        history_state: "live",
        edge_version: 1,
        segment_id: null,
        created_at_ms: child.created_at_ms ?? Date.now(),
      };
      entry.inherited = {
        segment,
        lineage: { session_id: sessionId, hops: [hop], branches: [] },
      };
    }
  }
  return entry.inherited ?? undefined;
}

/** Show the first message in the successor before its queue or echo arrives.
 * It shares the client message id of both, so either replaces it in place. The
 * Controller already owns its delivery, so it carries no local send status. */
function showFirstMessage(
  sessionId: string,
  message: NonNullable<SuccessorHandoff["message"]>,
): void {
  const cmid = `context-${message.operation}`;
  const shown = rt.state.optimisticMessages.get(sessionId) ?? [];
  if (
    shown.some((row) => row.cmid === cmid) ||
    rt.state.timelines.get(sessionId)?.some((event) => event.cmid === cmid)
  )
    return;
  const [row] = fromWire([
    { id: cmid, cmid, text: message.text, content: message.content as ContentBlock[] },
  ]);
  if (!row) return;
  const optimisticMessages = new Map(rt.state.optimisticMessages);
  optimisticMessages.set(sessionId, [...shown, row]);
  rt.state = { ...rt.state, optimisticMessages };
  globalThis.setTimeout(() => {
    const rows = rt.state.optimisticMessages.get(sessionId);
    if (!rows?.some((candidate) => candidate.cmid === cmid)) return;
    clearOptTimers(cmid);
    const next = new Map(rt.state.optimisticMessages);
    const kept = rows.filter((candidate) => candidate.cmid !== cmid);
    if (kept.length > 0) next.set(sessionId, kept);
    else next.delete(sessionId);
    setInteractiveState({ ...rt.state, optimisticMessages: next });
  }, HANDOFF_BUBBLE_MS);
}

/** Prepare a successor before anything can present it: from the send receipt,
 * or from its first broadcast when the source's Trash broadcast overtakes that
 * receipt and the reader follows the source there. Idempotent. */
export function admitSuccessor(child: SessionMeta, handoff: SuccessorHandoff): void {
  const sourceId = child.continued_from ?? child.forked_from;
  if (sourceId === undefined) return;
  const existing = fresh.get(child.id);
  if (existing) {
    existing.sourceTrashed ||= handoff.sourceTrashed === true;
  } else if (
    // A busy source is cut at a turn the Controller chooses.
    child.continued_from !== undefined ||
    handoff.beforeSeq !== undefined ||
    sourceMeta(sourceId)?.status !== "busy"
  ) {
    const entry: FreshSuccessor = {
      child,
      sourceId,
      beforeSeq: handoff.beforeSeq,
      sourceTrashed: handoff.sourceTrashed === true,
    };
    fresh.set(child.id, entry);
    globalThis.setTimeout(() => {
      if (fresh.get(child.id) === entry) fresh.delete(child.id);
    }, FRESH_SUCCESSOR_MS);
  }
  if (handoff.message) showFirstMessage(child.id, handoff.message);
  // The reader may move there in this very task. Present its current status
  // and message now, not one coalesced store frame after the switch.
  setInteractiveState({ ...rt.state });
}
