import { record } from "../crates/service/contract.generated.ts";
import type { Json } from "./wire.ts";
type Call = (path: string, init: RequestInit) => Promise<Response>;
const json = { "content-type": "application/json" };
const SETTINGS = "/v1/settings/cache";

/** How warm the cache of a conversation is, and its switch. */
export const cachePath: RegExp = /^\/api\/sessions\/(n-[A-Za-z0-9_.:-]+)\/(cache-metrics|context-rollover)$/;

export async function sessionCache(req: Request, session: string, what: string, call: Call): Promise<Response> {
  const metrics = what === "cache-metrics";
  const init = { cache: "no-store", signal: req.signal, redirect: "error", headers: json } as const;
  if (req.method === "PUT" && !metrics) {
    const body: unknown = await req.json().catch(() => undefined);
    const enabled = record(body) ? body["enabled"] : undefined;
    if (enabled !== null && typeof enabled !== "boolean") return new Response(null, { status: 422 });
    return call("/v1/cache/choice", { ...init, method: "PUT", body: JSON.stringify({ session, enabled }) });
  }
  if (req.method !== "GET") return new Response(null, { status: 405 });
  const limit = Number(new URL(req.url).searchParams.get("limit") ?? 25);
  const reply = await call("/v1/cache", {
    ...init,
    method: "POST",
    body: JSON.stringify({ session, limit: Number.isSafeInteger(limit) && limit > 0 ? limit : 25 }),
  });
  if (!reply.ok) return reply;
  const view: unknown = await reply.json();
  if (!record(view)) throw Error("Invalid cache view");
  return Response.json(view[metrics ? "metrics" : "renewal"], { headers: { "cache-control": "no-store" } });
}

/** What holds for all sessions of this person. The list of offers can be
 * late on a slow line. Only a list that is here and says no is believed. */
export async function renewalPreferences(req: Request, raw: unknown, dataset: Json, call: Call): Promise<Response> {
  const offered = !record(raw) || raw["cache_renewal"] === true;
  const ask = { signal: req.signal, redirect: "error" } as const;
  if (req.method === "PUT") {
    if (req.headers.get("x-cowboy-dataset") !== dataset["dataset_id"])
      return Response.json({ error: { code: "dataset_changed" } }, { status: 409 });
    if (!offered)
      return Response.json({ error: { code: "This service does not renew prompt caches" } }, { status: 409 });
    const input: unknown = await req.json().catch(() => undefined);
    const { scope: _, ...edit } = record(input) ? input : {};
    return call(SETTINGS, { ...ask, method: "PUT", headers: json, body: JSON.stringify(edit) });
  }
  const reply = offered ? await call(SETTINGS, { ...ask, cache: "no-store" }) : undefined;
  if (reply?.ok === true) {
    const saved: unknown = await reply.json();
    if (!record(saved)) throw Error("Invalid cache settings");
    return Response.json({ dataset, ...saved }, { headers: { "cache-control": "no-store" } });
  }
  if (reply !== undefined && reply.status !== 404) return reply;
  // No renewal here. The old editor's default stays inert, and an edit is
  // never acknowledged as saved.
  return Response.json({
    dataset,
    preferences: {
      scope: "context_rollover",
      revision: 0,
      values: { enabled: false, min_context_tokens: 80_000, idle_minutes: {} },
    },
    providers: [],
  });
}
