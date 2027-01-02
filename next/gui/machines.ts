// The Machines of the service under the older paths: their list, a new reading
// of one, and which of them can run an agent for the projects of another. They
// come with the switches of a Machine. Until then the older routes answer.
import { decodeSettingsSnapshot, Refusal } from "../crates/service/account/contract.generated.ts";
import { record } from "../crates/service/contract.generated.ts";
import type { Asked } from "./more.ts";
import type { PageContext } from "./pageContext.ts";
import { machines, runnable } from "./placements.ts";
import type { Json } from "./wire.ts";

const KEPT = { headers: { "cache-control": "no-store" } };

/** What the service offers now, with the present places of every Machine. */
async function offers(app: Pick<PageContext, "ANSWER_MS" | "call">, signal: AbortSignal): Promise<{ offer: unknown; rows?: unknown }> {
  const read = async (path: string): Promise<unknown> => {
    const reply = await app.call(path, { cache: "no-store", redirect: "error", signal: AbortSignal.any([signal, AbortSignal.timeout(app.ANSWER_MS)]) });
    if (!reply.ok) throw new Error("Unavailable");
    return reply.json();
  };
  const offer = await read("/v1/projects");
  if (!record(offer) || offer["settings_machines"] !== true) return { offer };
  const fleet = decodeSettingsSnapshot(await read("/v1/settings/machines"));
  if (fleet instanceof Refusal || fleet.machines === undefined) throw new Error("Invalid fleet");
  return { offer, rows: fleet.machines };
}

/** One row for each provider: an agent runs where its project is. */
export function projectPlacements(raw: unknown, machine: string): Json | undefined {
  const known = machines(raw).find((m) => m["id"] === machine);
  if (known === undefined) return undefined;
  return {
    machine_id: machine,
    default_runtime_machine_id: null,
    placements: (known["connected"] === true ? runnable(raw, machine) : [])
      .map((provider) => ({ runtime_machine_id: machine, provider, mode: "local" })),
  };
}

type Used = Pick<PageContext, "ANSWER_MS" | "active" | "call" | "choice" | "offerRead">;

export function fleet({ req, url, app, ready }: Omit<Asked, "app"> & { readonly app: Used }): Promise<Response | undefined> | undefined {
  const refreshed = /^\/api\/machines\/([^/]+)\/refresh$/u.exec(url.pathname)?.[1];
  const list = url.pathname === "/api/machines";
  const placed = url.pathname === "/api/project-placements";
  if (req.method !== (refreshed === undefined ? "GET" : "POST") || (refreshed === undefined && !list && !placed)) return undefined;
  return (async () => {
    await ready();
    if (!record(app.choice) || app.choice["maintenance"] !== true) return undefined;
    const read = await offers(app, req.signal).catch(() => undefined);
    if (read === undefined) return new Response("could not list machines", { status: 503 });
    const { offer, rows } = read;
    const raw = record(offer) && rows !== undefined ? { ...offer, machine_rows: rows } : offer;
    if (list) return Response.json(machines(raw), KEPT);
    if (placed) {
      const found = projectPlacements(raw, url.searchParams.get("machine_id") ?? "");
      return found === undefined ? new Response("Unknown project Machine", { status: 404 }) : Response.json(found, KEPT);
    }
    const machine = machines(raw).find((m) => m["id"] === decodeURIComponent(refreshed ?? ""));
    if (machine?.["connected"] !== true) return new Response("Machine is not connected", { status: 409 });
    // Its projects, accounts and places, in every view of this page.
    app.offerRead(offer);
    const line = app.active?.connected();
    line?.offer(offer);
    line?.capacity(rows);
    return Response.json({ request_id: crypto.randomUUID() });
  })();
}
