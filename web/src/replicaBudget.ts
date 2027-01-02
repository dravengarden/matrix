// What this device keeps of the conversations, in one small record, and which
// of it goes first when it is more than the device should carry.
export interface Kept {
  /** When it was last written or opened. */
  readonly at: number;
  /** Bytes of the newest part and of what was read before it. */
  readonly tail: number;
  readonly older: number;
  /** Everything of the service up to here is in the newest part. */
  readonly through?: number;
}
export type KeptSessions = Readonly<Record<string, Kept>>;
/** `null` forgets a session. */
export type KeptChange = Partial<Kept> | null;

export const KEPT_SESSIONS = 64;
/** The newest parts take at most 8 MiB of it, so only read-back parts yield. */
export const KEPT_BYTES = 16 * 1024 * 1024;

const count = (value: unknown): value is number =>
  typeof value === "number" && Number.isFinite(value) && value >= 0;

/** A record of another shape is no record: the next listing starts a new one. */
export function decodeKept(value: unknown): KeptSessions {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return {};
  return Object.fromEntries(Object.entries(value).filter(([, row]: [string, unknown]) => {
    if (typeof row !== "object" || row === null) return false;
    const { at, tail, older, through } = row as Record<string, unknown>;
    return count(at) && count(tail) && count(older) && (through === undefined || count(through));
  })) as KeptSessions;
}

export function changeKept(kept: KeptSessions, changes: ReadonlyMap<string, KeptChange>): KeptSessions {
  const next: Record<string, Kept> = { ...kept };
  for (const [id, change] of changes) {
    if (change === null) delete next[id];
    else if (next[id] !== undefined || change.tail !== undefined) next[id] = { at: 0, tail: 0, older: 0, ...next[id], ...change };
  }
  return next;
}

/** What has to go, least recently used first. */
export function surplus(
  kept: KeptSessions, sessions = KEPT_SESSIONS, bytes = KEPT_BYTES,
): { readonly whole: readonly string[]; readonly older: readonly string[] } {
  const rows = Object.entries(kept).sort(([, a], [, b]) => a.at - b.at);
  const whole = rows.splice(0, Math.max(0, rows.length - sessions)).map(([id]) => id);
  let total = rows.reduce((sum, [, row]) => sum + row.tail + row.older, 0);
  const older: string[] = [];
  for (const [id, row] of rows) {
    if (total <= bytes) break;
    if (row.older === 0) continue;
    older.push(id);
    total -= row.older;
  }
  return { whole, older };
}
