// Background transcript prefetch (docs/offline-first-sync.md §Architecture 3,
// priority P2). Pure policy plus a small runner; the store owns the fetches.
//
// After the active session's bootstrap settles, the tails of sessions the user
// is likely to switch to are fetched in the background so a later switch, or a
// later offline open, paints from cache. Busy sessions come first: they are
// the ones changing. The transcript MRU follows, newest first, then listed
// sessions this device holds no tail of. Nothing here gates a send, and a
// session switch cancels everything queued.

import type { Status } from "./protocol.ts";

export interface HydrationStamp {
  at: number;
  generation: number;
  epoch: number;
  gap: number;
}

export function isFreshHydration(
  previous: HydrationStamp | undefined,
  current: HydrationStamp,
): boolean {
  return previous !== undefined && current.at - previous.at < 15_000 &&
    previous.generation === current.generation && previous.epoch === current.epoch &&
    previous.gap === current.gap;
}

interface PrefetchSession {
  readonly id: string;
  readonly created_at_ms?: number;
  readonly history_unavailable?: string;
  readonly status: Status;
  readonly trashed_at_ms?: number;
  readonly closing?: boolean;
  readonly parent_session_id?: string;
}

/** Idle sessions read per page start. The other cache slots stay free for
 * sessions that turn busy later. */
const UNREAD_AHEAD = 12;

export interface PrefetchCandidateInput {
  readonly sessions: readonly PrefetchSession[];
  /** The opened session: its bootstrap is P1 and never a prefetch. */
  readonly activeId: string | undefined;
  /** Transcript MRU, oldest first (the store's `transcriptSessionCache`). */
  readonly recent: readonly string[];
  readonly hydrated: ReadonlySet<string>;
  /** Upper bound so prefetches never evict the active session from the MRU. */
  readonly limit: number;
  /** Total transcript cache slots. A prefetch is speculative: it may only
   * fill free slots, never evict a cached transcript. Otherwise more busy
   * sessions than slots evict each other on every `sessions` broadcast and
   * refetch full bootstraps forever. Omitted means unbounded. */
  readonly capacity?: number;
  /** Sessions whose tail this device already stores. When given, listed idle
   * sessions without one are read last: on a slow line their first open would
   * otherwise wait for the whole tail. A stored one already opens at once. */
  readonly stored?: ReadonlySet<string>;
  /** When a session last changed. Without it the newest ones count. */
  readonly changed?: (id: string) => number | undefined;
  /** Also warm already-stored tails from the device, without a network read. */
  readonly restoreStored?: boolean;
}

/** Sessions worth fetching now, in priority order, capped at `limit`. */
export function prefetchCandidates(input: PrefetchCandidateInput): string[] {
  const available = input.sessions.filter(row => row.trashed_at_ms === undefined && !row.closing &&
    row.history_unavailable === undefined);
  const listed = new Set(available.map((session) => session.id));
  const cached = new Set(input.recent);
  // The opened session keeps a slot even before its own bootstrap touches it.
  let free = input.capacity === undefined ? Infinity : input.capacity - cached.size -
    (input.activeId !== undefined && !cached.has(input.activeId) ? 1 : 0);
  const out: string[] = [];
  const push = (id: string): void => {
    if (id === input.activeId || input.hydrated.has(id) || !listed.has(id)) return;
    if (out.includes(id)) return;
    // An already cached (but unhydrated) entry reuses its own slot.
    if (!cached.has(id)) {
      if (free <= 0) return;
      free -= 1;
    }
    out.push(id);
  };
  for (const session of input.sessions) {
    if (session.status === "busy") push(session.id);
  }
  for (let index = input.recent.length - 1; index >= 0; index -= 1) {
    push(input.recent[index]!);
  }
  if (input.stored !== undefined) {
    // The transport can list by id. Take a fixed window before removing
    // stored tails, or each restart would copy another dozen sessions.
    const at = (row: PrefetchSession): number => input.changed?.(row.id) ?? row.created_at_ms ?? 0;
    const newest = available.filter(row => row.parent_session_id === undefined)
      .sort((a, b) => at(b) - at(a))
      .slice(0, UNREAD_AHEAD);
    for (const row of newest) {
      if (cached.size + out.length >= UNREAD_AHEAD) break;
      if (input.restoreStored || !input.stored.has(row.id)) push(row.id);
    }
  }
  return out.slice(0, Math.max(0, input.limit));
}

export interface PrefetchRunner {
  /** Replace the queue with `ids`; sessions already in flight are kept. */
  schedule(ids: readonly string[]): void;
  /** Drop the queue and abort every fetch in flight (a switch preempts P2).
   * `except` keeps one fetch running: the session being opened may already
   * be in flight as a prefetch, and its bootstrap must not be thrown away. */
  cancel(except?: string): void;
  /** Remove one deleted session from the queue and abort it if in flight. */
  drop(id: string): void;
  readonly inFlight: readonly string[];
  readonly queued: readonly string[];
}

export function createPrefetchRunner(opts: {
  readonly concurrency: number;
  readonly start: (sessionId: string) => Promise<void>;
  readonly abort: (sessionId: string) => void;
}): PrefetchRunner {
  let queue: string[] = [];
  const inFlight = new Set<string>();
  let generation = 0;
  const pump = (): void => {
    while (inFlight.size < opts.concurrency && queue.length > 0) {
      const id = queue.shift()!;
      if (inFlight.has(id)) continue;
      inFlight.add(id);
      const started = generation;
      let settled: Promise<void>;
      try {
        settled = opts.start(id);
      } catch {
        settled = Promise.resolve();
      }
      void settled.catch(() => undefined).then(() => {
        inFlight.delete(id);
        if (started === generation) pump();
      });
    }
  };
  return {
    schedule(ids): void {
      queue = ids.filter((id) => !inFlight.has(id));
      pump();
    },
    cancel(except?: string): void {
      generation += 1;
      queue = [];
      for (const id of inFlight) {
        if (id !== except) opts.abort(id);
      }
    },
    drop(id: string): void {
      queue = queue.filter((queued) => queued !== id);
      if (inFlight.has(id)) opts.abort(id);
    },
    get inFlight(): readonly string[] {
      return [...inFlight];
    },
    get queued(): readonly string[] {
      return [...queue];
    },
  };
}
