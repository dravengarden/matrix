# Moving plugins, projects, subagents, Agent API receipts and experiments

Projects, receipts and experiments are [built](#built-and-what-a-release-does). The
rest is design. Part of [the plan](spec.md). Lines are those of `d824c4b9f`, rows are from the live main
Store of 2026-12-23. `store/` means `components/store/src/store/`, `rt/` means
`components/server-runtime/src/server/`, `sp/` means
`components/server-plugins/src/server/`. Other short paths are unique file names.

| Domain | Goes to | When | Ledger format |
| --- | --- | --- | --- |
| Plugins | Rust slot `plugin:<machine>/<plugin>` with rows; desired set stays Core | Stage 10, after Stage 8. The Machine registry first, then the plugins as a move of their own | Own number |
| Projects | One Core record. No `project` actor | Not before Stage 8. Needs no common commit with the Machine registry | 3 |
| Observed subagents (`subagent_events`) | A second timeline in the transcript of the parent | With the parent's transcript: Stage 6, Claude in Stage 8 | Own number, unless the reader of the transcripts knows it before anyone writes it |
| Managed subagents (four empty tables) | `task`, parent `session` | Stage 9, with calls | That of calls |
| Agent API receipts | Core rows with the key owner, session, operation | As a whole, apart from the sessions | 4 |
| Automations (owner: the accounts track) | Moved already: `automation:<id>`, Pack `automation`. Left are the import of old rows, the browser preferences and the engine | Old rows any time; preferences with the push subscriptions; the engine with the sessions it starts, Claude in Stage 8 | None of its own so far |
| Experiments | Definitions: Core rows. Assignment: with its `session` | Definitions as a whole, apart from the sessions; assignments with each session | 5 for the definitions |

Transcripts move one session at a time and by provider, not as a domain. The plan is
in [transcript-reads.md](transcript-reads.md#plan). The observed subagents stay in the
main Store until the second timeline exists.

Common to all, and as for preferences: a mark in the main Store closes the old
tables, all rows are read, one ledger commit stores and compares them, and that
commit decides. It can be repeated until then. If the ledger is missing after the
move, the source is **lost**: every reader gets an error, never the old rows, an
empty list or a default. A person starts a move; no release or restart does. The
reader ships one release before the writer. Numbers are given when readers ship.

## Plugins

| Table or file | Rows | Goes to |
| --- | --- | --- |
| `plugin_install_operations` | 1616 | Rows of the slot, byte for byte. The slot's state holds only the open operation, the fence and the newest confirmed one |
| `plugin_install_staging_resolutions` | 26 | Rows, joined to their operation as now |
| `plugin_uninstall_operations`, `plugin_uninstall_resolutions` | 20, 1 | Same. The session list of an uninstall (at most 256 KiB, 679 bytes live) is an Object above 8 KiB |
| `telemetry_binding_journal`, `telemetry-plugin.json` | 0, disabled | With this domain, as rows; nothing to copy |
| `machine-plugins.json`, `plugin-hosts.json` | files | Stay Core files, unchanged. They are the desired set, not its history |

| Memory | Goes to |
| --- | --- |
| `plugin_lifecycle_fences`, `ProviderReloadFence` | Computed from the committed rows, as at each start today |
| `plugin_uninstall_plans` | Dropped at a restart as now; the plan is asked for again |
| `plugin_catalog`, `desired_machine_plugins`, `desired_machine_components`, `component_convergence`, `convergence_freeze` | Stay in Core |

**Writers.** Install: `sp/plugin_install.rs:510,574,613,626,900,1037`,
`plugin_install/journal.rs:24,44,78`, `plugin_install/interrupted.rs:271`.
Uninstall: `sp/plugin_uninstall.rs:65,71,132,357-557`,
`plugin_uninstall/resolution.rs:189,192`. They are entered from the host socket
(`rt/local_operator.rs:194-353`), where the hourly converge timer of the host
installs, from the Agent API (`agent_api/control.rs:1000,1023`) and from HTTP. A
Machine that connects lets `rt/machine_connection.rs:1080` look at interrupted
operations, and only where the fence says so.

**Readers.** Upgrade view and history (`rt/upgrade_api.rs:242-300`,
`plugin_history.rs:178-184`); Cardea (`cardea_authorization.rs:102`,
`cardea_authorization/v4.rs:84`); retention of Catalog releases and of installed
generations (`rt/background_jobs.rs:1080,1241`, `store/sqlite.rs:5010,5048`,
`store.rs:6180,6196`); admission of an Agent's next session
(`store/session_agents/advance.rs:55,209`); the purge guard
(`store/session_work.rs:20`, `store/native_conversation_purges/queries.rs:210,304`);
`store/copy.rs:65-68`. The fences are read by dispatch
(`rt/background_jobs/dispatch.rs:833`), session start, workspace preparation and
maintenance.

### The 23 operations on OVH

They are not open. None holds a slot or a fence, and none waits for anything.

- **17 are `needs_attention` with a staging resolution.** The Machine reported
  that the outcome was unknown while the package was still in staging (10 expired, 3
  authorization ended, 3 effect failures, 1 interrupted; 2026-09-30 to
  2026-12-14). The operator resolved each. The phase stays as evidence, and the
  open-slot index excludes them.
- **6 are `authentication_pending`**, which is final. The package is installed and
  only the later copy of the sign-in failed. For Codex this is the newest
  operation on Studio (2026-12-22).

By plugin: Codex 6, Claude Code 6, Grok 3, machine-browser 2, Antigravity 2,
deepseek-harness 2, Zed 1, matrix-pi-anthropic 1. They still have three effects:

1. They keep their release in the Catalog. Of 31 releases kept by the journal, 26
   are kept only by such rows of all Machines.
2. The upgrade view counts the 17 as unresolved, because its query does not look
   at the resolution (`store/plugin_installations.rs:20-30`). Fixed on
   `matrix/plugin-journal-limit`.
3. The ID of a converge is made from Machine, Plugin and version
   (`src/machine_convergence/plugin_plan.rs:203`). A repeated ID is only looked
   up, so that version is not installed again under that ID.

**The import copies them as they are**: phase, receipts, digests, marker,
resolution and times. It resolves nothing, and it does not mark anything as
interrupted. The three effects stay.

**One operation is really open**: the uninstall of deepseek-harness on
laptop, `needs_attention` since 2026-11-23. It fences that slot and blocks a
new install there and the purge of one deleted session. It is copied as open.

### Why the move changes no Claude package

Which package runs is decided by two things the move does not write: the
installation pointer on the Machine, and the generation digest pinned in each
session. The journal is evidence. A command goes to a Machine only from
`run_admitted` and the uninstall coordinator, after a live approval and over a
live connection. The import has neither. Four ways could still change something:

| Way | Closed by |
| --- | --- |
| A lost journal forgets a converge ID, and the next timer run installs again | Lost is an error. `begin` refuses, before the fence is touched |
| An empty journal releases Claude's old packages from the Catalog | Retention skips its run on an error, as today. Lost never reads as empty |
| The desired set changes | The files are not moved, and the import does not read them |
| The timer runs during the move | The move takes the lifecycle lock of all slots. A request meanwhile is refused as not dispatched, without an "uncertain" fence |

These tests do not exist yet. They are written against the old code first:

- `plugin_journal/move.rs::moving_the_journal_sends_nothing_to_any_machine`: fake
  Machines for Claude and three others record every frame over reader start,
  move, restart, lost ledger and return. No install, uninstall, activate, probe
  or start frame, and no Provider reload.
- `...::the_same_packages_are_kept_and_selected`: the Catalog's keep set, the
  desired set, the converge plan and the pinned generation of each session are
  equal before and after, on a copy in the shape of the live rows.
- `...::a_known_operation_never_runs_again`: every operation ID is sent again
  after the move and is only looked up.
- `...::fences_are_equal_in_both_places`: over random journals, with errors.

### Transactions that span domains

| Today | After |
| --- | --- |
| Begin install checks the open uninstall, begin uninstall checks the open install; both lock both tables (`plugin_installations.rs:457`, `plugin_operations.rs:438`) | One slot has one state, so this is a rule |
| Begin uninstall reads `sessions` and `session_agent_advances` | The slot first commits "uninstalling". Session creation and Agent advance read it in their own commit and refuse. Then the slot reads the sessions once |
| Commit uninstall completes the row, deletes the sessions, seals lineage, removes the supervisor opt-in, marks `session_agents` | [Work across sessions](spec.md#work-across-sessions): the slot's commit decides; each session gets `delete` under `plugin/<operation>/<session>`; the operation is completed when all have answered |
| Resolve uninstall compares `machines.connection_epoch` | Only a read. It goes behind one function, "is this connection current and the Machine not revoked". The Machine registry moves first and answers it from the ledger; while only one of the two has moved, a barrier in the process replaces the lock |
| The purge guard reads the open uninstall | The purge of a session asks the slot row in the same commit. Until sessions are actors it is a join |

**Crash points.** Before the deciding commit: the old tables are opened again
at the next start and nothing is changed. After it: the rows of the ledger count.
An install cut between "sent" and "receipt" stays uncertain and fenced, and is
observed, not repeated. An uninstall cut between two sessions goes on with the
same operation IDs. The fences are restored before the Home opens
(`rt/startup_restore.rs:498`). They then come from a read-only connection, and a
fence that cannot be read counts as closed; marking an operation as interrupted
waits until the Home is open.

**Order.** (1) All statements on the four tables behind functions of the two
journal modules. (2) Record answers, fences and frames. (3) Pure transition rules.
(4) Slot, rows and import, not connected. (5) Reader release. (6) Move, on
request, with no operation in flight.

**Return.** While nothing was written after the move, the mark is lifted. Later,
the rows are copied back under the same lock and compared, then the mark is
lifted. Neither sends a command.

**The journal filled up.** Every install ever made counted against a limit of
4,096, which would have been reached at about the end of March 2027. The refusal
left a fence that held back all prompts of that Provider on that Machine, also for
Claude on Studio. This is fixed apart from the move, on `matrix/plugin-journal-limit`:
only open operations count, and a refusal leaves no fence. No row is deleted. The
slot keeps both rules. The journal of uninstalls counts the same way now.

**A refused install leaves no fence** if it failed before the COMMIT of the journal:
the approval expired while it waited, the lock was not taken, or a statement
failed. No row exists then and nothing was sent. A failed COMMIT is uncertain and
keeps the fence, and so does another operation in the slot
(`sp/plugin_install/tests/journal_refusals.rs`).

## Projects

There is no table of projects. A project is a directory on a Machine and a rule
about where its work may run.

| Part | Goes to |
| --- | --- |
| `project-placement.json` (which Machines host projects, which run Providers) | One Core record next to the Machine registry, same text, same revision |
| `workspace_preparations` (set in memory, `rt/workspace_preparation.rs:20-150`) | Class 1 effect of the `session` that needs the workspace. It may be repeated already today: a scan every 15 s starts it again |
| Folder defaults (`session_folders.defaults_json`, 10 rows) | `library`, already designed |
| Pinned documents, snapshots | The `doc` side; not here |
| Project roots | Stay on the Machine |

So the `project` actor of the inventory is not needed. An actor with one writer,
one record and no effects would only add a wait to reads that are synchronous.

**Writer**: `rt/projects.rs:22-73` through `src/project_placement.rs:435-498`. It
compares the expected revision, reads the enrolled Machines and informs the egress
tracker. **Readers**, all without waiting: `rt/agents/policy.rs:172` (admission, launch,
recovery), `rt/machine_connection/frames.rs:21`, `rt/execution/sessions.rs:173,519,779`,
`rt/execution/recovery.rs:996,1019`, `rt/external_intake.rs:500`,
`rt/managed_calls/coordinator/readiness.rs:204`, `rt/session_api.rs:1174`,
`rt/session_api/creation_defaults.rs:55`, `rt/session_api/placement.rs:223`,
`rt/folder_defaults.rs:138`, `rt/projects.rs:10,114`,
`agent_api/query/adapters.rs:185`, `agent_api/control/delegate.rs:627`. They keep
reading a snapshot in memory that is replaced after the commit.

**Two dangers.**

- **A missing file means "allow everything"** today, because it is the state of a
  new installation. After the move, missing must be lost and closed. Otherwise
  a lost ledger would allow a Provider on a Machine that the rule excludes.
- **The revision is evidence.** It seeds the egress evidence of each Machine
  connection. A new text with the same content would invalidate that evidence
  for all Machines, Studio included. The record is copied as bytes.

The pin of Claude to Studio (`--provider-runtime-machine`, runtime restrictions, the
floor on the host) is separate. It does not move and stays in force if this fails.

**Spanning**: only the check against enrolled Machines, which needs no common commit. **Crash points**: before the commit the file counts, after
it the record. A crash between commit and snapshot is healed at start.
**Order**: one source with the answers file, record and lost; record the decisions
of all readers over random placements; move the record on its own.
**Return**: write the file from the record, byte for byte, then lift the mark.

Tests to write: `project_placement/move.rs::a_lost_placement_allows_nothing` and
`...::the_revision_and_the_egress_evidence_survive_the_move`.

## Subagents

Two things share the name. The inventory had joined them.

### Observed subagents

`subagent_events` holds what a native subagent of a Provider did, mostly Claude's
Task tool. Matrix only watches. 80,509 rows, 168 MB, 38 sessions, 174 children.
80,238 rows are from Claude and 271 from Codex. All are from the last 20 days, and
one day brought 32,687. A child has 463 rows on average and 4,476 at most. 93 rows
are larger than 64 KiB. 45,260 rows (120 MB) are `tool_call_update`.

**Writer**: only `src/subagent_transcripts.rs`. It takes the events out of the
parent's stream (`src/remote_runtime/notice_recovery.rs:542`), queues at most
8,192, writes 256 at a time or after 50 ms, and records a gap when it has to drop.
It limits a row to 128 KiB and a child to 20,000 rows. Clear deletes
(`client_commands/clear.rs:191`). Memory: `SINK`, `FENCES`, `FENCE_GEN`,
`FENCE_WAKE`, `ORDER`.

**Readers**: the Web page of one child, at most 200 rows and 2 MiB
(`rt/background_tasks.rs:413`). And the **purge of native conversations**
(`store/native_conversation_purges/queries.rs:152,243`, `writers.rs:234,840-885`):
it asks whether a session still names a child. It asks this only for Antigravity
(`supports_native_conversation_purge`), and no stored row belongs to Antigravity.

**Relation to the transcript.** The rows are not rows of the parent's transcript,
but they are numbered in the same worker stream (`runtime_seq`). Stage 6
acknowledges a stream only when it is durable. So the transcript writer must take
these events or discard them on purpose; it cannot ignore them. **Relation to
calls**: none. A managed call has its own child session with its own transcript.

**Target.** The child is a second timeline in the parent's transcript, with the
key session, agent number, child. The same writer stores both in one commit, the
same cursor covers both, and the queue, the gaps and the fences in memory go.
Reads stay as fast as today:

- One index row per child holds the number of rows, the first and last sequence and
  the status. The Web needs no `COUNT`, and the purge asks this row.
- Old ranges are sealed into Objects like the transcript's. A page reads at most
  one or two of them.
- Children are never loaded with the session. `session` holds nothing about them.

**Are all rows needed?** For the work, no: nothing decides on them except the
purge, and it needs only the index row. All rows are kept and none are merged, as
decided on 2026-12-23. 45,260 of them are updates of a tool call that the next one
replaces, so merging later could save up to about two thirds of the bytes. 36,542
rows belong to Claude sessions in Trash. They are not copied early and go with
their session's purge.

**Spanning**: the deletion of a session deletes the rows and arms the purge of
native conversations in one transaction (`writers.rs:234,840-885`). After the
move, the purge command of the session returns the child IDs from the index rows
in the same commit. **Crash points**: the same as for a transcript. A difference
to today: output is no longer lost between queue and Store. **Order**: first the
index by child with the present table; then the timeline with the transcript
writer; Codex in Stage 6; Claude in Stage 8. **Return**: with the parent's
transcript, or not at all; a parent and its children are never in two places.

### Managed subagents

`subagent_sessions`, `subagent_turns`, `subagent_notices` and
`subagent_definitions` are empty. A managed subagent is a call with several turns.
It takes the design of calls: child `session`, a lease of the parent, the notice as
a queue row of the parent, capacity as Core rows. The definitions become state of
the parent `session` (name, prompt, limit per session as today).

| Transaction in `store/subagents/` | Locks | After |
| --- | --- | --- |
| `admit_subagent_start` (`queries.rs:331`) | Machine capacity, account, parent session, then the counts | Parent's turn grants the lease; the capacity row decides |
| `admit_subagent_turn` (`:559`) | The same, and one active turn | Turn of the `task` |
| `mark_subagent_running` (`:682`), `settle_subagent_turn` (`:726`) | Session, turn, notice | `task` settles, then one message to the parent |
| `mark_all_subagents_stopping_for_parent` (`:829`), `confirm_subagent_killed` (`:851`), `mark_subagent_failed_confirmed` (`:903`), `request_subagent_cancel` (`cancel.rs:123`) | Subagent, turn | Turns of the `task`; repeated under the same ID |

Loops in memory: `rt/subagents/reconcile.rs:39-190`, and the start leases in
`src/core/hub_subagents.rs:44-70`. Both end. Other users:
`rt/swarms.rs:324`, `rt/swarms/effects.rs:141`, `rt/session_tasks.rs:294`,
`rt/session_tasks/projection.rs:348`, `rt/session_context/fork/admission.rs:42`,
`rt/workflows.rs:596`. Nothing has to be copied. The move refuses if a row exists.

## Agent API receipts

`agent_api_operations` remembers each write of an agent: who asked, the digest of
the request and the answer. It is written **before** the effect. A repeated
request gets the old answer, and one without an answer is "unknown" and is never
done again. 4,935 rows, 2.6 MB, 913 in the last week. 5 have no answer, all from widgets.

A session has up to 197 rows and 136 KB, so they cannot be actor state. They
become **Core rows** with the key owner, session, operation, and move all at once,
apart from the sessions. No receipt is split among the actors that did the work.

**Statements**: all in `store/agent_api_operations.rs`: admit, look up, finish,
receipt, reopen a supervision that was never sent, and the list of supervisions
across all sessions. A test names the file. **Callers**:
`agent_api/control/apply.rs:64,151,268`, `agent_api/control.rs:1483`,
`agent_api/actions.rs:1350`, `agent_api/widgets.rs:392-441`,
`rt/send_delivery.rs:748,782,806,851`, `rt/superagent/actions.rs:46-260`,
`rt/superagent/dispatch.rs:72,126`, `rt/superagent/wake.rs:131`,
`rt/pinned_docs/card.rs:81,101,117`. **Memory**: only the lock `ADMISSIONS` of
the widgets, which ends with the turn of the session.

"Session" in the key is not always the caller. For `send:` it is the session that
receives, for `sa-` the one that is supervised. The key stays as it is.

**Spanning**: none. No foreign key, and each statement stands alone. That is also
the weakness: a crash between effect and answer leaves "unknown". Once a
domain is an actor, its command takes an ID made from session and operation, and a
second look can ask that domain. Until then nothing changes. In particular a
`send:` without an answer stays unknown and is not sent again.

**Crash points**: after admission and before the effect, or after the effect and
before the answer. Both read as unknown before and after the move. **Return**:
all rows are copied back and compared.

2,674 rows belong to 171 sessions that no longer exist. Nobody can ask for them,
because the caller is gone. The import counts and reports them, and they stay in the
old Store until it closes. Nothing is deleted.

## Experiments

| Table | Rows | Goes to |
| --- | --- | --- |
| `experiments` | 3 (2 paused, 1 draft) | State of `experiment:<id>` and one Core row with state, revision, layer, fence |
| `experiment_revisions`, `experiment_proposals`, `experiment_audit_log`, `experiment_decision_snapshots` | 5, 2, 9, 0 | Rows of that slot |
| `session_experiment_assignments` | 20, 4 of them on Claude sessions | State of the `session`. Without the "fenced" mark, which follows from the experiment |
| `experiment_mcp_call_facts` | 201 | Evals, not here |

`experiment:<id>` is a Rust slot and not a Pack, because session creation and each tool
call read its row inside the Controller.

| Memory | Goes to |
| --- | --- |
| `session_experiment_overrides` (`src/core/experiments.rs`) | Computed from the session's state; no loading at start (`rt/startup_restore.rs:263`) |
| `experiment_debug_pins` | A field of the create command |
| Consecutive breaches of the guardrail watcher (`rt/experiments_api.rs:1220`) | Stay in memory; lost at a restart, as now |

**Writers**: `store/experiments/queries.rs` (`:443` enroll, `:852` pause, `:932`
safety stop), `queries_proposals.rs:249`, the exposure mark
(`store/eval_facts/capture.rs:322`). **Readers**: `queries.rs:1088` and
`queries_store.rs:370` (fence), `agent_api/actions.rs:675-700`,
`agent_api/experiments_runtime.rs:59-217`, `agent_tools.rs:1263`,
`rt/memory_relay.rs:333,373`, `rt/mcp_bindings/defaults.rs:205`,
`rt/execution/recovery.rs:275-283`, `provider_accounts/transitions.rs:17-23`,
the watcher, Evals.

**The assignment** is made in the transaction that creates the session. Four
places call it: `store/session_metadata.rs:857`, `store/sqlite/session_metadata.rs:268`,
`provider_accounts/portable.rs:398`, and for native Claude sign-ins
`provider_accounts/logins/native_admission.rs:298`. The decision has no
SQL (`store/experiments/assignment.rs`): it needs the session, what its Machine can do, the
running experiments and the parent's assignment. After the move:

1. The create command carries what the Machine can do and a debug pin.
2. The turn that creates the session reads the running experiments as facts and decides.
   Session and assignment are one commit, as today. A debug pin that does not fit
   refuses the creation, as today.
3. No lock on the experiment is needed. If it is paused at the same moment, the
   result equals a session created just before. If it is **fenced**, each use asks
   the experiment's row again and is refused, also for a session that was just assigned.

| Other transaction | After |
| --- | --- |
| Safety stop: experiment, all its assignments and audit (`queries.rs:932`) | One commit of the experiment. No message to sessions, so it counts at once |
| Commit of a proposal: limits per owner and one running per layer | One Core row per owner and layer, checked in the same commit |
| Exposure mark | Idempotent command to the session; a late one changes nothing |
| Metrics join assignments, sessions and facts | Read of rows; Evals gets assignments as facts |

**Definitions move on their own.** The transaction that creates a session reads a
copy of them in the main Store, and nothing about it changes. Point 3 above is what
makes that safe without a shared transaction.

**Crash points**: before the create commit neither session nor assignment exists,
after it both. A stop is one commit. **Return**: the
definitions are copied back while the mark is set.

**Proof for Claude**: the same input gives the same assignment. The planner is
compared with the present transaction over random experiments, forks, pins, fences
and Machines, with the overrides sent at launch. All 3 experiments
are inactive, so at present no new session gets an assignment. The move may run
only while none is running.

**Noted, not changed**: if the Store fails while the fence is read, the tool call
goes on (`agent_api/actions.rs:675`, `experiments_runtime.rs:56`). It stays so
until the owner decides. The move keeps this one read as it is: an error does not
refuse the call.

## Built, and what a release does

A release serves each of the three domains, formats 3 to 5, the catalog, the pinned
documents, the incidents and the deliveries of notifications from where they are
(`rt/home_domains.rs`). A start only looks: `locate` before anything reads,
`connect` once the Home is open. It never moves one. A person does that through the
local operator endpoint of the running Controller, or takes one back. The library is
the exception: the endpoint only notes the wish, and the next start carries it out
(see [Switching the library](#switching-the-library)).

    matrix operator home-domains
    matrix operator home-domains --domain placement --to home
    matrix operator home-domains --domain placement --to main

The first line only shows where each domain is and whether it may move. A move there
is refused with `rollback_release_unverified` until the release has the format in
`WRITES` and the host's floor covers it. The way back needs neither, so it needs no
release. A move runs in a task of its own: a caller who goes away does not cut it in
two, a second move is refused meanwhile, and a repeat after a lost answer does nothing
if the domain is there. The way back does not lower the mark of the ledger: releases
that cannot read the format stay refused.

**The receipts, the experiments, the pinned documents and the incidents have no way
back.** `--to main` refuses and changes nothing. A row that is deleted while the way back
runs could come back with it, and an end that is not noted leaves the ledger as their
place after it was emptied. The five kinds of work have a fence and an end in one commit
against this, which these four lack. No release needs their way back: the mark of the
ledger already refuses every release that cannot read the format, also after a way back.

If the process ends during a move, the next start settles it: the ledger commit
decides, and the domain is served from the place that commit left it in. A regular
stop refuses new requests of the operator and waits for a move that runs, up to the
seven seconds that `StopDeadline` has for serving. After that it is cut like a crash.

The acknowledgements use the same common code. They are not among these: their own
`locate` and `connect` find them in the main Store. The deliveries have no `locate`,
because nothing uses them before the Home is open, and no way back
([spec.md](spec.md#switching-notification-deliveries)).

- Verified-by: `test:components/server-runtime/src/server/home_domains/tests.rs::every_mix_of_places_is_served_over_restarts`
- Verified-by: `test:components/server-runtime/src/server/home_domains/tests/startup.rs::a_controller_start_finds_each_domain_where_it_is`
- Verified-by: `test:components/server-runtime/src/server/home_domains/tests/startup.rs::a_controller_start_finds_the_waiting_pushes_where_they_are`
- Verified-by: `test:components/server-runtime/src/server/home_domains/tests.rs::a_refused_way_back_changes_nothing_while_the_domain_is_in_use`
- Verified-by: `test:components/server-runtime/src/server/home_domains/tests.rs::only_what_this_release_writes_can_move`
- Verified-by: `test:components/server-runtime/src/server/home_domains/tests.rs::a_caller_who_goes_away_does_not_cut_a_move`
- Verified-by: `test:components/server-runtime/src/server/home_domains/tests.rs::a_stop_during_a_move_is_settled_by_the_next_start`
- Verified-by: `test:components/server-runtime/src/server/local_operator/tests.rs::a_domain_is_shown_and_moved_only_with_a_grant`

**Common** (`store/ledger_place.rs`, for the placement
`src/project_placement/home.rs`): a mark, then one ledger commit that stores and
compares all rows, then the final mark. The way back is the same in the other
direction and takes along what was written meanwhile; a domain has it only if it
implements `Return`. The marks are rows of the
reserved owner `matrix.moved` in `agent_api_operations`; for the placement a file
beside it. Tests: the same random requests in both places, exact equality of all
reads before and after each move, a failure at every step, a restart after it,
and a ledger that is missing, damaged or not configured.

**Lost and unreadable are two things.** Lost: the domain has moved, and no
configured ledger file has it. That stays until a person has found the ledger
and restarts. Unreadable: there is a ledger, and it cannot be read. Then each
request gets "unavailable, try again" (`LedgerUnavailable`, HTTP 503), nothing is
taken for new, and at most once a second one request looks again. The process
goes on by itself once the ledger can be read. This also holds without a mark,
because the main Store can be an older copy. A start does not need the ledger: the
experiment assignments that it loads then come from the main Store, whose copy has
every fence up to the last change, and each later use asks the ledger.

**Projects** (format 3). The record is the text of the file, byte for byte, with
its revision. Lost allows nothing. An edit compares the revision in the ledger
commit. Admission reads a snapshot and never waits for an edit. The old file stays,
because a release that reads only the file takes a missing one for "allow
everything". If the ledger cannot be read right after the move, the snapshot
stays in use, since both places have the same text, and an edit first looks where
the placement is. While the ledger cannot be read at a start, nothing is allowed.
A reader never waits: it starts a thread that looks again. The egress evidence is
not asked for anew after that, since the placement itself has not changed. The
handler of an edit runs on a blocking thread, with the notice to the egress
tracker, so a client that goes away does not cut an edit in two. Nothing else of this domain moves here: the
folder defaults belong to `library`, and `workspace_preparations` is only in
memory and becomes an effect of the session.

**Receipts** (format 4). All receipts of sessions that still have a row move,
also those in the Trash. The others are counted, reported and stay in the main
Store. Their sessions are listed in the ledger, and an operation of theirs is
refused, so it never looks new. The list of supervisions still shows theirs. Until the Home is open, receipts can be read and
nothing is admitted.

**Experiments** (format 5). The definitions, revisions, proposals, audit log and
snapshots move. The assignments stay in the main Store, because the transaction
that creates a session writes them, also in the native sign-in of Claude
(`provider_accounts/logins/native_admission.rs`). That transaction reads the
running experiments and needs their rows for a foreign key. So the main Store
keeps a copy of the definitions, which follows each ledger commit and is repaired
at a start. **`native_admission.rs` needs no change** until the session itself is
created in the ledger; then its assignment is written in the same commit, from the
definitions as rows.

- A session that is created before the copy is current equals one that was created
  just before the change. A stop still reaches it: every use asks the ledger.
- The fence of an assignment is no longer a mark on it. The definition says below
  which revision all assignments are fenced. This also covers a session that
  missed the stop, and it stays after the experiment is cleared.
- **For the Session actor**: `Store::list_session_experiment_assignments(session)`
  gives the assignments from committed state, or an empty list, or an error when
  it is not known. An error is never none.
- Creating a session does not need the ledger. If the ledger is lost, a new session
  can still join an experiment, and its use then fails or, where the fence is not
  read today either, goes on as today.
- **Deleting a user** takes three commits: the ledger notes the deletion, the main
  Store deletes the user, the ledger removes his definitions, revisions, proposals
  and audit log. After a crash the note tells the next start what to do: a user who
  is still there keeps everything, and otherwise the removal is finished. If the
  ledger cannot be written, the deletion is refused before anything is gone. The
  decision snapshots name no user and stay, as in the main Store. The ID of an
  audit entry is never used again, because the Evals read the log by ID.

**The end of the orphan receipts.** They stay in the main Store as long as it
exists. The last step before it goes is a second import: the rows of the listed
sessions go into the same ledger table, unchanged, and the list is emptied in the
same commit. Then an old operation gets its old answer again, and no special rule
is left. They are about 1 MB. Nothing is deleted; an age limit for receipts would be
a decision of its own, for all receipts and not only for these. This step is not
built. It belongs to the release that removes the main Store, and that release must
refuse to start while the list is not empty.

## Switching the placement

First of the three. Receipts and experiments follow later, each in a release of its
own that adds one format to `WRITES`, with the same steps. The order is: the reader
release is accepted, a release with the format in `WRITES` raises the floor of the
host, then a person starts the move.

### Raising the floor

Only the activator raises it, never a person: it does so while it activates a release
whose `writer` is above the floor. So this step is the activation of the release with
`WRITES` 2 and 3 (`writer` 3). As user `operator` on Workshop, first read:

    D=$(dirname "$(systemctl show matrix -p Environment --value | tr ' ' '\n' |
      sed -n 's/^MATRIX_LEDGER_READER_FLOOR=//p')")
    jq '{revision,activeRelease,outcome}' $D/current.json
    jq .actorLedger "$(jq -r .activeRelease $D/current.json)"/etc/*-release/source.json
    jq .readerSchema $D/actor-ledger-reader-floor.json

Expected: `outcome` is `succeeded` and `revision` that of the reader release,
`readerSchema` 5 with `writerSchema` 2, and floor 2. If the release that serves reads
less than 3, stop: the activator refuses too, with `first activate a release that only
reads the format`.

The Controller bootstrap release of the host must read 3 as well, and be installed
before this step. NixOS selects it only when the component profile is lost. If it is
older, the host then refuses to start it and Matrix stays down until a person activates
a newer release:

    B=$(grep -o '/nix/store/[a-z0-9]*-[a-z]*-controller-release' /run/current-system/activate | sort -u)
    jq '{revision,actorLedger}' $B/etc/*-release/source.json

Expected: one release, with `readerSchema` 3 or higher. `null` means that it reads none.

Then, in a clean checkout of the revision to release:

    nix build .#matrix-controller-release --out-link result-controller
    jq .actorLedger result-controller/etc/*-release/source.json
    nix develop ~/columbus/infra/machines -c \
      just --justfile ~/columbus/infra/machines/justfile \
      matrix-controller-activate "$(readlink -f result-controller)"

The new release must show `readerSchema` 5 and `writerSchema` 3 before the last
command. Give no recovery release: the activator would then compare with that one too.
Afterwards repeat the first reads. Expected: the new revision, `succeeded`,
`writerSchema` 3 and floor 3, with the reader release as `anchorRelease` in the floor
file. Nothing has moved yet.

**What can no longer be undone.** The activator writes the floor after its checks and
before it starts the new release. From that moment, also if the new release then fails
and the host returns to the reader release, and also if nothing ever moves:

- No Controller release that reads less than 3 can be activated or started on this
  host again. That includes every release before the reader release, their retained
  recovery releases, and the bootstrap release of NixOS as long as its pin is older.
- The floor is never lowered. Never write or delete its file by hand.
- The way back is the reader release or a later one. A fault that needs an older
  state needs a new release with `reader` 3 or higher.
- Once the new release is accepted, the activator refuses the reader release itself,
  because its revision is an ancestor of the active one. To return by hand, commit a
  revert of the faulty change on top of the active revision and activate that. It
  keeps `writer` 3: `ledger-format-check` refuses a lower one. Only a failed
  activation or a crash loop returns to the old release itself.

What stays possible: to move the placement back at any time. Before the activation everything can be undone.

### The move

**Preconditions**

1. The floor is 3, as above, and the release with `WRITES` 2 and 3 serves.
2. The newest backup set is complete and younger than a day
   (`sudo ls -l /var/backup/matrix`: `complete-*.json` and its `home-*.tar.zst`). It does not hold
   `project-placement.json`, so keep a private copy of that file.
3. Nobody edits the Machine policies meanwhile. An edit would wait and then succeed.

`matrix` is the binary of the running release, as user `operator` on Workshop:
`M="$(readlink -f /proc/$(systemctl show matrix -p MainPID --value)/exe) operator --data-dir /var/lib/matrix"`.

**Before**

| Read | Expected |
| --- | --- |
| `$M home-domains` | `floor` 3, `writes` `[2, 3]`, placement `main` with `may_move` true, the other two `main` and false |
| `$M project-policies`, keep the output | The policies and `revision` |
| `sha256sum /var/lib/matrix/project-placement.json` | Keep it |
| `/var/lib/matrix/project-placement.place` | Does not exist |

**Command**

    $M home-domains --domain placement --to home

It took at most 91 ms on a copy of the live data. Admission goes on with the snapshot
and does not wait. The answer is the new status. No restart is needed.

**After**

| Read | Expected |
| --- | --- |
| `$M home-domains` | placement `home`, the others unchanged |
| `$M project-policies` | Equal to the output before, with the same `revision` |
| `SELECT revision, text FROM core_placement_record` in the ledger, read-only | The same `revision`; the SHA-256 of `text` is that of the file |
| `SELECT reader FROM ledger_use` | 3 |
| `project-placement.place` | `"moved"`. The file `project-placement.json` stays, unchanged |
| Journal of `matrix.service` | `a domain was moved`, with `took_ms`; no `the project placement is lost` or `cannot be read` |

Then look once more after the next ordinary restart. No restart only for this.

**The way back**, at any time, with this release or the reader:

    $M home-domains --domain placement --to main

It took 5 ms. It writes the current text, with every edit since, into the file and
removes the mark. Read the same things; `ledger_use` and the floor stay at 3. The
reader release serves the placement in both places, so it needs no way back first. A
release below reader 3 stays refused.

**If it stops halfway.** Never edit or delete the file, the mark or a row by hand, and
do not restart in order to repair.

| Seen | Meaning | Do |
| --- | --- | --- |
| HTTP 409 `rollback_release_unverified` | The release or the floor does not allow it. Nothing changed | Check the preconditions |
| HTTP 409 `another move is running` | The first one goes on | Read the status, which waits for it |
| Another HTTP 409, placement still `main` | The move failed and took itself back. Admission is unchanged | Read the reason in the journal. Repeat once at most |
| No answer, or the connection ended | The move goes on without its caller | Read the status, then repeat the same command: it does nothing if the placement is there |
| The Controller ended meanwhile | The start settles it: with the ledger commit it is `home`, without it `main` | Read the status. Repeat only if it is `main` |
| `unreadable` | The ledger cannot be read now. After a move the last placement stays in use; after a start nothing is allowed until it can be read | Wait and read `project-policies` again, which looks once a second. If it stays, report the error of the journal |
| `lost` | The mark says moved, and the ledger has no placement. No new session is placed anywhere | Stop. A person finds the ledger: a wrong `state_dir` or a restored old copy |

## Switching the receipts

The second of the three, in a release of its own with `WRITES` 2, 3 and 4 (`writer` 4).
The steps are those of [the placement](#switching-the-placement). This section holds
only what differs.

**Before the release.** The placement is in the ledger, was seen there after a restart,
and the release that put it there is accepted. That release and the bootstrap release
must read 4. The activation raises the floor from 3 to 4, with that release as the
anchor. From then on no release that reads less than 4 can start on the host.

**What moves.** The receipts of all sessions that still have a row. On 2026-12-23 these
were 2,379 of 104 sessions. Another 2,674 of 171 deleted sessions stay in the main
Store. The newest of those is ten days old, and nothing can ask for them.

**While it runs**, requests that need a receipt wait, and none is refused. On a copy of
the live data it took 40 to 160 ms there and 95 to 330 ms back. An effect that was
admitted before the move gets its answer in the ledger.

| Read | Before | After |
| --- | --- | --- |
| `$M home-domains` | `floor` 4, `writes` `[2, 3, 4]`, receipts `main` with `may_move` true | receipts `home`, the others unchanged |
| `core_receipts_moved` in the ledger, read-only | No such table | One row: the receipts that moved, and those that stayed |
| Mark in the main Store: `agent_api_operations` with owner `matrix.moved` and operation `receipts` | No row | `request_hash` is `moved` |
| `SELECT reader FROM ledger_use` | 3 | 4 |
| Journal | | `the receipts are in the Home ledger` with the counts, `a domain was moved` |

**Command**. There is [no way back](#built-and-what-a-release-does):

    $M home-domains --domain receipts --to home

The old rows stay in the main
Store after the move, but the mark closes them.

**If the ledger cannot be read** after the move, a request that needs a receipt is
refused before its effect: no message, no delegation, no wake-up. Nothing is taken for
new, so nothing is sent twice. If only the answer cannot be stored, the operation stays
"unknown", as before the move.

**Restoring a backup.** Take the main Store and the Home from the same complete set. A
main Store with the mark and a Home from before the move is `lost`: every request that
needs a receipt is refused until the right ledger is back.

## Switching the experiments

In the first release that has 5 in `WRITES`. The steps are those of [the placement](#switching-the-placement). This section holds only
what differs.

**Before the release.** The receipts are in the ledger, were seen there after a restart,
and that release is accepted. It and the bootstrap release must read 5. The floor
must be 5 or more, which it is since the library.

**What moves.** The definitions, revisions, proposals, audit log and snapshots. The
assignments stay with their sessions in the main Store, and so does a copy of the
definitions that each later change updates.

**No experiment may run.** Otherwise the command answers HTTP 409 with its ID. The
move itself could cope, but nothing should be assigned while a person compares.

| Read | Before | After |
| --- | --- | --- |
| `$M home-domains` | `floor` 5 or more, 5 in `writes`, experiments `main` with `may_move` true | experiments `home`, the others unchanged |
| `core_experiments_moved` in the ledger, read-only | No such table | One row: the number of experiments, and the last ID of the audit log |
| Mark in the main Store: `agent_api_operations` with owner `matrix.moved` and operation `experiments` | No row | `request_hash` is `moved` |
| `SELECT reader FROM ledger_use` | | At least 5 |
| The experiments in the app | | As before |

**Command**. There is [no way back](#built-and-what-a-release-does):

    $M home-domains --domain experiments --to home

**If the ledger cannot be read** after the move, the start goes on, and sessions are
created as before from the copy. Reading or changing an experiment is refused until the
ledger can be read again.

- Verified-by: `test:components/store/src/store/experiments/ledger_tests.rs::nothing_moves_before_the_host_allows_it_or_while_an_experiment_runs`

## Switching the library

Folders, places, drafts and Trash, format 7 (`LIBRARY`), and the two orders of the
sidebar, format 8 (`LIBRARY_ORDERS`). Both are in `WRITES` since the same release, and
nothing moves until a person asks. **Both have moved live on 2026-12-24**
([result](#the-live-move)). The orders follow the contents in the same start,
once the Home is open. **They have no way back:** `--to main` returns the contents, and
the orders stay in the ledger. Both sides serve that mix, the reader release too.

**The start moves it, not the running Controller.** More than thirty statements write
these rows, and drafts move between them and the sessions. A start does it after the
main Store is open and before the Hub reads anything, so there is no writer, timer,
retention pass or route yet, and no hold is needed. The operator command only notes the
wish in the main Store (`store/library/switch.rs`):

| `asked.step` | Meaning | Next |
| --- | --- | --- |
| `waiting` | The next start tries it | Restart, or take it back |
| `trying` | A start is at it. No running Controller shows it, unless the result could not be noted | Read the journal |
| `done` | It is there. `took_ms` is how much longer that start took | Nothing |
| `refused` | A check or a step failed. The library stayed, and the start went on. `reason` says why | Each later start tries once more. Remove the reason or take the wish back |
| `stopped` | The start ended during its try. The library is where the commit left it, and no start tries again | Find out why it ended, then ask again |

To take a wish back, ask for the place where the library is.

### Before the release

1. The reader release is active and accepted. It reads 8, serves the library from both
   sides, finds it before the Hub is restored, and repairs the Trash marks. It is also
   the release that a rollback selects, and the bootstrap release must read 8 as well.
2. The migration with the fence (`library_moved`) has run live for one release.
3. The rehearsal below was equal, with the code of the release that will move it.

Raising the floor is the activation of the release with 7 and 8 in `WRITES`, as for
[the placement](#raising-the-floor). It moves nothing. From then on no release that
reads less than 8 can run on this host, also if nothing ever moves.

### The move by a start

**Preconditions**

1. The floor is 8, and the release with 7 and 8 in `WRITES` serves.
2. The newest backup set is complete and younger than a day, with the main Store and
   the ledger in it.
3. The catalog is still in the main Store. A change of its rows and of a folder is one
   transaction there, and the library moves first. Otherwise the start refuses.
4. A time when a restart is acceptable. It is an ordinary one.

**Before**, with `$M` as for the placement. `S` is the file of the main Store and `L`
is `home.sqlite3` in the state directory of the Home:

| Read | Expected |
| --- | --- |
| `$M home-domains` | `floor` 8, 7 and 8 in `writes`, library `main` with `may_move` true, `orders_in_home` false and no `asked` |
| `SELECT count(*) FROM session_reservations` in `S`, read-only | 0 |
| `SELECT count(*) FROM session_draft_transfers WHERE ended_at_ms IS NULL` in `S` | 0 |
| The counts below, for `S` | Keep them |

    counts() {  # prints numbers only
      sqlite3 -readonly "$S" "
        SELECT 'folders', count(*) FROM session_folders UNION ALL
        SELECT 'places', count(*) FROM sessions
          WHERE folder_id IS NOT NULL AND deleted_at_ms IS NULL UNION ALL
        SELECT 'documents', count(*) FROM draft_documents UNION ALL
        SELECT 'versions', count(*) FROM draft_document_history UNION ALL
        SELECT 'operations', (SELECT count(*) FROM draft_document_operations)
          + (SELECT count(*) FROM draft_document_purged_ops) UNION ALL
        SELECT 'tombstones', count(*) FROM draft_document_tombstones UNION ALL
        SELECT 'folder_receipts', count(*) FROM folder_trash_only_receipts UNION ALL
        SELECT 'trashed_sessions', count(*) FROM sessions
          WHERE trashed_at_ms IS NOT NULL AND deleted_at_ms IS NULL;"
    }

**Command**

    $M home-domains --domain library --to home

It is refused with `rollback_release_unverified` until the release and the floor allow
it, and with `a change of the library is still open` and two numbers while a session is
reserved or a draft is on its way. Otherwise the status shows `asked` with `waiting` and
the counts, and the library is still `main`. Compare the counts with those above. Then
restart `matrix.service` once.

The start checks everything again: permission, floor, Trash marks, reservations, drafts
on their way, and that the ledger is one that a start has admitted and not a copy from a
backup. Only then it sets the mark and the fence, copies in one ledger commit and
compares every row in that commit.

The restart, and what it said:

    T=$(date '+%F %T'); sudo systemctl restart matrix.service
    $M home-domains | jq '.domains.library'
    journalctl -u matrix.service --since "$T" --no-pager |
      grep -E 'the library was|orders are not connected|library_move'

`$M` has to be set again after a restart, because it contains the process.

**After**

| Read | Expected |
| --- | --- |
| `$M home-domains` | library `home` with `orders_in_home` true, the others unchanged; `asked` is `done`, with the counts of before plus what was changed until the restart |
| `SELECT state FROM library_moved` in `S`, read-only | `moved` |
| The counts, for `S` | As before the restart. The old rows stay and are fenced |
| `SELECT count(*), sum(kept) FROM core_library_trashed` in `L` | `trashed_sessions`, and 0 |
| `SELECT reader FROM ledger_use` in `L` | At least 8 |
| Journal of `matrix.service` | `the library was moved`; no `the library was not moved` |
| The app | The sidebar, the drafts and the Trash as before |

Then rename a folder and back, and edit a draft made for this. Look once more after the
next ordinary restart.

**The way back**, at any time, with this release or the reader, and again one restart:

    $M home-domains --domain library --to main

It needs neither the format in `WRITES` nor the floor. It takes along every change made
since. Afterwards the library is `main`, `library_moved` has no row, and the library
tables of the ledger are empty, except the orders. `orders_in_home` stays true, and
`ledger_use` and the floor stay.

**If only the orders fail** to follow, the journal has `the sidebar orders are not
connected to the Home` and `orders_in_home` is false. The main Store goes on with them,
and each later start tries again.

**If the ledger cannot be read** after the move, sessions still start. The sidebar shows
no folders, folder and draft requests get the reason, and nothing is written.

### The rehearsal

`real_rows_move_there_and_back_by_a_start` runs the start of the Controller itself on a
private copy that is deleted afterwards. It compares every row there and back, kills the
process at each step, takes marks out of the main Store and prints counts and times only.

Last run on 2026-12-24, in a debug build of the release that serves. The copy had
10 folders, 911 places, 27 documents, 34 versions, 173 operations, 297 sessions in the
Trash, and orders of 1,189 sessions and 5,456 sidebar items.

| | Time |
| --- | --- |
| The question, with its checks and counts | 35 ms |
| The start took longer by, there (5 rounds) | 366 to 399 ms |
| The start took longer by, back (5 rounds) | 288 to 370 ms |
| The next start after a kill, in place of about 150 ms | 147 to 540 ms |

All rows were equal there and back, and after each of the twelve kills. Of the 297 Trash
marks, 99 were taken out of the main Store. The start repaired and kept all 99, and they
stayed kept on the way back. The copy had only these tables and an empty ledger, so the
live start can take a little longer. There is no limit on the whole move, only the busy
timeout of SQLite on each step.

| Killed | The next start has it | `asked` |
| --- | --- | --- |
| There: after the note, after the mark, inside the ledger commit | `main` | `stopped` |
| There: after the commit, before the result is noted | `home` | `done` |
| There: while the orders follow, at three steps | `home`, with the orders | `done` |
| Back: after the note, inside the transaction of the main Store | `home` | `stopped` |
| Back: after that transaction, after the ledger is cleared, before the result is noted | `main` | `done` |

### The live move

On 2026-12-24 with release `e6aed4a6b`, by the start at 19:00:14 UTC. `asked` is `done`
with `took_ms` 299, and `orders_in_home` is true. There was no warning.

| | Before and after |
| --- | --- |
| Folders, places | 10, 911 |
| Documents, versions, operations | 27, 34, 173 |
| Sessions in the Trash | 297, in the ledger too, none of them kept |
| Reader in `ledger_use` | 8 |

### Who still names the old rows

Checked on 2026-12-24 in two ways: every statement in the code, and the tests of the
library with the ten old tables renamed and all old places and positions made wrong
right after the move. Only the way back and the tests' own look at the old rows failed.
**Nothing decides on the old rows any more, and nothing shows them.** A test has the list
of the files, so a statement in another one is noticed.

| Who | Old rows | After the move |
| --- | --- | --- |
| Folders, places, drafts, Trash (`store.rs`, `sqlite.rs`, `session_trash.rs`, `draft_documents*`, `workspace_documents.rs`) | All | Asks for the side first. The triggers refuse a write that does not |
| Agents (`agents.rs`, `agents/replacement.rs`) | Folder defaults | Takes them from the ledger, and otherwise refuses with `library_moved` |
| Copy of the catalog (`agents/home/copy.rs`) | Folder defaults of a replacement | Notes and repairs none. The library moves before the catalog, so none is left over |
| Start (`restore.rs`, `sqlite/startup`) | `sessions.folder_id`, `sessions.position` | Reads both and replaces them (`place_restored`, `arrange_sessions`) |
| The mark of the orders (`library/place.rs`) | One row of `workspace_item_order` | **In use.** It says that the ledger has the orders |
| The mark of the contents (`library_moved`) | Its row | **In use**, also by the triggers |
| The way back (`library/fence.rs`) | All | Replaces them by those of the ledger |
| Erasing old copies (`library/erase.rs`) | Drafts deleted for ever | Only when a person asks, see below |
| `store-copy` (`copy.rs`) | All | Refuses a main Store with the mark |
| Portolan (`sqlite.txt`, `postgres.txt`) | Names only | A list of the tables |
| Backups | The whole file | They need the Home too, see step 2 |
| Evals, usage, search, exports, tools | None | At most `sessions.trashed_at_ms` |

`sessions.trashed_at_ms`, `session_trashed_with`, `session_sidebar_detached` and
`session_draft_transfers` are not old rows. They belong to the sessions and go with them.

**Before the tables can go**, in this order:

1. The owner gives up the way back. From then on only a backup returns an earlier state.
2. Every backup set that can still be restored has the Home in it. Today the host also
   publishes a set without the Home when its copy fails, and reports the failure. The
   library cannot be restored from such a set: it is `lost`. The restore drill should
   refuse one, and compare the marks of both files.
3. No release that can be started here reads the old rows: the floor is at least that of
   the release without them, and the bootstrap release has it too.
4. Both marks have another place. Without its mark the library counts as `main`, and then
   as empty.
5. A new installation begins with an empty library in the ledger. Today it begins in the
   main Store. A Controller without a Home then has no library, so a Home is required,
   also with PostgreSQL.
6. The code goes: the `main_*` functions and the choice of the side, the import, the
   fence and the way back, the folder part of the catalog's copy, both columns in the
   start, and the names in `store-copy` and Portolan. Tests that compare both sides keep
   recorded answers instead.
7. One migration drops the triggers, the ten tables, `workspace_item_order` and
   `library_moved`. `sessions.folder_id` and `sessions.position` go with the sessions.
   Until then, a migration that builds `sessions` or one of the ten tables anew has to
   create their triggers again.

**Open: a draft deleted for ever keeps its old copy.** The ledger erases its text. The
old rows still have the text from before the move, and the triggers keep it there until
the tables go. Before the move, only backups had it. Erasing it cannot be undone, so the
owner decides. Until then nothing erases a copy: no start, no sweep and no later deletion.
Two commands are there for it, with `$M` as for the placement:

| Command | What it does |
| --- | --- |
| `$M deleted-drafts` | Counts, and changes nothing. `drafts` are those whose permanent deletion the ledger has recorded and that still have old rows, with their `documents`, `versions` and `trash_rows`. `restored` went back into a session. They were not deleted, and their old rows stay |
| `$M erase-deleted-drafts --drafts <n>` | Erases exactly those rows. `<n>` is the `drafts` that a person has seen. With any other number nothing is erased |

The erasing is one transaction of the main Store: the mark goes from `moved` to
`returned`, the rows go, and the mark is `moved` again. Nobody else sees the fence open,
and a process that ends in between has erased nothing. No other row changes, neither
does the ledger. The way back does not need the erased rows, because it takes everything
from the ledger. SQLite also overwrites the space of these rows. The text can remain in
free space that earlier changes of the draft left, in the write-ahead log until its next
checkpoint, and in backups until they expire.

- Verified-by: `test:components/server-runtime/src/server/library/tests/erase.rs::only_old_copies_of_deleted_drafts_are_erased`
- Verified-by: `test:components/server-runtime/src/server/library/tests/erase.rs::the_file_loses_the_text_and_no_other_row`
- Verified-by: `test:components/server-runtime/src/server/library/tests/erase.rs::a_killed_erasing_leaves_the_fence_closed_and_all_or_nothing`
- Verified-by: `test:components/server-runtime/src/server/library/tests/erase.rs::a_lost_library_erases_nothing`
- Verified-by: `test:components/store/src/store/library.rs::only_these_files_use_the_stored_library`

### After a restore of the library

**Restoring a backup.** Take the main Store and the Home from the same complete set. A
main Store from before the move with a ledger from after it is `lost`: nothing is
guessed, and the wish in it is refused. A set taken while a wish was `waiting` has that
wish too. Its first start refuses it, because the ledger comes from a backup, and the
one after it would move. Take the wish back first if that is not wanted.

- Verified-by: `test:components/server-runtime/src/server/library/tests/switch.rs::the_next_start_moves_what_was_asked_for_and_nothing_else_does`
- Verified-by: `test:components/server-runtime/src/server/library/tests/switch.rs::a_refused_move_holds_up_no_start`
- Verified-by: `test:components/server-runtime/src/server/library/tests/switch.rs::one_connection_is_enough_for_a_move_a_change_and_the_way_back`
- Verified-by: `test:components/server-runtime/src/server/library/tests.rs::nothing_moves_before_older_releases_are_refused`
- Verified-by: `test:components/server-runtime/src/server/library/tests/switch.rs::a_start_killed_at_any_step_is_followed_by_one_that_serves`
- Verified-by: `test:components/server-runtime/src/server/library/tests/switch.rs::a_failed_step_leaves_one_side_that_serves_this_start`
- Verified-by: `test:components/server-runtime/src/server/library/tests/switch.rs::the_rehearsal_finds_made_up_rows_equal`

## Switching the catalog

Later than the three, and not possible yet: no release has `CATALOG_MOVE` in
`WRITES`. Its number is still provisional, `N` below. How the catalog
is served is in `spec.md`, "Moving the catalog".

### Before `WRITES` may have the format

1. **A reader release.** It serves the catalog completely, and only then gives
   `CATALOG_MOVE` the number after `READER` and raises `READER` to it
   (see "Rollback floor" in `spec.md`). The other provisional formats do not have to
   be ready for that. The release must have the repair that waits for the owner's
   actor (`a_change_whose_caller_has_gone_reaches_the_copy`), because it is also the
   release that a rollback selects.
2. **Claude.** The catalog moves as a whole, with the Agents of Claude, and is not
   split. Its move waits for Stage 8.
3. **A restore.** The reader release must have the refusal of
   [After a restore](#after-a-restore), because a rollback selects it too.
4. **No alarm.** A copy that cannot be repaired, and a profile that does not follow its
   defaults, are only lines in the journal. Decided on 2026-12-24: it stays so.
5. **PostgreSQL.** The tests with a moved catalog pass there too (`postgres_*` in
   `catalog/tests/served.rs`).
6. **A new trial** of all rows on a private copy with the release that will move them
   (`real_rows_move_unchanged`). The number of rows changes with each release that
   brings Skills.

7. **A move that nothing can disturb.** Built: a generation for each move, a fence
   against deletions while one runs, and an end in one commit, both ways. Older releases
   lack this and read only `CATALOG`, 11. So the format of the move is `CATALOG_MOVE`:
   until a release reads and writes it, `--domain catalog --to home` is refused on every
   host.

Then, as for the placement: the reader release is activated and accepted, and only a
later one adds `N` to `WRITES`.

### Raising the floor

The steps and commands are those of the placement. The reader release must show
`readerSchema` `N` or more. The release to activate must show the same and `writerSchema`
`N`, and the floor is `N` afterwards. From then on no release that reads less than `N` can
run on this host, also if nothing ever moves.

### The move

**Preconditions**

1. The floor is `N`, and the release with `N` in `WRITES` serves. It has
   everything under [Before `WRITES` may have the format](#before-writes-may-have-the-format),
   also item 7.
2. The newest backup set is complete and younger than a day, with the main Store and
   the ledger in it.
3. Nobody edits Agents, routes, resources or defaults meanwhile, and no Agent is being
   replaced. An edit would wait and then succeed.
4. The last trial of item 6 above was equal in all rows and answers.

**Before**, with `$M` as for the placement:

| Read | Expected |
| --- | --- |
| `$M home-domains` | `floor` `N`, `N` in `writes`, catalog `main` with `may_move` true |
| The Agents in the app, one of each Provider | Keep name, model, tools and Skills |
| Journal of `matrix.service` since its start | No error that names the catalog |

**Command**

    $M home-domains --domain catalog --to home

On a copy of the live rows it took 10 ms. Whatever reads the catalog waits that long,
also the check before a prompt. No prompt is sent because of the move, and no session
starts. No restart is needed.

**After**

| Read | Expected |
| --- | --- |
| `$M home-domains` | catalog `home`, the others unchanged |
| `SELECT rows FROM core_catalog_moved` in the ledger, read-only | The number of all rows at the move |
| `SELECT count(*) FROM core_catalog_owed` | 0. During a change it can be 1 for a moment |
| `SELECT reader FROM ledger_use` | At least `N` |
| The comparison below | For each table two equal numbers, then `0` and `0` |
| The Agents in the app | As before |
| Journal of `matrix.service` | `a domain was moved`, with `took_ms`; no `the copy of the catalog is not up to date` |

The comparison only reads, and prints numbers but no contents. `S` is the file of the
main Store and `L` is `home.sqlite3` in the state directory of the Home:

    same() {  # main table, its columns, ledger table, its columns, filter
      sqlite3 -readonly "$S" "
        ATTACH 'file:$L?mode=ro' AS home; BEGIN;
        CREATE TEMP VIEW a AS SELECT $2 FROM main.$1;
        CREATE TEMP VIEW b AS SELECT $4 FROM home.$3 WHERE ${5:-1};
        SELECT '$1', (SELECT count(*) FROM a), (SELECT count(*) FROM b),
          (SELECT count(*) FROM (SELECT * FROM a EXCEPT SELECT * FROM b)),
          (SELECT count(*) FROM (SELECT * FROM b EXCEPT SELECT * FROM a));"
    }
    same agents owner_user_id,id,name,current_revision,archived,generation_key,slug,alias_of,model_override \
      core_catalog_agents owner,id,name,current_revision,archived,generation_key,slug,alias_of,model_override
    same agent_revisions owner_user_id,agent_id,revision,schema_version,payload \
      core_catalog_revisions owner,agent,revision,schema_version,payload
    for k in policy_profiles skills mcp_servers; do
      same $k owner_user_id,id,revision,schema_version,payload,digest,archived \
        core_catalog_resources owner,id,revision,schema_version,payload,digest,archived "kind='$k'"
      same agent_$k owner_user_id,agent_id,agent_revision,resource_id,resource_revision,constraints \
        core_catalog_links owner,agent,agent_revision,resource,resource_revision,constraints "kind='$k'"
    done
    same routes owner_user_id,id,role,class,schema_version,agent_ids,revision,pinned_revisions,overlay \
      core_catalog_routes owner,id,role,class,schema_version,agent_ids,revision,pinned_revisions,overlay
    same agent_replacements owner_user_id,operation_id,digest,receipt \
      core_catalog_replacements owner,operation,digest,receipt

Then change the name of an Agent that no session of Claude uses, change it back, and
compare again. Look once more after the next ordinary restart. No restart only for this.

**The way back**, at any time, with this release or the reader:

    $M home-domains --domain catalog --to main

It took 8 ms. It first settles what the ledger owes, then makes the tables equal to the
ledger, clears the ledger's rows and removes the mark. Expected: catalog `main`, no row
in `core_catalog_moved` and in the other `core_catalog_*` tables, and the Agents as they
were last. `ledger_use` and the floor stay at `N`.

**If it stops halfway.** Never edit a row, the mark or the copy by hand, and do not
restart in order to repair. The table of the placement holds for the answers of the
command. In addition:

| Seen | Meaning | Do |
| --- | --- | --- |
| `a change of the catalog is not finished; try again` on the way back | A change whose caller has gone was still running. Nothing changed | Repeat the command |
| `the main Store and the ledger make different catalogs` for one change | The copy differed. Nothing was written, and the next use repairs it | Repeat the change once. If it comes again, report it and take the catalog back |
| `the copy of the catalog is not up to date` in the journal | The repair failed. Each use tries again and is refused until it succeeds | Report the error beside it. Do not go back: that needs the repair too |
| `Session policy unavailable` at a prompt | The catalog could not be read. The prompt stays in the queue and is not sent by itself | Find the cause first. Then a person sends it |
| `unreadable` | The ledger cannot be read now. Everything that needs the catalog is refused | Wait and read the status again. If it stays, report the error of the journal |
| `lost` | The mark says moved, and the ledger has no catalog. The copy never answers for it | Stop. A person finds the ledger, see [After a restore](#after-a-restore) |
| `catalog_differs_after_restore` | The main Store and the ledger are from different times | See [After a restore](#after-a-restore) |

### After a restore

The main Store and the ledger can come from different times, even in one backup, which
copies the main Store first. The ledger commits every change first. In the same commit
it remembers the ID of the write and a digest of all rows of the owner after it, for the
last 256 writes of each owner (`core_catalog_past`). The main Store has the ID of the
last write it knows, in a row beside the mark of the move.

**The main Store is only older** if the ledger remembers that write with the digest of
the rows in the main Store. Then nothing in the catalog is lost by following the ledger,
and the start does so without a person. The digest alone would not do: rows can be equal
to an earlier state and still be newer. No session may be bound to an Agent that is
missing in the ledger or means something else there.

**Anything else is refused**: the ledger is older, a copy is older than all remembered
writes or from before the move, or one of them was changed by hand. Then there is no
Agent, no new session, no prompt and no edit, and nothing is repaired
(`home/restored.rs`). A prompt shows `catalog_differs_after_restore` and stays in the
queue. No later start and no choice sends it.

**What a restore of the main Store loses, as today.** Journal rows and approvals of
Portolan and the folder defaults of a replacement are in the main Store. The ledger has
them only until the main Store has committed them. An older main Store lacks those of
all later changes, although it gets the Agents back. They are gone with the restore.

`file_origin.rs` tells which file was restored, and from which backup. It does not
decide: it sees the ledger only once the Home opens, which is after the sessions are
restored, and it cannot see a copy that is put back before the next start.

If it was refused, `$M home-domains` shows a `difference` for the catalog:

| Field | Meaning |
| --- | --- |
| `files` | What `file_origin` found: `restored`, its cause, the backup and its time |
| `home.loses`, `main.loses` | What is gone if this side goes on: `agents` by name, `newer_revisions_of` an Agent, the number of `rows`, and `bound_sessions` whose Agent this side lacks or defines differently |
| `accept` | Stands for exactly these rows. The choice has to repeat it |

What to do:

1. If both sides lose something, restore both files from the same backup set and start
   again. That is always the safest choice.
2. If one side loses nothing, go on with it:
   `$M home-domains --domain catalog --to home --accept <accept>`, or `--to main`. With
   `main` the catalog is in the main Store afterwards and can move again later.
3. A side with `bound_sessions` above 0 is refused. Otherwise a session could start
   with another Agent or with other rights than it had.
4. Afterwards read the Agents, and send the waiting prompts by hand.

If the ledger is from before the move, the catalog is `lost`. The difference then only
has the number of rows in the main Store. First look for the right ledger. `--to main`
goes on with the copy, which can lack the very last change.

In a debug build the first of these tests needs more than 1.5 MB of stack; a test
thread has 2 MB. It is a deep call, not a recursion. A stack overflow there means
that a large future came back: `Box::pin` it.

- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored.rs::an_older_ledger_takes_no_agent_away`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored.rs::an_older_main_store_gets_the_newer_agents_back`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored.rs::an_edit_between_the_two_copies_of_a_backup_needs_no_person`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored.rs::a_copy_older_than_all_remembered_writes_asks_a_person`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored.rs::the_same_rows_at_a_later_time_are_not_taken_for_older`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored.rs::a_main_store_from_before_the_move_asks_a_person`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored.rs::an_agent_without_sessions_is_lost_only_by_choice`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored.rs::a_ledger_from_before_the_move_is_lost_until_a_person_chooses`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored.rs::both_files_from_one_backup_belong_together`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/launch.rs::a_session_whose_agent_the_restored_ledger_lacks_sends_nothing`

## Switching the pinned documents

Moved on the live host on 2026-12-24 at 20:19 UTC, with b7891cec7: 52 documents and 69
snapshots in 48 ms, without an error.

In a release with 10 (`PINS`) in `WRITES`, and only by the command. The steps are those
of [the placement](#switching-the-placement). How they are served is in `spec.md`, "Moving widgets and pinned documents".

**Before the release.** A release that reads 10 is accepted, and the bootstrap release
reads 10 as well. It must have the refusal after a restore, because a rollback selects
it. The activation raises the floor to 10. While the floor is lower, the command answers
`rollback_release_unverified` and nothing changes.

| Read | Before | After |
| --- | --- | --- |
| `$M home-domains` | `floor` 10, 10 in `writes`, pinned_documents `main` with `may_move` true | pinned_documents `home`, the others unchanged, no `difference` |
| Mark in the main Store: `agent_api_operations` with owner `matrix.moved` and operation `pins` | No row | `request_hash` is `moved` |
| `SELECT count(*) FROM core_pins_documents` in the ledger, read-only | No such table | As in `session_pinned_docs` |
| The pinned documents in the app | | As before, with their texts |

**Command**. There is [no way back](#built-and-what-a-release-does):

    $M home-domains --domain pinned_documents --to home

**If it says `pins_differ_after_restore`**, the main Store and the ledger are from
different times. Nothing is removed. Restore the two files of one backup set, or accept
the list that the status shows.

## Switching the first session

How a session moves is in `spec.md`, "Import, return and rollback". This is what must hold
before `matrix operator session-moves` moves the first one.

1. The release that serves, the rollback target and the bootstrap release all have the
   settled pause: `session_pause_reason` in the Hub and `pause_reason` in an actor. That is
   every release that contains commit c6af189b4. To check one:
   `git merge-base --is-ancestor c6af189b4 <commit of the release>`.
2. **Once one session has moved, nobody goes back to a release without that commit**, also
   not by hand and not for a short time. The floor does not refuse this: earlier releases read the format
   `SESSIONS` too. But when one of them writes the state of an actor, the reason of a pause
   is gone, and from then on an agent or an automation can resume a queue whose prompts may
   already have been sent. The reason does not come back with a later release.
3. If a release has to go anyway, choose one that contains the commit. If there is none, first
   bring every session back (`session-moves` to the main Store), and check that the status
   lists none with an actor.

## Slices

Smallest first. None changes behavior, and none touches a Provider, a worker or a
launch. Each records the answers of the old code first.

1. **Receipts**: every statement on `agent_api_operations` in one module, with the
   same recorded answers on both backends. Done.
2. **Experiments**: the decision of an assignment without SQL, compared with the
   transaction on both backends over 400 random sessions. Done.
3. **Projects**: one source for the placement that can say "lost"; no caller sees
   the difference yet (`src/project_placement/source.rs`). A lost placement
   allows nothing and refuses edits. The answers after random edits are as
   recorded. Done.
4. **Plugins**: every statement on the four journal tables in the two journal
   modules, except the purge guards and the Agent admission of other tracks. Done
   on `matrix/plugin-journal-modules`, which builds on the journal limit.
5. **Plugins**: transitions and fences as pure rules, compared over random
   journals. Done on the same branch. The guards that need two rows, such as a
   free slot, are still asked in SQL under the lock.
6. **Observed subagents**: a test on both backends shows that one entry per child
   answers what the purge asks (`store/subagent_events/purge_tests.rs`). The index
   itself comes with the new timeline. Today the primary key already answers the
   question, and a migration would write an entry for 80,000 rows at a start. The
   statements stay in the files of the purge until its owner changes them.

## Requests to other tracks

| Track | Request |
| --- | --- |
| Transcript | `subagent_events` share the worker's stream. The writer must take or discard them on purpose before it acknowledges. Needed: a second timeline per child with an index row |
| Library, Trash | The purge guards name `plugin_uninstall_operations` and `subagent_events` directly. They should ask one function of the owner |
| Catalog, Agents | `session_agents/advance.rs:55,209` reads the open uninstalls and locks the journal tables. It should ask a function of `plugin_operations.rs` |
| Session rules | Create command with fields for the debug pin and the Machine's experiment readiness. Read assignments only through `list_session_experiment_assignments` |
| Accounts, Machines | The Machine registry moves before the plugin slots. One function says whether a connection is current and its Machine not revoked. The native sign-in keeps the assignment in its create commit |
| Calls | Managed subagents take the lease, capacity and notice of calls |
| Catalog | Retention asks the plugin journal for the releases to keep, and must keep skipping its run on an error |

## Decided on 2026-12-23

- The limit of the install journal is fixed on its own branch, before any move.
- The upgrade view no longer counts resolved operations as unresolved.
- All rows of observed subagents are kept, and none are merged for now.
- No receipt is deleted. The import reports those without a session.

## Open points for the owner

1. The open uninstall on laptop needs the owner to resolve it.
2. Should a tool call be refused when the safety fence of an experiment cannot be
   read? Today it goes on.
