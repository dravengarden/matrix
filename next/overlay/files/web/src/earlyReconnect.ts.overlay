// When a reconnect may skip the rest of its backoff wait. The wait protects a
// Service that is down or restarting, but a phone that comes back every few
// seconds builds up the same pressure although the Service is fine.
//
// Each skip is one attempt through the ordinary single-flight path, and a
// failed attempt continues with the grown backoff:
// - a resume (the page returns or the network comes back) allows two: one at
//   once, and one when an HTTP response shows that the network really works;
// - without a resume, HTTP evidence allows one per EVIDENCE_INTERVAL_MS, the
//   backoff cap, so a Service that answers HTTP but refuses sockets is not
//   tried much more often than the backoff itself would.

const RESUME_REASONS = new Set(["apple_foreground", "foreground_stale", "network_online"]);
const RESUME_COALESCE_MS = 5_000;
const RESUME_NOW_MS = 5_000;
const RESUME_REACHED_MS = 30_000;
const EVIDENCE_INTERVAL_MS = 15_000;
const SPREAD_MS = 250;

/** `now` is on the clock of `performance.now()`, like HTTP request starts. */
export function createEarlyReconnect(now: () => number = () => performance.now()) {
  let resumedAt = Number.NEGATIVE_INFINITY;
  let earlyAt = Number.NEGATIVE_INFINITY;
  let lostAt = Number.NEGATIVE_INFINITY;
  let atOnce = false;
  let whenReached = false;
  let capacityWait = false;
  return {
    /** A recovery hint; only a resume grants early attempts. */
    hint(reason: string): void {
      if (!RESUME_REASONS.has(reason) || now() - resumedAt < RESUME_COALESCE_MS) return;
      resumedAt = now();
      atOnce = true;
      whenReached = true;
    },
    lost(): void {
      lostAt = now();
    },
    /** A wait begins. Nothing may shorten one that the server asked for. */
    waiting(capacity: boolean): void {
      capacityWait = capacity;
    },
    takeActivity(): boolean {
      if (capacityWait || now() - earlyAt < 1000) return false;
      earlyAt = now();
      atOnce = false;
      return true;
    },
    /** Claim the attempt that a recent resume allows at once. */
    takeResumed(): boolean {
      if (capacityWait || !atOnce || now() - resumedAt > RESUME_NOW_MS) return false;
      atOnce = false;
      earlyAt = now();
      return true;
    },
    /** Claim an attempt after a successful HTTP response. */
    takeReached(requestStartedAt: number): boolean {
      if (capacityWait) return false;
      const granted = whenReached && now() - resumedAt <= RESUME_REACHED_MS;
      // Without a resume, a response already under way when the socket closed
      // may be the last one of a Service that is shutting down.
      if (!granted && (requestStartedAt < lostAt || now() - earlyAt < EVIDENCE_INTERVAL_MS)) return false;
      whenReached = false;
      earlyAt = now();
      return true;
    },
  };
}

/** Clients that notice the same recovery still arrive spread out. */
export function earlyReconnectDelay(random: () => number = Math.random): number {
  return Math.round(SPREAD_MS * random());
}

/** A release stops the service for some seconds: try often until it is back,
 * and grow only after about ten. Background tabs spread their checks across the
 * long interval until brought forward. */
export function returnDelay(attempts: number, hidden: boolean, random = Math.random): number {
  if (hidden) return Math.round(6000 + 4000 * random());
  const step = [500, 1000, 1500, 1500, 1500, 1500, 1500, 3800, 8000][attempts] ?? 10_000;
  return Math.round(step * (0.9 + random() * 0.1));
}
