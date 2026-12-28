import type { SessionTasks, TaskRow } from "./sessionTasks";
import { joinedSession } from "../joinedSession";
import { heldReason } from "../service/serviceFunctions";

interface Work {
  status: "queued" | "starting" | "running" | "waiting_input" | "stopping";
  kind: "terminal" | "tool" | "subagent";
  position: number;
  slot: number;
  changed: number;
  title: string;
  fresh: boolean;
  stop: boolean;
}
interface Report {
  worker: string;
  position: number;
  background?: number;
  rows: Work[];
  truncated: boolean;
}
interface Activity {
  list(session: string, signal: AbortSignal): Promise<Report>;
  stop(input: unknown): Promise<void>;
}
function api() {
  return (globalThis as { matrixActivity?: Activity }).matrixActivity;
}
export function hasActivity(session: string) {
  return joinedSession(session) && !!api() && !heldReason("composer.activity", session);
}
export async function workerActivity(session: string, signal: AbortSignal): Promise<SessionTasks> {
  const service = api();
  if (!service || !hasActivity(session)) throw new Error("Activity unavailable");
  const data = await service.list(session, signal);
  const items = data.rows.map(
    (row): TaskRow => ({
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
export async function stopWorkerTask(session: string, row: TaskRow, operation: string) {
  const service = api();
  if (
    !service ||
    !hasActivity(session) ||
    row.stop_capability !== "supported" ||
    row.source !== "worker"
  )
    throw new Error("Stop unavailable");
  await service.stop({
    session,
    operation,
    worker: row.delivery_worker_epoch,
    position: row.turn_seq,
    slot: row.assignment_generation,
  });
}
