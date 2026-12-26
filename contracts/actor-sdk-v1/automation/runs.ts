/** The runs of an automation, from their admission to their end. */
import { Refusal } from "../refusal.ts";
import type { Json } from "../types.ts";
import {
  touch,
  setSchedule,
  revisionOf,
  runOf,
  end,
  stopRun,
  cancelQueued,
  samePlacement,
  remember,
  NOT_STARTED,
  LIVE,
  ENDED,
  TRIAGE,
  type Draft,
} from "./draft.ts";
import type { Capacity, Slot, Admission, OnRun, AutomationInput, Of } from "./input.ts";
import type { Automation, Revision, Run } from "./draft.ts";
import type { RunPhase } from "./state.ts";

const START_RUN = "automation.start_run";
export const NOTIFY = "automation.notify";
const CAPACITY_WINDOW_MS = 30 * 60_000;
const CAPACITY_BACKOFF_MS = 60_000;
/** Uses one of the host's run slots. */
const OCCUPYING: readonly RunPhase[] = ["admitted", ...LIVE, "stopping", "settling"];
const PRIMARY: readonly RunPhase[] = [...OCCUPYING, "deferred_quota", "deferred_capacity"];
const DEFERRABLE: readonly RunPhase[] = [
  "admitted",
  "deferred_quota",
  "deferred_capacity",
  "preflight_running",
  "session_starting",
];
const REPORTABLE: readonly RunPhase[] = ["running", "awaiting_input", "settling"];

function capacityBlock({ s }: Draft, run: Run, capacity: Capacity): string | null {
  const mine = s.runs.filter((other) => other.id !== run.id && OCCUPYING.includes(other.state));
  if (capacity.other_runs + mine.length >= capacity.max_runs) return "global_concurrency_limit";
  if (run.provider_account_id === "") return null;
  const account = mine.filter((other) => other.provider_account_id === run.provider_account_id);
  return capacity.other_account_runs + account.length >= capacity.max_account_runs
    ? "account_concurrency_limit"
    : null;
}

type AdmissionResult = { readonly outcome: string; readonly [key: string]: Json };

function admit(
  draft: Draft,
  revision: Revision,
  trigger: "scheduled" | "manual",
  slot: Slot | null,
  input: Admission,
): AdmissionResult {
  const { s } = draft;
  const now = input.now_ms;
  const run: Run = {
    id: input.run_id,
    automation_id: s.automation.id,
    revision_id: revision.id,
    owner_user_id: s.automation.owner_user_id,
    trigger_source: trigger,
    scheduled_slot_ms: slot?.slot ?? null,
    due_at_ms: slot?.due ?? null,
    pause_epoch: s.automation.pause_epoch,
    provider_account_id: revision.provider_account_id ?? "",
    execution_machine_id: revision.execution_machine_id,
    runtime_machine_id: revision.runtime_machine_id,
    session_id: null,
    active_turn_id: null,
    worker_epoch: null,
    command_id: null,
    provider_generation_digest: null,
    target_executor_digest: null,
    workspace_incarnation_id: null,
    state: "admitted",
    deferred_until_ms: null,
    defer_expires_at_ms: null,
    defer_attempts: 0,
    defer_reason: null,
    base_state_version: s.automation.state_version,
    committed_state_version: null,
    state_disposition: null,
    malformed_outcome_attempted: false,
    headline: null,
    unstructured: false,
    error_code: null,
    error_detail: null,
    stop_requested_at_ms: null,
    stop_reason: null,
    seen_at_ms: null,
    created_at_ms: now,
    started_at_ms: null,
    finished_at_ms: null,
    updated_at_ms: now,
  };
  const previous = s.runs.find((other) => PRIMARY.includes(other.state));
  const queue = (stopping: string | null): AdmissionResult => {
    s.runs.push({
      ...run,
      state: "queued_followup",
      trigger_source: stopping === null ? "queued_followup" : trigger,
    });
    return { outcome: "queued_followup", run_id: run.id, stopping_previous_run_id: stopping };
  };
  const skip = (code: string): AdmissionResult => {
    end(run, "skipped", code, now);
    run.updated_at_ms = now;
    s.runs.push(run);
    return { outcome: "skipped_overlap", run_id: run.id };
  };
  let cancelled: string | null = null;
  if (previous !== undefined) {
    if (input.overlap_policy === "queue_one") {
      const full = s.runs.some((other) => other.state === "queued_followup");
      return full ? skip("overlap_queue_full") : queue(null);
    }
    if (input.overlap_policy !== "cancel_previous") return skip("overlap_skipped");
    if (!NOT_STARTED.includes(previous.state)) {
      stopRun(draft, previous, "cancelled_by_overlap", now);
      cancelQueued(draft, "superseded_by_newer_overlap", now);
      return queue(previous.id);
    }
    end(previous, "cancelled", "cancelled_by_overlap", now);
    cancelled = previous.id;
  }
  const reason = capacityBlock(draft, run, input.capacity);
  s.runs.push(run);
  if (reason === null)
    return { outcome: "admitted", run_id: run.id, cancelled_previous_run_id: cancelled };
  run.state = "deferred_capacity";
  run.deferred_until_ms = now + CAPACITY_BACKOFF_MS;
  run.defer_expires_at_ms = now + CAPACITY_WINDOW_MS;
  run.defer_reason = reason;
  return { outcome: "deferred_capacity", run_id: run.id, reason };
}

const notRunnable = (automation: Automation): string =>
  automation.circuit_open_latched || automation.state === "circuit_open"
    ? "circuit_open"
    : `automation_state_${automation.state}`;

export function takeSlot(draft: Draft, input: Of<"slot">): Json | Refusal {
  const { automation, runs } = draft.s;
  if (automation.state !== "active" || automation.circuit_open_latched)
    return { outcome: "not_runnable", reason: notRunnable(automation) };
  if (
    automation.active_revision_id !== input.expected_revision_id ||
    automation.pause_epoch !== input.expected_pause_epoch ||
    automation.next_slot_at_ms !== input.expected.slot ||
    automation.next_due_at_ms !== input.expected.due
  )
    return { outcome: "stale_snapshot" };
  let outcome: AdmissionResult = { outcome: "advanced" };
  let next = input.next;
  if (input.claim) {
    if (runs.some((run) => run.scheduled_slot_ms === input.nominal.slot))
      return { outcome: "slot_already_claimed" };
    const revision = revisionOf(draft, input.expected_revision_id);
    if (revision === undefined) return new Refusal("revision_not_found");
    outcome = admit(draft, revision, "scheduled", input.nominal, input);
    const skipped = outcome.outcome === "skipped_overlap";
    if (skipped && input.next_on_skip !== null) next = input.next_on_skip;
  }
  automation.last_scheduled_slot_ms = input.nominal.slot;
  setSchedule(automation, next);
  touch(automation, input.now_ms);
  return outcome;
}

export function runNow(draft: Draft, input: Of<"run_now">): Json | Refusal {
  const { automation } = draft.s;
  if (automation.circuit_open_latched || automation.state !== "active")
    return { outcome: "not_runnable", reason: notRunnable(automation) };
  const active = automation.active_revision_id;
  if (active === null) return { outcome: "not_runnable", reason: "no_approved_revision" };
  const elapsed = input.now_ms - (automation.last_manual_run_at_ms ?? Number.NEGATIVE_INFINITY);
  if (elapsed < input.min_interval_ms)
    return { outcome: "rate_limited", retry_after_ms: input.min_interval_ms - elapsed };
  const revision = revisionOf(draft, active);
  if (revision === undefined) return new Refusal("revision_not_found");
  if (!samePlacement(input.caller, revision)) {
    return { outcome: "not_runnable", reason: "cross_machine_denied" };
  }
  const outcome = admit(draft, revision, "manual", null, input);
  automation.last_manual_run_at_ms = input.now_ms;
  touch(automation, input.now_ms);
  remember(draft, input, "run_now", outcome, input.now_ms);
  return outcome;
}

/** Whether `run` may still go ahead; cancels it if the automation changed. */
function stillWanted({ s }: Draft, run: Run, manualToo: boolean, now: number): boolean {
  const { automation } = s;
  const stopped =
    automation.circuit_open_latched ||
    automation.pause_epoch !== run.pause_epoch ||
    ["archived", "circuit_open"].includes(automation.state) ||
    (automation.state !== "active" && (manualToo || run.trigger_source !== "manual"));
  if (stopped) end(run, "cancelled", "automation_state_changed", now);
  return !stopped;
}

function readmit(draft: Draft, run: Run, input: Of<"readmit">): Json {
  const now = input.now_ms;
  if (!["deferred_quota", "deferred_capacity"].includes(run.state)) return false;
  if (run.defer_expires_at_ms !== null && run.defer_expires_at_ms <= now) return false;
  if (!stillWanted(draft, run, false, now)) return false;
  const reason = capacityBlock(draft, run, input.capacity);
  run.defer_reason = reason;
  if (reason === null) {
    run.state = "admitted";
    run.deferred_until_ms = null;
    run.started_at_ms = null;
  } else {
    run.state = "deferred_capacity";
    run.deferred_until_ms = now + Math.max(input.backoff_ms, CAPACITY_BACKOFF_MS);
    run.defer_attempts += 1;
  }
  touch(run, now);
  return reason === null;
}

/** Take an admitted run for its preparation. */
function claim(draft: Draft, run: Run, input: Of<"claim">): Json {
  const { s } = draft;
  const now = input.now_ms;
  if (run.state !== "admitted" || !stillWanted(draft, run, true, now)) return false;
  const fenced = s.fences.some((fence) => fence.machine_id === run.execution_machine_id);
  const reason = fenced ? "pending_stop_fence" : capacityBlock(draft, run, input.capacity);
  if (reason !== null) {
    defer(run, "deferred_capacity", now + CAPACITY_BACKOFF_MS, now + CAPACITY_WINDOW_MS, reason);
    touch(run, now);
    return false;
  }
  run.state = "preflight_running";
  run.started_at_ms = now;
  run.base_state_version = s.automation.state_version;
  touch(run, now);
  return true;
}

function defer(
  run: Run,
  state: "deferred_quota" | "deferred_capacity",
  until: number,
  expires: number,
  reason: string,
): void {
  run.state = state;
  run.deferred_until_ms = until;
  run.defer_expires_at_ms ??= expires;
  run.defer_attempts += 1;
  run.defer_reason = reason;
  run.started_at_ms = null;
}

function bind({ s }: Draft, run: Run, input: Of<"bind">): Json {
  const { automation } = s;
  if (
    automation.pause_epoch !== input.expected_pause_epoch ||
    run.pause_epoch !== input.expected_pause_epoch ||
    automation.circuit_open_latched ||
    ["archived", "circuit_open"].includes(automation.state) ||
    run.state !== "session_starting"
  )
    return false;
  run.session_id = input.session_id;
  run.active_turn_id = input.turn_id;
  run.worker_epoch = input.worker_epoch;
  run.command_id = input.command_id;
  run.provider_generation_digest = input.provider_generation_digest;
  run.target_executor_digest = input.target_executor_digest;
  run.workspace_incarnation_id = input.workspace_incarnation_id;
  run.base_state_version = input.base_state_version;
  run.state = "running";
  run.started_at_ms = input.now_ms;
  touch(run, input.now_ms);
  return true;
}

function settle(draft: Draft, run: Run, input: Of<"settle">): Json | Refusal {
  const { s } = draft;
  const { automation } = s;
  const now = input.now_ms;
  if (!ENDED.includes(input.state)) return new Refusal("invalid_terminal_state");
  if (ENDED.includes(run.state))
    return { settled: false, circuit_opened: false, promoted_followup_run_id: null };
  run.state = input.state;
  run.headline = input.headline ?? run.headline;
  run.unstructured = input.unstructured;
  run.error_code = input.error_code ?? run.error_code;
  run.error_detail = input.error_detail ?? run.error_detail;
  run.committed_state_version = input.committed_state_version ?? run.committed_state_version;
  run.state_disposition = input.state_disposition ?? run.state_disposition;
  run.finished_at_ms = now;
  touch(run, now);

  if (input.state === "failed") automation.consecutive_failures += 1;
  else if (["completed", "quiet", "needs_attention"].includes(input.state))
    automation.consecutive_failures = 0;
  const opened =
    automation.state === "active" &&
    input.state === "failed" &&
    automation.consecutive_failures >= input.max_consecutive_failures;
  const wasLatched = automation.circuit_open_latched;
  const wasActive = automation.state === "active";
  if (opened) {
    automation.state = "circuit_open";
    automation.circuit_open_latched = true;
  }
  if (automation.circuit_open_latched) setSchedule(automation, null);
  else if (
    input.next !== null &&
    run.trigger_source !== "manual" &&
    wasActive &&
    automation.active_revision_id === run.revision_id &&
    automation.pause_epoch === run.pause_epoch
  ) {
    setSchedule(automation, input.next);
    if (input.update_schedule_anchor) automation.schedule_anchor_ms = now;
  }
  automation.last_run_id = run.id;
  automation.state_version = Math.max(automation.state_version, input.committed_state_version ?? 0);
  automation.state_digest = input.state_digest ?? automation.state_digest;
  touch(automation, now);
  if (input.notify_category !== null && input.notify_expires_at_ms !== null)
    draft.effects.push({
      effectId: `${run.id}:notify:${input.notify_category}`,
      class: "idempotent",
      payload: {
        kind: NOTIFY,
        run_id: run.id,
        category: input.notify_category,
        headline: run.headline ?? "Automation finished",
        expires_at_ms: input.notify_expires_at_ms,
      },
    });
  let promoted: string | null = null;
  if (opened || wasLatched || ["paused", "archived", "circuit_open"].includes(automation.state)) {
    const circuit = opened || wasLatched;
    cancelQueued(draft, circuit ? "circuit_opened" : "automation_not_active", now);
  } else {
    const queued = s.runs.find((other) => other.state === "queued_followup");
    if (queued !== undefined) {
      queued.state = "admitted";
      queued.base_state_version = automation.state_version;
      queued.started_at_ms = null;
      touch(queued, now);
      promoted = queued.id;
    }
  }
  return { settled: true, circuit_opened: opened, promoted_followup_run_id: promoted };
}

export function onRun(
  draft: Draft,
  input: Extract<AutomationInput, OnRun & { type: string }>,
): Json | Refusal {
  const { s } = draft;
  const now = input.now_ms;
  if (input.type === "slot" || input.type === "run_now") return null;
  if (input.type === "fence_confirmed") {
    const open = s.fences.length;
    s.fences = s.fences.filter((fence) => fence.run_id !== input.run_id);
    return s.fences.length < open;
  }
  const run = runOf(draft, input.run_id);
  if (run === undefined) return new Refusal("run_not_found");
  switch (input.type) {
    case "readmit":
      return readmit(draft, run, input);
    case "claim":
      return claim(draft, run, input);
    case "start":
      if (run.state !== "preflight_running") return false;
      run.state = "session_starting";
      // A prompt. It is proposed once per run, whatever becomes of it.
      draft.effects.push({
        effectId: `${run.id}:start`,
        class: "unverifiable",
        payload: { kind: START_RUN, run_id: run.id },
      });
      break;
    case "settling":
      if (!input.from.includes(run.state)) return false;
      run.state = "settling";
      break;
    case "defer":
      if (!DEFERRABLE.includes(run.state)) return false;
      defer(run, input.state, input.until_ms, input.expires_at_ms, input.reason);
      break;
    case "stop":
      if (ENDED.includes(run.state) || ["stopping", "settling"].includes(run.state)) return false;
      stopRun(draft, run, input.reason, now);
      return true;
    case "bind":
      return bind(draft, run, input);
    case "report":
      if (run.active_turn_id !== input.turn_id || !REPORTABLE.includes(run.state)) return false;
      run.headline = input.headline;
      run.unstructured = false;
      break;
    case "malformed":
      if (run.active_turn_id !== input.turn_id || !REPORTABLE.includes(run.state)) return false;
      run.malformed_outcome_attempted = true;
      run.error_code = "malformed_outcome_payload";
      run.error_detail = input.detail;
      break;
    case "seen":
      if (!TRIAGE.includes(run.state)) return "not_terminal";
      if (run.seen_at_ms !== null) return "already_seen";
      run.seen_at_ms = now;
      touch(run, now);
      return "marked";
    case "settle":
      return settle(draft, run, input);
  }
  touch(run, now);
  return true;
}
