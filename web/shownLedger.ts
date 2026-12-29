// Which service state the transcript of a session came from. After a restore
// another conversation can stand under the same ID, so the mark stays with
// the events themselves, in the page and in the copy on this device.
import type { ReplicaTail } from "./src/replica";

const live = new Map<string, string | undefined>();
const kept = new Map<string, string | undefined>();
type Marked = { readonly matrix_ledger?: string };

export function transcriptShown(session: string, mark: unknown): void {
  live.set(session, typeof mark === "string" ? mark : undefined);
}
/** The copy carries the mark in its last event. */
export function marked(session: string, tail: ReplicaTail | null): ReplicaTail | null {
  const last = tail?.events.at(-1);
  if (!tail || !last) return tail;
  const { matrix_ledger: _old, ...event } = last as typeof last & Marked;
  const mark = live.get(session);
  return { ...tail, events: [...tail.events.slice(0, -1), { ...event, ...(mark ? { matrix_ledger: mark } : {}) } as typeof last] };
}
export function transcriptKept(session: string, tail: ReplicaTail | null): void {
  kept.set(session, (tail?.events.at(-1) as Marked | undefined)?.matrix_ledger);
}

/** The mark of the row, unless the transcript below it came from elsewhere. */
export function shownLedger(
  session: string, row: string | undefined, source: "live" | "replica" | undefined, events: boolean,
): string | undefined {
  if (!source || !events) return row;
  return (source === "live" ? live : kept).get(session) === row ? row : undefined;
}
