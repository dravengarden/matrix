import type { SessionTasks, TaskRow } from "./sessionTasks";
import { joinedSession } from "../joinedSession";
import { heldReason } from "../service/serviceFunctions";

interface Activity {
  tasks(session: string, signal: AbortSignal): Promise<SessionTasks>;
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
  return service.tasks(session, signal);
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
