import { record } from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";

export async function projectChecks(req: Request, session: string, offers: unknown, call: Call): Promise<Response> {
  const list = req.method === "GET";
  const unavailable = () => list
    ? Response.json({ apiVersion: 1, allowed: false, runnable: false, declared: [], runs: [] })
    : new Response(null, { status: 409 });
  if (!record(offers) || offers["project_checks"] !== true) return unavailable();
  // One attempt. The old page keeps the operation on a lost answer.
  const reply = await call("/v1/checks/" + encodeURIComponent(session), {
    method: req.method, signal: req.signal,
    ...(list ? {} : { headers: { "content-type": "application/json" }, body: await req.text() }),
  });
  return reply.status === 404 ? unavailable() : reply;
}
