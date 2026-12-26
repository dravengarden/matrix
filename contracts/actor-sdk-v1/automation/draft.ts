/** Changes that both approvals and runs make. */
import type { EffectIntent, Json } from "../types.ts";
import type { Placement, Slot, Operation } from "./input.ts";
import type { AutomationState, Receipt, RunPhase } from "./state.ts";
import type * as State from "./state.ts";

// Only the private copy being decided may change. Published records stay readonly.
type Mutable<T> = { -readonly [K in keyof T]: T[K] };
export type Automation = Mutable<State.Automation>;
export type Revision = Mutable<State.Revision>;
export type Run = Mutable<State.Run>;
export type Challenge = Mutable<State.Challenge>;
export type WorkingState = {
  -readonly [K in keyof AutomationState]: AutomationState[K] extends readonly (infer Item)[]
    ? Mutable<Item>[]
    : Mutable<AutomationState[K]>;
};

export function copyState(state: AutomationState): WorkingState {
  const detached = structuredClone(state);
  return {
    ...detached,
    revisions: [...detached.revisions],
    runs: [...detached.runs],
    challenges: [...detached.challenges],
    fences: [...detached.fences],
    receipts: [...detached.receipts],
    results: [...detached.results],
  };
}

export const NOT_STARTED: readonly RunPhase[] = [
  "admitted",
  "queued_followup",
  "deferred_quota",
  "deferred_capacity",
];
export const LIVE: readonly RunPhase[] = [
  "preflight_running",
  "session_starting",
  "running",
  "awaiting_input",
];
export const ENDED: readonly RunPhase[] = [
  "completed",
  "quiet",
  "needs_attention",
  "failed",
  "cancelled",
  "skipped",
  "deferred_expired",
];
export const TRIAGE: readonly RunPhase[] = ["completed", "needs_attention", "failed"];
const MAX_RECEIPTS = 100;

export type Draft = { readonly s: WorkingState; readonly effects: EffectIntent[] };

/** Every change has a later time than the one before. */
export const touch = (record: { updated_at_ms: number }, now: number): void => {
  record.updated_at_ms = Math.max(record.updated_at_ms + 1, now);
};

export function setSchedule(automation: Automation, next: Slot | null): void {
  automation.next_slot_at_ms = next?.slot ?? null;
  automation.next_due_at_ms = next?.due ?? null;
}

export function revisionOf({ s }: Draft, id: string | null): Revision | undefined {
  return s.revisions.find((revision) => revision.id === id);
}

export function runOf({ s }: Draft, id: string): Run | undefined {
  return s.runs.find((run) => run.id === id);
}

export function end(run: Run, state: RunPhase, code: string, now: number): void {
  run.state = state;
  run.error_code = code;
  run.finished_at_ms = now;
  touch(run, now);
}

/** The run keeps its slot until its Machine confirms the stop. */
export function stopRun({ s }: Draft, run: Run, reason: string, now: number): void {
  run.state = "stopping";
  run.stop_requested_at_ms ??= now;
  run.stop_reason ??= reason;
  touch(run, now);
  s.fences = s.fences.filter((fence) => fence.run_id !== run.id);
  s.fences.push({
    run_id: run.id,
    machine_id: run.execution_machine_id,
    created_at_ms: now,
    updated_at_ms: now,
  });
}

export function stopAllRuns(draft: Draft, reason: string, now: number): void {
  for (const run of draft.s.runs) {
    if (NOT_STARTED.includes(run.state)) end(run, "cancelled", reason, now);
    else if (LIVE.includes(run.state)) stopRun(draft, run, reason, now);
  }
}

export function cancelQueued({ s }: Draft, code: string, now: number): void {
  for (const run of s.runs) if (run.state === "queued_followup") end(run, "cancelled", code, now);
}

export function samePlacement(caller: Placement | null, revision: Placement): boolean {
  return (
    caller === null ||
    (caller.execution_machine_id === revision.execution_machine_id &&
      caller.runtime_machine_id === revision.runtime_machine_id)
  );
}

export function remember(
  { s }: Draft,
  input: Operation,
  action: string,
  value: Json,
  now: number,
): void {
  const receipt: Receipt = {
    operation_id: input.operation_id,
    action,
    request_hash: input.request_hash,
    value,
    created_at_ms: now,
  };
  s.receipts = [...s.receipts, receipt].slice(-MAX_RECEIPTS);
}
