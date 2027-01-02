import {
  connectionDiagnosticMeta,
  connectionNotice,
  connectionRetryCountdown,
  type ConnectionNotice,
} from "../connectionNotice";
import {
  STARTS_HELD_DETAIL,
  SYNC_RECOVERED_FLASH_MS,
  syncNoticeDelay,
  type SyncPhase,
  type SyncStatus,
} from "../../syncStatus";
import type { GlyphStatus } from "../../ui/primitives/StatusGlyph";
import type { NativeDeliveryState } from "../../nativeDeliveryState";
export type UpdatePhase =
  | "downloading"
  | "countdown"
  | "held"
  | "manual"
  | "failed"
  | "rejected"
  | "native";
export interface ShellUpdate {
  phase: UpdatePhase;
  version: string;
  progress?: number;
  seconds?: number;
  requested?: boolean;
  paused?: boolean;
  reload: () => void;
  pause?: () => void;
}

export function updatePresentation(update: ShellUpdate) {
  const version = "New version";
  switch (update.phase) {
    case "downloading":
      return {
        title: version,
        detail: update.progress === undefined ? "Downloading" : `Downloading ${update.progress}%`,
        action: update.requested ? "Cancel" : "Reload when ready",
        danger: false,
      };
    case "countdown":
      return {
        title: `${version} ready`,
        detail: update.paused ? "Paused" : `Reloading in ${update.seconds ?? 0} s`,
        action: "Reload now",
        danger: Boolean(update.paused),
      };
    case "held":
      return {
        title: `${version} ready`,
        detail: "Held while typing or active",
        action: "Reload",
        danger: false,
      };
    case "manual":
      return {
        title: `${version} ready`,
        detail: "Downloaded and cached locally",
        action: "Reload",
        danger: false,
      };
    case "failed":
      return {
        title: version,
        detail: "Download paused · Staying on current build",
        action: "Retry",
        danger: true,
      };
    case "rejected":
      return {
        title: "The new version did not start",
        detail: "Rolled back to the build that works",
        action: "Try again",
        danger: true,
      };
    case "native":
      return {
        title: "Matrix Desktop update ready",
        detail: "Active agent sessions keep running",
        action: "Restart app",
        danger: false,
      };
  }
}

export interface UncertainEffect {
  session: string;
  method: string;
  sequence: string;
}
export function sameEffect(a: UncertainEffect, b: UncertainEffect | null): boolean {
  return (
    b !== null && a.session === b.session && a.method === b.method && a.sequence === b.sequence
  );
}
export interface HeldMessage extends NativeDeliveryState {
  id: string;
  text: string;
  attachments?: number;
}

/** Desktop maps a lasting outage to the same semantic error as its status
 * pill. Brief reconnects, instability and capacity waits remain warnings. */
export function shellSyncTone(phase: SyncPhase): "success" | "warning" | "error" {
  switch (phase) {
    case "live":
      return "success";
    case "connecting":
    case "waiting":
    case "degraded":
      return "warning";
    case "offline":
    case "unreachable":
    case "auth_required":
    case "fenced":
      return "error";
  }
}

/** Sign-in owns a separate decision surface. All other non-live phases
 * belong to the same Desktop outage, including a reconnect in progress. */
export function isDesktopConnectionOutage(phase: SyncPhase): boolean {
  return phase !== "live" && phase !== "auth_required";
}

export type DesktopConnectionPresentation = SyncPhase | "recovered" | null;

/** Gate only entry into Layer N (`syncNoticeDelay`). Once visible, changing transport
 * phases (including returning to backoff) cannot tear down the card.
 * Recovery is independent of held deliveries and has a precise deadline. */
export function desktopConnectionPresentation(
  status: SyncStatus,
  previous: DesktopConnectionPresentation,
  now: number,
): DesktopConnectionPresentation {
  if (status.phase === "live") {
    return previous !== null && now - status.since < SYNC_RECOVERED_FLASH_MS ? "recovered" : null;
  }
  if (!isDesktopConnectionOutage(status.phase)) return null;
  return previous !== null || syncNoticeDelay(status, now) === 0 ? status.phase : null;
}

type ShellConnectionBase = Omit<ConnectionNotice, "tone"> & {
  tone: ConnectionNotice["tone"] | "error";
};

export interface ShellConnectionNotice extends ShellConnectionBase {
  /** Exactly one short line, even while transitioning to success. */
  detail: string;
  glyph: GlyphStatus;
}

function connectionToastReading(
  presented: SyncPhase | "recovered",
  countdown: string | null,
): Pick<ShellConnectionNotice, "detail" | "glyph"> {
  switch (presented) {
    case "recovered":
      return { detail: "Connection restored", glyph: "done" };
    case "connecting":
    case "unreachable":
      return { detail: countdown ?? "Retrying now…", glyph: countdown ? "waiting" : "running" };
    case "offline":
      return { detail: "Waiting for network", glyph: "failed" };
    case "waiting":
      return { detail: "Retrying automatically", glyph: "waiting" };
    case "degraded":
      return { detail: "Waiting for heartbeat", glyph: "waiting" };
    default:
      return { detail: "Reload required", glyph: "failed" };
  }
}

export function shellConnectionNotice(
  status: SyncStatus,
  presented: DesktopConnectionPresentation,
  now: number,
): ShellConnectionNotice | null {
  if (presented === null) return null;
  const notice: ConnectionNotice | null =
    presented === "fenced"
      ? {
          tone: "warning",
          title: status.startsHeld === true ? "Reload to try again" : "Stale authority",
          hint: status.startsHeld === true ? STARTS_HELD_DETAIL : "Reload to reconnect to the current authority.",
          meta: null,
          countdown: null,
          canRetry: false,
        }
      : presented === "connecting"
        ? {
            tone: "warning",
            title: "Reconnecting…",
            hint: "Trying to reach Matrix.",
            meta: connectionDiagnosticMeta(status, now),
            countdown: connectionRetryCountdown(status, now),
            canRetry: true,
          }
        : connectionNotice(status, presented, now);
  return notice
    ? {
        ...notice,
        tone: presented === "recovered" ? "success" : shellSyncTone(presented),
        ...connectionToastReading(presented, notice.countdown),
      }
    : null;
}
