// What a session asks its owner before a call starts. The page knows the
// message and the answer of the old service.
import { decodePersonDecision, record, Refusal, type T_PersonDecision, type T_Summary } from "../crates/service/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";
import type { Json } from "./wire.ts";
import type { Call } from "./service.ts";

export function approvalPath(path: string): boolean {
  return /^\/api\/sessions\/n-[^/]+\/calls\/approval$/.test(path);
}

export async function approvalInput(req: Request): Promise<T_PersonDecision | undefined> {
  const input = strictJson(await req.text(), 32768, 4);
  if (!record(input) || Object.keys(input).some((k) => k !== "decision" && k !== "presented" && k !== "prompt_revision"))
    return undefined;
  const session = decodeURIComponent(new URL(req.url).pathname.split("/")[3] ?? "");
  const query = decodePersonDecision({ session, decision: input["decision"], presented: input["presented"] });
  return query instanceof Refusal || query.presented.length === 0 ? undefined : query;
}

export async function decideCalls(call: Call, req: Request): Promise<Response> {
  const query = await approvalInput(req);
  if (query === undefined) return new Response(null, { status: 400 });
  return call("/v1/calls/approval", {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(query), signal: req.signal,
  });
}

export class CallAsks {
  readonly #told = new Map<string, string>();
  reset(): void {
    this.#told.clear();
  }
  /** What the page does not know yet of these rows. */
  news(rows: readonly T_Summary[], now: number = Date.now()): Json[] {
    return rows.flatMap((row): Json[] => {
      const asks = row.call_asks;
      const text = asks === undefined ? "" : JSON.stringify(asks);
      if ((this.#told.get(row.session) ?? "") === text) return [];
      if (asks === undefined) {
        this.#told.delete(row.session);
        return [{ type: "call_approval", session_id: row.session, approval: null }];
      }
      this.#told.set(row.session, text);
      return [{ type: "call_approval", session_id: row.session, approval: {
        schema: 1, caller: row.provider, reason: "preset_approval_required", requests: asks.ids.length,
        agents: [...new Set(asks.items.map((ask) => ask.agent))].sort(),
        items: asks.items.map(({ id, ...ask }) => ({ approval_request_id: id, ...ask })),
        request_ids: asks.ids, prompt_revision: asks.revision, ttl_ms: Math.max(1, asks.until_ms - now),
      } }];
    });
  }
}
