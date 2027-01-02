import { recordActionFailure } from "../clientFailure";
import { actionErrorMessage } from "../actionErrorMessage";
import { type ConfigOptionChange, configOptionsMatchChanges } from "../configOptionMutation";
import { SessionActionCancelled, type SessionActionOwner } from "../sessionActionWait";
import type { SessionMeta } from "../protocol";
import { upsertSession } from "../sessionDelta";
import { send, sendWithAck } from "./connection";
import { hydrateSession } from "./history";
import { prioritizeOpening } from "./readAhead";
import { restoreReplicaTail, schedulePrefetch } from "./replica";
import {
  closingDeletes,
  readAheadSources,
  inFlightLoadOlder,
  seededCreatedLineage,
  sessionHydrationRetryTimers,
  setInteractiveState,
  replica,
  touchTranscriptSession,
  notify,
  rt,
  setState,
  unlistedCreatedSessions,
  waitForState,
} from "./state";

function markDeletingSession(sessionId: string, deleting: boolean): void {
  const next = new Set(rt.state.deletingSessionIds);
  if (deleting) next.add(sessionId);
  else next.delete(sessionId);
  setInteractiveState({ ...rt.state, deletingSessionIds: next });
}

function deleteSessionFailureMessage(error: unknown): string {
  const raw = error instanceof Error ? error.message : "";
  if (raw.includes("unavailable while reconnecting")) {
    return "Could not delete this session while reconnecting.";
  }
  if (raw.includes("was not acknowledged")) {
    return "Could not delete this session. Try again.";
  }
  return actionErrorMessage(error, "Could not delete this session. Try again.");
}

/** Toast for each requested deletion the Controller retained because its
 * execution environment did not confirm the stop. */
export function reportRetainedClosures(sessions: readonly SessionMeta[]): void {
  if (closingDeletes.size === 0) return;
  const present = new Map(sessions.map((session) => [session.id, session]));
  for (const sessionId of closingDeletes) {
    const session = present.get(sessionId);
    if (session?.closing) continue;
    closingDeletes.delete(sessionId);
    if (session) {
      recordActionFailure("delete", "ack", "environment_stop_unconfirmed");
      notify("Could not confirm this session's environment stopped. The session was kept; try deleting it again.");
    }
  }
}

/** Soft-delete one Matrix session. The row stays in the list, disabled and
 * busy, until the authoritative `sessions` broadcast drops it or marks it
 * `closing`; a closing row stays busy until its environment stop resolves. A
 * lost round-trip restores the row and toasts instead of hanging forever. */
export function deleteSession(sessionId: string, options: { quiet?: boolean; owner?: SessionActionOwner } = {}): Promise<void> {
  if (rt.state.deletingSessionIds.has(sessionId)) return Promise.resolve();
  markDeletingSession(sessionId, true);
  return sendWithAck(
    { type: "delete_session", session_id: sessionId },
    (snapshot) => !snapshot.sessions.some((session) => session.id === sessionId && !session.closing),
    "Delete session",
    undefined,
    options.owner,
  ).then(() => {
    if (rt.state.sessions.some((session) => session.id === sessionId && session.closing)) {
      closingDeletes.add(sessionId);
    }
  }).catch((error: unknown) => {
    if (!options.quiet && !(error instanceof SessionActionCancelled)) notify(deleteSessionFailureMessage(error));
    throw error;
  }).finally(() => {
    markDeletingSession(sessionId, false);
  });
}

export function setSessionConfigOptions(
  sessionId: string,
  changes: readonly ConfigOptionChange[],
): Promise<void> {
  if (changes.length === 0) return Promise.resolve();
  for (const change of changes) {
    if (!send({
      type: "set_config_option",
      session_id: sessionId,
      config_id: change.configId,
      value: change.value,
    })) {
      return Promise.reject(
        new Error("Update agent preset is unavailable while reconnecting"),
      );
    }
  }
  return waitForState(
    (snapshot) =>
      configOptionsMatchChanges(
        snapshot.configOptions.get(sessionId) ?? [],
        changes,
      ),
    "Update agent preset",
  );
}

/** Stop the running turn. Cancel is live-only (docs/offline-first-sync.md,
 * class C): it cannot be queued for a turn that may have ended by the time
 * the socket returns, so an unreachable Matrix says so instead of dropping
 * the tap silently. */
export function cancelTurn(sessionId: string): boolean {
  if (send({ type: "cancel", session_id: sessionId })) return true;
  notify(
    "Needs a connection to stop this turn. Matrix keeps running it until it can be reached.",
    "warning",
  );
  return false;
}

/** Stop one subagent of the session while its turn continues. Live-only, like
 * {@link cancelTurn}: a stop delivered later could reach a later run. */
export function cancelSubagent(sessionId: string, subagentSessionId: string): boolean {
  if (
    send({
      type: "cancel_subagent",
      session_id: sessionId,
      subagent_session_id: subagentSessionId,
    })
  ) return true;
  notify("Needs a connection to stop this subagent.", "warning");
  return false;
}

/** Retry only this session's bootstrap; never reload the whole application or
 * discard a local composer/delivery state merely because history was slow. */
export function retrySessionHydration(sessionId: string): Promise<void> {
  return hydrateSession(sessionId, true, 0);
}

export function openSession(id: string, { reassert = true } = {}): void {
  if (!reassert && rt.openedSessionId === id) return;
  const previous = rt.openedSessionId;
  if (previous !== undefined && previous !== id) inFlightLoadOlder.get(previous)?.controller.abort();
  rt.openedSessionId = id;
  // Keep an in-flight prefetch for this session and yield other work to it.
  prioritizeOpening(id);
  touchTranscriptSession(id);
  replica.used(id);
  const source = rt.state.transcriptSources.get(id);
  if (source && readAheadSources.has(source)) {
    const transcriptSources = new Map(rt.state.transcriptSources);
    transcriptSources.set(id, { source: "replica", syncedAt: source.syncedAt });
    setInteractiveState({ ...rt.state, transcriptSources });
  }
  send({ type: "open_session", session_id: id });
  void restoreReplicaTail(id);
  void hydrateSession(id, false, 0, false, true).then(schedulePrefetch);
}

// Mark a session hydrated WITHOUT waiting for a server snapshot — called the
// moment the client creates a new session. A brand-new session has no history
// and the agent only starts on the first prompt, so NO snapshot is coming
// (`OpenSession` revives the agent but never snapshots; snapshots are sent only
// at connect-time, for sessions that already existed). Without this the transcript
// skeleton (`loading = !hydrated`) would spin forever on a freshly created
// session. Idempotent; a later real snapshot (e.g. after reload) just no-ops.
export function markSessionHydrated(id: string): void {
  const retry = sessionHydrationRetryTimers.get(id);
  if (retry !== undefined) clearTimeout(retry);
  sessionHydrationRetryTimers.delete(id);
  if (!rt.rawSessions.some((session) => session.id === id)) {
    unlistedCreatedSessions.set(id, Date.now());
  }
  if (rt.state.hydrated.has(id)) return;
  setState({ ...rt.state, hydrated: new Set(rt.state.hydrated).add(id) });
}

/** Seed a newly created/replaced/forked session from its HTTP receipt directly
 *  into the store before the WebSocket catches up, so Transcript, Ancestor
 *  Lineage, Empty-State mode, and Outgoing Queue selectors observe full
 *  metadata (`continued_from`, `forked_from`, `title`, `workspace_id`,
 *  `machine_id`) on the very first frame. */
export function seedCreatedSession(session: SessionMeta): void {
  const now = Date.now();
  if (!rt.rawSessions.some((entry) => entry.id === session.id)) {
    unlistedCreatedSessions.set(session.id, now);
  }
  if (session.continued_from !== undefined || session.forked_from !== undefined) {
    seededCreatedLineage.set(session.id, {
      continued_from: session.continued_from,
      forked_from: session.forked_from,
      seededAt: now,
    });
  }
  const { sessions } = upsertSession(rt.rawSessions, session);
  rt.rawSessions = sessions;
  rt.ops.commitSessions();
}
