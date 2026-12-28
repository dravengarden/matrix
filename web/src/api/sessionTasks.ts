import { workerActivity, stopWorkerTask } from "./workerActivity";
import { joinedSession } from "../joinedSession";
import { apiFetch, apiFetchJson, apiFetchStatus } from "./httpClient";

export type TaskStatus =
  | "queued" | "starting" | "running" | "waiting_input" | "stopping"
  | "done" | "failed" | "stopped" | "expired" | "interrupted";

export type ObservedTaskKind = "timer" | "cron" | "command" | "daemon" | "subagent" | "workflow" | "swarm";

export interface TaskTarget {
  turn_seq: number | null;
  delivery_worker_epoch: string | null;
  delivery_turn_id: string | null;
  assignment_generation: number | null;
}

export interface TaskRow extends TaskTarget {
  task_id: string;
  aliases: string[];
  kind: "command" | "subagent" | "call" | "tool";
  entity_type: string;
  source: string;
  status: TaskStatus;
  needs_user_action: boolean;
  result_delivery?: "delivered" | "undeliverable" | "unknown";
  outcome_detail: string | null;
  reporting_freshness: "live" | "stale" | "unreported";
  title: string;
  command_preview: string | null;
  started_at_ms: number | null;
  task_kind?: ObservedTaskKind | null;
  background_confirmed?: boolean;
  due_at_ms?: number | null;
  ended_at_ms: number | null;
  updated_at_ms: number;
  stop_capability: "supported" | "none";
  output_capability: "stream_offset" | "transcript" | "none";
  output_total_bytes: number | null;
  child_session_id: string | null;
  anchor_seq: number | null;
}

export interface SessionTasks {
  session_id: string;
  controller_boot_epoch: string;
  controller_watermark_seq: number;
  complete: boolean;
  active_count: number;
  unobserved_extra_count: number;
  items: TaskRow[];
}

interface TaskOutput {
  output: string;
  next_offset: number;
  total_bytes: number;
  output_evicted: boolean;
}

function path(session: string, task?: string): string {
  const root = `/api/sessions/${encodeURIComponent(session)}/tasks`;
  return task ? `${root}/${encodeURIComponent(task)}` : root;
}

export async function listSessionTasks(session: string, signal: AbortSignal): Promise<SessionTasks> {
  if (joinedSession(session)) return workerActivity(session, signal);
  const response = await apiFetch(path(session), {cache: "no-store", signal});
  if (!response.ok) throw new Error(`Tasks unavailable (${response.status})`);
  return apiFetchJson(response) as Promise<SessionTasks>;
}

export async function readSessionTaskOutput(session: string, task: string, offset: number, signal: AbortSignal): Promise<TaskOutput> {
  const response = await apiFetch(`${path(session, task)}/output?offset=${offset}&max_bytes=32768`, {
    cache: "no-store", signal,
  });
  if (!response.ok) throw new Error("Task output unavailable");
  return apiFetchJson(response) as Promise<TaskOutput>;
}

export function taskStopTarget(task: TaskRow): TaskTarget {
  return {
    turn_seq: task.turn_seq,
    delivery_worker_epoch: task.delivery_worker_epoch,
    delivery_turn_id: task.delivery_turn_id,
    assignment_generation: task.assignment_generation,
  };
}

export async function stopSessionTask(session: string, task: TaskRow, operationId: string): Promise<void> {
  if (joinedSession(session)) return stopWorkerTask(session, task, operationId);
  const response = await apiFetchStatus(`${path(session, task.task_id)}/stop`, {
    method: "POST",
    headers: {"Content-Type": "application/json"},
    body: JSON.stringify({operation_id: operationId, expected_target: taskStopTarget(task)}),
  });
  if (!response.ok) {
    const result = await apiFetchJson(response).catch(() => null) as {error?: string} | null;
    throw new Error(result?.error ?? `Stop unavailable (${response.status})`);
  }
}
