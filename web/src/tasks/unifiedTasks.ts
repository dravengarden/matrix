import { hasActivity } from "../api/workerActivity";
import { useCallback, useEffect, useSyncExternalStore } from "react";
import { type ObservedTaskKind, type SessionTasks, type TaskRow, type TaskStatus, listSessionTasks, taskStopTarget } from "../api/sessionTasks";
import type { TaskSummary } from "../backgroundTaskSummaries";
import { failureAckMarker, failureRequiresHuman } from "../backgroundTaskAcknowledgements";
import type { RenderItem } from "../derive";
import { admittedBackgroundRows } from "./backgroundAdmission";
import { subscribeConnectionGeneration } from "../clientConnection";
import { elapsedLabel } from "../managedCalls";
import { terminalGroup, type DisplayGroup } from "../subagents";

interface ActiveRead {
  timer?: ReturnType<typeof setInterval>;
  snapshot: SessionTasks | null;
  listeners: Set<() => void>;
  request: AbortController | null;
  refreshPending: boolean;
}

const reads = new Map<string, ActiveRead>();

export function taskSnapshotChanged(
  snapshot: Pick<SessionTasks, "controller_boot_epoch" | "controller_watermark_seq"> | null,
  bootEpoch: string,
  watermark: number,
): boolean {
  return !snapshot || bootEpoch !== snapshot.controller_boot_epoch
    || watermark !== snapshot.controller_watermark_seq;
}

export function refreshUnifiedTasks(sessionId: string): void {
  const read = reads.get(sessionId);
  if (!read) return;
  if (read.request) {
    read.refreshPending = true;
    return;
  }
  const request = new AbortController();
  read.request = request;
  void listSessionTasks(sessionId, request.signal).then((snapshot) => {
    if (snapshot.session_id === sessionId && !request.signal.aborted) read.snapshot = snapshot;
  }).catch(() => {
    if (!request.signal.aborted) read.snapshot = null;
  }).finally(() => {
    if (request.signal.aborted) return;
    read.request = null;
    read.listeners.forEach((listener) => listener());
    if (read.refreshPending) {
      read.refreshPending = false;
      refreshUnifiedTasks(sessionId);
    }
  });
}

export function useUnifiedTasks(sessionId: string): SessionTasks | null {
  useEffect(() => {
    if (!sessionId) return;
    const changed = (event: Event): void => {
      const detail = (event as CustomEvent<{
        sessionId: string;
        bootEpoch: string;
        watermark: number;
      }>).detail;
      if (detail.sessionId !== sessionId) return;
      const current = reads.get(sessionId)?.snapshot;
      if (taskSnapshotChanged(current ?? null, detail.bootEpoch, detail.watermark)) {
        refreshUnifiedTasks(sessionId);
      }
    };
    globalThis.addEventListener("cowboy:session-tasks-updated", changed);
    const unsubscribe = subscribeConnectionGeneration(() => refreshUnifiedTasks(sessionId));
    return () => {
      globalThis.removeEventListener("cowboy:session-tasks-updated", changed);
      unsubscribe();
    };
  }, [sessionId]);
  return useSyncExternalStore(
    useCallback((notify: () => void) => {
      if (!sessionId) return () => {};
      let read = reads.get(sessionId);
      if (!read) {
        read = {snapshot: null, listeners: new Set(), request: null, refreshPending: false};
        reads.set(sessionId, read);
        refreshUnifiedTasks(sessionId);
      }
      read.listeners.add(notify);
        const timer = read.listeners.size === 1 && hasActivity(sessionId) ? setInterval(() => refreshUnifiedTasks(sessionId), 4000) : undefined;
        if (timer !== undefined) read.timer = timer;
      return () => {
        read.listeners.delete(notify);
        if (read.listeners.size === 0) {
          read.request?.abort();
          clearInterval(read.timer);
          reads.delete(sessionId);
        }
      };
    }, [sessionId]),
    () => reads.get(sessionId)?.snapshot ?? null,
    () => null,
  );
}

export function currentUnifiedTask(sessionId: string, task: TaskRow): boolean {
  const row = reads.get(sessionId)?.snapshot?.items.find((row) => row.task_id === task.task_id);
  return row?.stop_capability === "supported"
    && row.child_session_id === task.child_session_id
    && JSON.stringify(taskStopTarget(row)) === JSON.stringify(taskStopTarget(task));
}

const STATUS: Record<TaskStatus, {group: DisplayGroup; chip: string}> = {
  queued: {group: "waiting", chip: "Queued"},
  starting: {group: "active", chip: "Starting"},
  running: {group: "active", chip: "Running"},
  waiting_input: {group: "needs_you", chip: "Waiting for input"},
  stopping: {group: "stopping", chip: "Stopping"},
  done: {group: "done", chip: "Done"},
  failed: {group: "failed", chip: "Failed"},
  stopped: {group: "stopped", chip: "Stopped"},
  expired: {group: "failed", chip: "Expired"},
  interrupted: {group: "failed", chip: "Interrupted"},
};

const OBSERVED_KIND_LABELS: Record<ObservedTaskKind, string> = {
  timer: "Scheduled timer",
  cron: "Scheduled cron",
  command: "Background command",
  daemon: "Background daemon",
  workflow: "Workflow",
  subagent: "Subagent",
  swarm: "Swarm",
};

function hasScheduleId(row: TaskRow): boolean {
  return [row.task_id, ...row.aliases].some((id) => id.startsWith("schedule:"));
}

export function observedTaskKindLabel(row: TaskRow): string | null {
  if (row.source !== "direct_native_observed") return null;
  return row.task_kind ? OBSERVED_KIND_LABELS[row.task_kind] : hasScheduleId(row) ? "Scheduled timer" : null;
}

export function displayObservedTaskTitle(row: TaskRow): string {
  if (row.source !== "direct_native_observed" || (row.task_kind !== "timer" && !hasScheduleId(row))) return row.title;
  if (!/^\d+$/.test(row.title.trim())) return row.title;
  const seconds = Number(row.title);
  if (!Number.isInteger(seconds) || seconds <= 0 || seconds > 86400 * 365) return row.title;
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor(seconds / 60) % 60;
  const remainder = seconds % 60;
  const duration = [hours && `${hours}h`, minutes && `${minutes}m`, remainder && `${remainder}s`].filter(Boolean).join(" ");
  return `Timer ${duration}`;
}

function summary(row: TaskRow, prior: TaskSummary | undefined, acknowledged: (key: string, marker: string) => boolean): TaskSummary {
  const status = STATUS[row.status];
  const stale = row.reporting_freshness === "stale";
  const source = prior?.source ?? "observed";
  const anchored = prior?.anchorSeq ?? row.anchor_seq;
  const unseenFailure = terminalGroup(status.group) && failureRequiresHuman({ ...(prior?.call ? {call: prior.call} : {}), unified: row })
    && !acknowledged(prior?.key ?? row.task_id, failureAckMarker({ ...(prior?.call ? {call: prior.call} : {}), unified: row }));
  return {
    key: prior?.key ?? row.task_id,
    source,
    title: displayObservedTaskTitle(row),
    subtitle: row.command_preview === row.title ? "" : row.command_preview ?? prior?.subtitle ?? "",
    group: stale ? "not_reporting" : status.group,
    chip: stale ? "Not reporting" : status.chip,
    attention: row.needs_user_action ? "needs_you" : unseenFailure ? "failed_unseen" : "none",
    parentKey: prior?.parentKey ?? null,
    childAttention: prior?.childAttention ?? 0,
    childCount: prior?.childCount ?? 0,
    canStop: row.stop_capability === "supported",
    anchorSeq: anchored,
    health: stale ? "Last observed on the worker" : null,
    pendingRequests: prior?.pendingRequests ?? 0,
    sortAt: row.updated_at_ms,
    diag: prior?.diag ?? {
      source, entity: row.task_id, execution: row.source, incarnation: row.delivery_worker_epoch,
      sourceRevision: String(row.assignment_generation ?? ""), observedSeq: null,
      anchorSeq: anchored, reconciledBy: null, reconciledAt: null,
    },
    ...(prior?.subagent ? {subagent: prior.subagent} : {}),
    ...(prior?.call ? {call: prior.call} : {}),
    unified: row,
  };
}

export function mergeUnifiedTasks(legacy: TaskSummary[], snapshot: SessionTasks | null, items: readonly RenderItem[] = [], acknowledged: (key: string, marker: string) => boolean = () => false): TaskSummary[] {
  if (!snapshot) return legacy.map((task) =>
    task.subagent?.incarnation === "durable-subagent-v1" ? {...task, canStop: false} : task,
  );
  const byKey = new Map(legacy.map((task) => [task.key, task]));
  const covered = new Set<string>();
  const rows = admittedBackgroundRows(snapshot.items, items).map((row) => {
    const alias = row.aliases[0];
    const key = alias && (row.kind === "call" || row.kind === "subagent")
      ? `${row.kind}:${alias}`
      : undefined;
    const prior = key && !covered.has(key) ? byKey.get(key) : undefined;
    if (key && prior) covered.add(key);
    return summary(row, prior, acknowledged);
  });
  return [...rows, ...legacy.filter((task) => !covered.has(task.key)).map((task) =>
    task.subagent?.incarnation === "durable-subagent-v1" ? {...task, canStop: false} : task,
  )];
}

type ObservedTaskTiming = Pick<TaskRow, "status" | "started_at_ms" | "ended_at_ms" | "updated_at_ms" | "due_at_ms">;

function observedTaskActive(status: TaskStatus): boolean {
  return status === "queued" || status === "starting" || status === "running"
    || status === "waiting_input" || status === "stopping";
}

function finiteTimestamp(value: number | null | undefined): value is number {
  return value != null && Number.isFinite(value);
}

/** Presentation only: reaching a deadline is never evidence of completion. */
export function formatCountdown(dueAtMs: number, now: number): string {
  if (dueAtMs <= now) return "Due · awaiting confirmation";
  const seconds = Math.ceil((dueAtMs - now) / 1000);
  const minutes = Math.floor(seconds / 60);
  const padded = (value: number) => String(value).padStart(2, "0");
  if (minutes >= 60) return `in ${Math.floor(minutes / 60)}h ${padded(minutes % 60)}m`;
  if (minutes > 0) return `in ${minutes}m ${padded(seconds % 60)}s`;
  return `in ${seconds}s`;
}

export function observedTaskNeedsClock(row: ObservedTaskTiming): boolean {
  return observedTaskActive(row.status)
    && (finiteTimestamp(row.due_at_ms) || finiteTimestamp(row.started_at_ms));
}

export function observedTaskTimeLabel(row: ObservedTaskTiming, now = Date.now()): string | null {
  const active = observedTaskActive(row.status);
  if (active && finiteTimestamp(row.due_at_ms)) return formatCountdown(row.due_at_ms, now);
  if (!finiteTimestamp(row.started_at_ms)) return null;
  const end = active ? now : (row.ended_at_ms ?? row.updated_at_ms);
  return finiteTimestamp(end) ? elapsedLabel(row.started_at_ms, end) : null;
}
