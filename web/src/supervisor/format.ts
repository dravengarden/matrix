export interface SupervisorUsableAgent {
  readonly agentId: string;
  readonly name: string;
  readonly providerId: string;
  readonly accountId: string;
}

export interface SupervisorDelegatedBlock {
  readonly childSessionId: string;
  readonly childTitle: string;
  readonly promptId: string;
  readonly taskId: string | null;
  readonly startedAtMs: number;
  readonly waitingMs: number;
  readonly causeId: string;
  readonly causeEpoch: string;
  readonly accountId: string | null;
  readonly providerId: string | null;
  readonly quotaGroup: string | null;
  readonly reason: string;
  readonly resetAtMs: number | null;
}

export interface SupervisorNoticeData {
  readonly caseKind: "session_quota_hold" | "delegated_quota_hold" | string;
  readonly causeId: string;
  readonly causeEpoch: string;
  readonly accountId: string | null;
  readonly providerId: string | null;
  readonly quotaGroup: string | null;
  readonly reason: string;
  readonly resetAtMs: number | null;
  readonly usableAgents: readonly SupervisorUsableAgent[];
  readonly delegatedChildren: readonly SupervisorDelegatedBlock[];
}

export type SupervisorViewStatus =
  | "off"
  | "watching"
  | "blocked"
  | "disabled_globally"
  | "unavailable";

export interface SupervisorToggleState {
  readonly globalEnabled: boolean;
  readonly enabled: boolean;
  readonly eligible: boolean;
  readonly status: SupervisorViewStatus;
  readonly packAvailable: boolean;
}

export function formatSupervisorReset(
  resetAtMs: number | null,
  nowMs: number = Date.now(),
): string {
  if (resetAtMs === null || !Number.isFinite(resetAtMs) || resetAtMs <= 0) {
    return "Reset time unknown";
  }
  const date = new Date(resetAtMs);
  const sameDay = date.toDateString() === new Date(nowMs).toDateString();
  const time = date.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  if (sameDay) return `Resets ${time}`;
  const day = date.toLocaleDateString([], { month: "short", day: "numeric" });
  return `Resets ${day}, ${time}`;
}

export function formatWaitingDuration(waitingMs: number): string {
  const minutes = Math.max(1, Math.floor(waitingMs / 60_000));
  if (minutes < 60) return `${String(minutes)}m`;
  const hours = Math.floor(minutes / 60);
  const rem = minutes % 60;
  return rem === 0 ? `${String(hours)}h` : `${String(hours)}h ${String(rem)}m`;
}

export function supervisorToggleCaption(state: SupervisorToggleState): string {
  if (!state.globalEnabled) {
    return "Disabled globally by Service configuration (sessions.supervisor_enabled = false).";
  }
  if (!state.eligible) {
    return "Unavailable for this session.";
  }
  if (!state.enabled) {
    return "Off by default. Observe confirmed quota holds and notify once per shared cause.";
  }
  if (!state.packAvailable || state.status === "unavailable") {
    return "Opted in, but the session-supervisor Pack is unavailable on this Home. Session behavior is unchanged.";
  }
  if (state.status === "blocked") {
    return "Active · waiting on a confirmed quota hold (observation only; never switches or sends prompts).";
  }
  return "Watching this session for confirmed quota holds (observation only).";
}

export function supervisorNoticeHeadline(notice: SupervisorNoticeData): string {
  const first = notice.delegatedChildren[0];
  if (notice.caseKind === "delegated_quota_hold" && first !== undefined) {
    const extra =
      notice.delegatedChildren.length > 1
        ? ` (+${String(notice.delegatedChildren.length - 1)} more)`
        : "";
    return `${first.childTitle}${extra} waiting ${formatWaitingDuration(first.waitingMs)} · ${first.reason}`;
  }
  return notice.reason;
}
