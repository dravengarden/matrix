# Session agents and session-owned work

## Context

A Matrix session today is three things at once:

1. **The conversation**: id, transcript, workspace and worktree, folder, queue,
   Drafts, Trash and deletion unit, the identity other sessions and the owner
   refer to (`sess-…`).
2. **The agent behind it**: Provider, release pins (`provider_version`,
   `provider_generation_digest`, `provider_auth_generation`,
   `provider_behavior`), `provider_account_id`, `config_preferences`,
   `execution_binding`, the native session id (`agent_session_id`) and worker
   state. These are columns of `sessions` and fields of `SessionMeta`
   (`components/store/src/model.rs:249-346`) and are treated as immutable
   (`web/src/protocol.ts:229-242`).
3. **The owner of delegated work**: managed calls, call notices, peer watches,
   delegated sessions, approvals, turn budgets and creator grants, background
   commands, durable subagents, swarms and workflows, each keyed by the
   session id.

Because (2) cannot change in place, changing Provider or account means a new
session (Replace / Continue in new agent, `session_context.rs:949-953`), and
everything in (3) stays behind on the old id. Observed consequences:

- Replace loses or strands delegated work: notices for a Trashed source are
  held by the queue and disappear on purge; a source kept as History is woken
  by completions and plans alongside its replacement.
- The new session cannot read, cancel or answer that work (`calls.*` and the
  ledger are scoped by the creating session; executor reports go to the
  creator's peer watch).
- Retiring a Provider account (for example a default card) needs a new
  session per conversation and a transcript re-read.
- Work-like mechanisms diverge (survey of the code at `0b90d38`):
  - Only five kinds (calls, background commands, subagents, swarms,
    workflows) use the durable notice claim/echo ledger (`NoticeKind`,
    `components/store/src/agent_model.rs:107-161`); peer notices
    (`session-notice:`), approval outcomes (`call-approval-*`), subagent turn
    prompts and superagent deliveries use weaker per-path mechanisms.
  - Ownership keys differ: `parent_session_id` FK CASCADE, a coordinator id,
    `owner_user_id`, or no FK (`peer_watches`, `agent_api_operations`).
  - The Trash idle check covers an ad hoc subset (calls, background commands,
    subagents, workflows); swarms, peer watches and automation runs are not
    checked.
  - Restricted-preset approvals, hub notice claims, cleared-worker fences and
    peer reminder evidence live in process memory; turn budgets and creator
    grants live in key-value settings rows; turn numbers are event sequence
    numbers that cannot be compared across sessions.

Context rollover already proves the core mechanic: the same session id gets
a fresh native context while dormant, under the Supervisor lifecycle lock,
with a cleared-native fence and an in-transcript boundary
(`src/core/context_rollover.rs`, `src/supervisor.rs:1216`). It only refuses to
change Provider or account.

## Options & Trade-offs

| Option | Summary | Verdict |
| --- | --- | --- |
| A. Transfer work between sessions | Keep Replace; move exact in-flight items from the old session to the new one (draft chg-f8vagh) | Treats the symptom; every work kind needs cross-session re-routing |
| B. Guard and surface only | Block or warn on switch; let the new session read the old session's results | Leaves automatic follow-up broken and divergent mechanisms in place |
| C. Session agents + session-owned work | The session keeps its id; the agent behind it becomes a sequence of session agents switched in place; every work kind obeys one ownership, Trash and notice contract | Chosen |

Decisions within C (each was weighed in two design-review rounds):

- **Keep `sessions` agent columns as a projection of the active agent**
  rather than removing them, so existing readers keep "current agent"
  semantics.
- **Cross-Machine or cross-project continuation stays a new session.**
  Workspace, worktree and Machine placement are conversation properties.
- **One work predicate as a store view over per-kind tables**, not a
  registry table that needs dual writes and backfills.
- **One notice contract over per-kind ledgers**, not one merged outbox: the
  existing ledgers carry kind-specific exactly-once columns. Kinds without a
  durable ledger join the contract.
- **Keep event-sequence turn numbers**: the session id no longer changes, so
  they stay comparable.
- **Defer Fork take-over.** In-place switching covers the Provider, account
  and preset cases; moving ownership between sessions touches immutable
  child bindings, creator cascades and live watch tasks and is reconsidered
  only after phases S1–S3 ship and real need is observed.

## Decision & Invariants

### Architecture

1. **Session** — the stable conversation: id, transcript, workspace,
   worktree, Machine placement, folder, queue, Drafts, settings, Trash and
   deletion unit, and owner of all work it starts.
2. **Session agent** — one entry in a per-session sequence
   (`session_agents`, keyed by `(session_id, agent_no)`) holding Provider,
   release pins, account, preset/config preferences, execution binding and
   native session id. Exactly one is active; the session row projects it.
   The name avoids the Machine's existing "session incarnation" term.
3. **Agent switch** — replaces the active agent in place on the same Machine
   and workspace while the session is dormant, through an explicit,
   recoverable Controller and Machine protocol. It replaces Replace /
   Continue in new agent for same-Machine changes.
4. **Session-owned work** — every work kind exposes owner, participants and
   blocking state through one store view used by Trash, hard purge and
   restore; every completion or outcome notice uses the durable notice
   contract.

### Invariants

1. A session has exactly one active agent; the projection equals it once the
   strict check is enabled.
2. Only the active agent can launch, adopt or reconnect a worker, and runtime
   frames are accepted only from it. Retired agents keep their account
   journals, quiescence and revocation evidence and their auth-generation
   retention until the session is deleted, so account revocation and
   generation retention still see them; they never run again unless an owner
   switch makes one active.
3. A switch never moves, drops or duplicates work or notices; it is admitted
   only when no turn, notice attempt or Provider-bound work is open, and only
   for owner-interactive sessions: managed-call children, automation-run
   sessions, orchestrated children (subagent, swarm member, workflow agent)
   and system sessions are never switchable.
4. Native conversations, auth generations and usage are retained, purged and
   attributed under the Provider and account of the agent that produced
   them.
5. Trash, hard purge and restore decisions for every work kind come from
   one predicate covering owners and participants.
6. Each notice is delivered at most once; uncertain delivery is fenced,
   never resent.
7. Every release is rollback-safe to the previous one; behaviour is enabled
   only after the read side that understands it has shipped.

### Phases

Each phase is its own change specification with its own design review and
acceptance, written against the code slice it touches.

| Phase | Scope | Exit criterion |
| --- | --- | --- |
| **S1 Agent foundation** | `session_agents` with agent 1 per session and projection reconciliation; `agent_no` on runtime wire, native tracking, usage and telemetry; agent-aware native retention, references, purge and auth-generation retention; Machine capability, journals and launch state keyed by session and agent; recoverable agent-advance protocol; colocated and split execution-binding transitions designed and proven; all read-side awareness a later switch writes (`agent_switched` marker schema, boundary predicates and SQLite indexes, agent-scoped experiment assignment and MCP binding placement schemas) | No behaviour change; rollback to the previous release is clean; a Machine and Controller test harness can advance an agent end to end |
| **S2 In-place switch** | Controller switch sequence and preconditions, agent-scoped state reset, writing agent-scoped settings (experiments, MCP bindings, capabilities, config revert) into the S1 schemas, Turn-0 digest, API and web UI | A dormant session switches Provider and account on Workshop with work running and no lost or duplicated notice |
| **S3 Session-owned work** | Store view with owner and participant roles, admission locks, durable approvals, peer and approval notice ledgers, restore pins | Trash, purge and restore use only the view; peer and approval notices survive restart exactly once |
| S4 Fork take-over (deferred) | Ownership transfer between sessions | Reconsidered after S1–S3 |

Phases ship in order **S1 → S3 → S2**. S2 requires S1 (agent schema,
Machine protocol, read-side awareness) and S3 (a switch relies on durable
peer and approval notices, admission locks and the work view to keep
invariant 3). S3 requires only the current code. Rolling back S2 to S3, or
S3 to S1, never meets data its predecessor cannot read.

### Review findings carried into phases

The two design-review rounds on this change (Antigravity Neon,
`call-b4w83m9y` and `call-1qsq6a08`) produced findings that each phase must
close; each phase specification lists the ones it owns and reports their
disposition:

- **S1:** `agent_switched` marker fields, boundary predicates and indexes;
  experiment assignment keys and MCP binding placement schemas; retired-agent
  journals kept for revocation and retention; Machine account worker exit, stop, donor and quiescence journals
  and `durable_active_worker_binding` keyed by session only; Broker launch
  state immutability; recoverable agent advance across disconnect and
  restart; Machine rollback below the new journals; colocated attestation and
  existing worktrees; split-binding keepers; cleared-native fence vs resume;
  native purge over subagent observations, transcript anchors, legacy events,
  fork scopes, prompt dispatch purge and uninstall guards;
  `session_native_conversations` key on switch back; generation retention and
  account revocation of retired agents; Clear vs retained native
  conversations; SQLite partial-index use on rollback; default-account
  binding equality.
- **S2:** switch reservation coverage of Supervisor wake, reload, reset and
  delete, config writes and worker projection; dormancy wait before the
  write barrier; synchronous lifecycle checks at commit; default-account
  registration ordering; complete preconditions (fork pending, trashed or
  closing, lineage pins, workspace preparation, unconfirmed cleanup);
  complete agent-scoped cache reset (experiment overrides, missing
  generation marks, RemoteRuntime config and repair maps, call grants,
  stored config options and usage); writing experiment assignments and MCP
  binding placement per agent; resumed vs fresh Turn-0 digest; stale client
  config caches; S2 → S3 rollback; non-switchable session kinds.
- **S3:** view roles for participants, unconfirmed cleanup and unsettled
  notices; purge of prompt dispatches; admission locks for peer watches,
  approvals, swarms and scheduled wakeups; approval request identity and
  pre-admission deferred calls; wave batches vs one-notice-per-command;
  approval notice identities; dual-path notice cutover without duplicates
  or stranding; copy and restore coverage of new tables.
- **S4 (deferred):** creator cascades on `parent_session_id`, request-id
  uniqueness, owner reads in runner and coordinator, peer-watch birth
  timestamps, cross-session budget turns, creator-grant authority and keying
  creator grants by grantor.

## Migration / Compatibility

Compatibility rules for every phase:

- Additive schema first; behaviour behind a capability or release boundary
  after the read side ships; old paths removed one release after the new
  path is authoritative.
- Machines advertise new capabilities; the Controller never sends new
  commands to Machines without them, and switching is unavailable there
  (clients offer Fork).
- Existing `replace` lineage edges, `continued_from` and History sessions
  remain readable and restorable.
- Older web builds read the projection.

The approved chg-f8vagh is superseded by this change and removed with the
owner's approval.

## Delta

### ADDED req-sa4k01: A session keeps one active agent and switches agents in place

A session's Provider, account, release and preset belong to a sequence of
session agents with exactly one active agent whose values the session row
projects. An agent switch on the same Machine and workspace keeps the session
id, transcript, queue, settings and owned work. It is admitted only on a
Machine with the session-agents capability, only for owner-interactive
sessions (never managed-call children, automation-run sessions, orchestrated
children or system sessions), and only when the documented preconditions
hold (no live turn, settled notice attempts, no Provider-bound
active work, no pending preparation, reload, Clear or Trash); it holds a
switch reservation, hibernates an idle worker, flushes buffered writes, runs
creation-time account admission and binding preparation, commits the new
agent, retirement, projection, transcript marker and epoch advance together,
and clears agent-scoped in-memory state.

- Verified-by: manual:planned for S2/S3 — test:components/server-runtime/src/server/session_agents.rs::switch_keeps_session_identity_queue_and_work
- Verified-by: manual:planned for S2/S3 — test:components/server-runtime/src/server/session_agents.rs::switch_refuses_unsettled_notices_and_provider_bound_work
- Verified-by: manual:planned for S2/S3 — test:components/server-runtime/src/server/session_agents.rs::buffered_writes_of_the_old_agent_never_land_after_switch
- Verified-by: manual:planned for S2/S3 — test:components/store/src/store/session_agents.rs::projection_equals_the_active_agent

### ADDED req-sa4k02: Workers, Machines and native conversations are bound to their agent

Worker frames carry `agent_no` and are accepted only for the active agent
with matching Provider and account. The Machine scopes account worker exit,
stop and donor journals by session and agent and replaces a session's launch
state only through an explicit agent advance after the previous worker tree
has exited. Native conversations, subagent observations, fork scopes, auth
generations, usage and telemetry record their agent; retention, reference
checks and purge use each agent's own Provider and account, and a switch
does not blocklist the retired agent's native id.

- Verified-by: test:src/remote_runtime.rs::frames_from_a_retired_agent_are_rejected
- Verified-by: test:components/machine/src/machine_plugins/account_stop/worker_exit.rs::journals_are_scoped_by_session_agent
- Verified-by: manual:planned for S2/S3 — test:components/store/src/store/native_conversation_purges.rs::purge_and_references_cover_every_agent_of_a_session

### ADDED req-sa4k03: One work predicate decides Trash, purge and restore for every kind

Managed calls, peer watches, pending approvals, background commands,
subagents, swarms, workflows, scheduled wakeups and automation runs each
expose, through one store view, every session they involve with its role
(owner or participant such as child, member, agent or watch target) and
whether it blocks Trash, blocks hard purge or pins restore, including
unconfirmed cleanup and unsettled notices after the item is terminal. The
view reproduces today's per-kind rules and is the only work predicate
Trash, hard purge and restore pins use; non-work purge guards such as
unfinished Plugin uninstalls stay in force. Admission of peer watches,
approvals, swarm members and scheduled wakeups locks the owner session row
so it serialises with Trash. Pending approvals are durable.

- Verified-by: manual:planned for S2/S3 — test:components/store/src/store/session_work.rs::view_matches_per_kind_trash_and_purge_rules
- Verified-by: manual:planned for S2/S3 — test:components/store/src/store/storage_contract_tests/trash_cascade.rs::peer_watch_admission_serializes_with_trash
- Verified-by: manual:planned for S2/S3 — test:components/server-runtime/src/server/managed_calls/approval.rs::pending_approval_survives_restart

### ADDED req-sa4k04: Every completion notice uses the durable notice contract

Peer-watch terminal and reminder notices and approval outcome notices have
durable ledgers under the same claim, dispatch, echo and recovery contract as
call, background-command, subagent, swarm and workflow notices, with
distinct notice ids and batch settlement for waves. Notices go to the item's
owner (swarm member notices to the member) at most once, whichever agent is
active; uncertain delivery is fenced, never resent.

- Verified-by: manual:planned for S2/S3 — test:components/server-runtime/src/server/peer_notices.rs::peer_notice_and_reminders_are_delivered_once_after_restart
- Verified-by: manual:planned for S2/S3 — test:components/server-runtime/src/server/session_agents.rs::notice_is_delivered_once_across_an_agent_switch
- Verified-by: manual:planned for S2/S3 — test:components/server-runtime/src/server/managed_calls/approval.rs::approval_outcome_notice_is_durable

### ADDED req-sa4k06: Clients show agents and owned work

The session header, run configuration and transcript show the active agent,
agent segments and switch points; the switch control replaces Replace for
same-Machine changes and lists blocking work; Fork shows the source's active
work read-only.

- Verified-by: manual:planned for S2/S3 — test:web/src/sessionAgents.test.ts::switch_marker_and_segments_render
- Verified-by: manual:Workshop — delegate from a Codex planner session, switch it to Claude in place while the executor runs; the completion reaches the session once and the Claude agent handles it

### MODIFIED req-6d2x7b @ sha256:6dd43debc92e: The Trash move is atomic and idle-only

A working session refuses the move because hibernating it would lose work.
This covers a busy or in-flight turn, native background tasks, a pinned
colocated worker, or any work the session work view marks as blocking Trash
for that session (managed call, peer watch, pending approval, background
command, subagent, swarm, workflow, scheduled wakeup or automation run, as
owner or participant). One working member refuses the whole batch.

- The write-behind barrier flushes first. One SQL transaction then rechecks
  every row (PostgreSQL `FOR UPDATE`, SQLite `BEGIN IMMEDIATE`). Any refusal
  returns before commit and changes nothing.
- Trash and task admission serialize: they never both succeed.
- A crashed system session may be trashed; a non-crashed system session or
  an orchestrated child may not.

- Verified-by: `test:src/core/session_trash.rs::a_working_session_refuses_the_whole_move`
- Verified-by: `test:src/core/session_trash.rs::crashed_system_session_can_move_to_trash_while_non_crashed_is_refused`
- Verified-by: `test:components/server-runtime/src/server/session_trash.rs::colocated_pinned_session_refuses_trash_exposes_worker_pinned_and_deletes_permanently`
- Verified-by: `test:components/server-runtime/src/server/session_trash.rs::unpinned_colocated_worker_clears_worker_pinned_and_moves_to_trash`
- Verified-by: `test:components/store/src/store/background_commands/tests.rs::sqlite_task_admission_racing_trash`
- Verified-by: `test:components/store/src/store/storage_contract_tests/trash_cascade.rs::sqlite_trash_cascade_membership_is_atomic`
- Verified-by: manual:planned for S2/S3 — test:components/store/src/store/session_work.rs::view_matches_per_kind_trash_and_purge_rules

### MODIFIED req-6d2x7c @ sha256:d23e84780d18: Explicit Trash carries a recorded cascade

Explicitly trashing a session carries its sidebar descendants. Each member
records `session_trashed_with:<child>` (root plus Trash epoch) in the same
transaction.

- Excluded from the cascade: other owners, managed-call children,
  orchestrated children and Trigger runs.
- Legacy Replace retirement, startup-failure cleanup and automatic retirement
  move only the retired row. An agent switch retires no session row.
- Membership requires a matching root, epoch and owner. Timestamps alone
  never establish it.
- Restoring a child alone clears its membership. A later independent Trash
  does not rejoin the old batch.
- Membership survives Hub restart.

- Verified-by: `test:src/core/session_trash.rs::explicit_session_cascade_refuses_busy_child_then_restores_the_whole_batch`
- Verified-by: `test:src/core/session_trash.rs::independent_restore_and_retrash_do_not_join_the_old_purge_batch`
- Verified-by: `test:src/core/session_trash.rs::cascade_respects_owner_managed_and_orchestrated_child_lifecycles`
- Verified-by: `test:components/server-runtime/src/server/session_trash.rs::session_trash_cascade_survives_hub_startup_and_child_restore`

## Verification

- Verified-by: check:check-compact
- Verified-by: manual:Workshop — account retirement: switch an existing session's account in place without creating a new session
