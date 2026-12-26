/** What the host may tell an automation. */
import type { Json } from "../types.ts";
import type { Automation, AutomationState, Challenge, Revision, RunPhase } from "./state.ts";

/** Runs that other automations have, and the limits they count towards. */
export type Capacity = {
  readonly other_runs: number;
  readonly other_account_runs: number;
  readonly max_runs: number;
  readonly max_account_runs: number;
};

export type Placement = {
  readonly execution_machine_id: string;
  readonly runtime_machine_id: string;
};
export type Slot = { readonly slot: number; readonly due: number };
export type Operation = { readonly operation_id: string; readonly request_hash: string };
export type Admission = {
  readonly run_id: string;
  readonly overlap_policy: string;
  readonly capacity: Capacity;
  readonly now_ms: number;
};
export type OnRun = { readonly run_id: string; readonly now_ms: number };

export type AutomationInput =
  | { readonly type: "index.add"; readonly id: string }
  | { readonly type: "body.put"; readonly body: Json }
  | { readonly type: "body.drop" }
  | { readonly type: "import"; readonly state: AutomationState }
  | ({
      readonly type: "stage";
      /** Used only for the first revision. */
      readonly automation: Automation;
      readonly revision: Revision;
      readonly title: string;
      readonly description: string;
      readonly expected_head: string | null;
      readonly max_pending: number;
      readonly now_ms: number;
    } & Operation)
  | { readonly type: "prune"; readonly revision_ids: readonly string[] }
  | {
      /** The Agent edit this revision was staged for did not happen. */
      readonly type: "unstage";
      readonly revision_id: string;
      readonly previous: string | null;
      readonly now_ms: number;
    }
  | {
      readonly type: "restage_needed";
      readonly revision_id: string;
      readonly reason: string;
      readonly now_ms: number;
    }
  | { readonly type: "challenge"; readonly challenge: Challenge }
  | {
      readonly type: "confirm";
      readonly challenge_id: string;
      readonly owner_user_id: string;
      readonly action: Challenge["action"];
      readonly token_sha256: string;
      readonly browser_session_id: string;
      readonly operation_id: string;
      readonly expected_revision_id: string | null;
      readonly expected_definition_digest: string | null;
      readonly expected_context_tree_digest: string | null;
      readonly expected_pause_epoch: number;
      readonly next: Slot | null;
      readonly now_ms: number;
    }
  | ({
      readonly type: "pause";
      readonly caller: Placement | null;
      readonly now_ms: number;
    } & Operation)
  | ({
      /** Move past due slots, claiming one of them if `claim` says so. */
      readonly type: "slot";
      readonly expected_revision_id: string;
      readonly expected_pause_epoch: number;
      readonly expected: Slot;
      readonly nominal: Slot;
      readonly next: Slot | null;
      readonly next_on_skip: Slot | null;
      readonly claim: boolean;
    } & Admission)
  | ({
      readonly type: "run_now";
      readonly caller: Placement | null;
      readonly min_interval_ms: number;
    } & Admission &
      Operation)
  | ({
      readonly type: "readmit";
      readonly capacity: Capacity;
      readonly backoff_ms: number;
    } & OnRun)
  | ({ readonly type: "claim"; readonly capacity: Capacity } & OnRun)
  | ({ readonly type: "start" } & OnRun)
  | ({ readonly type: "fence_confirmed" } & OnRun)
  | ({ readonly type: "settling"; readonly from: readonly RunPhase[] } & OnRun)
  | ({
      readonly type: "defer";
      readonly state: "deferred_quota" | "deferred_capacity";
      readonly until_ms: number;
      readonly expires_at_ms: number;
      readonly reason: string;
    } & OnRun)
  | ({ readonly type: "stop"; readonly reason: string } & OnRun)
  | ({
      readonly type: "bind";
      readonly expected_pause_epoch: number;
      readonly session_id: string;
      readonly turn_id: string;
      readonly worker_epoch: string;
      readonly command_id: string;
      readonly provider_generation_digest: string;
      readonly target_executor_digest: string;
      readonly workspace_incarnation_id: string;
      readonly base_state_version: number;
    } & OnRun)
  | ({ readonly type: "report"; readonly turn_id: string; readonly headline: string } & OnRun)
  | ({ readonly type: "malformed"; readonly turn_id: string; readonly detail: string } & OnRun)
  | ({ readonly type: "seen" } & OnRun)
  | ({
      readonly type: "settle";
      readonly state: RunPhase;
      readonly max_consecutive_failures: number;
      readonly headline: string | null;
      readonly unstructured: boolean;
      readonly error_code: string | null;
      readonly error_detail: string | null;
      readonly committed_state_version: number | null;
      readonly state_digest: string | null;
      readonly state_disposition: string | null;
      readonly notify_category: string | null;
      readonly notify_expires_at_ms: number | null;
      readonly next: Slot | null;
      readonly update_schedule_anchor: boolean;
    } & OnRun)
  | {
      readonly type: "matrix.effect";
      readonly payload: {
        readonly effectId: string;
        readonly kind: string;
        readonly outcome: string;
        readonly result: Json;
      };
    }
  | { readonly type: "matrix.wake"; readonly atMs: number; readonly payload: Json };

export type Of<T extends AutomationInput["type"]> = Extract<AutomationInput, { readonly type: T }>;
