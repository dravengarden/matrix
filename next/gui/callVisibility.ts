import {
  decodePersonDismiss, decodeVisibilityRead, decodeVisibilityResult,
  record, Refusal, fromService, type T_PersonDismiss,
} from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";
import { strictJson } from "../contract/strict-json.ts";

export function dismissPath(path: string): boolean {
  return /^\/api\/sessions\/n-[^/]+\/calls\/dismiss$/.test(path);
}

export async function dismissInput(req: Request): Promise<T_PersonDismiss | undefined> {
  const input = strictJson(await req.text(), 32768, 4);
  if (!record(input) || Object.keys(input).some((k) => k !== "call_ids" && k !== "dismissed"))
    return undefined;
  const session = decodeURIComponent(new URL(req.url).pathname.split("/")[3] ?? "");
  const query = decodePersonDismiss({ ...input, session, operation: crypto.randomUUID() });
  return query instanceof Refusal || query.call_ids.length === 0 ? undefined : query;
}

export async function dismissCalls(call: Call, req: Request): Promise<Response> {
  const query = await dismissInput(req);
  if (query === undefined) return new Response(null, { status: 400 });
  const reply = await call("/v1/calls/dismiss", {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(query), signal: req.signal,
  });
  if (!reply.ok) return reply;
  const raw: unknown = await reply.json();
  const result = fromService(() => decodeVisibilityResult(raw));
  if (result instanceof Refusal || result.call_ids.some((id) => !query.call_ids.includes(id)))
    return new Response(null, { status: 502 });
  return Response.json(result);
}

export async function visibleCalls(call: Call, session: string, list: Response, signal: AbortSignal): Promise<Response> {
  if (!list.ok) return list;
  const raw: unknown = await list.json();
  if (!record(raw)) return new Response(null, { status: 502 });
  const detail = record(raw["call"]);
  const rows = detail ? [raw["call"]] : raw["calls"];
  if (!Array.isArray(rows)) return new Response(null, { status: 502 });
  const calls: unknown[] = rows;
  const visible: unknown[] = [];
  for (let at = 0; at < calls.length; at += 100) {
    const batch = calls.slice(at, at + 100);
    const query = decodeVisibilityRead({ session, call_ids: batch.map((c) => record(c) ? c["call_id"] : undefined) });
    if (query instanceof Refusal) return new Response(null, { status: 502 });
    const reply = await call("/v1/calls/hidden", {
      method: "POST", headers: { "content-type": "application/json" }, signal, body: JSON.stringify(query),
    });
    if (!reply.ok) return reply;
    const body: unknown = await reply.json();
    const result = fromService(() => decodeVisibilityResult(body));
    if (result instanceof Refusal) return new Response(null, { status: 502 });
    const hidden = new Set<string>(result.call_ids);
    for (const [i, id] of query.call_ids.entries()) if (!hidden.has(id)) visible.push(batch[i]);
  }
  return Response.json(detail ? { ...raw, dismissed: visible.length === 0 } : { calls: visible });
}
