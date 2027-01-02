import { newSession, Service, type Call } from "./service.ts";
import { machineName } from "./names.ts";
import { places } from "./placements.ts";
import {
  decodeMaintenanceAsk, decodeMaintenanceView, fromService, record, Refusal, type T_MaintenanceRow, type T_PageCursor,
} from "../crates/service/contract.generated.ts";
import type { Route } from "./more.ts";
import type { T_SettingsSnapshot } from "../crates/service/account/contract.generated.ts";
import type { T_Summary } from "../crates/service/contract.generated.ts";

export type Located = { readonly machine: string | undefined; readonly summary: T_Summary };
/** The three switches of a Machine, by their older names. The one for places is
 *  left out while nobody chose. The page says what holds then. */
const policy = (row: T_MaintenanceRow | undefined): Record<string, boolean | number> => ({
  memory_reclaim: row?.memory_reclaim === true,
  ...(row === undefined ? { reclaim_on_capacity: false } : { reclaim_rest_ms: row.reclaim_rest_ms }),
  ...(row?.reclaim_on_capacity === undefined ? {} : { reclaim_on_capacity: row.reclaim_on_capacity }),
  auto_update_idle_sessions: row?.auto_update === true,
});

/** Every Machine, after one change if `wish` names one. An older service has no such switches. */
export async function switches(call: Call, choice: unknown, signal: AbortSignal, wish: unknown = {}): Promise<Response | readonly T_MaintenanceRow[]> {
  if (!record(choice) || choice["maintenance"] !== true) return [];
  const ask = decodeMaintenanceAsk(wish);
  if (ask instanceof Refusal) return new Response("Invalid request.", { status: 400 });
  const reply = await call("/v1/maintenance", {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(ask), signal, cache: "no-store", redirect: "error",
  });
  if (!reply.ok) return new Response(await reply.text(), { status: reply.status });
  const body: unknown = await reply.json();
  const told = fromService(() => decodeMaintenanceView(body));
  return told instanceof Refusal ? new Response(null, { status: 502 }) : told.machines;
}

/** Changes one Machine. What the body does not name stays, and `null` takes the choice for places back. */
export async function change(req: Request, name: string, call: Call, choice: unknown): Promise<Response> {
  const body: unknown = await req.json().catch(() => undefined);
  if (!record(body)) return new Response("Invalid request.", { status: 400 });
  const { auto_update_idle_sessions: auto, reclaim_on_capacity: places, ...rest } = body;
  const machine = decodeURIComponent(name);
  const rows = await switches(call, choice, req.signal, {
    ...rest, machine, ...(auto === undefined ? {} : { auto_update: auto }),
    ...(places === undefined ? {} : places === null ? { reclaim_reset: true } : { reclaim_on_capacity: places }),
  });
  if (rows instanceof Response) return rows;
  const row = rows.find((r) => r.machine === machine);
  return row === undefined ? new Response(null, { status: 404 }) : Response.json(policy(row), { headers: { "cache-control": "no-store" } });
}

/** `PUT /api/machines/{id}/maintenance`. */
export const upkeep: Route = ({ req, url, app, ready }) => {
  const name = /^\/api\/machines\/([^/]+)\/maintenance$/u.exec(url.pathname)?.[1];
  if (name === undefined || req.method !== "PUT") return undefined;
  return ready().then(() => change(req, name, app.call, app.choice));
};

export function maintenance(snapshot: T_SettingsSnapshot, sessions: readonly Located[], choice?: unknown,
  switches: readonly T_MaintenanceRow[] = []): Response {
  if (snapshot.machines === undefined) throw new Error("Missing fleet");
  const only = snapshot.machines.length === 1 ? snapshot.machines[0]?.machine : undefined;
  return Response.json(snapshot.machines.map(m => {
    const rows = sessions.filter(s => (s.machine ?? only) === m.machine).map(s => s.summary);
    const idle = rows.filter(s => s.activity === "idle");
    const name = machineName(choice, m.machine) + (m.maximum === undefined ? " · capacity not reported" : "");
    const chosen = switches.find((row) => String(row.machine) === String(m.machine));
    return {
      machine: { id: m.machine, display_name: name, connected: m.connected, local: false,
        capacity: { max_sessions: m.maximum ?? 0, draining: false }, active_sessions: m.used },
      can_configure: chosen !== undefined,
      policy: policy(chosen),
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

// Never derive counts from an incomplete listing or from the old page cache.
export async function located(call: Call, choice: unknown): Promise<Located[]> {
  const service = new Service(call);
  const machines = places(choice);
  const rows = new Map<string, Located>();
  let after: T_PageCursor | undefined;
  for (;;) {
    const answer = await service.command({ tag: "list", ...(after === undefined ? {} : { after }) });
    if (answer.tag !== "ok" || answer.response.tag !== "listing") throw new Error("Listing unavailable");
    for (const summary of answer.response.sessions) {
      if (!newSession(summary.session) || rows.has(summary.session)) throw new Error("Invalid session");
      rows.set(summary.session, { machine: machines.get(summary.project ?? ""), summary });
    }
    const next = answer.response.next;
    if (next === undefined) return [...rows.values()];
    if (next.position <= (after?.position ?? 0)) throw new Error("Invalid cursor");
    after = next;
  }
}
