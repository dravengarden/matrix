/** Records keep the field names of the Controller's types, which read them. */
import type { Json } from "../types.ts";

export type AutomationPhase =
  | "pending_approval"
  | "active"
  | "paused"
  | "circuit_open"
  | "archived";

export type Automation = {
  readonly id: string;
  readonly owner_user_id: string;
  readonly slug: string;
  title: string;
  description: string;
  state: AutomationPhase;
  circuit_open_latched: boolean;
  active_revision_id: string | null;
  pending_revision_id: string | null;
  /** Why the pending revision can never be approved and must be staged again. */
  restage_reason: string | null;
  last_run_id: string | null;
  pause_epoch: number;
  schedule_anchor_ms: number | null;
  last_scheduled_slot_ms: number | null;
  next_slot_at_ms: number | null;
  next_due_at_ms: number | null;
  consecutive_failures: number;
  last_manual_run_at_ms: number | null;
  state_version: number;
  state_digest: string;
  readonly created_at_ms: number;
  updated_at_ms: number;
  archived_at_ms: number | null;
};

/** The facts rules need. The text of a revision lives in its own actor. */
export type Revision = {
  readonly id: string;
  readonly automation_id: string;
  readonly owner_user_id: string;
  revision_seq: number;
  approval_status: "pending" | "approved" | "rejected" | "superseded";
  readonly definition_digest: string;
  readonly context_tree_digest: string;
  readonly execution_machine_id: string;
  readonly runtime_machine_id: string;
  readonly provider_account_id: string | null;
  approved_by_user_id: string | null;
  approved_at_ms: number | null;
  rejected_by_user_id: string | null;
  rejected_at_ms: number | null;
  readonly created_at_ms: number;
  /** Fields only the host reads. */
  readonly [key: string]: Json;
};

export type RunPhase =
  | "admitted"
  | "deferred_quota"
  | "deferred_capacity"
  | "queued_followup"
  | "preflight_running"
  | "session_starting"
  | "running"
  | "awaiting_input"
  | "stopping"
  | "settling"
  | "completed"
  | "quiet"
  | "needs_attention"
  | "failed"
  | "cancelled"
  | "skipped"
  | "deferred_expired";

/** The report's text and payloads live in the run's own actor. */
export type Run = {
  readonly id: string;
  readonly automation_id: string;
  readonly revision_id: string;
  readonly owner_user_id: string;
  readonly trigger_source: "scheduled" | "manual" | "queued_followup";
  readonly scheduled_slot_ms: number | null;
  readonly due_at_ms: number | null;
  readonly pause_epoch: number;
  readonly provider_account_id: string;
  readonly execution_machine_id: string;
  readonly runtime_machine_id: string;
  session_id: string | null;
  active_turn_id: string | null;
  worker_epoch: string | null;
  command_id: string | null;
  provider_generation_digest: string | null;
  target_executor_digest: string | null;
  workspace_incarnation_id: string | null;
  state: RunPhase;
  deferred_until_ms: number | null;
  defer_expires_at_ms: number | null;
  defer_attempts: number;
  defer_reason: string | null;
  base_state_version: number;
  committed_state_version: number | null;
  state_disposition: string | null;
  malformed_outcome_attempted: boolean;
  headline: string | null;
  unstructured: boolean;
  error_code: string | null;
  error_detail: string | null;
  stop_requested_at_ms: number | null;
  stop_reason: string | null;
  seen_at_ms: number | null;
  readonly created_at_ms: number;
  started_at_ms: number | null;
  finished_at_ms: number | null;
  updated_at_ms: number;
};

export type Challenge = {
  readonly challenge_id: string;
  readonly automation_id: string;
  readonly owner_user_id: string;
  readonly kind: "intent" | "challenge";
  readonly action: "approve" | "reject" | "resume_circuit" | "archive";
  readonly revision_id: string | null;
  readonly expected_definition_digest: string | null;
  readonly expected_context_tree_digest: string | null;
  readonly expected_pause_epoch: number;
  readonly expected_state: string;
  readonly operation_id: string;
  readonly browser_session_id: string | null;
  readonly token_sha256: string;
  state: "pending" | "consumed";
  readonly expires_at_ms: number;
  consumed_at_ms: number | null;
  readonly created_at_ms: number;
};

/** A stop that the run's Machine has not confirmed yet. */
export type Fence = {
  readonly run_id: string;
  readonly machine_id: string;
  readonly created_at_ms: number;
  readonly updated_at_ms: number;
};

/** What one of the owner's operations did, for its retry. */
export type Receipt = {
  readonly operation_id: string;
  readonly action: string;
  readonly request_hash: string;
  readonly value: Json;
  readonly created_at_ms: number;
};

export type Result = {
  readonly op: string;
  readonly error: string | null;
  readonly value: Json;
};

export type AutomationState = {
  automation: Automation;
  revisions: Revision[];
  /** Oldest first. */
  runs: Run[];
  challenges: Challenge[];
  fences: Fence[];
  receipts: Receipt[];
  results: Result[];
  /** The latest wake asked for, so that an older one does nothing. */
  wake_at_ms: number | null;
};

/** `automation:index` names every automation; states are never deleted. */
export type IndexState = { ids: string[] };

/** The text of a revision or of a run's report. Null once dropped. */
export type BodyState = { body: Json };
