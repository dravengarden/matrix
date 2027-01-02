import { machineWait } from "./outgoingDelivery";
import type { MachineSummary, SessionMeta } from "./protocol";

/** Opening is inspection. A live session on a disconnected Machine is
 * still in the Controller's session list; its worker cannot be reconciled
 * until the Machine returns. Keep this separate from missing focus. */
export function sessionOpenMachineWait(
  session: SessionMeta | null,
  machines: readonly MachineSummary[],
  connected: boolean,
): string | null {
  if (!connected || !session || !["starting", "running", "busy"].includes(session.status))
    return null;
  return machineWait(session, machines)?.label ?? null;
}

/** How long a lost Machine may redial before the open session says so. In its
 * rapid window a Machine redials every second, each dial bounded to 10 s, so
 * this covers at least three attempts; ordinary drops recover within 20 s. */
export const MACHINE_WAIT_NOTICE_MS = 30_000;
/** The Controller already gave up on this Machine (its 60 s reconnect grace
 * expired), so opening its session reports the wait at once. */
export const MACHINE_OFFLINE_NOTICE_MS = 180;

export function sessionOpenMachineWaitDelay(
  session: Pick<SessionMeta, "machine_id"> | null,
  machines: readonly MachineSummary[],
): number {
  const machine = machines.find((item) => item.id === session?.machine_id);
  return machine?.status === "offline" ? MACHINE_OFFLINE_NOTICE_MS : MACHINE_WAIT_NOTICE_MS;
}

/** Continuations are placed directly after their source in the sidebar, so
 *  in wire order (its reverse) the latest one comes last. A source kept open
 *  and handed off again has several. */
export function newestContinuation<T>(matches: readonly T[]): T | undefined {
  return matches.at(-1);
}

/** The live session that carries on `sessionId`'s work: its continuation, or
 *  that continuation's own, when a Replace trashed the source. A hop that was
 *  itself replaced (and so is trashed) is walked through, never opened. */
export function continuationOf(
  sessions: readonly SessionMeta[],
  sessionId: string,
  trashed: readonly SessionMeta[] = [],
): SessionMeta | undefined {
  const seen = new Set<string>([sessionId]);
  let live: SessionMeta | undefined;
  for (let from = sessionId; ; ) {
    const source = from;
    const next =
      newestContinuation(sessions.filter((session) => session.continued_from === source)) ??
      newestContinuation(trashed.filter((session) => session.continued_from === source));
    if (!next || seen.has(next.id)) return live;
    seen.add(next.id);
    if (sessions.includes(next)) live = next;
    from = next.id;
  }
}

/** The row of a session that was asked for by a link and is not listed yet. */
export function openingSession(id: string): SessionMeta {
  const label = "Opening conversation";
  return { id, provider: "", cwd: "", title: label, status: "exited", history_unavailable: label };
}

/** Keep a freshly-created session selected while its WS list broadcast catches
 *  up, and follow a replaced session to its continuation. */
export function resolveActiveSession(
  sessions: readonly SessionMeta[],
  activeId: string | null,
  pendingCreatedSession: SessionMeta | null,
  trashed: readonly SessionMeta[] = [],
): SessionMeta | null {
  return (
    sessions.find((session) => session.id === activeId) ??
    (pendingCreatedSession?.id === activeId
      ? pendingCreatedSession
      : ((activeId === null ? undefined : continuationOf(sessions, activeId, trashed)) ??
        sessions[0] ??
        null))
  );
}
