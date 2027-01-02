import { record } from "../crates/service/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";
import { activity } from "./activity.ts";
import type { Children } from "./children.ts";
import type { Call } from "./service.ts";

export function taskMethod(path: string): string | undefined {
  if (/^\/api\/sessions\/n-[^/]+\/tasks$/.test(path)) return "GET";
  if (/^\/api\/sessions\/n-[^/]+\/tasks\/[\w-]+\/stop$/.test(path)) return "POST";
  return undefined;
}

function identity(session: string, worker: string, position: number, slot: number): string {
  const bytes = new TextEncoder().encode(JSON.stringify([session, worker, position, slot]));
  return btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

export async function tasks(req: Request, call: Call, children: Children, available: (session: string) => boolean = () => false): Promise<Response> {
  const path = decodeURIComponent(new URL(req.url).pathname);
  const session = path.split("/")[3] ?? "";
  const client = activity(call, available, (id, worker) => children.assignments(id, worker));
  const refused = () => Response.json({ error: "Task unavailable. Check the current worker report." }, { status: 409 });
  if (taskMethod(path) !== req.method || (new URL(req.url).search) !== "") return refused();
  try {
    if (req.method === "POST") {
      const body = strictJson(await req.text(), 16384, 4);
      if (!record(body) || !record(body["expected_target"])) return refused();
      const target = body["expected_target"];
      const worker = target["delivery_worker_epoch"];
      const position = target["turn_seq"];
      const slot = target["assignment_generation"];
      if (typeof worker !== "string" || typeof position !== "number" || typeof slot !== "number" ||
          target["delivery_turn_id"] !== null || path.split("/")[5] !== identity(session, worker, position, slot))
        return refused();
      await client.stop({ session, operation: body["operation_id"], worker, position, slot });
      return new Response(null, { status: 202 });
    }
    const data = await client.list(session, req.signal);
    const items = data.rows.map((row) => ({
      task_id: identity(session, data.worker, row.position, row.slot),
      aliases: [],
      kind: row.kind === "terminal" ? "command" : row.kind,
      entity_type: row.kind,
      source: "worker",
      status: row.status,
      needs_user_action: row.status === "waiting_input",
      outcome_detail: null,
      reporting_freshness: row.fresh ? "live" : "stale",
      title: row.title,
      command_preview: null,
      started_at_ms: null,
      ended_at_ms: null,
      updated_at_ms: row.changed,
      stop_capability: row.fresh && row.stop ? "supported" : "none",
      output_capability: "none",
      output_total_bytes: null,
      child_session_id: null,
      anchor_seq: null,
      delivery_worker_epoch: data.worker,
      turn_seq: row.position,
      assignment_generation: row.slot,
      delivery_turn_id: null,
    }));
    // A finished child keeps its line with the time of its end.
    const ended = (await children.finished(session, req.signal)).map((child) => ({
      task_id: identity(session, child.worker, child.sequence, 0),
      aliases: [child.child],
      kind: "subagent",
      entity_type: "subagent",
      source: "worker",
      status: child.status,
      needs_user_action: false,
      outcome_detail: null,
      reporting_freshness: "live",
      title: child.title,
      command_preview: null,
      started_at_ms: null,
      ended_at_ms: child.changed,
      updated_at_ms: child.changed,
      stop_capability: "none",
      output_capability: "none",
      output_total_bytes: null,
      child_session_id: null,
      anchor_seq: null,
      delivery_worker_epoch: child.worker,
      turn_seq: child.sequence,
      assignment_generation: 0,
      delivery_turn_id: null,
    }));
    return Response.json({
      session_id: session, controller_boot_epoch: data.worker, controller_watermark_seq: data.position,
      complete: !data.truncated, active_count: items.length, unobserved_extra_count: data.background ?? 0, items: [...items, ...ended],
    });
  } catch {
    return refused();
  }
}
