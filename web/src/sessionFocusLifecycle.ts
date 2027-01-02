import { type MutableRefObject, useEffect, useState } from "react";
import { setActiveSessionId } from "./controlPlane";
import { type SessionMeta } from "./protocol";
import { continuationOf, sessionOpenMachineWait, sessionOpenMachineWaitDelay } from "./sessionSelection";
import { notify, notifySessionMachineWait, openSession, useStoreSelector } from "./store";

/** Effects that follow the resolved focused session: persist it, report a
 *  restored focus that vanished, and warm the focused agent. Called once by App, in the
 *  position its effects always ran. */
export function useSessionFocusLifecycle({
  active,
  sessions,
  trashedSessions,
  sessionsSource,
  draftActive,
  restoredFocusRef,
  goneCheckedRef,
}: {
  active: SessionMeta | null;
  sessions: readonly SessionMeta[];
  trashedSessions: readonly SessionMeta[];
  sessionsSource: "none" | "replica" | "live";
  draftActive: boolean;
  restoredFocusRef: MutableRefObject<string | null>;
  goneCheckedRef: MutableRefObject<boolean>;
}): void {
  const machineWait = useStoreSelector((snapshot) =>
    sessionOpenMachineWait(draftActive ? null : active, snapshot.machines, snapshot.connected),
  );
  const machineWaitDelay = useStoreSelector((snapshot) =>
    sessionOpenMachineWaitDelay(active, snapshot.machines),
  );
  const activeSessionId = active?.id;
  const machineWaitKey =
    machineWait === null || activeSessionId === undefined
      ? null
      : `${activeSessionId}\n${machineWait}`;
  const [dueMachineWait, setDueMachineWait] = useState<string | null>(null);
  // Presence, not a failed open or an absent worker, owns this warning.
  // Use the existing out-of-flow notice; never replace the readable history
  // or remount the composer. The Machine redials by itself, so the notice
  // waits until those retries have kept failing.
  useEffect(() => {
    if (machineWaitKey === null) {
      setDueMachineWait(null);
      return;
    }
    const timer = globalThis.setTimeout(() => setDueMachineWait(machineWaitKey), machineWaitDelay);
    return () => globalThis.clearTimeout(timer);
  }, [machineWaitKey, machineWaitDelay]);
  // Separate from the timer: a Machine going from reconnecting to offline
  // shortens the delay but must not retract a notice already shown.
  const machineWaitDue = machineWaitKey !== null && dueMachineWait === machineWaitKey;
  useEffect(() => {
    if (!machineWaitDue || machineWait === null || activeSessionId === undefined) return;
    return notifySessionMachineWait(
      activeSessionId,
      `${machineWait}. Session history and drafts remain available.`,
    );
  }, [activeSessionId, machineWait, machineWaitDue]);

  // Persist the *resolved* focus so a reload reopens it. Keyed on `active.id`
  // (not raw `activeId`) so a stale stored id that fell back to sessions[0]
  // gets corrected to what's actually shown. Skip while `active` is null —
  // during the initial load (sessions not yet broadcast) we must not clobber
  // the stored id with null before it has a chance to resolve.
  useEffect(() => {
    if (active) {
      setActiveSessionId(active.id);
    }
  }, [active]);

  // Fault tolerance for a restored focus that vanished: once the first session
  // list has arrived, if the id we persisted no longer names a live session,
  // warn the user (the view already fell back to sessions[0]). A session
  // replaced by a new agent is not lost: the view opened its continuation.
  // Runs once.
  useEffect(() => {
    if (sessionsSource !== "live" || goneCheckedRef.current) return;
    goneCheckedRef.current = true;
    const restored = restoredFocusRef.current;
    if (
      restored &&
      !sessions.some((s) => s.id === restored) &&
      continuationOf(sessions, restored, trashedSessions) === undefined
    ) {
      notify("Last session is no longer available — opened another instead.", "warning");
    }
  }, [sessionsSource, sessions, trashedSessions]);

  // Revive-on-open (design §7): tell the daemon which session is focused so it
  // warms that agent — reviving one whose agent died with a daemon restart —
  // before the user types, instead of only on the first prompt. Keyed on the
  // id (not the meta object) so status churn doesn't re-fire it; reconnects
  // are handled by the store re-asserting the open id on every onopen.
  useEffect(() => {
    if (active) openSession(active.id, { reassert: false });
  }, [active?.id]);
}
