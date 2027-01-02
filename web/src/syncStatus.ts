// One derived connectivity/sync status for every product surface
// (docs/offline-first-sync.md §Architecture 4). The store feeds raw inputs;
// this module owns the phase derivation and the user-facing copy so Mobile and
// Desktop present the same truth.

export type SyncPhase =
  | "live"
  | "connecting"
  | "waiting"
  | "degraded"
  // This device has no network at all.
  | "offline"
  // The network is up but the Matrix server does not answer (VPN or overlay
  // down, service stopped). Named apart from `offline` so the copy sends the
  // user to the right thing to check.
  | "unreachable"
  | "auth_required"
  | "fenced";

export interface SyncOutboxSummary {
  /** Durable mutations that have not been confirmed by the Hub. */
  readonly pending: number;
  /** Rows the user must look at: timed out and held, or rejected. */
  readonly held: number;
  /** Sessions that own at least one pending or held row. */
  readonly sessions: readonly string[];
}

export interface SyncStatus {
  readonly phase: SyncPhase;
  /** When the current phase began (epoch ms). */
  readonly since: number;
  /** When the Hub stopped being live, across every phase since. Equals
   * `since` while live. */
  readonly outageSince: number;
  /** Failed connections in this outage: the lost one plus each failed retry. */
  readonly failures: number;
  /** Next automatic reconnect attempt, when one is scheduled. */
  readonly retryAt?: number;
  /** Capacity queue position, 1-based, while `waiting`. */
  readonly position?: number;
  /** Last moment the Hub was live for this device, when known. */
  readonly lastLiveAt?: number;
  /** The service answers, and says that its own state is old. */
  readonly behind?: true;
  /** `fenced` only because the page started again too often by itself. */
  readonly startsHeld?: true;
  readonly outbox: SyncOutboxSummary;
  readonly updateReady: boolean;
}

export interface SyncStatusInput {
  /** Bootstrap complete and the socket admitted. */
  readonly connected: boolean;
  readonly socket: "none" | "connecting" | "open";
  readonly online: boolean;
  /** Consecutive reconnect attempts since the outage began. */
  readonly attempts: number;
  readonly retryAt?: number;
  readonly capacity?: "active" | "waiting" | "channel_limit" | "lost" | "unavailable";
  readonly position?: number;
  readonly pausedForAuth: boolean;
  readonly fenced: boolean;
  /** The page started again too often by itself and now waits for a press. */
  readonly startsHeld?: boolean;
  /** Milliseconds since the last frame on an open socket. */
  readonly silenceMs: number;
  /** How old the state of the service is, by its own word. 0 when it is the one of now. */
  readonly behindMs?: number;
  readonly lastLiveAt?: number;
  readonly outbox: SyncOutboxSummary;
  readonly updateReady: boolean;
}

/** A healthy socket carries a heartbeat every 25 s; beyond this silence the
 * connection is presented as unstable before the 60 s watchdog replaces it. */
export const SYNC_DEGRADED_SILENCE_MS = 30_000;
/** A host with a copy hears from the service every 5 s. One that says its state
 * is older than this has lost the way, whatever the line of this device does. */
export const SYNC_BEHIND_MS = 12_000;
/** Outage attempts before a blip is presented as being offline. Matches the
 * connection banner's historical threshold. */
export const SYNC_OFFLINE_ATTEMPTS = 2;
/** States the server or this account has settled (sign-in, a stale authority,
 * a seat queue) are not retries: they are presented after this short debounce. */
export const SYNC_PRESENTATION_DEBOUNCE_MS = 1_500;
/** A device without a network waits out a Wi-Fi/cellular handoff. */
export const SYNC_OFFLINE_NOTICE_MS = 5_000;
/** An outage is presented only once automatic reconnects have had a fair
 * chance: this long since the Hub was live, and this many failed connections
 * (the lost one plus two retries). A Controller restart is back in about 10 s;
 * the attempt count keeps a page resumed after a long sleep from presenting an
 * outage before it has retried. */
export const SYNC_OUTAGE_NOTICE_MS = 20_000;
export const SYNC_OUTAGE_NOTICE_FAILURES = 3;
/** How long the green "Synced" confirmation lingers after recovery. */
export const SYNC_RECOVERED_FLASH_MS = 2_000;

export const STARTS_HELD_DETAIL =
  "Matrix started again twice within a minute, so it now stays as it is. What is here can still be read. Reload when you want to try again.";

const isBehind = (input: SyncStatusInput): boolean => (input.behindMs ?? 0) > SYNC_BEHIND_MS;

export function deriveSyncPhase(input: SyncStatusInput): SyncPhase {
  if (input.fenced || input.startsHeld === true) return "fenced";
  if (input.pausedForAuth) return "auth_required";
  if (input.connected && input.socket === "open") {
    return input.silenceMs > SYNC_DEGRADED_SILENCE_MS || isBehind(input) ? "degraded" : "live";
  }
  if (input.capacity === "waiting" || input.capacity === "channel_limit") {
    return "waiting";
  }
  if (!input.online) return "offline";
  if (input.attempts >= SYNC_OFFLINE_ATTEMPTS) return "unreachable";
  return "connecting";
}

export function deriveSyncStatus(
  input: SyncStatusInput,
  previous: SyncStatus | undefined,
  now: number,
): SyncStatus {
  const phase = deriveSyncPhase(input);
  const since = previous !== undefined && previous.phase === phase ? previous.since : now;
  const status: SyncStatus = {
    phase,
    since,
    outageSince:
      phase === "live" || previous === undefined || previous.phase === "live"
        ? since
        : previous.outageSince,
    failures: phase === "live" ? 0 : input.attempts,
    outbox: input.outbox,
    updateReady: input.updateReady,
    ...(input.retryAt !== undefined && (phase === "connecting" || phase === "unreachable")
      ? { retryAt: input.retryAt }
      : {}),
    ...(input.position !== undefined && phase === "waiting" ? { position: input.position } : {}),
    ...(input.lastLiveAt !== undefined ? { lastLiveAt: input.lastLiveAt } : {}),
    ...(phase === "degraded" && isBehind(input) ? { behind: true as const } : {}),
    ...(!input.fenced && input.startsHeld === true ? { startsHeld: true as const } : {}),
  };
  if (
    previous !== undefined &&
    previous.phase === status.phase &&
    previous.since === status.since &&
    previous.outageSince === status.outageSince &&
    previous.failures === status.failures &&
    previous.retryAt === status.retryAt &&
    previous.position === status.position &&
    previous.lastLiveAt === status.lastLiveAt &&
    previous.behind === status.behind &&
    previous.startsHeld === status.startsHeld &&
    previous.updateReady === status.updateReady &&
    previous.outbox.pending === status.outbox.pending &&
    previous.outbox.held === status.outbox.held &&
    previous.outbox.sessions.length === status.outbox.sessions.length &&
    previous.outbox.sessions.every((id, index) => id === status.outbox.sessions[index])
  ) {
    return previous;
  }
  return status;
}

export function ordinal(position: number): string {
  const rem100 = position % 100;
  if (rem100 >= 11 && rem100 <= 13) return `${String(position)}th`;
  const rem10 = position % 10;
  const suffix = rem10 === 1 ? "st" : rem10 === 2 ? "nd" : rem10 === 3 ? "rd" : "th";
  return `${String(position)}${suffix}`;
}

export function relativeAge(fromMs: number | undefined, now: number): string | null {
  if (fromMs === undefined) return null;
  const seconds = Math.max(0, Math.round((now - fromMs) / 1000));
  if (seconds < 45) return "just now";
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${String(minutes)} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return hours === 1 ? "1 hour ago" : `${String(hours)} hours ago`;
  const days = Math.round(hours / 24);
  return days === 1 ? "1 day ago" : `${String(days)} days ago`;
}

function countLabel(count: number, singular: string, plural: string): string {
  return `${String(count)} ${count === 1 ? singular : plural}`;
}

/** Compact pill / status-line label. `null` means nothing is shown. */
export function syncStatusLabel(status: SyncStatus, now: number): string | null {
  switch (status.phase) {
    case "live":
      return status.outbox.held > 0
        ? `${countLabel(status.outbox.held, "message needs", "messages need")} attention`
        : null;
    case "connecting": {
      if (status.retryAt !== undefined && status.retryAt > now + 1_500) {
        return `Reconnecting in ${String(Math.ceil((status.retryAt - now) / 1000))} s`;
      }
      return "Reconnecting…";
    }
    case "waiting":
      return status.position !== undefined
        ? `Waiting for a seat (${ordinal(status.position)})`
        : "Waiting for a seat";
    case "degraded":
      return "Connection unstable";
    case "offline":
      return status.outbox.pending > 0
        ? `Offline · ${countLabel(status.outbox.pending, "queued", "queued")}`
        : "Offline";
    case "unreachable":
      return status.outbox.pending > 0
        ? `Can't reach Matrix · ${countLabel(status.outbox.pending, "queued", "queued")}`
        : "Can't reach Matrix";
    case "auth_required":
      return "Sign in to sync";
    case "fenced":
      return status.startsHeld === true ? "Reload to try again" : "Reload required";
  }
}

/** Longer explanation for the detail sheet or tooltip. */
export function syncStatusDetail(status: SyncStatus, now: number): string {
  const synced = relativeAge(status.lastLiveAt, now);
  const queued = status.outbox.pending > 0
    ? ` ${countLabel(status.outbox.pending, "message", "messages")} will send automatically.`
    : "";
  switch (status.phase) {
    case "live":
      return status.outbox.held > 0
        ? "Some messages could not be confirmed. Retry, edit, or discard them."
        : "Connected to Matrix.";
    case "connecting":
      return `Trying to reach Matrix.${queued}`;
    case "waiting":
      return "Another client holds this account's active seat. Matrix retries automatically.";
    case "degraded":
      if (status.behind === true) {
        return `The way to Matrix is slow or cut. What you see is the state ${synced === null || synced === "just now" ? "of a moment ago" : `of ${synced}`}; newer changes follow by themselves.${queued}`;
      }
      return `Last heard from Matrix ${relativeAge(now - 0, now) === "just now" ? "a moment ago" : "recently"}; waiting for a heartbeat.`;
    case "offline":
      return `This device is offline; check its network. ${synced ? `Last synced ${synced}. ` : ""}Everything you write is saved on this device.${queued}`;
    case "unreachable":
      return `The network is up but the Matrix server is not answering; check the VPN or the server. ${synced ? `Last synced ${synced}. ` : ""}Everything you write is saved on this device.${queued}`;
    case "auth_required":
      return status.outbox.pending > 0
        ? `${countLabel(status.outbox.pending, "queued message", "queued messages")} will send after you sign in.`
        : "Your sign-in needs to be renewed before Matrix can sync.";
    case "fenced":
      if (status.startsHeld === true) return STARTS_HELD_DETAIL;
      return "This device was signed in as a different account. Reload to continue.";
  }
}

/** One session's held (timed out or refused) outbox rows, by mutation id. */
export interface HeldSession {
  readonly id: string;
  readonly ids: readonly string[];
}

/**
 * Held rows a status surface should point at. Rows of the opened session are
 * excluded: their own chrome already shows the failure with Retry, Return and
 * Discard. Rows the user has already dismissed stay quiet until a new one
 * appears, so a resolved row never re-raises the reminder for the rest.
 */
export function attentionCount(
  sessions: readonly HeldSession[],
  activeId: string | null | undefined,
  acknowledged: ReadonlySet<string>,
): number {
  let count = 0;
  for (const session of sessions) {
    if (session.id === activeId) continue;
    for (const id of session.ids) {
      if (!acknowledged.has(id)) count += 1;
    }
  }
  return count;
}

/** The same status with a different held count; identity is kept when equal. */
export function withHeld(status: SyncStatus, held: number): SyncStatus {
  if (status.outbox.held === held) return status;
  return { ...status, outbox: { ...status.outbox, held } };
}

/** Tone maps onto MUI palette keys; outages are calm, not alarms. */
export function syncStatusTone(
  phase: SyncPhase,
): "success" | "warning" | "info" | "error" {
  switch (phase) {
    case "live":
      return "success";
    case "connecting":
    case "waiting":
    case "degraded":
    case "offline":
    case "unreachable":
      return "warning";
    case "auth_required":
      return "info";
    case "fenced":
      return "error";
  }
}

/**
 * How long until a non-live status has earned a notice: 0 when it has, null
 * when time alone cannot decide (live, or a retry has yet to fail).
 */
export function syncNoticeDelay(status: SyncStatus, now: number): number | null {
  switch (status.phase) {
    case "live":
      return null;
    case "auth_required":
    case "fenced":
    case "waiting":
      return Math.max(0, status.since + SYNC_PRESENTATION_DEBOUNCE_MS - now);
    case "offline":
      return Math.max(0, status.since + SYNC_OFFLINE_NOTICE_MS - now);
    // A silent socket has not failed yet, so only its duration counts.
    case "degraded":
      if (status.behind === true) return Math.max(0, status.since + SYNC_PRESENTATION_DEBOUNCE_MS - now);
      return Math.max(0, status.outageSince + SYNC_OUTAGE_NOTICE_MS - now);
    case "connecting":
    case "unreachable":
      return status.failures < SYNC_OUTAGE_NOTICE_FAILURES
        ? null
        : Math.max(0, status.outageSince + SYNC_OUTAGE_NOTICE_MS - now);
  }
}

/**
 * Presentation gate for the pill/segment. An outage is shown once it has
 * earned a notice (`syncNoticeDelay`) and then stays through every phase
 * change until recovery, which flashes briefly.
 */
export function presentedSyncPhase(
  status: SyncStatus,
  previousShown: SyncPhase | null,
  recoveredAt: number | undefined,
  now: number,
): SyncPhase | "recovered" | null {
  if (status.phase === "live") {
    if (status.outbox.held > 0) return "live";
    if (recoveredAt !== undefined && now - recoveredAt < SYNC_RECOVERED_FLASH_MS) {
      return "recovered";
    }
    return null;
  }
  if (previousShown !== null && previousShown !== "live") return status.phase;
  return syncNoticeDelay(status, now) === 0 ? status.phase : null;
}

/** A phone can lose the route while the OS still reports a working network.
 * A failed connection with work waiting on it has a visible cost already.
 * Otherwise give the handoff and two retries time before the usual
 * outage notice takes over. Keep the underlying diagnosis in the detail sheet. */
export function mobileReconnectPending(status: SyncStatus, now: number): boolean {
  const elapsed = now - status.outageSince;
  return (
    (status.phase === "connecting" || status.phase === "unreachable" ||
      (status.phase === "offline" && status.outbox.pending > 0)) &&
    status.lastLiveAt !== undefined &&
    ((status.outbox.pending > 0 && status.failures > 0 && elapsed >= 300) ||
      (status.failures >= SYNC_OUTAGE_NOTICE_FAILURES && elapsed >= SYNC_OFFLINE_NOTICE_MS)) &&
    elapsed < SYNC_OUTAGE_NOTICE_MS
  );
}
