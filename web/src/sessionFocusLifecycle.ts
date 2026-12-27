import { useEffect, useState } from "react";
import { clearDualStorage, readDualStorage, safeSessionStorage, writeDualStorage } from "./storageCompat";
import { setActiveSessionId } from "./controlPlane";
import { type SessionMeta } from "./protocol";
import { sessionOpenMachineWait, sessionOpenMachineWaitDelay } from "./sessionSelection";
import { notifySessionMachineWait, openSession, useStoreSelector } from "./store";

/** Effects that follow the resolved focused session: persist it, self-heal a load that never received a
 *  session list, and warm the focused agent. Called once by App, in the
 *  position its effects always ran. */
export function useSessionFocusLifecycle({
  active,
  sessionsSource,
  draftActive,
}: {
  active: SessionMeta | null;
  sessionsSource: "none" | "replica" | "live";
  draftActive: boolean;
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

  // Persist the *resolved* focus so a reload reopens it. Until a list answers
  // for the asked-for session, `active` is its own placeholder row, never
  // another session, so this cannot replace the choice. Skip while `active` is
  // null: nothing has resolved yet.
  useEffect(() => {
    if (active) {
      setActiveSessionId(active.id);
    }
  }, [active]);

  // Self-heal the "stuck on the loading skeleton" case (a fresh load that raced
  // a daemon restart — the deploy window: SW reloads the tab while cowboy is
  // briefly down, so the first connect fails). If the first session list hasn't
  // arrived after a grace, reload ONCE — by then the daemon is back, so the
  // reload connects cleanly. A per-tab flag guards against a loop when the daemon
  // is genuinely down: the SECOND stall doesn't auto-reload (LoadingState's own
  // 8s "reload" button takes over). Cleared the moment sessions load. A device
  // that painted its local replica is not stuck: the sync status pill reports
  // the reconnect instead, and nothing reloads under the user.
  useEffect(() => {
    const KEY = "matrix:stall-reloaded";
    const LEGACY_KEY = "cowboy:stall-reloaded";
    const session = safeSessionStorage();
    if (sessionsSource !== "none" || draftActive) {
      clearDualStorage(KEY, LEGACY_KEY, session);
      return undefined;
    }
    const t = globalThis.setTimeout(() => {
      if (!readDualStorage(KEY, LEGACY_KEY, session)) {
        writeDualStorage(KEY, "1", session);
        globalThis.location.reload();
      }
    }, 7000);
    return () => globalThis.clearTimeout(t);
  }, [sessionsSource, draftActive]);

  // Revive-on-open (design §7): tell the daemon which session is focused so it
  // warms that agent — reviving one whose agent died with a daemon restart —
  // before the user types, instead of only on the first prompt. Keyed on the
  // id (not the meta object) so status churn doesn't re-fire it; reconnects
  // are handled by the store re-asserting the open id on every onopen.
  useEffect(() => {
    if (active) openSession(active.id, { reassert: false });
  }, [active?.id]);
}
