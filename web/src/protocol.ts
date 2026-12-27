import type { AgentBinding } from "./api/agents";
// Wire protocol — mirrors src/core.rs (Outbound/Envelope/Event) and the
// inbound commands parsed in components/server/src/server.rs. The ACP pass-through `update`
// payloads are typed loosely; their discriminant is `sessionUpdate`.

import type { PluginContractInventory, ProviderContractInventory } from "@cowboy/provider-ui";

export type Status =
  | "starting"
  | "running"
  | "busy"
  | "exited"
  | "crashed"
  // Restored from a daemon restart that happened mid-turn — the last turn never
  // finished (src/core.rs Hub::restore). A dead/resumable state like exited.
  | "interrupted";

export type MachinePresence = "online" | "reconnecting" | "offline" | "updating" | "degraded";

export interface MachineSummary {
  id: string;
  display_name: string;
  platform: "linux" | "macos";
  architecture: "x86_64" | "aarch64";
  status: MachinePresence;
  local: boolean;
  connected: boolean;
  // AI runtime capacity; project ownership and Provider readiness are separate.
  schedulable: boolean;
  fingerprint?: string | null;
  workspaces: readonly {
    id: string;
    display_name: string;
    canonical_path: string;
  }[];
  picker_hidden_workspaces?: readonly string[];
  workspace_revision?: string | null;
  workspace_owner?: "host" | "cowboy" | null;
  components: readonly {
    id: { kind: string; slot?: string };
    state: string;
    version: string;
    generation: string;
    rollback_generation?: string;
    active_leases: number;
    auth?: string;
    detail?: string;
    update?: {
      latest_version: string;
      available: boolean;
      source: string;
      checked_at_ms: number;
      installable: boolean;
    };
    // An installed Plugin already serves this slot from its own pinned
    // generation, so the legacy host binary is not what sessions run.
    superseded_by?: string;
  }[];
  plugins: readonly unknown[];
  provider_contracts?: ProviderContractInventory;
  plugin_contracts?: PluginContractInventory;
  capacity: { max_sessions: number; draining: boolean };
  active_sessions: number;
  // Latest host observation; absent from Machines that do not report one.
  resources?: MachineHostResources;
  // Absent on a daemon that predates negotiated Machine capabilities.
  capabilities?: { hibernation: boolean; native_fork?: boolean; fork_workspace_mode?: boolean };
  pending_updates?: readonly { kind: string; slot?: string }[];
  // Why an automatic component has not converged yet. Absent entries are
  // converged; the Controller owns the decision, this is only its report.
  convergence?: readonly MachineComponentConvergence[];
  // Who owns this Machine's Plugin membership. Absent on a daemon that
  // predates the Service-side declaration.
  plugin_lifecycle?: "manual" | "managed";
}

export type MachineHostResources = {
  memory_total_bytes: number;
  memory_available_bytes: number;
  swap_total_bytes: number;
  swap_free_bytes: number;
  load_1m_milli: number;
  cpu_count: number;
  disk_total_bytes: number;
  disk_available_bytes: number;
  agent_memory_bytes?: number;
  memory_headroom_bytes?: number;
  uptime_seconds: number;
  observed_at_ms: number;
  // Absent without an active Machine browser Plugin or on older Machines.
  browser?: MachineBrowserResources;
};

// Machine browser counts and bytes. Browser units run in the Agent worker
// slice, so `memory_bytes` is part of `agent_memory_bytes`.
export type MachineBrowserResources = {
  running: number;
  max_instances: number;
  memory_bytes: number;
  budget_bytes: number;
  // Slots admission counts against `max_instances`: running instances plus
  // unregistered starts and units retained until their exit is confirmed.
  // Absent from Machines that predate it.
  occupied_slots?: number;
};

export type MachineComponentConvergence = {
  id: { kind: string; slot?: string };
  state: "pending" | "draining" | "verifying" | "retrying" | "blocked";
  attempts?: number;
  next_attempt_at_ms?: number;
  detail?: string;
};

// Which surface opened the session — for the sidebar badge. The wire values are
// legacy implementation names: "web" also covers the PWA/native shell, while
// "api" covers ACP clients such as Zed as well as direct API callers.
// Mirrors src/core.rs `SessionOrigin`. Older daemons that predate this field
// will omit it; treat absent as "api". (Legacy "zed" rows from the retired
// bridge now read back as "api".)
export type SessionOrigin = "api" | "web";

// User-facing source names describe the actual ownership boundary rather than
// the transport used internally. Absent origin (older daemons) is external,
// matching the daemon's `SessionOrigin` default.
export function originLabel(o: SessionOrigin | undefined): string {
  switch (o ?? "api") {
    case "web":
      return "Matrix";
    default:
      return "External";
  }
}

export interface ProviderUpdate {
  from: string;
  to: string;
  automatic: boolean;
  /** Controller clock (epoch ms) when the reload began. */
  started_at_ms: number;
}

/** A newer compatible Provider release installed on the session's Device. */
export interface ProviderUpdateAvailable {
  version: string;
  digest: string;
  /** The user asked to update once the current work finishes. */
  when_idle?: boolean;
  /** Estimated Controller epoch ms when the idle policy updates it. */
  automatic_at_ms?: number;
  /** Long unused: the idle policy applies it when the session is next
   *  opened rather than restarting the worker for every release. */
  on_open?: boolean;
}

export interface TriggerSessionMeta {
  kind: string;
  source: string;
  correlation_key?: string;
  outcome: string;
  settled_at_ms?: number;
  auto_trash_at_ms?: number;
}

export interface SessionAwaiting {
  delegations: number;
  oldest_started_at_ms: number;
  needs_owner: boolean;
  /** Distinct pending owner inputs; absent on older Controllers. */
  inputs?: number;
}

interface PeerWatchInputBase {
  child: string;
  request_id: string;
  title: string;
  summary: string;
}

export interface PeerWatchInputOption {
  id: string;
  label: string;
  kind: string;
}

/** Live owner prompts from a delegated child. An evicted, uncached request
 *  has no invented choices. A managed-call row represents the same bound
 *  aggregate prompt as the child's call_approval broadcast. */
export type PeerWatchInput = PeerWatchInputBase &
  (
    | { kind: "permission"; options: PeerWatchInputOption[] }
    | { kind: "question"; options: PeerWatchInputOption[]; elicitation?: unknown }
    | {
        kind: "call_approval";
        request_ids: string[];
        prompt_revision: number;
        reason: import("./callApproval").CallApproval["reason"];
        items: import("./callApproval").CallApprovalItem[];
      }
  );

export type SessionChildRelation = "delegation" | "spawned" | "forked";

export interface ChildPendingInput {
  child: string;
  task: string;
  relation: SessionChildRelation;
  input: PeerWatchInput;
}

export interface BtwCapabilities {
  supported: boolean;
  streaming: boolean;
  multi_turn: boolean;
  cancel: boolean;
  promote_native: boolean;
}

export interface BtwExchange {
  question: string;
  answer: string;
}

export type BtwEventPayload =
  | { kind: "started" }
  | { kind: "status"; status: string }
  | { kind: "delta"; text: string }
  | { kind: "completed"; answer: string; synthetic: boolean }
  | { kind: "cancelled" }
  | { kind: "error"; message: string };

export interface SessionMeta extends AgentBinding {
  next_options?: boolean;
  /** The title alone, where the shown one also names the state of a call. */
  next_title?: string;
  /** The access mode can be chosen. */
  next_mode?: boolean;
  /** The mode the worker still reports when it differs from the chosen one. */
  next_mode_now?: string;
  next_uploads?: boolean;
  next_steer_prompt?: string;
  /** The whole editable order, and the rows whose text must stay as it is. */
  next_queue?: { readonly prompts: readonly string[]; readonly fixed: readonly string[] };
  /** Absent without negotiation. False support marks remote execution as unavailable. */
  btw?: BtwCapabilities;
  created_at_ms?: number;
  parent_session_id?: string;
  /** Presentation-only Replace override or owner attachment of an independent row. */
  sidebar_parent_id?: string;
  /** Explicit Trash root of this still-trashed batch member. */
  trashed_with?: string;
  /** After a restore from backups only one copy had it in Trash. Nothing
   *  deletes it until it is restored. */
  trash_kept?: boolean;
  parent_relation?: "delegation" | "spawned";
  delegation_task_id?: string;
  /** A delegated/spawned child crashed before its first turn. */
  startup_failed?: boolean;
  /** Why the session does nothing: its stored history cannot be read now. The
   *  queue and drafts are kept. Absent otherwise. */
  history_unavailable?: string;
  sidebar_detached?: boolean;
  awaiting?: SessionAwaiting;
  /** Live human requests, independent of read state and transcript hydration. */
  attention?: { approvals: number; questions: number; other?: number };
  /** Advertised by this running worker, never inferred from installed packages. */
  supports_current_turn?: boolean;
  /** Owner queue-backed wrap-up steering hint support (Antigravity R1). */
  wrap_up_steering?: boolean;
  id: string;
  provider: string;
  /** Exact immutable Provider generation selected for this session. */
  provider_version?: string;
  provider_generation_digest?: string;
  provider_auth_generation?: number;
  /** Immutable subscription identity; old servers omit the legacy default. */
  provider_account_id?: string;
  /** The session this one continues as a new agent (title is inherited). */
  continued_from?: string;
  /** Handed off, and kept as a second line of work rather than history. */
  handoff_resumed?: boolean;
  /** The session this one forks with its native conversation. */
  forked_from?: string;
  /** Product-neutral external Trigger run metadata, absent for ordinary sessions. */
  trigger?: TriggerSessionMeta;
  /** Stable machine placement. Missing on older daemons means local. */
  machine_id?: string;
  /** Present unknown/null bindings must stay present and cannot imply local execution. */
  execution_binding?: unknown;
  /** Stable selected workspace identity; cwd may point at its isolated worktree. */
  workspace_id?: string;
  workspace_name?: string;
  workspace_source_path?: string;
  cwd: string;
  title: string;
  status: Status;
  origin?: SessionOrigin;
  /** Native conversation identity, absent before initialization. */
  agent_session_id?: string | null;
  /** True for a machine-driven, view-only system session: the UI hides its
   *  composer and shows a "System" badge. Persisted. */
  system?: boolean;
  /** User-set MANUAL PAUSE of the queue drain (the ⏸ toggle). While true queued
   *  messages don't auto-advance (even after the turn ends), but the running turn
   *  isn't interrupted. Persisted until the user resumes the queue. */
  paused?: boolean;
  /** An accepted deletion is waiting for the session's execution environment to
   *  confirm it stopped. The row disappears on confirmation, or returns without
   *  this flag (status Crashed) when the stop stays unconfirmed. Transient. */
  closing?: boolean;
  /** Epoch ms when the session moved to Trash; absent while it is live. A
   *  trashed session is read-only and never wakes until restored
   *  (docs/sessions-folders.md#trash). */
  trashed_at_ms?: number;
  /** Context-window usage the agent reports over ACP `usage_update`:
   *  `context_used` tokens of a `context_size`-token window (drives the composer's
   *  "context X% full" ring). `0`/`0` (or absent) = not reported yet. The last
   *  reading is persisted, so a session without a live worker still carries it;
   *  `usage.observed_at_ms` says when it was recorded. Clear resets it. */
  context_used?: number;
  context_size?: number;
  /** Native background tasks still active after the agent’s prompt turn
   *  ended. Presentation only; it never holds the queue. Absent = none. */
  background_tasks?: number;
  /** Passive long-lived daemons within background_tasks (0 through total).
   *  Absent = zero; these do not keep the waiting spinner active. */
  passive_background_tasks?: number;
  /** True while this session has a live worker whose task pin count is not
   *  known to be zero. Moving it to Trash is refused; clients offer permanent
   *  deletion instead. Absent/false otherwise. Transient. */
  readonly worker_pinned?: boolean;
  /** True while this session sits in a Controller-projected `crashed` hold
   *  for a recoverable turn failure whose native worker is still alive and
   *  reusable. Absent/false whenever the worker is gone or disconnected. */
  recoverable_live_worker?: boolean;
  /** Provider release switch in progress while `status` is "starting".
   *  `automatic` marks the unattended idle update. Cleared on the next status
   *  change. Transient. */
  provider_update?: ProviderUpdate;
  /** Newer installed Provider release this session can adopt. Absent while
   *  none is waiting or an update is already in progress. Transient. */
  provider_update_available?: ProviderUpdateAvailable;
  resource_wait?: string;
  /** What that wait is for: `start_turn` another session of the account just
   *  started, `transient` a Machine, memory, a workspace or a record being
   *  written. Both end by themselves. `stopped`: the session was interrupted
   *  and a person has to send the message. Absent with a reason: it may be a
   *  hold of the account (or an older Controller sent it). */
  resource_wait_kind?: "start_turn" | "transient" | "stopped";
  /** What helps, where only a person can. `reload`: the Machine refused a start
   *  beside an earlier worker. Beside it the kind is absent, since older
   *  clients would read any as something else. */
  resource_wait_action?: "reload";
  /** Automatic prompts wait for the owner. Another number: other holds. */
  prompts_held_mark?: number;
  /** Full latest ACP usage update. `raw` retains optional standard cost and
   * provider `_meta` rate-limit fields for the Info → Usage panel. */
  usage?: {
    used: number;
    size: number;
    raw: Record<string, unknown> | null;
    observed_at_ms: number;
    /** Epoch ms of a completed compaction this reading predates: the counters
     *  are history and the context ring shows unknown until the agent's next
     *  `usage_update` replaces the reading. */
    compacted_at_ms?: number;
  };
  /** Soonest fire time (epoch ms) across this session's SCHEDULED DRAFTS, or
   *  absent if none. Drives the session-row clock badge. Transient. */
  next_schedule_ms?: number;
  /** Product account that created this session. Absent is the pre-auth shared
   *  pool (legacy rows and unauthenticated creates). */
  owner_user_id?: string;
  /** Display username for `owner_user_id`. Absent when the session is unowned
   *  or the username is not yet joined. */
  owner_username?: string;
  /** Worker-only Stage 3 Swarm identity fields (never present on coordinators). */
  swarm_id?: string;
  swarm_coordinator_id?: string;
  swarm_member_id?: string;
  swarm_member_name?: string;
}

// A serialized ACP SessionUpdate. Internally tagged on `sessionUpdate`.
export interface AcpUpdate {
  sessionUpdate: string;
  content?: ContentBlock;
  // tool_call / tool_call_update
  toolCallId?: string;
  title?: string;
  kind?: string;
  status?: string;
  // plan
  entries?: PlanEntry[];
  // available_commands_update
  availableCommands?: AvailableCommand[];
  // current_mode_update
  currentModeId?: string;
  [key: string]: unknown;
}

export function isPureTerminalOutputDelta(update: AcpUpdate): boolean {
  if (update.sessionUpdate !== "tool_call_update") return false;
  if (
    !Object.keys(update).every(
      (key) => key === "sessionUpdate" || key === "toolCallId" || key === "_meta",
    )
  )
    return false;
  const meta = update._meta;
  if (typeof meta !== "object" || meta === null || Array.isArray(meta)) {
    return false;
  }
  if (!Object.keys(meta).every((key) => key === "terminal_output_delta")) {
    return false;
  }
  const terminal = (meta as Record<string, unknown>).terminal_output_delta;
  return (
    typeof terminal === "object" &&
    terminal !== null &&
    !Array.isArray(terminal) &&
    typeof (terminal as Record<string, unknown>).data === "string"
  );
}

export interface ContentBlock {
  type: string;
  text?: string;
  [key: string]: unknown;
}

export interface PlanEntry {
  content: string;
  priority?: string;
  status?: string;
}

export interface AvailableCommand {
  name: string;
  description: string;
}

export interface PermissionOption {
  optionId: string;
  name: string;
  kind: string;
}

// Event = the `kind`-tagged part of an Envelope.
export type Event =
  | { kind: "update"; update: AcpUpdate }
  | {
      kind: "permission_request";
      request_id: string;
      tool_call: unknown;
      options: PermissionOption[];
    }
  | {
      kind: "permission_resolved";
      request_id: string;
      option_id: string | null;
    }
  | { kind: "lifecycle"; status: Status; detail: string | null }
  | { kind: "turn_end"; stop_reason: string; usage?: TurnUsage };

/** Native usage for exactly one prompt, retained with its turn-end event.
 *  Mirrors components/wire/src/runtime_wire.rs `TurnUsage`: input includes
 *  cache reads, reasoning is already in output, and unknown cache evidence is
 *  null rather than zero. */
export interface TurnUsage {
  total_tokens: number;
  input_tokens: number;
  output_tokens: number;
  cached_input_tokens: number | null;
  uncached_input_tokens: number | null;
  cache_write_tokens: number | null;
  reasoning_tokens: number | null;
}

export type Envelope = { session_id: string; seq: number; cmid?: string } & Event;

// A UI-projected ACP config option. Raw ACP options can omit choices
// (boolean kind) or group them; projectConfigOptions normalizes the wire
// shape before config options enter the store.
export interface ConfigOption {
  id: string;
  name: string;
  description?: string;
  category?: string;
  type?: string;
  currentValue: string | boolean;
  options: {
    value: string | boolean;
    name: string;
    description?: string;
  }[];
  /** Provider-owned metadata, such as `cowboy.dev/configuration-equivalence`. */
  _meta?: Record<string, unknown>;
}

// A staged message on the wire — a queued prompt or a draft. `content` is the
// ACP content-block array (empty for plain text); `text` is kept for display /
// re-edit. Mirrors src/core.rs `QueuedMessage`. The store converts this to/from
// the UI shape (which carries reconstructed `Attachment`s instead of raw blocks).
export type WireDeliveryOrigin =
  | { kind: "owner" }
  | { kind: "automation" }
  | { kind: "peer"; from_session: string }
  | { kind: "cowboy"; source: string };

export interface WireQueued {
  /** Reason supplied by the joined history for a kept prompt. */
  kept_reason?: string;
  id: string;
  text: string;
  content: ContentBlock[];
  /** Client message id, round-tripped so the originating client can reconcile
   *  its optimistic row by id (never text). Absent for bridge/API-staged items. */
  cmid?: string;
  /** Present only on a DRAFT with a future fire time — the server auto-activates
   *  it then. Absent on plain drafts / queued items. Mirrors src/core.rs. */
  schedule?: DraftSchedule;
  /** Authoritative content writer provenance from C-auth (absent on pre-C-auth legacy rows). */
  origin?: WireDeliveryOrigin;
}

/** Where a fired scheduled draft lands in the send-queue. `back` = tail (runs
 *  after everything queued; default); `front` = head (runs before other queued
 *  prompts). BOTH wait for a running turn to finish and BOTH respect a paused
 *  queue — neither bypasses the ⏸ hold. */
export type Delivery = "back" | "front";

/** A draft's future auto-send instruction. Mirrors src/core.rs `DraftSchedule`. */
export interface DraftSchedule {
  /** Absolute epoch-ms fire time. */
  fire_at_ms: number;
  delivery: Delivery;
}

export interface ClientCapacity {
  status: "active" | "waiting" | "channel_limit" | "lost" | "unavailable";
  position?: number;
  retry_after_ms?: number;
  channels?: number;
  channel_limit: number;
  active_for_user?: number;
  active_for_service?: number;
  active_automation?: number;
  per_user_limit?: number;
  service_limit?: number;
  automation_limit?: number;
}

export type Outbound =
  | { type: "btw_event"; session_id: string; request_id: string; conversation_id: string; event: BtwEventPayload }
  | { type: "auth_session"; session: unknown }
  | { type: "client_capacity"; capacity: ClientCapacity }
  | { type: "sessions"; sessions: SessionMeta[]; /** Rows of `n-` sessions come from this device, not from their service. */ partial?: boolean }
  | { type: "session_updated"; session: SessionMeta }
  | { type: "session_removed"; session_id: string }
  | { type: "session_tasks_updated"; session_id: string; controller_boot_epoch: string; controller_watermark_seq: number }
  | { type: "session_task_output_available"; session_id: string; task_id: string; total_bytes: number; output_evicted: boolean }
  | {
      type: "machines";
      revision: number;
      machines: MachineSummary[];
      resync?: boolean;
    }
  // End of the deterministic connect snapshot. Browser clients need no action;
  // stdio bridges use it to avoid racing session/list against bootstrap.
  | { type: "bootstrap_complete" }
  // App-level heartbeat (see src/core.rs Outbound::Ping). Carries nothing; its
  // ARRIVAL is the signal — the client tracks the last-message time to detect a
  // half-open socket that never fires `onclose` and reconnect.
  | { type: "ping" }
  | { type: "connection_probe"; nonce: number }
  // The RECENT log tail (last SNAPSHOT_TAIL events). `reached_start` = these are
  // the whole log (nothing older to page to). Older history is fetched on demand
  // over HTTP — see loadOlder + GET /api/history/:id?before_seq=….
  | {
      type: "snapshot";
      session_id: string;
      events: Envelope[];
      reached_start: boolean;
    }
  | { type: "event"; envelope: Envelope }
  | { type: "config_options"; session_id: string; options: unknown }
  // Generic optimistic-sync snapshot patch (state-sync): the absolute
  // `value` of one `state` ("title" map / "order" array / "queue:<sid>" object)
  // at `version`, plus the mutation ids newly confirmed. `resync` = a
  // connect/reconnect snapshot the client adopts as ground truth regardless of
  // version (the daemon's clock resets on restart). The store folds it into that
  // state's sync client. See store.ts `sync_patch`. (Queue + drafts flow here as
  // state "queue:<session_id>" — no dedicated `queues` message anymore.)
  | {
      type: "sync_patch";
      state: string;
      version: number;
      value: unknown;
      confirmed: string[];
      resync?: boolean;
    }
  // Compatibility tombstone for clients cached before automatic resume was
  // retired. Current clients ignore the empty snapshot.
  | { type: "settings"; settings: Record<string, unknown> }
  // The Controller's account usage snapshot, sent whenever it or its refresh
  // state changes so every client shows the same values and progress.
  | { type: "usage"; snapshot: import("./usageLimits").UsageSnapshot }
  | { type: "account_usage_changed"; owner_user_id: string }
  // Agent calls this session's agent waits for a person to approve; null
  // once nothing waits. Re-sent while it waits (see callApproval.ts).
  | {
      type: "call_approval";
      session_id: string;
      approval: import("./callApproval").CallApproval | null;
    }
  // Addressed refusal of one client-authored command. Only the device whose
  // outbox owns `cmid` acts on it (docs/offline-first-sync.md §Conflict catalog).
  | {
      type: "command_result";
      session_id: string;
      cmid: string;
      // `stale`: the session exists but the targeted row already left the
      // queue or drafts.
      outcome: "not_found" | "rejected" | "stale";
      message: string;
    }
  | { type: "peer_watches_updated"; session_id: string }
  | { type: "swarm_updated"; session_id: string; swarm_id: string }
  | { type: "workflow_updated"; session_id: string; workflow_id: string; state: string }
  // Absent for a global error; Controllers before 2026-11-05 sent null.
  | { type: "error"; session_id?: string | null; message: string };

/** Focused-session hydration returned by the HTTP bootstrap route. Every item
 * uses the normal Outbound reducer so HTTP and live WebSocket overlap dedupes. */
export interface SessionBootstrapResponse {
  messages: Outbound[];
  /** Authoritative subagent observations (docs/background-tasks.md I5);
   *  absent from Controllers older than the contract. */
  subagent_state?: import("./backgroundTasks").SubagentStateWire;
  /** The account's acknowledgements here (docs/task-notifications.md). */
  task_acknowledgements?: import("./backgroundTasks").TaskAcknowledgement[];
}

export type Inbound =
  | { type: "btw_ask"; session_id: string; request_id: string; conversation_id: string; question: string; history?: BtwExchange[] }
  | { type: "btw_cancel"; session_id: string; request_id: string; conversation_id: string }
  | { type: "btw_discard"; session_id: string; conversation_id: string }
  | { type: "auth_activity" }
  | { type: "connection_probe"; nonce: number }
  | { type: "new_session"; provider: string; cwd?: string }
  | {
      type: "prompt";
      session_id: string;
      text?: string;
      content?: ContentBlock[];
    }
  | { type: "cancel"; session_id: string }
  // Stop one ACP subagent (its child session) while the turn continues.
  | { type: "cancel_subagent"; session_id: string; subagent_session_id: string; operation_id?: string; expected_target?: { turn_seq: number; delivery_worker_epoch: string; delivery_turn_id: string } }
  | { type: "watch_session_task_output"; session_id: string; task_id: string }
  // ACP bridge-only: remove exactly one queued prompt by its correlation id.
  | { type: "cancel_submitted"; session_id: string; cmid: string }
  | {
      type: "permission";
      session_id: string;
      request_id: string;
      option_id?: string;
    }
  | { type: "delete_session"; session_id: string }
  | { type: "trash_items"; session_ids: string[]; folder_ids: string[] }
  | { type: "restore_items"; session_ids: string[]; folder_ids: string[] }
  | { type: "purge_items"; session_ids: string[]; folder_ids: string[] }
  | { type: "rename_session"; session_id: string; title: string }
  // Generic optimistic-sync mutation (state-sync): `state` selects the
  // synced value ("title"/"order"/…), `name`+`args` are the mutator + args, `id`
  // is the client-minted mutation id (idempotent retry). The daemon arbiter
  // echoes a `sync_patch`. Supersedes rename_session/reorder_sessions for the web.
  | { type: "sync"; state: string; id: string; name: string; args: unknown }
  | {
      // Mode / model / effort change — same wire shape, server routes the
      // right ext_method downstream. See src/acp.rs SetConfigOption.
      type: "set_config_option";
      session_id: string;
      config_id: string;
      value: string | boolean;
    }
  // Client opened/selected a session — revive its agent if it died with a
  // daemon restart, without sending a turn. Idempotent. See src/core.rs.
  | { type: "open_session"; session_id: string }
  // "Clear conversation": the daemon respawns the agent with a fresh session/new
  // (dropping its context) and drops a Clear timeline marker. Over
  // ACP, clearing is the client's job — no agent exposes a `clear` command — so
  // this is a session reset, not a slash command. See src/core.rs Inbound.
  | { type: "reset_session"; session_id: string }
  // --- Server-authoritative queue + drafts (synced across terminals) --------
  // The Web UI sends these; the daemon owns the per-session queue/drafts and the
  // drain, so every terminal sees identical state. (The bridge keeps using
  // `prompt` for a direct, un-queued dispatch.) `content` is the ACP block array
  // (empty ⇒ plain text in `text`). See src/core.rs Inbound.
  // `force` = long-press send: jump to the front of the queue + interrupt the
  // running turn so it runs next (no-op on an idle session). `front` = jump to
  // the front of the queue WITHOUT interrupting (runs next after the current
  // turn, ahead of the rest of the queue); no-op on an idle/empty-queue session.
  | {
      type: "submit";
      session_id: string;
      text?: string;
      content?: ContentBlock[];
      cmid?: string;
      force?: boolean;
      front?: boolean;
      wrap_up?: boolean;
      wrap_up_target?: { worker_epoch: string; turn_id: string } | null;
    }
  // `cmid` on an edit or removal is the outbox mutation id, so a replay whose
  // row already ran is answered with an addressed `stale` result.
  | { type: "remove_queued"; session_id: string; id: string; cmid?: string }
  | {
      type: "edit_queued";
      session_id: string;
      id: string;
      text?: string;
      content?: ContentBlock[];
      cmid?: string;
    }
  | { type: "clear_queue"; session_id: string }
  | {
      type: "request_send_queued";
      session_id: string;
      id: string;
      cmid?: string;
      issued_ms?: number;
    }
  | { type: "force_push_queued"; session_id: string; id: string; cmid?: string; issued_ms?: number }
  | { type: "queued_to_draft"; session_id: string; id: string }
  | { type: "set_queue_editing"; session_id: string; id: string | null; token?: string }
  | {
      type: "add_draft";
      session_id: string;
      text?: string;
      content?: ContentBlock[];
      cmid?: string;
    }
  | {
      type: "edit_draft";
      session_id: string;
      id: string;
      text?: string;
      content?: ContentBlock[];
      cmid?: string;
    }
  | { type: "remove_draft"; session_id: string; id: string; cmid?: string }
  | { type: "clear_drafts"; session_id: string }
  | {
      type: "activate_draft";
      session_id: string;
      id: string;
      cmid?: string;
      front?: boolean;
      wrap_up?: boolean;
      wrap_up_target?: { worker_epoch: string; turn_id: string } | null;
      editing_token?: string;
    }
  | { type: "activate_all_drafts"; session_id: string }
  // Attach/replace a future fire time on a draft (creates it if id/cmid match
  // nothing). The server auto-activates it at fire_at_ms — fires even offline.
  | {
      type: "schedule_draft";
      session_id: string;
      id?: string;
      cmid?: string;
      text?: string;
      content?: ContentBlock[];
      fire_at_ms: number;
      delivery?: Delivery;
    }
  // Strip the schedule off a draft (it stays a plain parked draft).
  | { type: "unschedule_draft"; session_id: string; id: string }
  // Move a draft to another session's drafts (the "wrong session" fix).
  | { type: "move_draft"; session_id: string; id: string; to_session: string }
  // Drag-to-arrange (server-authoritative, synced). `order` is the full list of
  // ids in the new order; omitted ids keep their relative order at the end.
  | { type: "reorder_sessions"; order: string[] }
  | { type: "reorder_queue"; session_id: string; order: string[] }
  | { type: "reorder_drafts"; session_id: string; order: string[] }
  | { type: "set_paused"; session_id: string; paused: boolean }
  // Overlay action for errored turns.
  | { type: "retry_turn"; session_id: string }
  // Deprecated rollout tombstones. Current clients never send these; current
  // controllers accept them as no-ops for stale service-worker clients.
  | {
      type: "set_session_auto_resume";
      session_id: string;
      value: boolean | null;
    }
  | { type: "resume_turn"; session_id: string }
  | { type: "set_setting"; key: string; value: unknown };

// End of Inbound wire union.
