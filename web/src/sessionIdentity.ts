import type { SessionMeta } from "./protocol";

/** Structural equality for the plain JSON values a `sessions` frame carries. */
export function jsonValueEqual(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (
    typeof a !== "object" || typeof b !== "object" || a === null || b === null
  ) return false;
  if (Array.isArray(a)) {
    if (!Array.isArray(b) || a.length !== b.length) return false;
    for (let index = 0; index < a.length; index++) {
      if (!jsonValueEqual(a[index], b[index])) return false;
    }
    return true;
  }
  if (Array.isArray(b)) return false;
  const left = a as Record<string, unknown>;
  const right = b as Record<string, unknown>;
  const keys = Object.keys(left);
  if (keys.length !== Object.keys(right).length) return false;
  for (const key of keys) {
    if (!Object.hasOwn(right, key) || !jsonValueEqual(left[key], right[key])) {
      return false;
    }
  }
  return true;
}

const HIGH_FREQ_SESSION_KEYS = new Set([
  "updated_at_ms",
  "context_used",
  "context_size",
]);

const LAYOUT_IGNORED_KEYS = new Set([...HIGH_FREQ_SESSION_KEYS, "status"]);

export function sameSessionChromeMeta(
  a: SessionMeta | undefined,
  b: SessionMeta | undefined,
  ignored = HIGH_FREQ_SESSION_KEYS,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  const left = a as unknown as Record<string, unknown>;
  const right = b as unknown as Record<string, unknown>;
  for (const key of Object.keys(left)) {
    if (ignored.has(key)) continue;
    if (!Object.hasOwn(right, key) || !jsonValueEqual(left[key], right[key])) {
      return false;
    }
  }
  for (const key of Object.keys(right)) {
    if (ignored.has(key)) continue;
    if (!Object.hasOwn(left, key)) return false;
  }
  return true;
}

/** Desktop layout owns membership, order and metadata. Status belongs to
 * the selected owner, tab badges, stage and navigator subscriptions. */
export function sameDesktopLayoutSessions(
  previous: readonly SessionMeta[],
  next: readonly SessionMeta[],
): boolean {
  return previous === next || (
    previous.length === next.length &&
    previous.every((row, index) => sameSessionChromeMeta(row, next[index], LAYOUT_IGNORED_KEYS))
  );
}

function desktopStatusHasBadge(status: SessionMeta["status"]): boolean {
  return status === "interrupted" || status === "crashed";
}

/** Desktop sidebar rows mount a dedicated live status glyph for ordinary
 * running/busy/starting/exited transitions. Only interrupted/crashed statuses
 * add or remove fact badges and require re-rendering the row shell. */
export function sameDesktopRowSessionMeta(
  a: SessionMeta | undefined,
  b: SessionMeta | undefined,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  if (a.status !== b.status && (desktopStatusHasBadge(a.status) || desktopStatusHasBadge(b.status))) {
    return false;
  }
  return sameSessionChromeMeta(a, b, LAYOUT_IGNORED_KEYS);
}

/** Equality comparator for `App` chrome and `SessionList`. Ignores
 *  high-frequency `updated_at_ms`, `context_used`, and `context_size` ticks
 *  while reacting to every visual, status, badge, order, or membership change. */
export function sameAppChromeSessions(
  previous: readonly SessionMeta[],
  next: readonly SessionMeta[],
): boolean {
  if (previous === next) return true;
  if (previous.length !== next.length) return false;
  for (let index = 0; index < previous.length; index += 1) {
    if (!sameSessionChromeMeta(previous[index]!, next[index]!)) return false;
  }
  return true;
}

/** Keep the previous object for every session whose content is unchanged, and
 * the previous array when nothing changed at all.
 *
 * Every `sessions` frame is freshly parsed JSON, so without this each status
 * or context tick of one busy session gave every listed session a new
 * identity and re-rendered every row of the Sessions list and every selector
 * that finds a session by id. */
export function reuseUnchangedSessions(
  previous: readonly SessionMeta[],
  next: SessionMeta[],
): SessionMeta[] {
  if (previous.length === 0) return next;
  const byId = new Map(previous.map((session) => [session.id, session]));
  let changed = previous.length !== next.length;
  const out = next.map((session, index) => {
    const prior = byId.get(session.id);
    if (prior !== undefined && jsonValueEqual(prior, session)) {
      if (previous[index] !== prior) changed = true;
      return prior;
    }
    changed = true;
    return session;
  });
  return changed ? out : (previous as SessionMeta[]);
}
