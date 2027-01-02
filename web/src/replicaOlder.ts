// The part of a conversation before its stored tail that somebody has read on
// this device: one unbroken run of events that ends inside or behind the tail.
// It is read only when somebody scrolls back, never at the start of the page.
import { dropEventsBefore, lastContextClearSeq } from "./canonicalTimeline.ts";
import type { HistoryPage } from "./historyFetch.ts";
import type { Envelope } from "./protocol.ts";
import { sameEvent, trimReplicaTail } from "./replicaTail.ts";

export const OLDER_MAX_BYTES = 1024 * 1024;
const OLDER_MAX_EVENTS = 4000;
const PAGE_EVENTS = 200;

export interface ReplicaOlder {
  readonly events: readonly Envelope[];
  /** Where the service continues before the first event. */
  readonly before: number | null;
  readonly reachedStart: boolean;
}

export function boundOlder(run: ReplicaOlder): ReplicaOlder {
  const cleared = lastContextClearSeq(run.events);
  const kept = cleared === null ? run.events : dropEventsBefore(run.events, cleared);
  const events = trimReplicaTail(kept, { maxEvents: OLDER_MAX_EVENTS, maxBytes: OLDER_MAX_BYTES });
  return events.length === run.events.length
    ? run
    : { events, before: events[0]?.seq ?? null, reachedStart: false };
}

/** Two runs are one only when they share an event. Otherwise the new one stays. */
export function joinOlder(stored: ReplicaOlder | null, next: ReplicaOlder): ReplicaOlder {
  const first = next.events[0];
  if (stored === null || first === undefined) return boundOlder(next);
  const held = new Map(stored.events.map((event) => [event.seq, event]));
  const shared = next.events.filter((event) => held.has(event.seq));
  if (shared.length === 0 || shared.some((event) => !sameEvent(held.get(event.seq)!, event))) return boundOlder(next);
  const earlier = stored.events.filter((event) => event.seq < first.seq);
  const last = next.events.at(-1)!.seq;
  const later = stored.events.filter((event) => event.seq > last);
  return boundOlder({
    events: [...earlier, ...next.events, ...later],
    ...(earlier.length > 0
      ? { before: stored.before, reachedStart: stored.reachedStart }
      : { before: next.before, reachedStart: next.reachedStart }),
  });
}

/** The page before `beforeSeq`, when the run surely holds all of it. */
export function olderPage(run: ReplicaOlder, beforeSeq: number): HistoryPage | null {
  const last = run.events.at(-1);
  if (last === undefined || beforeSeq > last.seq) return null;
  const end = run.events.findIndex((event) => event.seq >= beforeSeq);
  if (end <= 0) return null;
  const start = Math.max(0, end - PAGE_EVENTS);
  const events = run.events.slice(start, end);
  return {
    events,
    reached_start: start === 0 && run.reachedStart,
    next_before_seq: start > 0 ? events[0]!.seq : run.before,
  };
}
