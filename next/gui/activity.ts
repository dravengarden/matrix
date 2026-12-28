import {
  decodeWorkRead,
  decodeWorkStop,
  decodeWorkList,
  fromService,
  Refusal,
  type T_WorkList,
} from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

interface Activity {
  list(session: string, signal: AbortSignal): Promise<T_WorkList>;
  stop(input: unknown): Promise<void>;
  tasks(session: string, signal: AbortSignal): Promise<Json & {
    complete: boolean;
    items: readonly (Json & { task_id: string; stop_capability: string })[];
  }>;
}

export function activity(call: Call): Activity {
  async function post(
    path: string,
    body: unknown,
    signal: AbortSignal,
  ): Promise<Response> {
    if (body instanceof Refusal) throw new Error("Invalid activity request");
    return call(path, {
      method: "POST",
      headers: { "content-type": "application/json" },
      signal,
      body: JSON.stringify(body),
    });
  }
  const service = {
    async list(session: string, signal: AbortSignal): Promise<T_WorkList> {
      const response = await post(
        "/v1/activity",
        decodeWorkRead({ session }),
        signal,
      );
      if (!response.ok) throw new Error("No live worker");
      const raw: unknown = await response.json();
      const answer = fromService(() => decodeWorkList(raw));
      if (answer instanceof Refusal) throw new Error("Invalid worker report");
      return answer;
    },
    async stop(input: unknown): Promise<void> {
      const response = await post(
        "/v1/activity/stop",
        decodeWorkStop(input),
        AbortSignal.timeout(15000),
      );
      if (response.status !== 202)
        throw new Error("Stop unconfirmed. Check the current worker report.");
    },
  };
  return {
    ...service,
    async tasks(session: string, signal: AbortSignal) {
      return pageTasks(session, await service.list(session, signal));
    },
  };
}

function pageTasks(session: string, data: T_WorkList) {
  const items = data.rows.map(
    (row) => ({
      task_id: JSON.stringify([session, data.worker, row.position, row.slot]),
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
    }),
  );
  return {
    session_id: session,
    controller_boot_epoch: data.worker,
    controller_watermark_seq: data.position,
    complete: !data.truncated,
    active_count: items.length,
    unobserved_extra_count: Math.max(0, data.background ?? 0),
    items,
  };
}
