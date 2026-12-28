import type { T_SettingsSnapshot } from "../crates/service/account/contract.generated.ts";
import type { T_Summary } from "../crates/service/contract.generated.ts";

export type Located = { readonly machine: string | undefined; readonly summary: T_Summary };
export function maintenance(snapshot: T_SettingsSnapshot, sessions: readonly Located[]): Response {
  if (snapshot.machines === undefined) throw new Error("Missing fleet");
  const only = snapshot.machines.length === 1 ? snapshot.machines[0]?.machine : undefined;
  return Response.json(snapshot.machines.map(m => {
    const rows = sessions.filter(s => (s.machine ?? only) === m.machine).map(s => s.summary);
    const idle = rows.filter(s => s.activity === "idle");
    const name = m.machine + (m.maximum === undefined ? " · capacity not reported" : "");
    return {
      machine: { id: m.machine, display_name: name, connected: m.connected, local: false,
        capacity: { max_sessions: m.maximum ?? 0, draining: false }, active_sessions: m.used },
      can_configure: false,
      policy: { memory_reclaim: false, reclaim_on_capacity: false, auto_update_idle_sessions: false },
      sessions: rows.length,
      working: rows.filter(s => s.activity === "busy" || s.activity === "stopping").length,
      warm: idle.filter(s => s.worker?.state === "available").length,
      sleeping: idle.filter(s => s.worker?.state === "ended").length,
      starting: rows.filter(s => s.activity === "starting").length,
      updating: 0,
      waiting: rows.filter(s => s.queued > 0).map(s => ({
        id: s.session, title: s.title.length > 0 ? s.title : s.session, paused: s.paused === true,
        reason: s.start.tag === "ready" ? "Queued" : s.start.tag,
      })),
    };
  }));
}
