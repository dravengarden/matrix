import { array, decodeLinkedView, record, Refusal } from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";

export function linkedIds(value: unknown): value is string[] {
  return array(value) && value.length <= 32 && new Set(value).size === value.length &&
    value.every(id => typeof id === "string" && /^n-[A-Za-z0-9_.:-]{1,126}$/.test(id));
}

export function linksOffered(value: unknown): boolean {
  return record(value) && value["create_context"] === true;
}

export async function linked(call: Call, session: string, signal: AbortSignal): Promise<Response> {
  const failed = () => new Response("Linked sessions unavailable.", { status: 503 });
  try {
    const reply = await call("/v1/linked", {
      method: "POST",
      signal,
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ session }),
    });
    if (!reply.ok) return failed();
    const view = decodeLinkedView(await reply.json());
    if (view instanceof Refusal) return failed();
    const ids = view.sources.map(s => s.session);
    const rows = view.sources.map(s => ({ id: s.session, available: s.available, before: s.before }));
    const revision = ids.length > 0 ? 1 : 0;
    return Response.json({
      revision, applied_revision: view.claimed ? revision : 0,
      sources: view.claimed ? [] : ids, source_sessions: view.claimed ? [] : rows,
      pending_links: view.claimed ? [] : ids, links: view.claimed ? rows : [],
      next_agent: null, delivery: null, max_sources: 32,
    });
  } catch {
    return failed();
  }
}
