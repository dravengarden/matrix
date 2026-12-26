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
  readonly title: string;
  readonly description: string;
  readonly state: AutomationPhase;
  readonly circuit_open_latched: boolean;
  readonly active_revision_id: string | null;
  readonly pending_revision_id: string | null;
  /** Why the pending revision can never be approved and must be staged again. */
  readonly restage_reason: string | null;
  readonly last_run_id: string | null;
  readonly pause_epoch: number;
  readonly schedule_anchor_ms: number | null;
  readonly last_scheduled_slot_ms: number | null;
  readonly next_slot_at_ms: number | null;
  readonly next_due_at_ms: number | null;
  readonly consecutive_failures: number;
  readonly last_manual_run_at_ms: number | null;
  readonly state_version: number;
  readonly state_digest: string;
  readonly created_at_ms: number;
  readonly updated_at_ms: number;
  readonly archived_at_ms: number | null;
};

/** The facts rules need. The text of a revision lives in its own actor. */
export type Revision = {
  readonly id: string;
  readonly automation_id: string;
  readonly owner_user_id: string;
  readonly revision_seq: number;
  readonly approval_status: "pending" | "approved" | "rejected" | "superseded";
  readonly definition_digest: string;
  readonly context_tree_digest: string;
  readonly execution_machine_id: string;
  readonly runtime_machine_id: string;
  readonly provider_account_id: string | null;
  readonly approved_by_user_id: string | null;
  readonly approved_at_ms: number | null;
  readonly rejected_by_user_id: string | null;
  readonly rejected_at_ms: number | null;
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
  readonly session_id: string | null;
  readonly active_turn_id: string | null;
  readonly worker_epoch: string | null;
  readonly command_id: string | null;
  readonly provider_generation_digest: string | null;
  readonly target_executor_digest: string | null;
  readonly workspace_incarnation_id: string | null;
  readonly state: RunPhase;
  readonly deferred_until_ms: number | null;
  readonly defer_expires_at_ms: number | null;
  readonly defer_attempts: number;
  readonly defer_reason: string | null;
  readonly base_state_version: number;
  readonly committed_state_version: number | null;
  readonly state_disposition: string | null;
  readonly malformed_outcome_attempted: boolean;
  readonly headline: string | null;
  readonly unstructured: boolean;
  readonly error_code: string | null;
  readonly error_detail: string | null;
  readonly stop_requested_at_ms: number | null;
  readonly stop_reason: string | null;
  readonly seen_at_ms: number | null;
  readonly created_at_ms: number;
  readonly started_at_ms: number | null;
  readonly finished_at_ms: number | null;
  readonly updated_at_ms: number;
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
  readonly state: "pending" | "consumed";
  readonly expires_at_ms: number;
  readonly consumed_at_ms: number | null;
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
  readonly automation: Automation;
  readonly revisions: readonly Revision[];
  /** Oldest first. */
  readonly runs: readonly Run[];
  readonly challenges: readonly Challenge[];
  readonly fences: readonly Fence[];
  readonly receipts: readonly Receipt[];
  readonly results: readonly Result[];
  /** The latest wake asked for, so that an older one does nothing. */
  readonly wake_at_ms: number | null;
};

/** `automation:index` names every automation; states are never deleted. */
export type IndexState = { readonly ids: readonly string[] };

/** The text of a revision or of a run's report. Null once dropped. */
export type BodyState = { readonly body: Json };
