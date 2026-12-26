# Run Matrix on actors and retire the legacy Hub

## Context

**What "sunset" means here.** The legacy Hub (`src/core.rs`, `src/core/hub*.rs`
and its in-memory state) and all direct writes to the main Store go away.
Rust Core keeps the ledger, effects, resources, auth, the HTTP and WebSocket
edge and the Machine connections, as chg-zvd8v2 says. Everything else is an
actor, or an effect or a projection of one.

**Rules for the work.** Go fast and in parallel. A short interruption, such as
a Controller restart, is fine. A full outage is not. Wait only where the wait
protects data or accounts. The migration must never change how a Claude
account is used; that rule wins over speed (see [Claude accounts](#claude-accounts)).

**Where we are.** The Hub still runs everything except one shadow actor.

- `HubInner` (`src/core.rs:1677`) holds all sessions under one lock. Changes
  reach the main Store later, through a queue of `StoreWrite` messages
  (`src/core.rs:1311`).
- Outside `src/core`, about 700 calls in 120 files change Hub state, and about
  1,900 calls in 280 files only read it (counted by text search).
- Agent output is acknowledged to the Machine after the Hub has seen it, not
  after it is stored (`src/remote_runtime/highwaters.rs:831`). A crash in
  between can lose it.

**What exists to build on.** Branch `matrix/swarm-actor` (`9ed03aaf9`,
`51331618e`) runs several Pack components per Home, each with its own slot. It
has a delivery queue for messages, wakes and effect results, and a scheduler
that runs effects through registered handlers. `matrix/quota-hold-enforce` lets
quota holds decide dispatch. `matrix/durable-idle-dispatch` keeps accepted
prompts over a crash.

**What this replaces.** The open phases of
`docs/architecture/session-mutation-actor.md`. Its command table, timer
revisions and Trash scope rules stay valid as input.

[inventory.md](inventory.md) lists every table, setting, file, Hub field,
coordinator and loop with its target.

## Options & Trade-offs

**One session is one actor.** Queue, drafts, in-flight prompt, holds, notices,
wakeup, configuration and lineage change together today, in one transaction. As
one actor they still do. Moving them one by one would need a transaction over
two database files.

| Choice | Decision | Best alternative and why not |
| --- | --- | --- |
| Session rules | Take the existing rules out of the Hub into a pure Rust crate. The Hub calls it first; the actor calls the same crate later | Rewrite as a TypeScript Pack. That needs a second set of rules, a long comparison, and runs all sessions through one JavaScript thread: 160 ms p99 for 16 sessions against a budget of 50 ms |
| Way back | A rollback floor: every release that may run understands the ledger | Keep writing the old format all the time. It needs acknowledgements that wait for it, triggers, re-import and an emergency exporter, and each has its own crash cases |
| Transcript | Its own Core record in `home.sqlite3` | A second file with its own writer. The inbox design below also works there, so this stays the fallback if the shared writer is too slow |
| Several sessions at once | Reserve, decide, apply, led by one actor | One transaction over several actors. Simple in one file, impossible across Homes |

## Decision & Invariants

### Claude accounts

Matrix runs Claude Code only on Studio. What Anthropic can see must not change
because of this migration. "Claude" means every session, account and Plugin of
the Anthropic vendor, including `matrix-pi-anthropic`.

| Rule | How it is kept |
| --- | --- |
| Machine host, worker, Claude Plugin, launch and egress on Studio stay byte for byte the same | No stage deploys to Studio. The desired component and Plugin set for Studio is compared before and after each Controller release and must be equal, because a published automatic component reaches a connected Machine by itself (`docs/machine-component-convergence.md`) |
| Binary, arguments, environment, unit, instructions and tool schema stay the same | The Controller also supplies instructions and the MCP tool list. The check compares all fields of `PassthroughBaseline` (`components/machine/src/passthrough_policy/equivalence.rs`) for a Claude launch built by the old and the new Controller |
| Credentials stay where they are | The credential vault files are not moved or rewritten. No login, refresh or renewal is part of any stage |
| No uncertain Claude prompt is sent again | It ends as "unknown" and waits for the user |
| No new automatic traffic | No new prompt, probe, poll or keepalive. A handover, start or rollback sends nothing by itself and wakes no worker. The check starts old and new Controller against a fake Claude Machine with the same data and compares every command it receives; the new one may not send more |
| No higher concurrency per account | All current limits stay. The effect scheduler sends Claude prompts one at a time per account, in queue order, and never runs more turns per account than the recorded peak of today |
| Quota limits do not get looser | A limit on a Claude account keeps holding the whole account. Holds per model group (`quota-hold-enforce`) are only for Antigravity |
| Claude moves last | Transcript, sessions and account rows of Claude move only after every other provider has moved and works |
| Tests never use a live Claude account | Fakes, recordings or other providers only |

If a change on Studio is truly needed, it goes last and alone, after a passed
comparison of the running launch with the accepted one, and with its own
approval.

### Final shape

| Part | Holds | Writer |
| --- | --- | --- |
| `home.sqlite3` | Actors, Log, messages, wakes, effects, transcript, Core records | `HomeWriter` only |
| CAS | Sealed transcript, attachments, large drafts, widgets, artifacts | Core, bytes before references |
| `evals.sqlite` | Evals and usage facts | Evals projector |
| Memory | Session list, live output, sockets, Machine links | Rebuilt at start |

No database for views is needed. The states of all sessions are about 10 MB, so
the list and the work view are built in memory from committed state.

A **Core record** is a table in `home.sqlite3` that Rust writes without an
actor. It is allowed for the transcript, auth, accounts and their browsers,
Machines and their desired set, push endpoints, Home admission and session
ownership. Any other table may skip the actor only if no code takes a decision
from it that has an effect. So far these are the incidents and the translation
cache. Once such a decision appears, for example a retry or a hold because of an
incident, the table needs an actor.

A write of such a table beside other work may be given up after a bounded retry,
if the loss is counted. The exception is a row that is the only copy of something.
There the source is acknowledged only after the row is stored, and waits until
then. Today that is the incident of a broken usage event
(`usage_batch.rs::settle`).

### Actors

| Actor | Owns | Runs as |
| --- | --- | --- |
| `session:<id>` | Queue, draft index, in-flight prompt, holds, turn state, configuration, wakeup, widget index, lineage, work leases, reservation | Rust |
| `library` | Folders, order and place of top-level sessions, draft documents, Trash and purge operations. One per Home | Rust |
| `call:<id>`, `task:<id>` | Managed call; background command, subagent or browser job | Rust, taken from existing code |
| `doc:<id>`, `principal:<user>` | Widget bodies; preferences | Rust |
| `catalog`, `plugin:<machine>/<plugin>`, `agent:<id>`, `signal`, `experiment:<id>` | Models, routes, installs, agent definitions, incidents, experiments | Rust |
| `workflow:<id>` | A script, its agents, requests and events | Rust, taken from existing code |
| `quota:<account>`, `swarm:<id>`, `automation:<id>` | Policy and orchestration at a low rate | TypeScript Pack |
| Accounts, auth, Machines, Home admission | Credentials references, grants, identity, lanes | Core record |

The rule: extract rules that already work in Rust; use a Pack for policy that
changes often and for domains that are still empty. Managed calls are 29,000
lines of working Rust, so a rewrite would repeat the risk we avoid for sessions.

A **Rust actor** is a pure function in its own crate:
`apply(state, input, facts, now) → new state, reply, rows, messages, wakes,
effects`. The crate has no dependency on tokio, SQL, files, network or the Hub.
A structure check enforces that, so the Hub cannot return under a new name. The
actor runs behind `ActorPackExecutor`. Today every slot needs a workerd process
(`Slot` in `components/server-runtime/src/actor_runtime/mod.rs` on
`swarm-actor`); a slot becomes either a Pack pool or a Rust function. Both
commit through the same K1, K2 and K3.

#### Interface of a Rust slot

The rules crate knows nothing of the host. A small adapter in the Controller
implements `RustActor` for it, and `with_rust_actor` adds it to the Home:

| Part | Meaning |
| --- | --- |
| `COMPONENT`, `PREFIX` | The component's name, and how all its actors' names start. No other component can create or run an actor with such a name, and this one runs no other |
| `State`, `Command`, `Reply` | Its own types, stored and sent as JSON |
| `facts(db, call, input)` | Reads committed data the rules need besides their own state. It can be out of date when the turn commits |
| `apply(call, state, input, facts)` | Decides, without side effects. An error refuses the input and writes nothing |
| `Decision` | New state or none, reply, events, messages, wakes, effects, and Core rows |

- A turn takes the actor's lane, reads its state, decides beside the writer and
  commits like a Pack's turn. `call` holds the actor, scope, operation ID and the
  only clock.
- What must still be true at the commit is checked in the rows, which run inside
  it and can refuse the whole turn.
- `input` is either a command or something the queue delivered: a message, a
  wake, an effect's outcome or an undelivered message. A caller cannot claim to
  be the queue.
- The reply comes back from the first commit only. A repeated operation ID
  returns its receipt without a reply, and the caller reads the state.
- A state that cannot be read is an error, never an empty state. A panic counts
  as the input's own failure, so a bad message is parked and does not repeat.
- Only the Controller gives commands, to Rust actors and Packs. No HTTP route
  takes a turn.
- Effects run through the same handlers and rules as those of a Pack. A prompt
  is Class 3, goes out once and spaced, and passes the account gates.
- Delivery never waits for a Pack. Sessions, the other Rust actors and Packs have
  16 places each, and a place is free again as soon as its own turn is over.
  A free place goes to the actor whose first due entry was queued first, so new
  messages to others keep no wake and no retry out.
- Packs keep to their own names. A proposal of a Pack with a message to a Rust
  actor, or with an effect ID that Core builds, is refused before the commit
  (`actor_runtime/names.rs`).
- A session takes a message about work from the actor of that work only. The
  notices of a session speak for it, and for its watches of other sessions.
- Rust slots do not appear among the Pack components in the diagnostics, because
  they have no generations. They work while no Pack is deployed.

Not included until an actor needs them: Objects and resource leases in a
decision (rows can already hold Objects), and a stored reply.

Source: `components/server-runtime/src/actor_runtime/rust_actor.rs`.

- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/rust_actor.rs::a_command_answers_once_and_its_state_survives_a_restart`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/rust_actor.rs::a_refusal_a_panic_or_a_failed_row_writes_nothing`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/rust_actor.rs::an_unreadable_state_is_refused_and_kept`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/rust_actor.rs::names_decide_who_evaluates_an_actor`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/rust_actor.rs::a_message_that_panics_counts_as_failed_and_is_parked`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/rust_actor.rs::an_effect_of_a_rust_actor_runs_once_and_reports_back`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/rust_actor.rs::a_rust_actor_needs_no_pack`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/driver/apart.rs::packs_that_hang_delay_no_rust_actor`
- Verified-by: `test:components/store/src/actor_ledger/tests/delivery.rs::constant_messages_keep_no_wake_and_no_retry_out`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/driver/apart.rs::a_crash_while_delivering_loses_and_repeats_nothing`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/rust_actor.rs::a_pack_cannot_take_the_effect_id_of_a_rust_actor`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/rust_actor.rs::a_pack_sends_nothing_to_a_rust_actor`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/session_actor/leases.rs::only_the_work_itself_changes_its_lease`
- Verified-by: `test:components/server/src/server.rs::no_route_takes_a_turn`

Sessions therefore do not depend on workerd. Stop works in Core: it fences the
worker generation, stops the process and then tells the actor.

### Transcript and live output

Live numbers from Workshop, seven days to 2026-12-22, counted per minute:

| Measure | Value |
| --- | --- |
| Raw events per active minute | p50 92, p99 1,778, max 16,655 (about 278/s) |
| Stored rows per active minute | p50 19, p99 103, max 193 |
| Active sessions per minute | p50 3, p99 9, max 16 |
| Stored row size | average 5.7 KB, p99 94 KB, max 1.53 MB |
| Turns, dispatches | 2,386 and 2,971 in seven days; at most 7 dispatches per minute |

Benchmark on a scratch ledger. It is one run of a Bun script on a loaded host,
not the Rust host. Stage 1 repeated it there. Its figures and what is still open
are in req-ab5312:

| Step | p50 ms | p99 ms |
| --- | --- | --- |
| K1 commit with fsync, 4 / 32 / 128 KiB state | 0.43 / 0.46 / 1.15 | 6.5 / 3.7 / 7.1 |
| Append 1 / 20 / 200 rows of 1.2 KB | 0.26 / 0.80 / 2.91 | 4.1 / 7.2 / 8.8 |
| Append one 1.5 MB row | 5.8 | 156 |
| Whole turn through workerd, one / 16 at once | 2.05 / 10.5 | 13 / 160 |

**One writer.** One Core transcript writer owns the sequence number and the
reducer of each session. Machine output and rows from the session itself, such
as the user's prompt, both go through it. Two writers on one sequence are not
possible.

**What is stored.** Live deltas go to clients at once and never reach SQLite by
themselves. The reducer joins them into blocks, as today
(`components/store/src/persistence.rs:52-64`). A block is stored when it closes.
A block that stays open is saved at most once per second, and only its new part
is written, so a long block does not rewrite itself. Rows above 64 KiB go to the
CAS outside the writer.

**Restart.** The reducer keeps open text, open tools, anchors and freeze floors.
All four can be read back from the transcript: open parts, open tool rows of the
last turn, an anchor table and the lineage record. The writer loads them before
it accepts new output.

**Acknowledgement.** `D` is the last Machine sequence number of a worker epoch
whose effect is stored. One commit writes all changed rows and moves `D`.
The acknowledgement follows later on its own path and never blocks the frame
reader. New epochs start at 1, so their `D` has no gap. A worker that is already
running at the switch follows [Moving a transcript](#moving-a-transcript).

**Inbox.** Some Machine events need a decision: turn start and end, permission,
undelivered prompt, native ID, crash. Their commit also adds an inbox entry. The
owner of the session reads the inbox in order from its own cursor, and moves the
cursor with its state. This works the same for the Hub, which keeps the cursor
in the main Store, and for the actor. After a crash the owner continues at its
cursor, so nothing is lost or handled twice. The delivery queue alone would not
do, because it can deliver out of order after a failure.

**Worker buffer.** The worker keeps output until it is acknowledged, in a map
without a limit (`src/worker.rs:91`). It gets a limit of 64 MiB, of which 4 MiB
are reserved for turn and lifecycle events. At the limit the worker stops
reading from the provider until space is free. The limit is a launch option that
is off by default, and it is released only to Workshop and Attic. Studio keeps its
present worker and the Controller supports both.

**Sealing.** When a turn is over and newer rows exist, Core packs its rows into
one compressed Object and keeps an index row. A fork refers to the Objects of its
parent.

### The ledger

| Today | Change |
| --- | --- |
| The Log keeps a full state copy per revision for ever; messages, wakes, receipts and effects point to it with foreign keys (`components/store/src/actor_ledger/schema.sql`) | Keep the Log row and empty its state after 72 hours. Delete a row only when nothing points to it. Keys stay valid and an earlier release can still read the file |
| Object reference counts only grow (`ledger.rs`, `objects`) | Emptying a Log row releases its Objects. The newest row always keeps its own. The collector then waits seven days as today |
| A message to a deleted actor aborts the sender's commit ("recipient deleted") | The commit succeeds, and the sender gets an "undeliverable" message. The same happens to messages that wait when the actor is deleted |
| Reading, CAS work and commit share one lock; published Objects are read and written again | Reads and CAS work leave the lock. A published Object is only pinned |
| Two turns on one actor race and one fails | One lane per actor; user commands go first |
| WAL limit of 1,024 frames (4 MiB) pauses background work during a backup | 64 MiB, with checkpoints by size |

| Budget in the Rust host, with peak output and a running backup | Limit |
| --- | --- |
| Transitions | 20/s |
| User command, receive to commit | p50 10 ms, p99 50 ms |
| Output, receive to `D` | p99 1.5 s; no delay for live deltas |
| Session state | Target 8 KiB, limit 64 KiB; text above 4 KiB as an Object |

req-ab5304 keeps stream data off SQLite. Stage 1 adds the exact limit there:
closed blocks, and open blocks at most once per second, are history and may be
stored. Raw deltas and other stream payloads may not.

### Sending a prompt

1. The session turn stores the user row, sets the prompt in flight and proposes
   one effect. The client gets its receipt after this commit.
2. Core prepares the send. A refusal here is certainly not sent and goes back to
   the session with its reason.
3. Core commits `MayHaveSent` and writes the frame.
4. The worker's receipt settles the effect. Without a receipt the outcome is
   unknown. The user sees that and decides.

**Revocation.** An account has a generation and a send gate. Steps 2 and 3 hold
the gate shared: they check the generation in the commit and write the frame.
A revocation takes the gate alone, raises the generation and lets go. After that
no old send can start. Sends from before are known as open effects, and the
revocation reports success only when each has stopped or settled. Until accounts
move, the existing protected write does this job
(`src/remote_runtime/native_admission.rs:724-769`).

### Work across sessions

`library` reserves for one operation at a time in the whole Home, so there is no
lock order and no deadlock. A second one is refused at once with "in progress;
try again", as today; the first is decided at most 10 s after its start. Slow
work comes after the decision: a purge that waits for an
offline Machine blocks only its own members.

1. **Record.** `library` stores the operation, its member list and a deadline of
   10 s before it asks anyone.
2. **Reserve.** Each session answers yes or no. It says no if it works, holds a
   work lease or is reserved. The answer names its current children; a missing
   one is added to the stored list and asked too. A reserved session refuses new
   prompts with 409 and grants no lease.
3. **Decide.** All yes: one commit makes the operation final. A no, a deleted
   member or the deadline: one commit aborts it. Only `library` decides.
4. **Apply.** Members get the decision, repeated until each has confirmed or is
   deleted. The list shows the new state from the decision on.

**Work leases.** Before a task, call, subagent, workflow, swarm, automation run
or wakeup starts for a session, it takes a lease from that session. The lease
ends with the work. Trash and new work are therefore ordered by one actor. A
lease whose work was never created ends after its deadline. While sessions are
still in the main Store, a lease is a row that the `session_work` view also
reads.

An open swarm holds its coordinator's session this way, from before it opens
until it has closed (`swarms/hold.rs`). The workers' sessions are held by their
subagent rows. The start corrects the leases from the ledger, as a crash
can leave one and a restored main Store can lack one.

| Promise | Design |
| --- | --- |
| Trash keeps everything and accepts no work (req-6d2x7a) | Only a mark on the session. The idle worker hibernates |
| All or nothing, idle only (req-6d2x7b) | Reserve and decide |
| Cascade and its exceptions (req-6d2x7c), work follows a continuation (req-6d2x7r) | Rules in the session crate. Member list, root and Trash epoch are stored with the operation. Work of a replaced session moves first |
| Restore (req-6d2x7d) | An operation on the same members; refused while a purge holds them |
| Claimed deletion (req-6d2x7e) | `library` claims members by their exact Trash time, children first, and checks handoffs again after the claim. The Machine confirms the stop and stores the ID in its deletion journal. Only then is the session marked deleted |
| Never early (req-6d2x7f) | A wake at the owner's retention deadline; an unreadable preference means wait. After the mark, another wake at three days, or at a later Plugin deadline. Then the native conversation is purged under its fixed operation ID and the actor is removed. Objects keep seven days of grace |

Moving folders without their sessions, and undoing that, changes only `library`:
it owns the place of sessions and drafts. It is one commit.

**Moving a draft.** The source hides the row, and its timer waits. The target
stores the row together with its answer, or refuses; this is the decision, as in
a transfer with the Trash. Then the source gives its row away or shows it again,
and only after that the target lets its copy go: until then nobody can change or
send it, and its timer waits too. A target that is gone counts as a refusal. The
two copies are never visible together, and never free or due together. A step
that fails is repeated. After a crash a start asks the target; a draft that it
did not take returns to the source (`ActorCommands::settle_moves`).

**Title and options.** The actor has the title and what people chose for the
agent (`State::settings`). A choice is stored first. Then the Hub's copy shows it
and the worker hears of it, as for any session. Without the commit neither
happens. An option for which the worker must start again is refused while a turn
runs; if one begins between the commit and the restart, the client hears that
the choice counts from the next start. When the worker no longer offers a choice,
the actor corrects it only while it is still that choice. A title that Matrix
makes replaces only the title that it knew. The Hub writes neither column of the
main Store for such a session, and a start shows what the actor has. The
following stay where they are: the working directory, the last options that the
worker reported, the record for "Back", and the settings of a session for tools,
updates and a new context, which are settings of the Hub and no rows of it.

**Clear.** The transcript is emptied as before, by the main Store and the
transcript ledger. Before that the actor holds its queue under the ID of the
operation (`Clear`), and refuses it while it moves, is captured or is on its way
to the Trash. When the worker is replaced, or the Clear failed, the Hub says so
(`ClearOver`), and the queue goes on. The turn that the Clear discards ends in the
actor as it does in the Hub. If the actor cannot store the hold, nothing is
cleared. If nobody knows whether it did, nothing is cleared either, and the hold
is taken back. A start calls `Hub::settle_actor_clears` after it has restored the
Clears that the main Store committed: those end the hold when the ledger is empty,
and any other hold of an earlier process ends at once. One difference is intended:
a second Clear during the first is refused, where the Hub clears twice.

**Reload.** It needs no command of its own: the Supervisor replaces the worker as
before, and the actor hears of the end of the turn and of the start as from any
worker. An installed release (`begin_provider_reload`) tells the actor `Reloading`
in the same step in which the Hub shows the start, so nothing leaves for the old
worker.

**Fork and copy.** The new session is one of the Hub's, and the source only gives:
title and options as its actor stored them, and copies of its drafts. A draft that
is being steered or moved is left out. If the rows of the source cannot be read,
the fork ends with an error and can be repeated under its ID. Queue and pause stay
with the source. The archive of a lineage in the main Store takes its title from
there, but only for a transcript that is there too, so never for an actor's
session. An import refuses a session whose fork is still being set up.

**Timers of drafts.** A wake that was set too late, or whose time passed before the
process started, waits as in the Hub: until the Machine of its session is back, and
until the last timer of its account is 15 seconds away. Hub and actors share that
clock (`Hub::actor_timer`), so an account never sees two at once. A wake that waits
is a commit with a later time. While a Machine is away the actor looks again after
a tenth of the delay, at least one second and at most one minute. The wakeups that
an agent asks for (`__wake__`) are not part of this; they move with the leases.

**Handoff.** Choosing the context of the next prompt works as before; the choice is
a setting of the Hub, and the actor hears of it as a fact (`Context::Held`). A
message with links (`sessions.context_send` without a new agent) goes to the actor
first in its queue, without stopping a turn, under the ID `context-<operation>`. As
in the Hub it leaves at once if nothing holds the queue, and waits behind a pause. If the ledger refuses it, the receipt says `failed`, and
nothing was sent. If nobody knows, the receipt says `unknown`: only that message
may still leave, and a person looks at it before anything else does.

A message to a *new* agent brings the session back to the Hub first, and this is
meant to stay so until new sessions are actors themselves. "Changing the
context at an actor" has what follows then. The new session is one
of the Hub's, the old one ends as history or in the Trash, and it must be idle for
that anyway. So the queue goes over in the one transaction of the main Store that
exists today, and the way to take it back is the tested one. Moving the rows from
the ledger to the main Store in two steps would need a record on both sides for a
session that nobody uses afterwards. Once new sessions are actors, the rows move
like drafts between two actors. Until the session is back, the Hub refuses to
start the new agent, to move the queue in either direction and to take a handoff
back, before it makes or changes anything. An import therefore refuses a session
whose first message still waits for its new agent.

**Clicks in widgets.** A click in a widget of an actor's session is one prompt to
the actor, under the message ID that comes from the decision. A second click and
the recovery (`recover_pending_decisions`), which runs until the transcript shows
the prompt, give the same command again. The actor knows that ID also when its
prompt was removed, became a draft, is unconfirmed or is over, and then does
nothing. If the actor cannot be reached, the click stays recorded and the person
hears that it was not sent. The import must bring every message ID that the Hub
knew, or a click of the last 24 hours could be sent again. New messages of
widget apps stay retired, and those of an actor's session are not queued again by
their own endpoint, only by the recovery.

**Managed calls** use fixed operation IDs from the call ID for creating the
child, sending the prompt and telling the parent.

### Operation IDs

A client's `cmid` is unique only within one session, so the ledger key is
`user / session / cmid`. The commands that a session has already seen are part of
its state and move with it. API operations keep their digest and result when
their domain moves. Between Homes, each sender numbers its messages per
receiver. The receiver keeps the highest number without a gap, so removing
repeats does not depend on the 30 day limit.

### Reads

The Hub's read calls keep working: they return the last committed state from
memory, whoever owns the session. Session list, folders, open session and
`session_work` come from there. Transcript pages and search read the ledger and
its Objects. MCP uses the same functions. No read decides anything.

- **Stream** is memory only. The transcript is its stored form.
- **Evals** reads the ledger with a stored cursor instead of a queue that can
  drop facts. The ledger empties nothing the cursor has not passed. Facts from
  emptied input exist only in `evals.sqlite`, so it stays in the backup.
- **Zion relay** stays in Core. It has no durable state and may fail without
  stopping a turn.
- **Widgets** are `doc` actors, draft documents belong to `library`. The 24 KiB limit and "never
  executable" stay.

### Falcon as a second Home

Each Home has its own ledger, and a session belongs to the Home that created it.
Actor IDs do not carry the Home: the actor of a session is `session:<id>` in every
ledger, and its row names the Home only as its owner scope. A session ID is random and
checked against its own Home only, so two Homes can make the same one, although rarely.
Therefore:

- Whoever looks at more than one Home, such as a control plane or a list, names a
  session by its Home and its ID, never by the ID alone.
- A Home that takes a session from another one refuses an ID that it knows, also one
  whose session has gone back to the Hub or was deleted.
- No session moves between Homes yet. Before one does, the source keeps a lasting note
  of the Home that has it now, and the target goes on with the source's generation plus
  one, because the IDs of prompts and effects contain it. An uncertain prompt is settled
  first. That needs a new table and a format number of its own, and nothing in format 13.

An account belongs to one Home. Another Home may use it
only with a lease that carries the account generation and ends after ten
minutes without renewal. A stop is complete when the other Home has confirmed it
or its lease has ended. Without a lease the other Home parks work on that
account; its own accounts and sessions go on. Claude accounts get no lease for
other Homes. The client shows both lists together.

## Migration / Compatibility

### Rollback floor

The Controller activator already has what is needed. It rolls back by itself
when a candidate is not healthy, it checks that the rollback target would start,
and it keeps a reader floor for project environments
(`infra/machines/internal/matrixrelease/project_environments.go` in Columbus). A
floor is written only when the candidate, the running release and the rollback
target can all read the data. The Controller checks the floor before it writes.

The ledger gets the same kind of floor:

1. Release R can read and write everything of a stage, including the way back,
   but does not start using it.
2. After R is accepted, the next activation writes the floor. It can follow at
   once.
3. Only with the floor in place does the Controller store "in use" in the ledger.
   From then on every release obeys that mark, also after a rollback.

Rules that keep this true: the schema only grows; a new field or command is read
by one release before another writes it; the startup check also opens the ledger;
the NixOS bootstrap release is moved past the floor first.

Each format number says what the ledger holds. A release reads a number before
another release writes it. The numbers are in `components/store/src/ledger_format.rs`.

| Format | Constant | Means | Stage |
| --- | --- | --- | --- |
| 2 | `PREFERENCES` | Preferences are in the ledger | 10 |
| 3 | `PLACEMENT` | Project placement | 10 |
| 4 | `RECEIPTS` | Receipts of the Agent API | 10 |
| 5 | `EXPERIMENTS` | Definitions of the experiments. Their assignments stay with the sessions | 10 |
| 6 | `TRANSCRIPTS` | Transcripts of the sessions that moved | 6 |
| 7 | `LIBRARY` | Library: folders, places, draft documents, Trash | 7 |
| 8 | `LIBRARY_ORDERS` | Library: the two orders of the sidebar | 7 |
| 9 | `NOTIFICATIONS` | Notification deliveries | 10 |
| 10 | `PINS` | Pinned documents and their snapshots | 7 |
| 11 | `CATALOG` | Catalog, read only. No release writes it, see `CATALOG_MOVE` | 10 |
| 12 | `INCIDENTS` | Incidents | 10 |
| 13 | `SESSIONS` | Sessions are actors | 7 |
| 14 | `GUARD` | The storm guard holds and slows lanes; in use from the first attempt to move a session that this start could read | 7 |
| Provisional | `ACKNOWLEDGEMENTS` | Task acknowledgements | 9 |
| Provisional | `WORK` | Notices, watches, background commands, browsers, calls, approvals and workflows, in one move | 9 |
| Provisional | `WIDGETS` | Widgets | 10 |
| Provisional | `CATALOG_MOVE` | Catalog, with a generation for each move | 10 |

13 had a reader first, which runs the actors of sessions and moves none. The release
that writes it moves none by itself either: only `matrix operator session-moves` does,
and it answers `rollback_release_unverified` until the floor of the host is 14. That
floor also means that an unreadable ledger holds every session.

Reader N reads every format up to N, so a kind gets its number only when its reader
ships: the one after `READER`, which rises with it. Until then it has a provisional
number from `ledger_format::PROVISIONAL` up, which no release reads or writes. No
number is kept for a kind in advance: a format that can still change has only its name,
and a release never claims to read it. So no kind has to wait for another one. The
compiler refuses a release with a provisional number or a gap.

| Situation | Way back |
| --- | --- |
| A candidate does not start or is not healthy | The activator returns to the previous release, which knows the ledger. No person needed; exists today |
| A release fails later and restarts again and again | New in Stage 5: after five failed starts the host returns once to the last accepted release above the floor |
| One session makes the rules fail | That session stops with a clear error, Stop still works, others go on. Its last good states are kept for 72 hours |
| Something is wrong with the actor path for a group | Its sessions go back to the Hub (below). No release change |
| Both releases fail | A person selects a repair release, as today |
| The ledger is damaged | Restore from backup, as for the main Store today |

**What is lost:** from the first floor on, no release from before the ledger can
run on this data. That is the exact point after which going back that far needs
an export. No such export is built. The way back to the Hub ends when Stage 11
deletes the Hub.
Before that, agent advances are removed or have a path of the actor
("Before the Hub is deleted: agent advances").

### Moving a session

The ledger records `(session, owner, generation)`. No record means Hub. A
session can move when no turn runs and no effect is open. Queue and drafts move
with it. A running turn never moves; the session moves right after it.

1. The Hub holds new commands and empties its write queue. A fence row for the
   session goes into the main Store. Triggers refuse every write to what moves
   with a session while the fence exists, whoever writes. Every check that the
   session is idle reads after that.
2. Core loads the state from the fenced rows. It must equal the state in memory.
   If not, the fence is removed, the Hub goes on and the rollout stops.
3. One ledger commit creates the actor and sets the owner. **This decides.**
4. Held commands go to the actor.

After a crash the ledger tells who owns the session, and the fence is removed or
kept to match. The old row stays behind the fence until Stage 11, because other
tables still refer to it.

**Back to the Hub** has two phases:

1. The actor stops taking commands and waits until its open effects and
   deliveries are done. All accepted work is then in its state.
2. Core writes that state to the main Store in one transaction, with its
   revision, and reads it back. Only if it is equal does a ledger commit give the
   session to the Hub, with a new generation.

A crash before the last commit leaves the actor as owner, and the export is
repeated.

**Order.** One new session, then all new and idle sessions of that provider,
then the next provider. A clean check is enough to go on; there is no waiting
period. Claude is last. Sessions that take part in one Trash or draft move may
have different owners during this time. That works because Hub and actor run the
same rules. The Hub stores its reservation before it answers.

**Domains.** A domain moves as a whole: fence writes, check, import, compare,
one ledger commit. "Empty" is checked behind the fence. If rows exist, the
import runs. Every domain has a tested import, also those that are empty now.

Calls are the one exception. The owner of a call is decided when it is created
and never changes: old calls end in the main Store, new ones are actors. A
running call has a prompt whose outcome may be open, and an import could not
settle it. The reason and the return are in
"Moving calls, notices, watches, tasks and workflows".

### Moving a transcript

In Stage 6 the transcript of a session moves to the ledger while the Hub still
owns the session. The hard part is a worker that runs at that moment: the Hub
has acknowledged some of its events and the worker has dropped them, so the
ledger can never receive them. The move decides exactly where the Hub stops and
the writer starts.

**One path per session.** The ledger records, in the import commit, that the
transcript of a session has moved. No record means the Hub. Only the named path
stores and acknowledges the output, for all worker epochs of the session. The
worker is not restarted, asked or told anything.

**Which workers may move.** All of these hold:

- The Machine's broker sends the oldest unacknowledged event first after a
  reconnect (`replay_gate`, since 2026-11-24). Without it a normal reconnect
  looks like lost output. The release on each Machine is checked before the
  switch.
- The worker is idle: no turn or native cycle, no prompt on its way, no open
  permission, no running background work, not draining or crashed.
- This Controller process has projected at least one event of the epoch, so it
  knows `H`, the last event that the Hub projected. After a Controller restart
  `H` is unknown until the worker sends something. The Hub then keeps the
  worker. That costs nothing, because an idle worker produces no output.

A session without a worker can move at any time. Its next worker starts a new
epoch at 1 and needs no `H`.

**The moment.** Under the session's advance gate, which already orders its
prompts and its worker events:

1. Check the conditions again. New events and prompts wait at the gate.
2. Empty the Hub's write queue for this session. A failed write stops the move.
3. Import the rows, anchors, freeze floors and open rows. Compare count and
   digest with the main Store.
4. One ledger commit stores the import, the next sequence number, `D = H` with
   the reason `handover` for events 1 to `H`, and the record of the move. **This
   decides.**
5. Release the gate. The next event is `H + 1`. An event up to `H` that the
   worker sends again is acknowledged and not projected again.

A crash before step 4 leaves the Hub in charge, and the import is thrown away. A
crash after it continues from `D`. Large transcripts are copied before the gate
is taken; under the gate only the rows that changed since then are copied.

**A running turn** never moves and is never stopped or hurried. It ends on the
Hub's path, with its last event, and the session is checked again at the next
idle point. If the worker crashes during the turn, the Hub handles the crash and
the session can move when no worker is left. Decisions that the Hub took before
the move are finished. The import creates no inbox entries for old rows, so no
old turn end is handled twice.

**Going back** uses the same gate and the same idle condition. The writer commits
everything, so `D` is the last event it took. The rows since the move are written
to the main Store and compared, the Hub takes `D` as its `H`, and one ledger
commit gives the path back.

**Order.** New sessions first, then sessions without a worker, then idle workers;
Workshop before Attic, one provider after the other. Sessions of the Anthropic
vendor, including `matrix-pi-anthropic`, move last, in Stage 8, after every other
provider has moved and works. The same rules apply to them, and three more:

- One idle session moves first, and the Claude check compares every command that
  its Machine receives. The move itself must send none.
- No Claude worker is stopped, restarted or prompted to make it idle or to learn
  `H`. If the broker on Studio does not meet the first condition, its sessions wait;
  the broker is not updated for this.
- The worker on Studio keeps its output without a limit until it is acknowledged.
  Its acknowledgement now waits for the commit, so the switch alarms when `D`
  stays behind for more than a minute.

### Worker output of a moved session

Until Stage 7 the Hub still projects and numbers the events of a moved session.
Its rows go through the store queue as before, but into the ledger.

1. The Hub brackets the rows of one worker event with a begin and an end mark.
   The end mark names the event, or says that it was skipped and why.
2. The lane of the store writer (`store_writer/moved_lane.rs`) checks that the
   rows continue the stored position and commits them with the position. The same
   row again changes nothing. A gap or another row at a stored sequence is
   refused.
3. Their effects follow in one commit of the main Store, which also moves
   `sessions.next_seq` (`moved_rows`).
4. The Machine gets the acknowledgement after step 2. Nothing else acknowledges
   an event of a moved session, also not a repeated one.

**An event with a save of its own**, such as a returned prompt, a returned notice
or a login that ran out, ends in two steps. Its rows are stored first, then the
save is committed to the main Store, and only then does the ledger get the
position. After a crash in between the Machine sends the event again. Rows of
such an event can then be stored a second time under new sequences: a status, and
the note about the return, as after a crash today. The save itself recognises the
event by its worker epoch and sequence, so the prompt is neither queued twice nor
pulled back after it was sent again.

**A pause.** While the ledger takes no commits, projected rows wait in memory.
Before they reach a limit (1,024 events or 4 MiB of a session, 16 MiB of all), or
when one waits for 30 seconds, the session is paused. A store queue that is half
full counts as a limit too, because a row that it refuses is lost. It leaves further events
with the Machine: not projected, not acknowledged. So the Hub never has rows that
the ledger will not get. The same happens when the save of a returned prompt is
refused. The pause ends by itself:

1. A barrier of the session passes, so all that was projected is stored and
   applied.
2. The Controller sends `Frame::Replay` for this session. Its worker repeats what
   is not acknowledged. The request is repeated after 15 seconds, then less often,
   down to every four minutes. With a new connection it goes out at once and the
   waits begin anew, so a loss is told about 30 seconds after it at the latest.
3. The missed events were taken. The session goes on under the usual rules, one
   after the other when several come back.

A Machine from before that request ignores it and repeats the events with its next
connection. The Controller never forces one. During the pause no prompt leaves
the queue, and the session shows the reason: output cannot be stored, or the
Machine has yet to repeat it. A cancel still reaches the worker. The session can
be deleted, but not trashed or copied.

**A worker that ends during a pause.** When its agent ends, the worker stays until
all its events are acknowledged, and it still answers the request, so nothing is
lost. The events are gone only with its process: killed, out of memory, a reboot,
a stop by the service manager after its deadline, or replaced. The Controller
requests them at least once before it gives up:

| The Machine reports | The Controller |
| --- | --- |
| The same worker, running, ended or crashed | Waits and asks again. When its process is gone, the answer to the request says so; an older Machine says it with the next connection |
| The session without a worker, still starting | Waits: after its own restart the Machine gives a worker 45 seconds to come back |
| The session without a worker, ended or crashed; another worker; or hibernated | Gives up after one request that brought nothing, when the next one is due |
| Not the session | Gives up after three such requests in a row |

It then writes one line into the transcript, that output is lost and that the last
turn may have finished or not, and sets the session to interrupted. So the queue
waits for a person, also when another worker is there and idle. The prompt whose
end was lost is never sent again. An event that comes after all is still taken.
During a pause or a hold the Controller neither hibernates the worker nor replaces
it for an update or a new login. Its pins count as unknown, so whatever looks for
an idle worker passes it by and does not try again and again. A person who asks
gets the reason. A new login reaches the worker with its next prompt. A reset by a
person still stops it.

**A restart of the Controller during a pause.** `session_output_pause:<id>` in
`settings` names the workers with missed events, each with the first one. It is
written when the pause begins, or misses another worker. The start restores the
pause from it, so the session sends nothing, and the rules above end it: a worker
that lives says how far it is and repeats everything, and a loss is told. When
the worker is gone nobody knows what came after the first missed event, so the
line is written even if the ledger has that one. It can be wrong in one case: the
Controller crashes after a pause ended and before the mark is removed, and the
worker is gone by the next start. The mark goes only after a
barrier of the session, so the line or the missing rows are stored first; after
that the queue goes on. After a crash in between the line is not written again.
While the history cannot be read, the events stay with the Machine as well, and
they are requested once it is there. No connection is closed for them.
The mark is in the main Store and goes past the waiting rows. When that fails together with the ledger, or the
Controller crashes before the mark is committed, a loss is not told.

A burst may hold up the connection for about two seconds before its session is
paused, so that a ledger that works never causes a pause in practice.

**A hold** is for a fault. A session is held when an event is missing that nobody
left out, a row does not fit, a projection stops in the middle, or the queue loses
a write. It then takes no output, starts no worker and sends nothing; its queue
and drafts stay. The Hub may show rows that are stored nowhere. So nothing ends
the hold but a start of the Controller, which reads the session from the ledger
again. If the event is still missing, the session is held again. The limits of the
lane (8,192 writes, 16 MiB, 64 MiB of all) are above those of the pause, and
reaching them is a fault as well. Sessions in the main Store, and the Machine's
connection, are not affected in any of these cases.

**Ending a hold without a start** was examined and is not built. The Hub's copy
would have to be replaced by one from the ledger. Besides the log, these depend on
events that were projected and dropped:

| In memory | Rebuilt from | Safe |
| --- | --- | --- |
| Log, `next_seq`, positions, context and history marks | Ledger, as at a start | Yes |
| Status, `active_turn_id`, `turn_completion_latched` | Snapshot of the live worker | Only when it is current. It can be ahead of the events that come again, as after any new connection |
| `in_flight` and its epoch, `dispatch_pending` | Nothing. A start clears them, because its dispatcher and connection are new | No. The old dispatcher may still have the prompt between "saved as left" and "sent" |
| Pending and attempted commands of the connection (`pending`, `attempted_sends`, `sent`) | Nothing. A lost connection turns the unresolved ones into drafts | No. The session's own would have to be fenced while the connection lives |
| Prompts on their way (`in_flight_prompts`) | `session_in_flight_prompts:*` | Yes, but its dispatch epoch belongs to this start of the Controller. After a rebuild an old epoch could match a new dispatch |
| Expected echo (`pending_echoes`, `active_echo`, `dispatched_origins`) | `prompt_dispatches` has the origin, but not how many blocks have come | Partly. An echo cut in the middle would be shown as unverified |
| Queue and drafts | `sessions`, if the last write was taken | No. A write refused at the hold is only in memory: an edit or a withdrawal by the owner could be undone |
| Steering, claims of notices, wakeup, Clear and fork in progress | Partly, in several tables | No |

The three rows about dispatch decide it. A second dispatch is excluded only if the
dispatcher, the connection's commands and the queue are fenced together for one
session, and that is what a start of the Controller does for all. The causes do
not justify it either: a missing event is missing after the recovery too, and the
others are faults in the program. So a hold stays until the next start. In Stage
7 the Session actor keeps this state in the ledger, and the question ends there.

**Trash, deletion, fork and Clear** come after the rows. Trash and fork wait for
a barrier of the session and compare its position with the ledger. They are
refused when that fails. The write of a Clear, and the freeze of a prefix that a
fork reads, wait in the lane behind the rows and are refused after 10 seconds. A
deletion waits there without a limit; that of a held session is refused. A
barrier for other sessions does not wait for the ledger (`store_barrier_for`).

**A new fork** needs its rows in both databases. The ledger freezes them before
the freeze is answered, and holds them for the fork before the main Store records
it. When a fork ends, the main Store forgets it first and then the ledger lets the
rows go. So a crash can leave only a hold without a fork. Each start removes those,
and so does the daily purge; a hold with a recorded fork stays. A fork of a fork
gets a hold of its own on every session above it. The old copy of the rows is
never archived.

**A Clear** commits in the main Store, which notes in the same commit where the new
conversation begins (`transcript_ledger:clear:<id>` in `settings`). Then the ledger
clears, the note goes, and only then is the Clear answered. From the note on, no
reader sees a row from before it. Until the answer the session waits as in any
Clear: no prompt leaves, and fork, copy and Trash are refused, also after a restart,
which finishes the Clear first. Repeating a step changes nothing. What the old
worker says until the Hub has cleared its own copy counts as taken, but gets no row.
After a restart its worker epoch is recognized, so what it left unread at the
Machine does not come back. If the Controller stopped before that worker was
replaced, the next prompt that leaves the queue replaces it, in the main Store as
well, with the admission of any start; nothing else starts one. What the owner
wrote since the Clear goes out by the usual rules.

If the Hub and the ledger disagree about a Clear, or its outcome is unknown, the
session is held. After a restore of the main Store alone to a time before a Clear,
the transcript stays cleared, although the main Store again names the old native
conversation.

**A notice that comes back** is given back to the queue only if no echo of it is
known. The release waits in the lane behind all earlier rows, so an echo before
it is applied first. A row behind it is not stored before the release is
committed, also when the queue has to try the release again. So no echo falls
between the read of the ledger and that commit.

**After a restore of the main Store alone** the ledger is ahead. The start
applies the missing rows without any notification, because the owner may have
heard of them before. This holds for as long as `restored_since(main)` differs
from the epoch that the session has dealt with (`transcript_ledger:restore:*` in
`settings`, written in the commit that moves `next_seq`). Without an observation
the main Store counts as restored. Rows from after that start notify as usual.
An unmarked copy of the main Store that is taken and put back within one run of the
Controller is not noticed. When the ledger alone is older, the session is held.
When both are restored, a
Machine may send an event again whose acknowledgement was lost before the
restore. Nothing tells it from a new one, so its notification can come twice. That is
accepted.

**At start** the store writer runs before the Home opens the ledger. Rows wait
in memory until then. A cold session learns the positions of its workers together
with its history.

- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::a_failing_ledger_stops_the_moved_session_and_no_other`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::what_a_crash_lost_comes_again_once`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::a_return_that_comes_again_does_not_touch_the_second_dispatch`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::a_held_session_sends_nothing_and_starts_nothing`
- Verified-by: `test:src/remote_runtime/moved_output_tests.rs::a_gap_holds_the_session_and_skips_nothing`
- Verified-by: `test:src/remote_runtime/moved_output_tests.rs::output_that_cannot_be_stored_stays_with_the_machine`
- Verified-by: `test:src/remote_runtime/moved_output_tests.rs::a_full_store_queue_loses_no_row`
- Verified-by: `test:src/remote_runtime/moved_output_tests.rs::output_lost_with_its_worker_is_told_and_no_prompt_leaves_by_itself`
- Verified-by: `test:src/remote_runtime/moved_output_tests.rs::a_worker_that_may_have_its_events_is_not_given_up`
- Verified-by: `test:src/remote_runtime/moved_output_tests.rs::a_new_connection_asks_at_once_and_soon_tells_a_loss`
- Verified-by: `test:src/remote_runtime/moved_output_tests.rs::no_idle_worker_is_put_to_sleep_during_a_pause`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::the_output_of_an_agent_that_ended_in_an_outage_is_requested`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::output_lost_with_its_worker_is_told_once_and_the_queue_waits`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::output_lost_with_its_worker_is_told_without_a_new_connection`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::nothing_stops_the_worker_of_a_paused_session_or_keeps_trying`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::output_lost_during_a_restart_is_told_once`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::a_pause_goes_on_after_a_restart_and_ends_with_the_output`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::a_pause_waits_for_the_history_and_ends_with_the_output`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::a_pause_waits_for_the_history_and_then_tells_the_loss`
- Verified-by: `test:src/remote_runtime/moved_output_tests.rs::a_pause_that_comes_back_is_told_once_and_needs_a_missing_event`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::an_outage_longer_than_the_limits_ends_by_itself`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::an_older_machine_sends_the_missed_output_when_it_connects`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::a_prompt_returned_in_an_outage_is_sent_once_after_it`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::a_dropped_replay_request_is_repeated`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::nothing_ends_or_copies_a_session_before_its_rows_are_applied`
- Verified-by: `test:components/server-runtime/src/server/background_jobs/store_writer/moved_lane_tests.rs::a_notice_is_given_back_only_after_the_rows_before_it`
- Verified-by: `test:components/server-runtime/src/server/background_jobs/store_writer/moved_lane_tests.rs::a_row_waits_for_the_release_before_it`
- Verified-by: `test:components/server-runtime/src/server/moved_rows_tests.rs::after_a_restore_the_missing_rows_notify_nobody`
- Verified-by: `test:components/store/src/transcript/tests/forks.rs::a_fork_and_a_fork_of_it_keep_their_rows_over_a_clear_and_a_deletion`
- Verified-by: `test:components/store/src/transcript/tests/forks.rs::a_crash_before_the_fork_is_recorded_leaves_nothing`
- Verified-by: `test:components/store/src/transcript/tests/forks.rs::a_crash_after_a_fork_is_forgotten_leaves_nothing`
- Verified-by: `test:components/store/src/transcript/tests/forks.rs::a_fork_needs_frozen_rows_and_no_clear_on_its_way`
- Verified-by: `test:components/store/src/transcript/tests/forks.rs::a_clear_hides_the_rows_at_once_and_can_be_repeated`
- Verified-by: `test:components/store/src/transcript/tests/forks.rs::whatever_ends_a_fork_gives_its_rows_up`
- Verified-by: `test:components/server-runtime/src/server/background_jobs/store_writer/moved_lane_tests.rs::a_fork_waits_until_the_ledger_has_frozen_its_rows`
- Verified-by: `test:components/server-runtime/src/server/background_jobs/store_writer/moved_lane_tests.rs::a_clear_is_answered_when_the_ledger_has_cleared_too`
- Verified-by: `test:components/server-runtime/src/server/background_jobs/store_writer/moved_lane_tests.rs::a_start_finishes_a_clear_that_the_main_store_noted`
- Verified-by: `test:components/server-runtime/src/server/background_jobs/store_writer/moved_lane_tests.rs::a_clear_that_the_main_store_refused_changes_nothing`
- Verified-by: `test:components/server-runtime/src/server/background_jobs/store_writer/moved_lane_tests.rs::a_clear_that_the_hub_did_not_follow_holds_the_session`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::a_clear_waits_for_the_ledger_and_shows_nothing_old`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::a_clear_goes_on_after_restarts`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::a_worker_of_a_cleared_conversation_adds_nothing_after_a_restart`

#### A message is queued when it is stored

The Hub changes its queue first and saves it then. Until the save is stored, the
app and the API see the rows that are stored, without a receipt for the new
message, edit or removal. The queue value has `"saving": true` in that time. The
app shows the message as "sending" from the moment it is sent, and while it reads
`saving` it does not call the message unconfirmed after 60 seconds. An app that
does not know the field keeps that deadline and may put the text into a draft in a
long outage. A Controller that does not send the field gives the old behavior.
This holds for sessions in the main Store and in the ledger.

| What the store writer says of a save | What the Hub does |
| --- | --- |
| Stored | It shows the rows, sends the receipts, and lets the prompts leave that waited |
| Refused for good | It takes the new messages out of the queue and saves the rest. The person gets the text back as unsent, with the reason. An edited row gets its stored text back, and the person is told and keeps the edit |
| Nothing, or an attempt ended without an answer | Not a failure. It saves the same rows again after 250 ms, and later up to every 15 seconds |

A message is called unsent only when no save that has it can be in the Store: a
restart must not send what was called unsent. The Controller never sends a refused
message by itself. The person sends it again under the same ID.

A prompt goes to the dispatcher only after its own row or its handoff copy is
stored. The same ID again gets the state of the first one, also when that one was
sent, or when the person removed it: `session_removed_prompts:<id>` in `settings`
keeps the last 64 removed IDs of a session.

A crash before the save is stored loses the message in the Controller. The app has
no receipt for it, so it still has the text and sends it again when it connects,
as it does today. During a pending Clear or a pause of the ledger, saves of a moved
session wait behind its rows, so its messages are "sending" for that long.

A batch of the store writer that holds such a save takes only the writes that are
there already. Before, output of other sessions could hold a batch open for up to
256 writes.

The Session actor needs none of this: one turn commits its rows and the effect that
sends the prompt, and a repeated request is answered from the stored state.

- Verified-by: `test:src/core/stored_queue_tests.rs::a_message_shows_as_queued_when_it_is_stored`
- Verified-by: `test:src/core/stored_queue_tests.rs::no_prompt_leaves_before_it_is_stored`
- Verified-by: `test:src/core/stored_queue_tests.rs::an_unknown_result_is_no_failure_and_the_rows_are_saved_again`
- Verified-by: `test:src/core/stored_queue_tests.rs::a_message_is_not_told_as_unsent_while_a_restart_could_send_it`
- Verified-by: `test:src/core/stored_queue_tests.rs::the_same_id_again_gets_the_state_of_the_first`
- Verified-by: `test:src/core/stored_queue_tests.rs::a_refused_edit_is_told_and_the_message_stays`
- Verified-by: `test:src/core/stored_queue_tests.rs::a_message_that_the_app_removed_is_not_queued_again`
- Verified-by: `test:src/core/stored_queue_tests.rs::edits_and_removals_show_when_they_are_stored`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/stored_rows.rs::a_message_that_the_store_refuses_is_told_as_unsent_and_never_leaves`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests/stored_rows.rs::a_message_does_not_wait_for_a_gap_in_the_output_of_others`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_session.rs::a_crash_during_a_pending_clear_neither_hides_nor_repeats_a_message`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/session_actor.rs::a_repeated_request_is_answered_and_not_done_again`

### The Session actor

Design of Stage 7. The [slices](#slices) that exist run in tests only. Numbers
are from the live database of 2026-12-23. What was decided for it is under
[Decisions](#decisions-on-the-session-actor).

**All of it is a Rust slot, none of it a Pack.** Every prompt, turn end and
queue edit goes through it, its rules exist in Rust, and its mistakes can send a
prompt twice. Policy that changes often stays outside as a Pack (quota, swarm,
workflow, automation, Supervisor). A Pack can ask a session for something, and
the session decides.

#### State and rows

The actor's state is what a decision needs. Text and lists that grow are Core
rows of the domain `session`, written in the commit of the same turn. The state
is copied into the history at each turn, and today drafts alone reach 460 KB in
one session.

| Place | Content |
| --- | --- |
| State, target 8 KiB, limit 64 KiB | One field per rule family; identity (Provider, account, Machine, pins); order and kind of queue and draft items, without text; the prompt in flight; holds; timers with their generation; open operations (Clear, fork, handoff, reservation); clear generation; an optional `supervisor`, always empty for now |
| `core_session_owners` | Session, `hub` or `actor`, generation. No row means Hub |
| `core_session_items` | Text and attachments of a queue item, draft or notice. A large one is an Object |
| `core_session_prompts` | One row per dispatch: `cmid`, origin, effect, turn, outcome. It replaces `prompt_dispatches`. Named by the epoch and by the count of moves to the actor, because the Hub's epoch starts again with each process |
| `core_session_commands` | A client's `cmid` or request ID and its result, for the life of the session |
| `core_session_leases`, `core_session_notices` | Leases, and the state of each notice and round |
| `core_session_details` | Option lists of the agent, usage and other values that no rule reads |

Not in the actor: the worker's live state, background work, last activity and
memory pressure. The Controller observes them and passes them in with a command.
A start of the Controller writes nothing for an idle session.

#### Commands

A repeated operation ID changes nothing. The ledger keeps IDs per user, not per
actor, and forgets them after 30 days. So every ID starts with
`session/<id>/`, and what must never happen twice is also refused by a row.

| Command | Operation ID after the prefix |
| --- | --- |
| Send, steer, interrupt, edit, reorder, hold, cancel, answer a question | `client/<command>/<cmid>`: one message ID can name a draft and then a prompt. Without one `request/<new ID>` |
| Prompt of the superagent | `client/<cmid>` |
| Rename, configure, clear, fork, handoff | `request/<ID>`; a Controller-made ID if the client has none |
| Decision of the transcript | `inbox/<source>` |
| Observation of a worker | `worker/<epoch>/<number>` |
| The queue may go on: account released, memory free, worker ready | `drain/<boot>/<number>` |
| Reserve and release of `library` | `reserve/<operation>`, `release/<operation>` |
| Leases, notices and rounds | [Work leases, notices and rounds](#work-leases-notices-and-rounds) |

#### Effects

| Effect | Class | After an uncertain result |
| --- | --- | --- |
| `prompt`, also for a steer or an interrupt that carries a message | 3 | Never repeated. The session shows it as unconfirmed |
| `cancel` of a turn, answer to a permission | 3 | Not repeated. The next observation of the worker shows the result |
| `worker.start`, `worker.stop`, `configure`, native fork | 2 | Ask the Machine for its receipt |
| Transcript operations: clear, freeze for a fork | 1 | Repeated with the same ID |

**A prompt is proposed only when it can leave now.** The drain command carries
what the Controller sees (worker ready, account admitted, memory). The rules
decide, move the item from the queue to "in flight" and propose the effect. A
queue item is never an open effect, so the owner can edit and cancel it, and
waiting costs nothing. The handler then:

1. Checks the account, the Trash mark and the context again. A refusal is
   `NotApplied`: the item goes back to the front, and only a new drain command
   tries again.
2. Arms the echo in the transcript (`HubChange::Dispatch`) and waits until that
   is durable.
3. Writes the frame through the protected write of today (`reserve_for_write`),
   with its account gate.
4. Settles on the worker's `CommandAck`: accepted is applied, refused is not
   applied and withdraws the echo. No answer is unknown.

**The lane** (`actor_runtime/session_lane.rs`) stands between the ledger and the
handler:

- One prompt at a time for each session. Hub and actor sessions together have
  the 32 places of today. The pause between the prompts of Packs does not apply.
- It offers a prompt to the handler once. What it does not offer, or what the
  handler refuses, is "not applied", and only a new `Drain` proposes it again.
  This includes every unsent prompt from before a start of the Controller, so a
  start sends nothing by itself.
- After a refusal it does not ask the handler again for two seconds, for that
  session. If the account refused, this holds for all sessions of the account.
  Two seconds is the tick of session maintenance, which retries today. Only one
  thing is slower than today: somebody who presses "send now" within two seconds
  after a refusal waits for the next tick.
- It refuses every provider of the vendor Anthropic, and a session that the
  handler does not know.
- At a stop it offers nothing more. A prompt that waits for a place is not
  claimed and stays unsent. One that is claimed but not yet with the handler is
  "not applied". What the handler already has gets five seconds to end with its
  real outcome, the time after which the Hub's stop reports its dispatcher as
  late. The rest is cut and stays uncertain. The Home's stop waits for this
  before its ledger closes, while the Machines are still connected.

**An unconfirmed prompt** holds the queue. Three things end that: its echo or
turn in the transcript (it was sent), the worker's `PromptUndelivered` (it was
not, and goes back to the queue as today), or a full report of the Machine
without a trace of it (it becomes a draft, and the owner decides). Nothing else
releases it, and no timer sends.

#### Order with the transcript

The transcript writer and the actor commit on their own, in the same ledger.

- The row comes first. A turn end is stored, then the actor reads it from the
  inbox. The turn that takes a decision also marks it consumed
  (`transcript::sqlite::consume` in the turn's rows), so both happen or neither.
- One reader for each session takes the inbox in order. A failing entry stops
  its session and no other.
- An entry from before the last start is marked as such. It completes the turn
  it names, but starts nothing: the queue goes on after the usual reconciliation
  with the worker, one head per session.
- The user's text enters the transcript through the worker's echo, as today. The
  actor writes no row of its own for it.

#### Who decides while both exist

`core_session_owners` decides, and only the commit that moves a session changes
it. The Controller loads it at start and routes each command under the lane of
the session.

| Question | Hub session | Actor session |
| --- | --- | --- |
| Queue, turn, configuration, Clear | Hub under its lock | Actor |
| Trash, restore, purge of a mixed group | Its member interface | The same calls as commands; `library` asks each owner |
| Leases | `session_work` | `core_session_leases`. A call in the main Store takes its lease first |
| Handoff between owners | The source gives the items away in one commit under a fixed ID, then the target takes them. A crash in between leaves them with the operation, not in both queues | The same |
| Account hold, spacing, memory | Controller | Controller, the same code |
| Reads: list, open, search | Hub memory | A copy in Hub memory, filled from committed state. The Hub refuses to change it |

The last point needs a check for every place in the Hub that changes a session.
`tools/session-mutation-inventory.json` lists them. A test asserts that each one
refuses a session that is not the Hub's, and the triggers in the main Store
refuse the write if one is missed.

#### Import, return and rollback

**One way in.** A new session is created as today, in the main Store, together
with its experiment assignment and the row that other tables refer to. It moves
before its first prompt. So new and old sessions use the same import. If the
Controller stops in between, it is an ordinary Hub session. What replaces this is
under [Sessions that begin at an actor](#sessions-that-begin-at-an-actor).

1. Its transcript is in the ledger already (`TRANSCRIPTS`).
2. No turn, no open effect, no unconfirmed prompt, no open operation and no
   reservation. No row in `session_work` either, which also lists watches and
   unsettled notices: work that began under the Hub ends under the Hub. Only
   the session's own scheduled wakeup moves with it.
3. Fence, idle check, load and comparison as in
   [Moving a session](#moving-a-session). A settings key or value that the import
   does not know refuses this session.
4. One commit writes the state, the rows, the owner, and hands the inbox to the
   actor (`transcript::sqlite::transfer`).

Moving creates no effect and no message. An overdue timer becomes a wake and
follows the rules for a timer found late.

**The fence** is the mark that also tells the start which sessions to leave out
(`session_marks.rs`), so the two cannot disagree. The first move creates the triggers
(`session_fence.rs`), which stay and bind older releases as well.

| Refused while the mark is there | Goes on |
| --- | --- |
| A changed queue, draft list, title or option in `sessions` | Status, folder, Trash, workspace, usage, Provider release of the session |
| The deletion of its row | Transcript, and the evidence of prompts in `prompt_dispatches` |
| A new or changed row in `session_draft_transfers` and `scheduled_wakeups` | Their deletion: all were settled before the move |
| New work: a call, approval, command, subagent, swarm, workflow or workflow agent that names the session in any part. A watch without a lease | What is there: it can change, end, be told and go |
| | Settings. The Hub still notes how a worker stopped; the way back writes them from the actor's state |

- Only the transaction that writes the rows anew, or removes the session, passes. It
  takes the mark away and puts it back before it commits, so nobody else sees the
  session without one.
- The refusal of new work holds until calls, tasks and workflows are written to the
  ledger. Commands and watches start with a lease of the actor. Until then they are in the main Store, and at their end the
  Hub's queue would refuse to tell a session that is with an actor. So nothing begins.
  Whoever asks hears `session_has_moved` before anything has started. A watch that
  the actor refuses is refused after its prompt was queued, and the answer says that no
  notice will come. A handoff leaves such a watch where it is and tries again. A lease for a swarm or for
  the run of an automation is refused by the function that takes it; the table itself
  is not fenced, because its owner writes it anew at a start for work that did start.
- The move writes its mark first and reads the open work after that. So it sees what
  came before, and refuses to move; what comes later finds the mark. The mark refuses
  while the session moves, has moved, is held or goes back.
- The writer of the Hub drops a refused write, logs it as an error and tells whoever
  waits for it. It does not try again, and the transcript of the session, its evidence
  and all other sessions go on.
- A test runs every kind of `StoreWrite` for the queue against the fence. The kinds
  come from `tools/session-mutation-inventory.json`, so a new kind fails the test
  until somebody decides.

- Verified-by: `test:components/store/src/store/session_fence_tests.rs::only_what_the_owner_of_the_queue_decides_is_fenced`
- Verified-by: `test:components/store/src/store/session_fence_tests.rs::nothing_new_waits_in_the_rows_that_a_session_left`
- Verified-by: `test:components/store/src/store/session_fence_tests.rs::only_the_transaction_that_opens_a_fence_passes_it`
- Verified-by: `test:components/store/src/store/session_fence_tests.rs::new_work_is_fenced_wherever_a_session_has_a_part_in_it`
- Verified-by: `test:components/store/src/store/session_fence_tests.rs::whoever_asks_for_new_work_hears_that_the_session_has_moved`
- Verified-by: `test:components/server-runtime/src/server/work_commands/tests/new_work.rs::a_session_that_left_begins_nothing_in_the_main_store`
- Verified-by: `test:components/server/src/server/session_marks_tests.rs::a_session_begins_no_work_from_its_mark_until_it_is_back`
- Verified-by: `test:components/server-runtime/src/server/background_jobs/fenced_writes_tests.rs::a_write_for_the_old_queue_of_a_moved_session_is_dropped_and_holds_up_nothing`
- Verified-by: `test:components/server-runtime/src/server/background_jobs/fenced_writes_tests.rs::every_kind_of_write_is_known_to_the_fence`

**Back:** as in [Moving a session](#moving-a-session). An unconfirmed prompt goes
back as a draft with its dispatch row, so the Hub refuses its `cmid` as a
repeat. The actor stays behind as "returned" and refuses every command; a later
import replaces its state under a higher generation.

**The first moves.** Decided by the coordinator on 2026-12-24, for the time in which
Slice 4 exists and Slice 5 does not:

- Only Codex, by an allow list. Every Provider that uses Claude is refused in the
  code of the import itself, not only by its caller.
- The import also refuses a session with a queue row that is not stored yet or a
  prompt that waits for that (`stored_queue.rs`), with a record of a prompt in
  flight or a command in the transport of its Machine, or with output that is paused
  or missing. The checks run again in the transaction that sets the fence.
- It refuses a session whose native fork is staging, whose context delivery is
  "preparing" or "unknown", or whose first message still waits for a new agent.
- A timer that is overdue at the import becomes a wake that says so (`late`), so that
  several do not fire at once on one account.
- The import carries every message ID that the Hub or its Store would call a repeat:
  of rows in the queue and of drafts, of dispatch rows, of the transcript, and those a
  person removed. The recovery of widget clicks offers a click again by its ID, and
  without that ID the actor would take it for new. A click whose prompt never came to
  the queue is offered once, as today. A test compares the answer to every recorded
  click before and after the move, and after the return.
- A command of Slice 5 given to a moved session first brings the session back to the
  Hub and then runs there. It is stored before it is accepted, so a restart does not
  lose it. While a turn runs it waits, and the owner sees that.
- The return never sends, wakes or retries a prompt. An unconfirmed prompt becomes a
  draft and stays one.
- A session that came back does not move again by itself. Only an explicit command
  moves sessions, one or a counted number at a time, and it can be stopped.
- The import leaves a mark for the session in the main Store, as for a transcript:
  "moving" before the ledger commit that decides, and "moved" after it. An actor takes
  no command before the mark says "moved". The way back removes the mark last.
- The restore of the Hub reads these marks before the first row of a session, and it
  neither loads nor writes a marked one. Today `restore_hub_from_store` reads all
  sessions, and on the way it prunes notices and withdraws reminders.
- A ledger that cannot be read does not stop the start. Each marked session is shown
  as unavailable, with the reason, and nothing is sent for it. All others work. Only
  marks that cannot be read end the start, because then the main Store is broken.
- With a readable ledger, "moving" without an actor means that the import never
  committed: the mark goes, and the session is one of the Hub. "Moving" with an actor
  becomes "moved". In every other case where mark and ledger disagree, such as "moved"
  without an actor or an actor without a mark, one of the two is an older copy. The
  session is then held, with the reason shown, until it is settled. It never comes back
  as a session of the Hub from its old rows.
- The tests for this go through the real `open_persistence` after an import. A restart
  makes no copy of the session in the Hub, changes none of its rows and sends nothing,
  and neither does a second one. After the return the Hub has it. One test has a ledger
  that cannot be read on a host whose floor knows no moved sessions, and one has each
  kind of disagreement; other sessions work in both. Tests that call the restore themselves do not count.
- `matrix/session-upgrades` is live before a release writes the ledger format of the
  sessions (`SESSIONS` in `ledger_format.rs`), so before the first session can move.
  With it comes its test for a turn that runs while its Provider is upgraded.
- A person settles a held session with `matrix operator held-session --session ID`. It
  shows the counts of both sides and the time and ID of the last message, and no text.
  `--keep hub` or `--keep actor` settles it. The decision is written down with what was
  shown. No row of the other side is deleted, and nothing is sent: with `hub`, what the
  actor may have sent stays unknown, and the queue of the main Store waits until a
  person resumes it. A "Send now" that had to wait passes a pause, so it ends there: its
  prompt stays in the queue like the others. The session comes back at the next start.
- A main Store that was restored alone can lack marks: all of them, or those of the
  sessions that moved after the backup. With a readable ledger the rule above holds
  these sessions. Without one, only the floor file of the host tells that sessions have
  moved: it is `SESSIONS` or higher. Then every session is held, whatever marks there
  are, because a mark says nothing about the other sessions. The start goes on, and the
  sessions can be read. No queue, wakeup, schedule, resume or automation sends anything,
  no session is made, and commands are refused with the reason. If there was no ledger
  at all, an empty one that the Home makes later does not end this. A ledger with
  sessions does, or a person with `matrix operator session-hold --keep hub`. That counts
  until a session moves or a start reads a ledger with sessions. A session with a mark
  stays out also then.
- With `--keep actor`, the actor starts paused. The setting
  `session_ledger:pause_actor:<session>` is written with the mark. The start gives the
  pause to the actor before the actor does anything else, and removes the setting when
  the ledger has it. The value is the time of the decision, so an answer to an earlier
  decision removes nothing. The setting also goes with the mark, so a session
  that went back or was purged does not start paused after a later move. A return that
  fails keeps it.
- After either decision the pause carries a reason, because prompts may already have been
  sent: the setting `session_pause_reason:<session>` in the Hub, and `pause_reason` in the
  state of an actor. Only a person ends that pause or sends past it. An agent, an
  automation, a timer, a notice and the superagent are refused, also when they force a
  prompt, retry the turn, interrupt or steer, move a draft to another session or
  continue in a new one. A move of a draft that was stored earlier is checked again when
  it goes on: one of a program ends, and the draft stays. A value that this release does
  not know is kept as it is and counts as a reason. A session with one does not move, in
  either direction, before a person has resumed it. The reason moves with the session and
  comes back with it. When a person resumes, it goes. An ordinary pause has no reason and stays as it
  was, also one that was set by an older release for a settled session.
- Whoever sends without the queue meets this pause at `Supervisor::send`: the turns of a
  workflow, the runs of an automation, the first prompts of new sessions and of the
  intake, and `Prompt` where there is no dispatcher. The step fails with that reason and
  is not repeated. Only the dispatcher goes past that check, because the queue has decided
  about its prompts. A child session of a workflow, a swarm or a subagent takes one command
  from a person, the resume of this pause. All others stay refused.
- An older release does not read the reason. For it the pause is an ordinary one: it
  holds the queue, and an agent can resume it or send past it. In the Hub the setting
  stays, so the session is paused again when this release starts. That release does not move
  such a session (`unknown_setting`). An actor loses the reason when an older release
  writes its state, and has an ordinary pause from then on. See the condition in
  [Switching the first session](domains.md#switching-the-first-session).
- That pause is a rule of its own, `after_hold`, because what the ledger has may be old.
  It also ends the request of the first prompt in the queue, since a request passes a
  pause. A prompt that was on its way becomes unconfirmed: the lane does not send a
  prompt that its actor no longer takes for one that leaves, and one without a trace
  becomes a draft. The lane gives prompts of an earlier process back as certainly unsent;
  for such a prompt that word does not count. The same request again changes nothing, also when a person has
  resumed since. If the pause cannot be stored, the session stays unavailable, and the
  next start asks again. If the requests cannot be read, all sessions of actors do.
- The lane sends nothing for a session that is unavailable. Such a prompt counts as
  unconfirmed.
- A restored Hub has only the end of a transcript. Whether the last prompt of a session
  arrived is therefore looked up in the whole transcript before a move or a return.
  Without its echo the session stays, with the reason `prompt_unconfirmed`.
- **Runbook: restore the main Store and the ledger together.** Before a Controller
  starts with a restored main Store, the ledger of the same Home must be there and
  readable. Never move the floor file away to get past a hold. If the ledger is lost for
  good, look at the last messages with `matrix operator session-hold` first: from the
  release on, an actor's prompt from after the backup is no longer known here.
- **Runbook: the ledger is damaged or missing.** What the owner sees depends on what
  is left of the Home. While the Controller does not start, nothing is sent.

  | What the owner sees | Why | What helps |
  |---|---|---|
  | Every session is there and unavailable, with the reason. Commands get 503 | The Home opened, but the start could not read the ledger, or the ledger is a new, empty one | `matrix operator session-hold` shows the reason. If the error was a passing one, restart. Otherwise put the ledger back as below |
  | The Controller does not start. The log says `opening Home admission` and `missing ledger in initialized Home` | `home-epoch.json` is there, `home.sqlite3` is not | Put the ledger back |
  | The same, with an SQLite error | `home.sqlite3` is damaged | Move it away with its `-wal` and `-shm` files, keep them, and put the ledger back |
  | The same, with `restored Home has no epoch record` | A backup was put back without its record | Put the `home-epoch.json` of this Home back. Do not write one by hand |

  To put the ledger back, use the host's restore tool and never a copy by hand. The
  exact commands are in the host's own backup runbook. It needs the
  Controller stopped, checks the backup, keeps the damaged ledger in `replaced-<time>/`
  and leaves `home-epoch.json`, `netmap-floors.json`, `file-witness.json`, `packs` and
  the floor files as they are. Restore only the ledger: the main Store, if it is whole,
  stays as it is. The start then logs `Recovering a restored Home ledger`, and
  `matrix operator session-hold` shows `held: null`. A backup from before the first
  session moved can leave the hold in place, since it does not say who has the sessions.
  Take a backup right after the first move.
  `matrix operator held-session --session ID` settles what the two databases disagree
  about. The `matrix operator` commands need a running Controller, so none of them helps
  before the start succeeds.

  **What is then lost:** all that only the ledger had since that backup. For a session
  with an actor these are its prompts, queue, drafts, title and options; for a moved
  transcript its rows since then; for the domains that have moved, such as the library,
  their changes. A session or transcript that moved after the backup is marked in the
  main Store and missing in the ledger. It is held, and its old rows end at the move.
  An effect without a settled answer becomes `Unknown` and is not sent again. A prompt
  after the backup may have reached its agent although no row says so, so read the
  agent's own transcript before you send it again. `session-hold --keep hub` is only for
  a ledger that is lost for good: the old rows then count for every session without a
  mark.

  With no usable backup there is no command yet that gets the Controller up with its
  Home. To delete `home-epoch.json` is not a way: the Home would forget what it has
  revoked. **Open:** the start should go on without the Home and hold every session, so
  that the owner can read them and decide. That code can wait.
- The way back is proven before the first move: a crash at every step, and every
  eligible session in and out again on a private copy of the live database.
- On the live data of 2026-12-25 the moves were clean: 751 of 816 Codex sessions went to
  their actors and back without a difference. The start was over its limit: 3,826 ms
  longer with all actors than without, and 3,000 ms are allowed. The first session may
  still move. Every further one waits until a start on live data keeps the limit.
  The two starts were three minutes apart, and whether that matters is not known. So
  the rule for the next run was fixed before it: after all sessions went out and in, the
  same process starts on the same copy without actors, with all, without and with all.
  The limit of 3,000 ms counts for the worse of the two pairs of neighbours. The time
  for the actors alone is reported beside it. If the worse pair is over the limit, the
  run has failed, and the rule does not change again.
  That run passed on the same day with the live release e58cdfa34: 750 of 818 Codex
  sessions went out and in without a difference, and no prompt was sent. The two pairs
  were 223 ms longer and 175 ms shorter with all actors; the actors alone took 148 ms.
  Why the first run took so much longer is not proved. All these starts read a copy that
  was just used, so none shows a start after the machine itself was restarted.
- Before the first move, one slow Pack must also not hold back the messages of the other
  actors. Today `deliver_due` in `actor_runtime/driver.rs` waits for its whole batch, so
  the wakeups and prompt results of a session could wait for a Pack.

**How a start goes** (`session_actor/service.rs`). Only a release with the switch
`PersistenceLifetime.runs_session_actors` does this. One without it leaves every
moved session out, as unavailable.

1. The restore loads a moved session with all that is not the actor's: status, folder,
   Trash, transcript, worker. Queue, drafts and options stay empty, and no list shows
   the session yet.
2. When the Home is open, the Controller reads what the actors have and shows it. One
   that cannot be read stays unavailable, with the reason.
3. Drafts that were on their way between two actors are settled, then the holds of
   Clears that the main Store had committed.
4. Only then the sessions appear, and only then the effects of the actors run. An
   error in one of these steps leaves the sessions unavailable, and the start goes on.

An actor takes no command that changes something before the mark says "moved"
(`Hub::actor_may_act`). Reports of its worker and answers of the transport still reach
it, because they are evidence.

**The command** is `matrix operator session-moves`, for named sessions or a counted
number. One moves at a time, with a rest of two seconds, and `--stop` ends the run after
the session that moves now. A session that has reasons to stay is counted with them; any
other error ends the run. The counted form takes only sessions of the allowed Providers
that were never with an actor. The run is not stored, so a restart ends it.

**The old row and the record of a prompt.** The main Store still gets the record of a
prompt before its worker does, and without that record the prompt does not leave. For a
session of the Hub the queue without the prompt goes into the same transaction. For an
actor's session only the record is written (`admit_durable_in_flight_prompt`): its queue is
in the ledger, and the old row keeps what it had at the move.

What a start does with such a prompt follows from what is certain. After a kill between the
record and the frame nobody can tell, so it is not sent and becomes a draft. When the record
was refused, or the connection was lost before any frame had the prompt, it certainly did
not leave: it goes back to the queue and leaves once when its worker runs, as in the Hub.

**Upgrades.** A session with an actor takes a new Provider release as before, by a
reload of its idle worker or by a new binding while it has none. The wish "when idle"
is a setting of the Hub, which a move does not touch, and the offer shows it. Nothing
leaves for the worker that is replaced: once the reload has begun, the Hub refuses
what the actor offers (`begin_actor_prompt`). Tests for both kinds of session:
`a_live_worker_is_replaced_after_its_turn_and_the_queue_goes_to_the_new_one`,
`an_update_waits_for_a_prompt_and_its_turn_and_repeats_neither` and
`a_session_without_a_worker_only_gets_a_new_binding`.

**Agent advances.** The Controller driver and its recovery loop are retired.
Only test builds can plan an advance. No client, plugin, CLI or job could
start one. The only production caller resumed pending rows at startup, and the
read-only count on 26 December 2026 found zero rows. Restore holds only the affected
sessions and shows the reason. Existing holds and actor ownership are preserved.
The Machine protocol, historical readers, execution
recovery handoff and maintenance reservations stay.

- Verified-by: `test:components/server-runtime/src/server/startup_restore.rs::unfinished_legacy_advance_holds_only_its_session`

**Back for a command** (`session_actor/returning.rs`). A draft that goes between a
session with an actor and one of the Hub's is written to `session_waiting_moves:<session>`
before the client hears anything. If a turn runs, the client is told that the draft
moves later, and it stays where it is. The Controller looks again every two seconds, and
after a restart once the Machine is back. Then the session returns, the Hub moves the
draft, and the setting is emptied last. After a kill in between, the repetition finds no
draft any more. The operator's status lists what waits. A message to a new agent is not
stored: the Hub refuses it during a turn, and so does an actor's session. Without a turn
the session returns within the request, before anything of the new session is made.

**Deletion for good** (`session_actor/deleting.rs`). A session with an actor comes back
first, and then everything is deleted as today, together with the sessions that went to
the Trash with it. If one of them cannot come back, nothing is deleted on either side.
The root stays in the Trash, `session_waiting_deletion:<session>` keeps the wish with its
reason, the owner is told, and every round of the Trash tries again. A restore from the
Trash ends the wish. A session that is not in the Trash is deleted only if it can come
back at once.

- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions.rs::a_session_stays_with_its_actor_over_restarts_and_comes_back`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions.rs::after_the_session_mark`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions.rs::after_the_session_commit`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions.rs::after_the_session_export`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions.rs::after_the_return_mark`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions.rs::after_the_return_commit`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions.rs::a_draft_waits_for_the_end_of_an_operation_and_then_moves_in_the_hub`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions.rs::a_session_with_its_actor_still_gets_the_release_that_it_waits_for`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions.rs::a_counted_run_takes_so_many_and_stops`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions.rs::a_session_whose_actor_cannot_be_read_is_unavailable_and_the_others_work`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions.rs::one_free_connection_is_enough_for_a_move_a_command_and_the_way_back`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions.rs::a_deletion_waits_until_the_session_is_back`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/prompts.rs::prompts_leave_once_from_a_session_that_moved_with_a_draft`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/prompts.rs::prompts_leave_once_from_a_session_that_moved_with_a_queued_prompt`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/prompts.rs::a_prompt_with_a_record_never_leaves_by_a_start_after_a_kill`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/prompts.rs::a_prompt_that_no_frame_had_leaves_once_after_a_lost_connection_alike_in_the_hub`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/prompts.rs::a_prompt_whose_outcome_is_missing_or_unreadable_never_leaves_by_itself`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/after_restarts.rs::prompts_that_never_left_start_in_turn_after_a_restart`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/after_restarts.rs::prompts_that_never_left_wait_for_the_hold_after_a_restart`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/after_restarts.rs::prompts_that_never_left_wait_for_the_end_of_a_crash_loop`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/prompts.rs::a_prompt_whose_record_is_refused_leaves_once_after_a_restart_alike_in_the_hub`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/prompts.rs::a_prompt_returned_by_a_lost_connection_meets_a_live_worker_alike_in_the_hub`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/prompts.rs::a_resume_wakes_only_a_sleeping_worker_alike_in_the_hub_and_with_an_actor`
- Verified-by: `test:components/server-runtime/src/server/durable_dispatch_tests.rs::a_handoff_stores_its_record_and_the_queue_together_or_neither`
- Verified-by: `test:components/store/src/store/session_fence_tests.rs::everything_that_moves_is_fenced`

**A session whose interrupting message has no known end.** Decided by the coordinator on
2026-12-25. It comes in two releases, both after batch 47:

- **First release:** its actors know the mark "unresolved", keep it and follow it. No
  import sets it yet, and such a session still stays with the Hub.
- **A later release:** the import and the way back carry the hold. It may go live only
  when a rollback from it ends at a release that knows the mark, because an older one
  drops the mark without a word. Even then the message does not leave: its ID is
  recorded as used (4), and nothing but a running send asks for it.

The Controller stopped between the hold of the queue (H4) and the result of the message.
The receipt of its operation says "pending" for ever, or "submitted" without the release
that should have followed. The message may have reached the agent. Nobody resolves this
but a person, so waiting does not help, and the session has to be able to move as it is.

1. **Whether somebody still works on it** is known in memory: the Controller notes the
   operation before it takes the hold and forgets it after the result is stored and the
   hold is kept or released. While it is noted, the session does not move. The import
   looks at it behind the fence, and a new message that ends a turn is refused there. A
   hold that is not noted is from an earlier process or from an unknown result.
2. **The hold moves as it is**, with the ID of its operation and marked as unresolved.
   With that mark the actor refuses `ReplaceTurn`, so the message itself can never leave
   again. Only `ReleaseDelivery` of the same operation, given by a person, ends the hold.
   The rule asks for this and does not rest on its callers: a release by a running send,
   an agent or an automation is refused. The release endpoint, which agents reach too,
   takes this from the verified caller. A cancel of the reserved row is too late, and
   the row cannot be steered again.
3. **The queue is paused by the import** if it was not. So a release alone sends nothing:
   the person first releases the hold and then resumes the queue. The owner sees why:
   "A message that was to end the turn may have arrived. Look at the conversation, then
   release it."
4. **The ID of the operation is recorded as used**, as for an unconfirmed prompt. A
   client that repeats the message gets its receipt, and a prompt under the same ID is a
   repeat. The receipt stays in the main Store unchanged: the import neither finishes it
   nor calls it lost.
5. **The row that the message was made of** stays reserved, with the same operation. The
   import has to carry this reservation as an item being steered; today it refuses it
   ("steer"). When a person releases the hold, the row becomes a recovery draft without
   a schedule, and only a person sends it. Neither the release, the resume nor a timer
   does.
6. **Nothing else changes.** No timer, retry, restart, upgrade or return ends the hold.
   The way back writes the hold, the reservation and the pause as the actor has them.

**Open, for the second release: a held session without a worker.** The endpoint releases
a hold only while the session is Running with an idle worker. That is the same for a
session of the Hub today. The hold keeps back every prompt that would start a worker, so
an exited session may stay held. Proposal, not decided: a
hold may also be released when all of this is true: the mark is there, a person asks, the
session has no worker, and it has no turn. Holds without the mark and sessions of the Hub
stay as they are. The message never leaves by this. The rest of the queue leaves only
after two acts of a person, the release and the resume, in either order: a resume is
accepted under the hold and sends nothing, and the release after it sends the rest. The
endpoint must then say why it refuses an agent; today it only says that the release was
not possible.

Claude sessions follow the same rules, when they may move at all.

What has to be proven before it is built into a move: a crash after each step of the
message, then move, restart, return and restart, with nothing sent; a repeat of the
message on both sides gets the old receipt; a message still at work refuses the move;
release and resume by a person send the rest of the queue once, and never the message.

**Rollback of a release:** ledger format `SESSIONS` means "sessions are actors". A
release reads it before another one writes it, and the floor excludes older ones.

#### Sessions that begin at an actor

**Accepted on 2026-12-24, and built.** It is off; until a person switches it on, "One
way in" above holds. The Hub
must stop being where a session is born, or it can never be removed. This covers
creation with or without a first prompt, the native fork, the linked copy, the
successor of a context change ("Continue here"), and "Continue" of an automation.
All of them already go through one function (`create_new_session`), and only its last
part changes. The rest of the creation stays as it is: account, placement, policy,
Agent revision and experiment.

**Who takes part.** The creation begins at an actor only if all of this is true.
Otherwise it takes today's path, without an error, and the log has the reason:

- The Provider is in the list of the import (`PROVIDERS`, only Codex). Claude is
  refused by name in the function that writes the birth, not only by its caller.
  Antigravity follows when its sessions move.
- The switch of this Provider is on. It is a setting, off by default. Only
  `matrix operator session-moves --begin codex on|off` changes it.
- This release and the host let sessions and transcripts move (their `Gate`), the
  actors of this Controller run, and no hold of all sessions is set.
- It is a Machine session of a person or an agent. The kinds under "Still to close"
  stay outside.

**The birth.** Before anything is written, the plan is complete: everything that the
actor gets, which is title, options, pause, the first prompt with its blocks, origin
and message ID, and the copied drafts of a fork. Code that today sets options after
the registration also runs on the plan: the same functions write to a Hub that exists only
for that (`session_births.rs`), so both ways of a creation have one set of rules. The
plan is a row of `session_births` in the main Store, which no list of settings shows.

| Step | Where | What | Who has the session after it |
| --- | --- | --- | --- |
| 0 | Ledger | The formats of sessions and transcripts are put in use, as before a first move | - |
| 1a | Main Store, one transaction | The plan, and the mark "held" ("this session is being created") for a session that does not exist yet | - |
| 1b | Main Store | Today's registration, unchanged: row in `sessions`, policy, experiment. The fence of the mark is there before the row | Nobody. The Hub knows it as one whose actor was not read yet: paused and busy, in no list |
| 2 | Main Store | What stays outside the actor: folder, Tools and MCP, delegation contract, lineage of a fork. Each write can be repeated | Nobody |
| 3 | Ledger | Its transcript, empty, by the existing move | Nobody |
| 4 | Ledger, one commit | State, first prompt in the queue, its message ID, owner "actor", generation 1. **This decides.** It is the commit of the import (`Move::Actor`), so there is one way in. `Command::Begin` stores no prompt and stays for tests | The actor, which takes no command yet |
| 5 | Main Store, one transaction | The mark becomes "moved", and the birth goes | The actor |
| 6 | Memory | The session appears, the client gets its answer, and the preparation of the workspace starts | The actor |

The Hub never has the session, and its first prompt is never a row of the Hub's
queue. The rows in `sessions` stay empty where the actor decides, so the way back
works as for any session.

**A crash.** The start reads the birth beside the mark, before the first row of a
session. An open birth is finished by the start, whatever the switch says now.

| Crash after step | The start finds | It does | The first prompt |
| --- | --- | --- | --- |
| 0, 1a | Perhaps a plan and a mark, and no session | Both go. Nothing was created, and the ID is free again | Only the client has it |
| 1b, 2, 3 | "held", a birth, no owner | Steps 3 to 5 from the birth. The session says that its creation was interrupted | Never left. It becomes a **draft** |
| 4 | "held", a birth, owner "actor" | Step 5 | Never left. It is in the queue, and leaves once when the worker is ready |
| 5 | "moved" | An ordinary session of an actor. The preparation goes on as today | As the actor stored it. The lane gives back what certainly did not leave; the rest is never repeated |

A birth that cannot be finished, because it cannot be read or does not fit the
ledger, leaves its session held and visible, with the reason. The start goes on, and
the Hub never gets the session by itself. Only the owner's command for held sessions
decides that, and the text of the prompt stays in the birth until then.

The draft has a reason: after a crash in step 2 nobody knows whether Tools and
permissions are complete, and no prompt may leave with others than the owner chose.
Today the prompt is lost in this window. If the ledger is an older copy and the
prompt had left before, a draft does not send it twice either.

If the ledger cannot be read, the session is shown as unavailable and the birth
stays. If step 3 or 4 fails without a crash, the Controller asks the ledger who has
the session and repeats the step every two seconds. Then the plan in memory still
holds, so the prompt keeps its place in the queue. The repetition writes only to the
ledger. It starts no worker and sends nothing.

**One first prompt, exactly once.**

- Its message ID is made from the session ID, as today (`initial:<session>`,
  `execution-initial:<session>`). Step 4 stores it in `core_session_commands`
  together with the row, so the same ID is refused for the life of the session.
- Only step 4 puts it anywhere from where a prompt can leave. That commit refuses a
  session that has an owner or was ever with an actor.
- It leaves by the lane of the actors, with their rule for an uncertain outcome:
  never repeated by itself.

**A repeated request.** The session ID is chosen before step 1 and does not change.

- With `Idempotency-Key`: as today, the second one waits for the first and gets the
  same answer. The stored receipt names the session ID; after a restart it finds the
  row and answers "created, recovered".
- Fork, copy and successor give the ID themselves. The function first looks at mark
  and ledger: a finished one answers "there", an open birth is finished, and a birth
  with another plan is a conflict. It never makes a second session.
- "Continue" of an automation has no such ID. Two clicks are two sessions today, and
  that stays.

**What a client sees.** Nothing before step 6, then a session that starts, with its
first prompt in the queue. If the ledger does not answer within ten seconds, the
request ends with the usual 201 and the session ID; the session is listed as
unavailable ("is being created") until it is finished. A refusal before step 1b is the same error as today,
and takes the plan away again. A failure in step 2 also ends in an actor, with the
first prompt as a draft and the session shown as failed with the reason.

- *Why 201 and not 202.* The registration is committed by then, so the session is
  created. 202 already has another meaning: "the receipt of this creation is not known
  yet". The web client asks again when it hears that, and a stored 202 would be repeated
  to it for ever. The same request ID gets the same 201 and session again.
- *Trash, delete and stop* during a birth are refused with the reason, like every
  command to a session that is not available, and change nothing. After step 6 they
  work as for any session. If a birth stays open for good, the owner's command for held
  sessions gives it to the Hub, and then it can be deleted.
- *The workspace cannot be prepared.* This happens after step 6 and is as today: the
  session shows the reason, and the prompt stays in the queue until a person retries.

**Fork and linked copy.** The capture of the source and the record `staging` (for a
copy: its receipt) come before step 1, as today. The birth has title, inherited and
chosen options, and the copied drafts, so what the source does meanwhile changes
nothing. The record becomes `pending` after step 5. While it says `staging` the actor
sends nothing (`Context::fork_staging`), so a crash in between needs only the
repetition of the same operation, as today. The drafts are in the new session once.
If its actor takes long, the operation ends with an error that asks to repeat it.

**"Continue" of an automation.** Title and draft are in the birth.

**Successor.** The function (`session_births::successor`) takes the session ID and
answers one of three: *begun*, *not begun* (nothing was written, also because the
switch is off), or *open* (a birth exists and will be finished, or the session is
unavailable). It never falls back to the Hub. The source gives
nothing away before *begun*. It repeats the call with the same ID to learn that. What
the source then gives, its queue and the message, goes from actor to actor like a
draft. Until the source uses this function, it
returns to the Hub first and its successor begins there, whatever the switch says.

**Off again.** The switch decides only about the next creation. Sessions that began
at an actor stay there and work. `matrix operator session-moves --to hub` brings them
back like all others, with their prompts and drafts. The status shows the switch and
the open births. The switch is `session_ledger:begin:<provider>` in `settings`, and no
client sees it. `--begin codex on` is refused unless this release and the host let
sessions move. To turn it on is a live step of its own, after the first moved sessions
have proven themselves.

**Still to close.** These begin in the Hub for now. Each has to be closed before the Hub
can go.

| Creation | Closed with |
| --- | --- |
| Children of managed calls | Stage 9, after the calls: the call then makes its child at an actor |
| Workers of experiments | Stage 11, before the Hub goes; the assignment stays in the registration |
| System sessions | Stage 11, before the Hub goes. The import refuses them too, so both need the same rule |
| `local` sessions, without a Machine | Stage 11: moved to a Machine, or ended |
| Antigravity, then Claude | When the sessions of that Provider move |

**An older release** needs no new ledger format for this. A mark "held" makes every
release that knows it show the session as unavailable, with the reason, whatever the
ledger says: it neither restores nor removes it, and sends nothing. That is why the
mark is "held" and not "moving", which would be removed. The table is only one more,
which that release does not read, and its start ignores newer migrations. The next
release that knows plans finishes the session. Step 0 keeps out every release that does
not know the marks.

Rehearsed on 2026-12-25 with batch 46 (`9b0d020f0`) as the older release, over a real
start with a fake Machine, for a birth that stopped after step 1a, 1b and 4. It started
three times on each, with actors, without them, and with them again. The session was
held with the reason, and visible if it was registered. Trash, delete, purge and
retention left the plan, the mark and the row as they were, nothing was sent for it,
and another session worked. The new release then finished the two registered births and removed
the third.

- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/births.rs::an_interrupted_creation_ends_at_the_actor_and_sends_nothing`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/births.rs::a_session_that_was_never_registered_leaves_nothing`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/births.rs::a_creation_that_cannot_be_finished_stays_held_and_visible`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/births.rs::a_release_without_actors_leaves_an_open_creation_alone`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/births.rs::a_session_that_began_at_its_actor_goes_to_the_hub_and_can_be_deleted`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/births.rs::only_codex_begins_at_an_actor`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/beginnings.rs::a_new_session_begins_at_its_actor_and_sends_its_first_prompt_once`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/beginnings.rs::a_kill_at_any_step_of_a_creation_makes_one_whole_session_or_none`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/beginnings.rs::a_creation_that_takes_long_is_one_session_and_refuses_every_command`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/beginnings.rs::a_workspace_that_cannot_be_prepared_keeps_the_first_prompt`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/beginnings.rs::a_fork_and_a_copy_begin_at_their_actor_with_what_the_source_had`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/beginnings.rs::a_kill_while_a_fork_or_a_copy_begins_needs_only_the_same_operation`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/beginnings.rs::a_successor_begins_once_at_its_actor_or_not_at_all`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/sessions/beginnings.rs::the_switch_needs_the_host_and_never_takes_claude_or_antigravity`

**Not tested.** "Continue" of an automation has no test over a real start, and two
equal requests that arrive at the same moment are covered only by the tests of the
receipt that all creations share.

#### Changing the context at an actor

**Built on 2026-12-25, dark.** A message to a new agent, and taking it back,
bring the session to the Hub first today ("Handoff"). When the new session also
begins at an actor, neither session needs the Hub.

**Who takes part.** Only a session whose actor has it, and only if its successor
begins at an actor (`session_births::successor`, for now Codex with the switch on).
All others stay on the present path, and so does every session of Claude: it has no
actor, and its successor is refused one. A change from Codex to Claude, or the other
way round, also stays there.

**The parts.** Two commands of the rules, one for each session, and an answer that
stays in the ledger:

- `HandOver {change}` holds the source. It is the reservation that the Trash uses
  (`reserved_by`), with the name `change/<operation>/<new session>`. From then on
  nothing leaves, no row changes, and no other operation begins. It is refused during a
  turn, for a prompt that is on its way or unconfirmed, for a draft that moves, for a
  message that is steered or interrupts, during a Clear, and for a session whose work
  has not ended.
- `TakeOver {change, message, queue, drafts}` gives the destination everything in one
  commit, with the texts: the message first, then the queue, then the drafts with their
  times. **This decides.** The answer is stored under the name of the change, as for a
  draft (`core_session_transfers`). Asking for an unknown change refuses it for ever, so
  a late `TakeOver` does nothing.
- `HandedOver {change, moved}` ends it at the source. If it moved, the rows go in this
  commit. If not, the source is as it was.

The rows are what the present path moves: a paused queue becomes drafts of the
destination, a moved draft loses the ID of a foreign author, a request to send now
ends, and the pause stays behind. The hold is not new for older releases. The held
items are also marked as steered, so no release offers them to a client. The state has
no new field and the ledger no new table, so no format number changes.

**The way there.** Steps 1 to 5 take nothing from the source.

| Step | Where | What |
| --- | --- | --- |
| 1 | Main Store | The receipt `preparing`, with the ID of the new session |
| 2 | Actor of the source | `HandOver` |
| 3 | - | `successor`, until it says *begun* |
| 4 | Main Store | Settings, folder, links and the context of the new session. Its receipt is `preparing`, so only this message may leave there |
| 5 | Main Store | The edge of the lineage |
| 6 | Actor of the destination | `TakeOver`. The message is in its queue, once |
| 7 | Actor of the source | `HandedOver`, moved |
| 8 | Main Store | Both receipts say `accepted`, the original is settled and goes to the Trash as today |

If a step before 6 fails, `HandedOver` says "not moved", the receipt says `failed`, and
the text stays with the client. If the successor is *not begun*, the source goes back
to the Hub and the present path runs. If it is *open*, the receipt says `failed` with
the ID of the session that is still being created, which stays empty. If nobody knows
whether 6 was stored, the Controller asks the destination until it knows. Meanwhile the
source stays held and the receipt says `preparing`.

**A crash.** The start does this after the drafts between two actors are settled, and
before a session appears. No code of the dead process can give a command any more, so
the ledger alone decides: did a session take this change? The start looks for the holds, for
receipts that say `preparing`, and for every answer that has not ended in a session that
could take something (`Changes::open`). An answer that stays open blocks the purge of its
session, so none may be missed.

| Crash after step | The start finds | It does | The message |
| --- | --- | --- | --- |
| 1 | `preparing`, no hold | The receipt says `failed` | Only the client has it |
| 2 to 5 | A hold, and nobody took the change | `HandedOver`, not moved. The receipt says `failed` and names the new session if it exists | Only the client has it |
| 6 | A hold, and the destination took it | Steps 7 and 8 | In the destination, once |
| 7, before the destination hears of it | `preparing`, no hold, and an open answer | The answer ends, then step 8 | In the destination, once |
| 7 | `preparing`, no hold, and the destination took it | Step 8 | In the destination, once |
| 8 | `accepted` | Nothing. The settlement goes on as today | In the destination |

The start never gives a `TakeOver`: it only finishes or gives up. So a crash can end a
change, and a person sends the message again, but no start sends it by itself. If the
ledger cannot say who took the change, the source stays held and shows the reason. If
the destination is not readable, the hold also stays: its answer is a row of the ledger
and not of the actor, so this happens only with a ledger that is broken.

**Nothing is sent twice.**

- The message has the ID `context-<operation>` and exists in one place only: with the
  client until step 6, then in the destination. That commit uses up the ID.
- A row leaves from the source only without the hold, and from the destination only
  after 6. The hold begins before 6 and ends after its answer is known.
- The same request again gets the receipt. Two at once: the second one waits for the
  lock of the session, and a hold with another name refuses it.
- A destination that took a change cannot be purged before the source has heard of it
  (`transfer::Record::blocks_purge`).
- No prompt starts a worker here. The destination starts its worker as for any first
  prompt, under the holds and spacings of its account.

**Taking it back** is the same way in the other direction, under the name
`change/<operation>/back/<attempt>/<original>`, new for every attempt. The hold at the new session is refused unless
exactly the message and rows that came with it wait and none has left; this is checked
in the commit that holds. Then:

| Step | Where | What | A crash after it |
| --- | --- | --- | --- |
| 1 | Main Store | The original leaves the Trash | The change stands, as today |
| 2 | Actor of the new session | The hold, also in the Trash | Not moved; the change stands |
| 3 | Actor of the original | `TakeOver`, without the message | The start goes on with 4 |
| 4 | Main Store | The receipt `cancelled` with the text of the message, and no lineage any more, in one transaction | The start goes on with 5; the text is in the receipt |
| 5 | Actor of the new session | `HandedOver`. The message goes too | The start finds the open answer and goes on with 6 |
| 6 | Actor of the original | The answer ends | The start goes on with 7 |
| 7 | Main Store | The receipt of the original says `cancelled` | The new session is retired as today |

**A failure while the Controller runs.** After step 3 the change is certain, so it must
be finished. Writing the receipt is tried nine times within about ten seconds. Whether
it was written before is read in the same transaction. Then the person hears that the
messages are back and that the same request finishes the rest. The hold stays until
then. The end of a hold is tried 14 times within about five minutes, and each wait is
twice as long as the one before. Nothing tries for ever. What is left is then a hold at
the source, an answer that has not ended at the other session, or both. The next
cancellation or change of the agent for one of the two sessions looks for both kinds at
both of them and finishes them, without a restart (`changing::resume`). It has the lock
of its own sessions, and refuses if another request has the lock of the other one. The
start does the same for all sessions (`changing::finish`). A plain message or another
command of a client to a session that is still held is refused as before, and starts the
same work in the background (`changing::look_again`), at most every 30 seconds for one
session. Nobody repeats the refused message, so it is there once when its author sends
it again.

**Two items with the same name.** Clients choose the message IDs, so an item can have
the ID of the first message. It goes over all the same and loses that ID, because the
source deletes what it gave. An item whose own ID is there already refuses the change.

The message is never without a stored copy: until 5 it is in the new session, and from
4 on in the receipt. A repeat gets the text from the receipt.

If only one of the two sessions has an actor, both ways use the Hub as today: the one
with the actor comes back first.

**Off again.** With the switch off, the next change takes the present path. A change
that is under way is finished by its process or by the next start. An older release
that finds a hold sends nothing for this session and changes nothing in it; the next
release that knows changes finishes it.

**Tests.** `hub_queue/session_actor_tests/changes.rs` gives random rows to a new agent
by the rules and by the present path of the Hub, and compares both sessions. It covers a
paused queue, scheduled drafts and a consumed row that was edited.
`real_start/sessions/changes.rs` uses the real start with a fake Machine: the same
change in the Hub and at the actors, a kill after each step and between each commit and
its answer, in both directions, with two starts after each, a ledger that fails before
and after a commit, two requests at once, and a successor that is *not begun*. Every
case counts the prompts that the Machine got, and after every start no session is held and
no answer is open. The main Store refuses the receipt for a short and for a long time, and
its answer is lost. `unfinished.rs` has a ledger that refuses the last steps for longer
than all tries, in both directions, and then the same request, a cancellation or another
change without a restart. It also has a draft with the ID of the first message, and a successor that stays *open*, with and without a crash:
nothing goes there, and the next change works. `cancelling.rs` compares the way back for
every place of the two sessions, also from the Trash. The session rules have the hold and the refusals.

Not tested on the real start: a purge of the destination in the middle of a change, and
a ledger that stays silent for more than a minute.

#### Clear, fork, Trash and purge

- **Clear.** One turn raises the clear generation, drops the native
  conversation, ends the notices as read and opens the operation. The transcript
  is cleared by a Class 1 effect with that ID. Queued prompts wait until it is
  done. A message of an older generation is dropped.
- **Fork and handoff.** The source records a capture, which refuses a Clear, and
  freezes the transcript for the fork's ID. The new session refers to the frozen
  rows. The capture ends when the new session exists or its creation is given
  up.
- **Trash.** `reserve` answers no while a turn, an unconfirmed prompt, a lease or
  an operation is open. From "reserved" on, the session takes no prompt and
  grants no lease. `release` sets or removes the mark. In the Trash no timer
  sends; on restore, missed ones are put aside as drafts.
- **A draft between the session and the Trash.** `library` records the transfer
  first, then the session adds or gives away the row, then `library` ends the
  transfer. In the turn that adds or removes the row, the session also stores
  its answer under the transfer's ID, for as long as the session exists. After a
  crash `library` asks for that answer and does not search the lists. A row
  that came back stays held until `library` has ended the transfer: no edit,
  send, removal or second archiving, and a timer that comes due waits. Clearing
  or sending all drafts leaves it out. The hold is part of the state, so it
  survives a restart. No timer ends it, and the owner sees why the row waits.
- **Purge.** `library` owns the operation. The session confirms the claim by its
  exact Trash time and stops its worker. Then one commit deletes its rows and the
  actor. Transcript rows that a fork reads stay until the fork gives them up.
  The main Store still has the row in `sessions`, on which the widgets and other
  tables hang. So the commit leaves the owner entry behind as "purging". Then
  today's purge transaction runs for that session, because it does more than delete
  the row: it also ends pins and records native conversations and worktrees. Only then
  the entry goes. A start and the sweep repeat this. Without
  the entry, a crash in between would leave a row that looks like a session of the
  Hub. A missing row in `sessions` is no proof of a purge: the main Store may be an
  older backup than the ledger. No ledger row is deleted for that reason.

#### Purge in the ledger

The three commits below are built (`store/session_lineage/moved_purge.rs`), with
SQLite only. Nothing calls them yet: a deletion still brings the session back to the
Hub first. That stays until a session can have its details and its binding in the ledger.

| Commit | What it does | After a crash behind it |
| --- | --- | --- |
| 0. Main Store, stays open | Takes the write lock. The session was deleted, its time is over, no work keeps it, and its mark says "moved" | Nothing has happened |
| 1. Ledger. **This decides** | Compares the generation. Removes the rows of the session, and writes `core_purge_sessions` with what the main Store has to record: the worktree, and for each agent the native conversations with Machine, Provider and account. The owner entry stays | The Hub does not get the session, and no clean-up touches it. The start goes on with 2 |
| 2. Main Store, the same transaction | Lifts the fence, deletes the row, and records worktree and conversations as commit 1 named them. The trigger notes the purge | The start does 3 |
| 3. Ledger | Removes the owner entry and marks the purge as done | - |

- **Evidence.** After the move the row of a session in the main Store is old. Its
  `execution_binding` can name a worktree of an earlier time. So commit 2 reads nothing
  from it. Whatever is not certain in commit 1, such as a binding that cannot be read,
  refuses the purge there, before anything is gone. If commit 1 names no worktree,
  commit 2 notes that too: then nothing is removed, whatever older receipts say.
- **Older copies.** Commit 2 needs the generation of the mark and the exact time of the
  deletion that commit 1 saw. A main Store without them is another copy: nothing is
  removed, the purge stays open, and the log says why. The row of a finished purge stays
  for good. Commit 1 gives each purge an ID, and commit 2 stores it as a receipt
  (`session_ledger:purged:<session>`). Only this receipt says that the main Store has done
  its part. The note `session_purges` does not: a copy can have purged the session on its
  own, from rows that name another worktree. So only two states of the main Store fit to a
  purge: the very session with the mark of its move, or the receipt and nothing else. In
  any other, also when it never knew the session, the start holds the ID, and nothing
  sends, purges or cleans up until a person decides. An older ledger gives a purged
  session to an actor that the main Store does not know; that is held as well.
- **The answer of a person** is `matrix operator held-session --session <id> --keep deleted`;
  `hub` and `actor` are refused for a purged session. One commit removes the rows here,
  writes the receipt and records that no worktree may go. Neither a worktree nor a
  conversation at the Provider follows, because it is not certain which are meant. Open
  work of the session refuses it. Later starts do not ask again.
- **Clean-up of worktrees.** While a session has a mark of any kind, its worktree stays.
  This is no longer only a matter of the ledger's purge: before, a session that the start had
  put aside could lose the worktree that its old row names.
- **`worktree_deletions` and `native_conversation_purges` stay in the main Store** until
  the last session has moved. They are only written in the commit that deletes a session
  there, so a second place before that would need a commit between two databases. Then
  each moves once and completely, with generation and fence, as the work does.
- **`session_duplicate_receipts`** is marked in commit 2 as today. It moves with the birth
  of forks, which writes it.
- **`session_experiment_assignments`** is written by the registration of a session and goes
  with its row. It moves completely after the last session, like the worktrees.

- **The end of the actor** is in commit 1 too, without a last turn. The caller reads the
  state and its revision first. Commit 1 refuses if the revision is another one, or if
  something of the actor is open: a delivery to it, also one that is set aside, a message
  that nobody has taken, an effect without a result, or a draft on its way. Its wakes and
  its history go. It cannot be created again. Commit 1 never waits for the ledger, because
  the main Store is locked: a busy ledger refuses, and a later sweep tries again.

- **At rest.** Before commit 0 the caller asks `Moves::at_rest`
  (`session_actor/import/at_rest.rs`), which gives the revision for commit 1. The state has
  to name the same time in the Trash as the row. Nothing may be open that also keeps a
  session from going back to the Hub, and no prompt may be on its way, also none that
  nobody can confirm. The Hub does not show the session, its Machine is connected, and
  no worker or command of it is left.

Still open: `library` as the owner of the operation. An actor also has to hear of the end of
its worker after the deletion, and an unconfirmed prompt has to be settled before it; until
then such a session is not purged.

- Verified-by: `test:components/store/src/store/session_lineage/moved_purge_tests.rs::a_purge_records_what_the_ledger_says_and_not_the_old_rows`
- Verified-by: `test:components/store/src/actor_ledger/tests/end_actor.rs::an_actor_ends_only_as_it_was_looked_at_and_never_comes_back`
- Verified-by: `test:components/store/src/actor_ledger/tests/end_actor.rs::an_actor_with_open_work_does_not_end`
- Verified-by: `test:components/store/src/actor_ledger/tests/end_actor.rs::an_effect_without_a_result_keeps_its_actor`
- Verified-by: `test:components/store/src/store/session_lineage/moved_purge_tests.rs::a_kill_at_any_step_purges_all_of_it_or_nothing`
- Verified-by: `test:components/store/src/store/session_lineage/moved_purge_tests.rs::a_purge_of_another_copy_is_no_receipt`
- Verified-by: `test:components/store/src/store/session_lineage/moved_purge_tests.rs::a_person_can_say_once_that_a_session_stays_deleted`
- Verified-by: `test:components/server-runtime/src/server/session_actor/import/tests/at_rest.rs::a_deleted_session_at_rest_is_purged_with_its_actor`
- Verified-by: `test:components/store/src/store/session_lineage/moved_purge_tests.rs::an_older_main_store_gives_nothing_away`
- Verified-by: `test:components/server-runtime/src/server/session_trash/worktree_cleanup.rs::a_purge_in_the_ledger_gives_only_the_worktree_that_it_names`
- Verified-by: `test:components/server-runtime/src/server/session_trash/worktree_cleanup.rs::a_worktree_stays_while_its_session_has_a_mark`

#### Work leases, notices and rounds

Agreed with the calls track; the types are in
`components/session-rules/src/work.rs`. Nothing uses them yet. Differences from
the first proposal:

- A lease has the stages `granted`, `kept`, `cleanup` and `ended`. `cleanup` lets
  a session go to the Trash but blocks its purge, as `session_work` does today
  for a command whose process still has to be cleaned up.
- The session keeps the state of each item until it is purged itself. So
  `unknown` always means "never taken".
- `Round` leads to `started` with `from_seq`, the first sequence that can belong to
  the prompt. The handler reads it when the session takes no other prompt any more
  and before anything is sent, and it is stored with the word that the Machine has
  the prompt. If a crash loses that word, the round stays `unconfirmed` without a
  sequence, also when its echo is found later: without the place an answer to an
  earlier call could be taken for this one. The caller then looks for the echo by
  its message ID, `managed-call:<call>`. A round is kept like a notice, in
  `core_session_notices`. A Clear does not drop it.
- A lease that was not kept ends by a wake of the session.
  If the wake is late, the deadline still counts: `Keep` after it answers `ended`,
  and the work does not start.
- An `End` that comes before its `Lease` counts, and that `Lease` is answered with
  `ended`. `Keep` and `Cleanup` of work without a lease are refused.
- Open leases are in the state of the session. Every lease has a row in
  `core_session_leases`, which stays until the purge. The row decides about ended
  work, not what the caller says.
- A refusal is not stored. The same command can be given again under its ID.
- A notice whose echo nobody can read gets an end. `sent` says whether the turn
  of the notice's prompt is over. The session hears of that end from the Hub, and
  the rows of the transcript may be stored a moment later. So whoever reads the
  transcript for the notices first waits until everything that the Hub had to
  store is stored, and then reads to the end. **Condition of the reader, not built.**
  If the row is still open, it becomes `unknown` with the reason
  `echo_unreadable`. The owner sees it, and only a person closes it. Nothing is
  sent again. A readable echo that is found later still counts. How the owner's
  mark is stored is open.
- `Drop` and `Untell` also count when they come first. The session remembers the
  round as never started, or the notice as withdrawn, and a later `Round` or
  `Tell` queues nothing. A lease that such a `Tell` ends still ends. The Trash
  and a reservation refuse neither command.
- **Notices are built** (`session/notices.rs` in the rules, `session_actor/inbox.rs`
  and `desk.rs`), each with a row in `core_session_notices`. No command says what
  it does to a notice: after each command the rules look where the notice is now,
  store a change and report it. So a new command cannot forget one.
  - A notice that was taken back, or that belongs to a cleared conversation, never
    leaves the queue, also when it comes back from the Machine later.
  - A message ID that the session used before it kept such rows is `unconfirmed`
    at once: it may have arrived, so nobody sends it.
  - A session without room for more refuses with `full`. The actor asks again after
    60 s. Nothing is lost and nothing is parked.
  - While the Hub has the session, `Tell` is refused as `reserved`. `Untell` is
    answered from the row alone: the session came back only once nothing could happen
    to a notice any more. Without a row it was never told, and is `withdrawn` for good.
  - A notice joins a running turn as `sending`. If the agent got it, it is over
    with that turn.
  - What a person removes from the queue, or rewrites, is `withdrawn`.
  - A message queues only. The Controller lets the queue go on, as after a timer.
  - `Cleared {generation}` says how often the conversation was cleared. Whoever
    clears it has to give it after the commit of the main Store. **Not connected
    yet**, and a condition for moving notices.
- **After a handoff** (Slice 5, decided by the coordinator on 2026-12-24). The turn
  that records an accepted handoff sends `Replaced {by, revision}` to
  `notices:<old>`. `by` is the direct successor only, with the revision of that
  handoff. "Continue here" sends it with no successor and a higher revision. Each
  hop passes its notices on by itself, because one hop in the middle can be taken
  back, and nobody could correct a name from the end of the chain.
  - The old session starts no turn for a notice, neither for one that waits nor for
    a new `Tell`. It still answers `Untell`.
  - Only a notice that is `withdrawn` is passed on. That includes one whose
    `Untell` came while it was being sent, if it certainly did not leave. An
    uncertain one is never passed on.
  - It keeps its notice ID through all hops, so the last session takes it once.
  - A cycle ends in "held": the notice stays where it is and the owner sees it.
    This is decided before the notice is withdrawn, because a session that gave a
    notice away answers a second `Tell` of it with `withdrawn`. The Hub has no
    limit for the length of a chain today, only this check for a cycle.
  - Test: random chains of handoffs, with hops taken back in between, end at the
    session that the Hub derives today (`Continuations::taken_over_by`).
    A cycle is the only difference it may have, named and with its own count: there
    the Hub names the last session before the repeat.
  - A purge of a session in the middle, with A replaced by B and B by C, goes in
    this order: A is told its new direct successor C, with a higher revision, and
    has answered, so nothing new reaches B; B passes on what it still holds, and C
    has taken it; only then B is purged. A crash at any point repeats the step and loses or doubles nothing.
    While a step cannot finish, the purge waits; it never drops a notice.
    Uncertain notices are recorded as uncertain and not passed on. Without a
    successor, the notices of B end as today.
- A notice names its origin (one of the seven of today), and its ID is the `cmid`
  of its prompt and echo. A client's `cmid` may not start like a notice's, as
  today. The actor writes nothing to `prompt_dispatches`; the calls side takes
  `sent` or `unconfirmed` from the session instead.

#### Commands per Provider

A session can move when everything its Provider offers works on the actor. The
code offers most commands for every Provider; no Provider package can turn one
off. The rest depends on what the running worker advertises, and the actor gets
that as an observation. So the first session of the first Provider already needs
all slices.

`server::session_actor::commands_tests` compares this table with the commands of
the WebSocket (`Inbound`) and with the writing operations of the Agent API below
`sessions`, `queue`, `drafts` and `tools.session`. It does not see HTTP routes
without a counterpart there, nor the mutations inside `sync`. For those the test
of the fence in slice 3 goes through `tools/session-mutation-inventory.json`.

"Slice" is the one that brings the command. "Outside" means that no session
decides it, or that it stays with its present owner.

| Command | Slice | Offered |
| --- | --- | --- |
| `submit`, `prompt`, `request_send_queued`, `queue.submit`, `queue.send` | 2 | Always |
| `cancel_submitted`, `remove_queued`, `edit_queued`, `clear_queue`, `reorder_queue`, `queued_to_draft`, `set_queue_editing`, `queue.edit`, `queue.remove`, `queue.clear`, `queue.reorder`, `queue.to_draft` | 1 | Always |
| `add_draft`, `edit_draft`, `remove_draft`, `clear_drafts`, `reorder_drafts`, `drafts.add`, `drafts.edit`, `drafts.remove`, `drafts.clear`, `drafts.reorder` | 1 | Always |
| `activate_draft`, `activate_all_drafts`, `drafts.activate`, `drafts.activate_all` | 2 | Always |
| `schedule_draft`, `unschedule_draft`, `drafts.schedule`, `drafts.unschedule` | 5 | Always |
| `move_draft`, `drafts.move` | 5 | Always. Two sessions, perhaps with two owners |
| `set_paused`, `sessions.pause` | 1 | Always |
| `cancel`, `permission`, `sessions.cancel` | 2 | Always |
| `retry_turn`, `sessions.retry` | 2 | Always |
| `force_push_queued`, `queue.force_send`, `queue.policy_set` | 2 | Always. Steering inside a turn only if the worker advertises it |
| `queue.release_hold` | 2 | For a person. An agent or an automation is refused |
| `cancel_subagent`, `sessions.cancel_subagent` | 2 | If the worker can stop one subagent |
| `btw_ask`, `btw_cancel`, `btw_discard` | 2 | If the worker advertises side questions |
| `open_session`, `sessions.wake`, `sessions.hibernate` | 2 | Always |
| `trash_items`, `restore_items`, `purge_items`, `delete_session`, `sessions.trash`, `sessions.restore`, `sessions.purge`, `sessions.delete` | 3 | Always |
| `reset_session`, `sessions.reset` | 5 | Always |
| `rename_session`, `sessions.rename` | 5 | Always |
| `set_config_option`, `sessions.configure`, `sessions.config_revert_restore`, `sessions.update_policy`, `sessions.context_rollover_set`, `tools.session_set` | 5 | Always. The choices come from the worker |
| `sessions.reload` | 5 | Always |
| `sessions.fork`, `sessions.duplicate`, `sessions.context_set`, `sessions.context_send` | 5 | Always. Without a native fork the new session gets the transcript as text |
| `sync` | 5 | Always. Only the title of a session. The order of the sidebar is `library`'s; what the review view shows (`mobile_review_state`) stays with the Hub, and no rule reads it |
| `new_session`, `sessions.create`, `sessions.delegate` | 4 | Always. Created in the main Store, then moved |
| `sessions.call_cancel`, `sessions.calls_dismiss` | Outside | The calls side |
| `reorder_sessions` | Outside | `library` |
| `sessions.review_open`, `sessions.review_fetch`, `watch_session_task_output` | Outside | Views |
| `auth_activity`, `connection_probe` | Outside | About the connection |
| `set_session_auto_resume`, `resume_turn`, `set_setting`, `sessions.sol_delegation_set`, `sessions.acknowledge_uncertain_effect` | Outside | Retired; accepted without effect |

#### What holds a prompt

Every condition under which the Hub keeps a prompt today, read from its code on
2026-12-23. **No session moves to the actor while a row below has no counterpart
or no passing test.** The Hub's rules still change, so
`server::session_actor::holds_tests` keeps a fingerprint of each function that
decides here, and a list of the places that give a prompt to the dispatcher. A
change to one of them fails the test until somebody has looked at this table.

Where the actor checks it:

- **Rules:** in the turn, from its own state or from the facts of the command.
- **Controller:** before it gives a `Drain`. The check only saves a useless turn;
  what must hold is checked by the handler as well.
- **Handler:** between the commit and the frame. A refusal is `NotApplied`, and
  the prompt goes back to the front of the queue. It leaves again by a new
  `Drain` only, which the maintenance loop gives as it does today.
- **None:** cannot occur for a session of the actor.

"Slice" before a test means that it comes with that slice.

| | Hold | In the Hub | Where | In the actor | Test |
| --- | --- | --- | --- | --- | --- |
| H1 | The worker is starting, crashed or in a turn; it stopped, and nobody may revive it | `hub_queue::gate`, `drain_head_inner` | Rules | `Gate::status`, `revive` | `every_hold_of_the_gate_keeps_the_prompt_even_from_its_owner`, `random_commands_decide_the_same_as_in_the_hub` |
| H2 | Another prompt is in flight or on its way | `gate` | Rules | `Gate::free`; an unconfirmed prompt counts as well | `random_commands_decide_the_same_as_in_the_hub`, `an_unconfirmed_prompt_holds_the_queue_until_there_is_evidence` |
| H3 | In the Trash, or on its way there | `gate`, `refuse_trashed` | Rules | `Gate::trashed`; the handler asks again | `every_hold_of_the_gate_keeps_the_prompt_even_from_its_owner`, `a_session_reserved_for_the_trash_sends_nothing` |
| H4 | An interrupting message owns the next turn | `gate`, `dispatch_interrupt_once` | Rules | `Gate::delivery_hold` | `every_hold_of_the_gate_keeps_the_prompt_even_from_its_owner`, `random_commands_decide_the_same_as_in_the_hub`, `an_interrupt_that_nobody_confirms_holds_the_queue_until_a_person_releases_it` |
| H5 | A Clear runs | `gate` | Rules | `Gate::clearing` | `every_hold_of_the_gate_keeps_the_prompt_even_from_its_owner`, Slice 5 `a_clear_holds_the_queue_until_the_transcript_is_empty` |
| H6 | The conversation moves to another session | `gate` | Rules | `Gate::moving`; for an actor it cannot happen, see "Handoff" | `every_hold_of_the_gate_keeps_the_prompt_even_from_its_owner` |
| H7 | A native fork is being prepared | `gate`, `dispatch_interrupt_once` | Rules | `Gate::fork_staging`; for an actor it cannot happen, see "Fork and copy" | `every_hold_of_the_gate_keeps_the_prompt_even_from_its_owner` |
| H8 | The stored history cannot be read | `gate` | Rules | `Facts::unread` | `nothing_leaves_while_the_history_cannot_be_read`, `random_commands_decide_the_same_as_in_the_hub` |
| H9 | Paused | `queue::drain` | Rules | The same rule | `random_commands_decide_the_same_as_in_the_hub` |
| H47 | Paused because its prompts may already have been sent: a request of a person passes it, one of an agent, an automation or the Controller does not | `queue::drain`, `submit::placement`, `dispatch_interrupt_once` | Rules | `State::pause_reason`, `Refusal::NeedsPerson` | `only_a_person_goes_past_the_pause_of_a_settled_session_in_the_hub`, `only_a_person_goes_past_the_pause_of_a_settled_session_with_an_actor`, `only_a_person_sends_past_the_pause_of_a_settled_session`, `a_wakeup_of_a_settled_session_waits_for_a_person`, `a_notice_to_a_settled_session_waits_for_a_person`, `the_superagent_does_not_reach_a_settled_session`, `nothing_goes_to_the_worker_of_a_settled_session_without_its_queue`, `a_wakeup_of_a_settled_actor_waits_for_a_person`, `a_notice_to_a_settled_actor_waits_for_a_person`, `the_superagent_does_not_reach_a_settled_actor` |
| H10 | Somebody edits the head or a row | `queue::drain` | Rules | The same rule | `random_commands_decide_the_same_as_in_the_hub` |
| H11 | The head was requested and waits for its retry, or for its Machine | `queue::drain` | Rules | The same rule. The reason that sent the prompt back sets `awaits_target`; an arrival, a lasting refusal or an empty queue ends it | `random_commands_decide_the_same_as_in_the_hub`, `a_prompt_that_waits_for_its_machine_leaves_by_a_retry_only`, `the_wait_for_the_machine_lasts_until_an_arrival`, `an_actor_shows_what_it_waits_for` |
| H12 | The row is being withdrawn or steered | `head_decision` | Rules | `State::steered` holds the row for its operation. A withdrawal is one turn, so no row is held for it. A cancel of a steered prompt, or of one on its way, is remembered: it is dropped if it was certainly not delivered | `random_commands_decide_the_same_as_in_the_hub`, `a_row_that_is_steered_or_withdrawn_does_not_leave`, `a_cancelled_prompt_that_was_not_delivered_does_not_leave_again` |
| H13 | A completion notice that belongs to the session that took over | `holds_notice` in `head_decision` | Rules | `Context::TakenOver`: a notice that waits stays, everything else leaves. Moving it to the other session is Slice 5 (condition 5) | `notices_of_a_session_that_was_taken_over_stay`, `a_session_that_was_taken_over_keeps_its_notices_as_in_the_hub`, `a_notice_of_a_session_that_was_taken_over_waits` |
| H14 | A context change is not applied, or its delivery is preparing or unknown | `session_context::allows_dispatch` | Rules | `Facts::context` | `every_hold_of_the_gate_keeps_the_prompt_even_from_its_owner`, `an_open_context_change_lets_only_its_own_message_leave` |
| H15 | Somebody edits the context, or the agent is being advanced | `context_allows_dispatch` | Rules | `Facts::context`; both become operations of the actor | `every_hold_of_the_gate_keeps_the_prompt_even_from_its_owner`, `an_open_context_change_lets_only_its_own_message_leave` |
| H16 | A second automatic restart after a failure (`claude-code`), also when a program sends or retries such a prompt | `automatic_restart::start_unasked`, `refuses_start`, `refuses_send_now` | Rules | The same rule. The owner is never held | `random_commands_hold_automatic_restarts_as_in_the_hub` |
| H17 | The session closes | `wake_queued_call_notice`, `dispatch_superagent_once` | Rules | `Gate::trashed` is true from `Reserve` on, in the Trash, and while the session is deleted (`Close`) | `a_session_reserved_for_the_trash_sends_nothing`, `a_session_that_works_cannot_be_reserved` |
| H18 | A scheduled draft is edited, steered or came due in the Trash | `fire_scheduled_draft_at` | Rules | The same rules. A timer that comes due in the Trash is refused; a restore makes it an ordinary draft, and a move that was given up wakes it | `random_commands_decide_the_same_as_in_the_hub`, `a_timer_missed_in_the_trash_sends_nothing` |
| H19 | A draft of a transfer that has not ended | `activating_recovery_drafts` | Rules | `State::held_drafts`, as `transfer::touch_held` says | `a_restored_draft_waits_for_the_end_of_its_transfer`, `a_timer_waits_for_the_move_and_then_goes_off_in_one_session` |
| H20 | A super-agent prompt: the two sessions must be idle, unpaused and of one owner | `dispatch_superagent_once` | Rules | `Supervise` leaves in its own turn or is refused. The Hub says whether the other session takes part, and asks both again next to the frame. A prompt that comes back is gone | `a_supervised_prompt_is_refused_unless_both_sessions_are_idle`, `a_supervised_prompt_leaves_only_while_its_peer_takes_part`, `a_supervised_prompt_that_is_refused_on_its_way_is_gone` |
| H21 | The dispatcher is not running yet, or stops | `drain_head_inner`, `dispatch_preflight` | Controller | `Facts::open` | `nothing_leaves_while_the_controller_sees_no_way`, `the_queue_goes_on_only_when_the_controller_sees_a_way` |
| H22 | 32 prompts are being prepared | `run_dispatcher` | Controller | `Hub::dispatch_places`: the dispatcher and the lane take their places from the same 32 | `sessions_share_the_places_and_each_sends_one_prompt_at_a_time`, `the_dispatcher_waits_while_others_have_every_place`, `many_sessions_of_one_account_leave_as_through_the_hub` |
| H23 | The Machine is not connected, or was not heard yet | `resource_block`, `cut_off` | Controller | The same functions decide `Facts::open` | `the_queue_goes_on_only_when_the_controller_sees_a_way`, `an_actor_waits_for_its_machine_its_workspace_and_its_provider` |
| H24 | No capacity known, draining, all slots taken, or too little memory | `resource_block`, `memory_wait`, `admit` | Controller | The same functions, again in the handler | `the_queue_goes_on_only_when_the_controller_sees_a_way`, `an_actor_is_asked_only_when_its_way_is_free`, `a_refusal_before_the_frame_brings_the_prompt_back` |
| H25 | One start for each Machine and tick; maintenance decides on it now | `retry_waiting_sessions`, `admit`, `reload_lease` | Controller | The same loop gives the drains of both kinds of sessions: one order by the time they wait, one set of started Machines | `sessions_of_the_hub_go_on_as_before_there_were_actors`, `hub_and_actor_sessions_share_one_start_per_tick` |
| H26 | The workspace is being prepared | `retry_blocked`, `workspace_preparation::resume`, `refuse_unprepared_workspace`, also before a cleared worker is replaced | Controller | The same functions, again in the handler | `the_queue_goes_on_only_when_the_controller_sees_a_way`, `an_actor_waits_for_its_machine_its_workspace_and_its_provider`, `a_refusal_before_the_frame_brings_the_prompt_back` |
| H27 | The Provider is removed or repaired on the Machine | `retry_blocked`, `check_sync_dispatch_gates_locked` | Controller | The same functions, again in the handler | `the_queue_goes_on_only_when_the_controller_sees_a_way`, `an_actor_waits_for_its_machine_its_workspace_and_its_provider`, `a_refusal_before_the_frame_brings_the_prompt_back` |
| H28 | Sessions of a released account, or after an outage, start in turn; in a crash loop of the Controller they start later | `start_waits`, `start_wait`, `admit` | Controller | The same pace for both kinds of sessions. The handler takes the turn | `many_sessions_of_one_account_leave_as_through_the_hub` |
| H29 | The colocated workspace is not ready or not admitted | `dispatch_one`, `refuse_colocated_launch` | Handler | The same functions | `a_refusal_before_the_frame_brings_the_prompt_back` |
| H30 | The policy of the session refuses, or waits for evidence | `admit_dispatch`, `verify_required` | Handler | The same functions | `a_refusal_before_the_frame_brings_the_prompt_back` |
| H31 | The account is retired, held, limited, not admitted, still loading, or a signal is being stored; with `accounts.hold_after_restore`, a restore is not dealt with yet | `before_dispatch`, `handoff_refusal`, `revival_gate` | Handler | The same functions, in this order, the last one next to the frame | `a_refusal_before_the_frame_brings_the_prompt_back`, `a_hold_that_comes_during_the_preflight_stops_the_prompt` |
| H32 | The execution environment is lost, being recovered or not permitted | `recovery::preflight`, `start_session`, `try_queue` | Handler | The same functions | `a_refusal_before_the_frame_brings_the_prompt_back` |
| H33 | The linked context cannot be recorded | `claim_carrier_in` | Handler | The same function until Slice 5; then part of the turn | `a_refusal_before_the_frame_brings_the_prompt_back`, `an_open_context_change_lets_only_its_own_message_leave` |
| H34 | A notice is being settled, was read, or its claim is not clear | `before_notice_dispatch_in` | Rules | A notice is taken by its row. `Drop`, `Untell` and `sent` replace the claim. While a start moves the notices into the Home, all of them wait. A copy in the Hub's queue waits until the recovery has decided about its notice, and then goes unsent. A notice that the Machine refuses with proof that no agent has it, or that never left a connection that ends, comes back to the actor's queue. After the lost connection it leaves once when the Machine is back. After an unclear refusal it is unconfirmed, and nothing sends it again by itself. A report that comes twice or late changes nothing | Slice 3 `a_notice_that_was_read_or_withdrawn_does_not_leave`, `a_notice_that_never_left_a_lost_connection_waits_again`, `a_refused_notice_waits_again_and_leaves_once`, `an_unclear_refusal_never_sends_a_notice_again`, `an_unclear_refusal_never_sends_a_notice_to_claude_again`, `a_late_refusal_changes_nothing_about_an_uncertain_notice`, `an_actor_watches_the_hub` |
| H35 | The message ID was used, is reserved or belongs to somebody else | `record_dispatch_provenance_in` | Rules | `core_session_prompts` and `core_session_commands` | `a_very_old_repeat_is_seen_and_a_returned_prompt_is_not_a_repeat`, `an_id_the_controller_makes_again_is_refused_only_while_it_is_open` |
| H36 | The old delegation setting is not settled | `sol_delegation::delivery::reconcile` | None | Import refuses a session with that setting | Slice 4 `a_session_with_an_unknown_setting_is_refused` |
| H37 | The P10 admission refuses, or an earlier attempt is uncertain | `dispatch_with_p10_guard` | Handler | The same functions; the attempt is named by the effect | `a_refusal_before_the_frame_brings_the_prompt_back`, `an_uncertain_attempt_of_the_admission_is_not_sent_again` |
| H38 | The first message of a continued session has no live worker | `waits_for_agent` | Handler | The same function: start the worker and give the prompt back | `a_refusal_before_the_frame_brings_the_prompt_back` |
| H39 | Restoring the native conversation timed out | `check_delivery_readiness` | Handler | The same function; only a Reload ends it | `a_refusal_before_the_frame_brings_the_prompt_back` |
| H40 | The worker is going to sleep | `check_delivery_readiness` | Handler | The same function | `a_refusal_before_the_frame_brings_the_prompt_back` |
| H41 | The placement is not permitted, or the session is controlled by a call or run | `authorize_prompt_delivery` | Handler | The same function | `a_refusal_before_the_frame_brings_the_prompt_back` |
| H42 | The configuration of the worker is not applied yet | `reserve_for_write` | Handler | The same function | `a_hold_that_comes_during_the_preflight_stops_the_prompt` |
| H43 | The account closes, or its turn is not there, when the frame is written; or the frame starts a worker in a crash loop | `account_gate::admits`, `account_gate::brakes` | Handler | The same function. The command waits in the transport as today | `a_command_that_waits_while_the_account_closes_is_never_written` |
| H44 | The prompt cannot be stored before it is sent | `admit_and_track_prompt` | Handler | The effect is stored in the turn, before the handler runs | `a_prompt_its_text_and_its_effect_are_one_commit` |
| H45 | The session was interrupted by more than a restart, and an automatic prompt came back | `retry_waiting_sessions`, `returned_dispatch_head`, `cut_off_by_restart`, `Hub::waits_for_a_person` in `drain_head_inner` | Rules | `State::waits_for_a_person`; maintenance shows the reason. See "After an interruption" | `a_session_that_was_stopped_waits_for_a_person`, `a_stop_is_over_when_its_turn_ends_or_the_session_starts_anew`, `an_interrupted_actor_goes_on_only_after_a_restart`, `an_interrupted_session_retries_as_in_the_hub`, `a_round_that_began_before_the_interruption_sends_no_returned_prompt`, `random_commands_decide_the_same_as_in_the_hub` |
| H46 | The start left the session out: its actor is not there, or no ledger says who has any session | `context_allows_dispatch`, `refuse_trashed`, `check_launch_gate` | Handler | The same functions. The actor takes no command either | `nothing_leaves_while_nobody_knows_which_sessions_moved`, `a_refused_launch_is_not_a_failed_worker` |
| H48 | The Machine or its worker refused a notice, so it certainly did not leave. The next try comes after 2 s, then after twice as long, up to 60 s. After 10 refusals it waits for a person or for its Machine to connect again; without them a changed session gives it one try an hour at most. Only this notice waits, and queued prompts of a person go before it. A prompt that the store could not record stays until a person sends it, for every Provider, and so does what is queued behind it | `note_notice_refused`, `refused_notice_stays`, `pass_refused_notices`, `head_decision`, `keep_for_person` | Rules | A refused notice stays in the queue. Maintenance tries it once an hour, ten times at most, with all its gates; a new Controller begins again with a whole hour. So does any prompt that the store could not record, and until it leaves the session shows that reason. Not for a session of Claude or of another protected Provider, where it shows the reason and waits for a person, as at the Hub. A session with such a prompt behind another one does not move | `a_prompt_that_was_not_recorded_gets_a_slow_try`, `no_protected_provider_is_tried_again_by_itself`, `a_prompt_that_was_not_recorded_says_so_and_waits_for_a_person`, `running_again_and_again_does_not_send_it`, `a_sleeping_worker_is_not_woken_for_it`, `a_restart_with_a_live_worker_does_not_send_it`, `a_prompt_that_was_not_recorded_leaves_only_for_a_person`, `a_prompt_that_was_not_recorded_stays_while_another_one_goes`, `a_notice_to_claude_that_the_lane_refused_gets_no_slow_try`, `a_notice_to_claude_that_the_dispatcher_refused_gets_no_slow_try`, `a_refused_notice_gets_ten_slow_tries_and_leaves_once`, `an_unclear_refusal_gets_no_slow_try`, `the_gates_of_maintenance_hold_a_slow_retry`, `a_lasting_refusal_is_not_offered_again_by_itself`, `a_worker_that_refuses_for_ever_gets_ten_offers_a_day`, `all_queued_prompts_of_a_person_go_before_a_refused_notice` |

**After an interruption** (H45). An automatic prompt that certainly did not
leave starts an interrupted session again only when nothing but a restart ended
the turn.

The Hub's drain and the actor's drain both decide this from the state they hold
when they take the head. Maintenance may have read the session before it was
interrupted, so its own answer is not the last one. In the Hub a prompt counts
as returned before its row is back, and the end of an earlier send does not clear
the wait of a prompt that came back since
(`a_retry_that_meets_a_returning_prompt_knows_that_it_came_back`,
`the_late_end_of_a_send_keeps_the_wait_of_its_returned_prompt`).

This rule is for a prompt that came back. A new wakeup, completion notice or
other automatic prompt still starts an interrupted session, also one that a
person stopped, when its queue is empty and no hold applies
(`an_automatic_prompt_revives_a_stopped_session_with_an_empty_queue`). That is
today's deliberate behaviour, and the actor keeps it until the owner decides
otherwise.

The actor copies these parts:

1. `request::returned_dispatch` with its argument `cut_off`, and
   `request::retires`, which keeps the wait of a prompt that may not go.
2. `restart::cut_off`. The actor knows the origin when it interrupts the turn,
   so it stores `restart::Interruption` in its state instead of reading it from
   the text of the newest lifecycle event.
3. The stop that somebody asked for (`session_stop_asked:` in the Hub). It is
   noted before the worker is told, and the stop never waits for the Store. It
   ends when that turn ends, a prompt of a person leaves, a person retries or
   resumes, or the session starts again. A cancelled end that arrives after the
   interruption is only the answer to the stop and does not end it
   (`restart::ends_stop`). A stop command of the actor sets it in
   its own turn; if that commit fails, the stop still goes to the worker. Import
   carries it.
4. The reason `wait_reason::STOPPED`, of the kind `stopped`.
5. A stop also ends the right to the retry of the execution Machine
   (`awaits_target`) for an automatic prompt.

The actor hears of an interruption, a stop and a resume from the Hub, as the next
part says. Test, on an actor: `a_stop_that_the_restart_overtook_still_holds`.

**What the Hub tells an actor.** The Hub keeps on projecting the worker. At each
place where it decides something about it, it also gives the decision to the
actor (`Hub::tell_actor`), under the same lock, so the actor hears everything in
the order in which the Hub decided it. The report is a command of the rules:

| Report | Given by |
| --- | --- |
| `StatusChanged` | `set_status_if_revision`, with the reason the Hub gives to its own rule. A repeated `Busy`, or a repeated `Running` while nothing waits, is left out |
| `Reloading` | `begin_provider_auth_recovery`: only the status changes |
| `TurnStarted`, `TurnObserved`, `TurnEnded` | `note_turn_started`, `sync_active_turn_id`, `end_turn` |
| `Over` | Each place where the Hub's slot comes free after a prompt was handed over. It names the actor's own epoch |
| `WorkerHoldsPrompt` | `adopt_worker_pending_prompt` |
| `AskStop`, `LiftHold`, `StopOver` | `note_stop_asked`, `lift_automatic_hold`, `end_stop` |

`session_actor::reports::Reports` brings them to the actors, one after another for
each session. A report that the ledger does not take is given again every two
seconds under the same operation ID. It holds back its own session and no other.
A stop does not wait for any of this: the worker is told at once, as today. A
report that is lost with the process is made up for after the next start, as
"After a start" says.

`Over` can come before the Machine's word that the prompt arrived. Then the actor
remembers it, and `Delivered` frees the session. It never confirms an uncertain
prompt. Tests: `an_actor_that_hears_of_its_worker_decides_the_same_as_the_hub`
(the random comparison, with nothing but these reports),
`the_next_prompt_leaves_when_the_hub_sees_the_turn_end`,
`a_report_that_fails_is_brought_again_and_holds_only_its_session`.

For its own readers the Hub keeps a copy of what an actor committed last
(`ActorView`: the message IDs of its prompts and drafts, when its timers are due,
paused, and the prompt that leaves). A session that is deleted for good takes its
copy, its slot and its waiting reports with it
(`a_deleted_session_leaves_nothing_behind`). The copy changes after the commit and
before the actor's next turn. A new process shows the state of every actor
(`Reports::show_all`) before one takes a command. An actor that nobody could read
yet counts as paused and busy.

**After a start.** Reports that the ledger did not take are gone with the
process. The next one brings each actor to the real state of its worker
(`session_actor::evidence`), once per session, after the Machine of the session
reported everything it has. It sends nothing. In this order:

1. *The open prompt.* An uncertain prompt, or one that arrived and whose turn the
   Hub does not see any more, is searched under every message ID it may have had:
   in the transcript, in the transport and in what the worker holds. If it is
   found, the actor hears `Delivered`, and then `Over` when its turn is over. If
   everything could be read and there is no trace, it hears `NoTrace`, and the
   text becomes a draft that only a person sends. While something cannot be read
   or the worker may still have it, nothing is decided and the queue waits.
2. *The rest.* The actor hears the status, a stop that the Hub has stored, the
   prompt or turn that the worker is in, or, if the worker is in none, that the
   turn is over. So a missed turn end cannot hold the queue for ever. None of
   these confirms an uncertain prompt; only step 1 does, by evidence.
3. *Records of prompts that the actor has forgotten.* The turn seemed over, but
   the worker never confirmed the prompt. If the transcript shows it, the record
   is retired. Otherwise the text becomes a draft that only a person sends.

While the Machine keeps output that is not stored yet, none of the three decides
anything: the echo may be in it
(`an_open_prompt_waits_for_the_output_that_the_machine_keeps`).

A record is retired only after the actor has stored the result, so a crash at any
point repeats the comparison. One limit stays: if the report of a normal turn end
or of `LiftHold` is lost, automatic prompts stay held until a person writes or the
next turn ends normally. That is too strict, never too loose. The queue shows why:
`wait_reason::FAILED_AGAIN`, or `STOPPED` for an interrupted session
(`an_actor_whose_session_failed_again_shows_why_its_prompt_waits`). It is only
shown and changes nothing about what leaves. Still missing: the line in the
transcript that the Hub writes once for the first prompt it holds
(`Event::AutomaticPromptsWait` has no reader yet). A stop that was lost
comes from the Hub's stored note.

At the live start `Reports::show_all` runs before a Machine connects and before an
actor takes a command. Tests: `reports_lost_with_the_process_are_made_up_for_after_the_start`,
`the_next_process_finds_that_a_prompt_arrived`,
`a_prompt_of_an_earlier_process_stays_with_the_actor`.

**The readers of the Hub's queue.** The Hub's own queue of an actor's session is
empty, and nobody may take that for idle. `Hub::waiting` answers for both kinds of
session: paused, how many prompts wait, and whether one is on its way. A prompt
that left the actor's queue counts as in flight before the Hub has its slot, as in
the Hub, where both happen at once. Fork, rollover, hibernation, wrap-up,
triggers, superagent, intake, re-pin, reclaim, Trash, the change of an agent,
session lists and the Agent API ask it, most of them through `session_info`.

- `every_reader_of_the_hubs_queue_knows_of_the_actors` finds each function of the
  Hub that looks at its own queue, drafts, pause or slot. A new one asks, or is
  listed with its reason. `every_reader_of_the_stored_queue_is_known` does the same
  for the main Store.
- `nobody_takes_the_session_of_an_actor_for_idle` compares the readers for a
  session of the Hub and one of an actor in the same state.
- The rows themselves, with their texts, are beside the view (`ActorRows`). The
  Agent API and the clients read them there (condition 11). While they are not
  known, the Agent API refuses to read them, and a client gets no queue instead of
  an empty one.
- A child that failed to start is not retired by itself while an actor has it.

The retry has no path of its own: it takes one turn of H25 and H28 and passes
H23 to H44. A refusal before the worker starts is tried again at each tick of
2 seconds at most, without a start. A start that fails makes the session
crashed, and there H16 allows one more start.

Conditions for the tests and for the lane, decided on 2026-12-23:

1. `a_refusal_before_the_frame_brings_the_prompt_back` is a table with a named
   case for each row and each refusing function. It fails when a row that names
   it has no case.
2. The counters and paces of H22, H24, H25 and H28 are one shared state for both
   kinds of sessions, not two copies with equal limits. The test runs both kinds
   on one account and one Machine and checks the total.
3. A `NotApplied` that repeats is not tried again sooner than today for the same
   reason. A refusal of the account (H31, H43) stops the lane for that account
   and does not go through its other sessions. Tested with the Claude fake.
4. A command that waits in the transport while its account closes (H43) is not
   written after a restart of the Controller either.
5. H12, H13, H17 and H20 have a counterpart. For H13 it only holds: the
   settlement of a handoff (`session_context::settlement`) moves the notices of
   the Hub's queue and does not see those of an actor. Until Slice 5 moves them,
   a session that was taken over must not have its original retired while its
   actor has a notice, so this prevents the first move. The calls that steer give
   it their commands. The Trash of `library` and the superagent do not yet;
   `session_actor::reports::supervise` is the way for
   the superagent.
6. A prompt that the worker returns after the Machine accepted it goes back to
   the actor, not into the Hub's queue. The worker's report is acknowledged only
   after the actor's turn is stored. If that takes longer than a moment (250 ms,
   once for each return), the output of this session stays with the Machine and
   the session is paused, as when the ledger takes nothing. The connection stays,
   and so do the other sessions on it. The Machine is asked for the return again
   until the actor has stored it. Test:
   `an_actor_that_cannot_be_read_stops_no_other_session_of_its_machine`. A pause
   needs a session whose transcript is in the ledger, which the import asks for.
   If the turn had already ended for the actor, `CameBack` takes the text once.
   Test: `a_prompt_returned_after_its_acceptance_goes_back_to_the_actor`.
7. A prompt of an earlier process belongs to the actor as well. The Hub makes no
   draft of its own from it; the actor keeps it as unconfirmed until there is
   evidence ("After a start"). The record of a prompt in flight names the actor's
   attempt, which identifies it exactly, also in the next process. Tests:
   `a_prompt_of_an_earlier_process_stays_with_the_actor`,
   `the_next_process_finds_that_a_prompt_arrived`.
   A prompt that the Hub sent before the actor had the session has a record
   without an attempt. When it comes back or leaves no trace, `Inherited` makes it
   a draft of the actor, once, and never a prompt in the queue. Test:
   `a_prompt_the_hub_sent_before_the_actor_had_the_session_becomes_a_draft`. The
   import still refuses a session with such a record, and one with a command in
   the transport of its Machine (Slice 4): the Hub's ways for a command that was
   refused or not written before a disconnect do not know the actor.

8. A turn that ends before its acceptance is heard frees the session. Test:
   `a_turn_that_ends_before_its_acceptance_is_heard_frees_the_session`.

9. Maintenance asks for the heads of all sessions every two seconds. It loads
   only sessions that have an item; one without has an empty queue. On
   2026-12-23 that was 14 of 1,318. Test, with 1,500 owned sessions:
   `the_heads_of_many_sessions_are_read_quickly`.

10. A drain that the ledger fails waits for the next round. It sends nothing
    twice, and no other session of the Machine starts in its place in that round.
    Test: `a_drain_that_the_ledger_fails_neither_repeats_a_prompt_nor_gives_its_turn_away`.

11. The functions that `readers_tests.rs` lists as `Command` change or read rows of
    the Hub. Before the first move each one goes to the actor or refuses its
    session, and none can send a prompt past the actor. The client and the Agent API
    then show the actor's rows with their texts.

    The inventory, decided on 2026-12-24. A command of a client is turned into a
    command of the actor where it enters (`client_commands::actor`: the socket, the
    Agent API and the prompt route of a session). Behind that, each function of the
    Hub that changes rows refuses the session itself, whoever calls it, so a
    forgotten caller queues and sends nothing.

    | Functions of the Hub | What a client's command becomes | Why |
    | --- | --- | --- |
    | `submit_inner` (`submit`), `add_draft_with_origin`, `edit_queued`, `remove_queued`, `clear_queue`, `reorder_queue`, `queued_to_draft`, `edit_draft`, `remove_draft`, `clear_drafts`, `reorder_drafts`, `schedule_draft`, `unschedule_draft`, `activate_draft_with_front`, `stage_regular_draft_activation`, `activate_all_drafts`, `set_paused`, `set_queue_editing_with_token`, `release_queue_editing_if_epoch` | The command of the same name | The rules have each of them, compared with the Hub at random |
    | `force_submit_with_provenance`, `drain_now`, `retry_turn` | `SubmitFirst` | Placing and sending are one commit, where the Hub takes two steps |
    | `promote_queued`, `request_send_queued_as`, `hold_queued`, `held_send_replay` | `SendNow` | A send that has to wait comes back to the front with its request |
    | `withdraw_queued_by_cmid`, `cancel_steered`, `drop_unsteered` | `CancelQueued` | One command also finds a prompt on its way |
    | `reserve_recovery_draft_activation`, `begin_durable_recovery_draft_activation`, `commit_recovery_draft_activation` | `SendDraft` | One commit needs no reservation |
    | `fire_scheduled_draft_at`, `take_due_deferred_drafts`, `lift_hold` | None: the actor's own wakes and reports | The Hub has no timer for these drafts |
    | `front_submit_with_outcome` | `SubmitFirst` | As a message for the front |
    | `wrap_up_queued_row`, `activate_draft_wrap_up`, `validate_recovery_draft_for_wrap_up` | `WrapUp` | One command with all their checks: pause, editor, author and steering |
    | `try_enqueue_wrap_up_hint` | None: it reads the rows of the actor | The hint names the turn that the client saw, and goes only while the message is the actor's next one. An edit in the same moment can come after the hint. Then the turn ends early and the edited message follows; nothing is sent twice |
    | `reserve_steer_source`, `commit_steer_reservation` | `Steer`, then `Steered` | The row is held under the ID of the operation until the worker has answered |
    | `publish_delivery_hold`, `dispatch_interrupt_once` | `HoldDelivery`, `ReplaceTurn`, `ReleaseDelivery` | The hold and the prompt that ends it are commits of the actor |
    | `move_draft` | `OfferDraft`, `Transfer`, `OfferEnded` | Two actors take part ("Moving a draft"). Between an actor and a session of the Hub it is refused |
    | `with_restored_draft`, `reserve_draft_for_transfer`, `stage_atomic_draft_removal`, `stage_atomic_draft_restore`, `snapshot_for_staged_transfer`, `commit_durable_draft_transfer` | `Transfer` | `library::sessions` asks the actor or the Hub. Today's SQL transactions between a session and the Trash refuse an actor's session; `library::actor_moves` takes its drafts there and back |
    | `rename_session`, `auto_title`, the title in `update_session_cwd` | `Rename` | A made title names the one that it replaces |
    | `set_owner_config_preference` | `Configure` | The Hub shows only what the actor has stored |
    | `set_config_options` | `Corrected` | Only for a choice that the worker no longer offers. Its snapshot stays in the Hub |
    | `apply_rename_sync` | `Rename` | The ID of the change is that of the operation, so a repeat only confirms |
    | `remove_draft_if_unchanged` | `Transfer` that nobody takes | The actor compares the draft in the commit that lets it go |
    | `submit_context`, managed prompts, `submit_plain`, wakeups and notices through `submit_inner`, `remove_queued_by_cmid` | Refused | They move with the leases (Slice 5) |
    | `requeue_dispatch_inner`, `retry_held_for_editing`, `end_explicit_intent`, `explicit_head` | None | A returned prompt goes to the actor by `end_actor_prompt`; maintenance has the actor's own heads |
    | `queue_facts`, `drain_decision`, `drain_head_inner`, `only_unasked_rows`, `queue_row`, `head_command`, `restore_dispatch_intent`, `prompt_already_accepted_excluding_draft`, `settle_restored_cancels`, `drop` (two) | None | Parts of the functions above, or no rows are left to find |

    A refusal has a plain reason and changes nothing. Automations that add a prompt
    or a draft themselves are refused as well until Slice 5 gives them the actor.

    **Prompts of programs that people do not type.** A widget and the external
    intake give their prompt to the actor by the same command as a client. The
    intake finds the session by the key of the alert. Its message ID follows from
    the key of the request and the session, so a request whose answer was lost is
    no second prompt, also after a restart. If the actor did not store the prompt,
    the caller gets an error and can ask again. Tests:
    `client_commands/intake_tests.rs`, `widget_interactions.rs`.

    **Drafts between a session and the Trash.** Archiving a draft, taking it back
    and undoing a copy work for an actor's session as for one of the Hub, with the
    same answers. The library records the move, the actor decides it, the library
    follows ("Moving a draft"). A crash or an error in between leaves the draft in
    one place, and the next start ends the move. Without the domain `library` in
    the ledger these are refused. Tests: `library/tests/actor_routes.rs`.

    **Taking back a change of the agent.** This is one transaction of the main
    Store over both sessions. The checks come first and read the actor's rows. Then
    each of the two sessions that an actor has comes back to the Hub, and the
    transaction runs there. A session that is busy does not come back, and nothing
    changes. Tests: `real_start/sessions/cancelling.rs`.

    **What a client hears.** The answer comes after the commit. A command that the
    ledger could not store is refused, and the text stays in the composer. If the
    answer of the actor was lost, the Controller asks once more with the same
    operation ID, and after that whether the ledger has the ID. If nobody can say,
    the client hears that the result is not known, and nothing is confirmed. A
    repeat shows the rows again, so a client also sees a commit whose answer was
    lost. The prompt route answers 503 then and keeps no result, so the same
    request can be made again.

    **The maintenance of an operator.** `execution::recovery` replaces the
    execution environment of a session. It pauses the queue at the actor before
    it writes anything. If the pause is not certain, the operation fails with the
    reason, the session goes on working in its environment, and the same request
    can be made again. Each attempt is a pause of its own, so a repeat also
    pauses a queue that the owner let go on. If a later step fails, the queue
    stays paused. Automatic recovery does not pause, as in the Hub. Tests:
    `client_commands/maintenance_tests.rs`.

    **A message for the running turn.** The actor remembers what the Controller
    does with the worker, so that no message goes two ways:

    - *Steer.* `Steer` uses up the message ID and holds the queued row, if there
      is one, before the worker hears of it. After the answer the row leaves, or
      it is free again. If the answer is not known, the row stays held. Nothing
      sends it again; a person can remove it.
    - *Interrupt.* `HoldDelivery` stops the queue before the turn is cancelled.
      `ReplaceTurn` ends the hold and sends the message in one commit, also in a
      pause. It is refused until the actor has heard that the turn ended, and the
      Controller asks again for ten seconds. If the cancel was not confirmed, the
      queue stays held until somebody releases it, as in the Hub. A crash between
      both leaves it held too.
    - A second operation is refused while one holds the session.
    - If the ledger does not store the first of these commits, the worker hears
      nothing.

    **A draft on its way.** `core_session_transfers` keeps the answers to the
    library and to other sessions, and `State::held_drafts` the drafts that wait
    for the end. The import, the way back and the purge of a session
    must look at both: a session with an open transfer or an offered draft
    neither moves nor is purged. An answer that cannot be read stays open, and
    its draft stays held; the other drafts of the session go on, because the
    state says which one it is. Before the first move of a session, a start calls
    `settle_moves` before it arms timers and lets clients write.

    **Known differences from the Hub:**

    - A prompt that comes back keeps its item ID.
    - A draft can have the message ID that the first message for a new agent gets
      (`context-<operation>`). At an actor both stay, and the message leaves once.
      The Hub keeps the draft, but the message is neither sent nor in any row, and
      the receipt says `accepted`. The Hub is not changed. Clients choose random
      IDs for drafts, so this needs an ID that somebody chose on purpose. Test:
      `a_draft_with_the_name_of_the_first_message_is_not_lost`.
    - Somebody who changes a queued prompt of another author, or makes a draft of
      it, becomes its author, and it loses its message ID. Clients take another
      way in the Hub (`apply_or_preview_owner_notice_withdrawal`). There an edit
      by somebody else than the owner changes the author too, but the message ID
      stays. An edit by the owner and a move to the drafts keep the old author.
      An edited wakeup or scheduled draft keeps its ID on every way, so it still
      waits after a failed automatic start.
    - Cancelling the row that is open in an editor closes that editor.
    - A queued prompt that may have joined a turn cannot be edited. The Hub lets
      a client change its text, and holds the row all the same. Test:
      `a_queued_prompt_joins_the_turn_once_or_stays_where_it_was`.
    - A repeated Send of a prompt that the actor had and that is gone is confirmed.
      It does not run again.
    - Send now for an account that is held leaves the queue, is refused by the
      dispatcher and comes back to the front with its request.
    - A Send now that is repeated after it took effect is answered as handled. The
      Hub has a receipt only for one that was held.
    - If the running turn cannot be stopped for a prompt, the client hears that,
      but the command is not refused: the prompt is stored.
    - A Send now that is too old is refused as too old, also when it was handled
      before.
    - One operation joins one message to a turn. If its ID comes with another row,
      the actor refuses it and keeps the first row held. The Hub's function
      (`reserve_steer_source`) takes the new row and frees the first, which might
      reach the agent twice, and it forgets on that row that a client took it
      back. No client gets there: both kinds of sessions refuse such an ID before
      (`send_native`). The Hub is not changed. The random comparison found this
      (seed 53438).

    A scheduled draft that came due can go back to the drafts. If a program and not
    the owner then sends it to a Claude session that failed, it counts as the one
    automatic start. If that one is used, or the draft could not leave at once, the
    command is refused and the draft stays where the owner sees it and can send it.
    So does one that may have been delivered. This holds in the Hub since 2026-12-24
    (`refuses_draft`) and in the actor; the random comparison had found that the Hub
    let such a program start a failing session again and again (seed 191063). Tests:
    `a_program_that_sends_a_draft_of_a_timer_does_not_pass_the_hold`, and in the Hub
    `a_program_does_not_restart_a_failing_session_again_and_again` with a fake worker.

    Tests:

    - `no_command_of_the_hub_touches_the_rows_of_an_actors_session` calls each
      function that refuses with rows that somebody left in the Hub, and once more
      for a session of the Hub, where the same call has to do something.
      `every_function_that_refuses_is_called_here` keeps its list complete, and
      `every_command_of_the_hub_refuses_the_session_of_an_actor` compares it with
      the list of the readers.
    - `random_commands_of_a_client_do_the_same_for_both_kinds_of_session` gives the
      same commands of a client to a session of the Hub and one of an actor, for
      `codex` and `claude-code`, and compares the rows that a client sees and the
      prompts that leave.
    - `a_new_process_shows_the_same_rows`, `a_repeated_command_has_one_effect`,
      `many_clients_at_once_send_one_prompt_and_queue_each_other_once`,
      `a_send_now_for_a_held_account_waits_with_its_request`,
      `a_ledger_that_fails_queues_nothing_anywhere_and_the_client_hears_so`,
      `a_repeat_shows_the_rows_that_the_hub_did_not_hear_of`,
      `a_prompt_waits_in_a_pause_until_somebody_sends_it`,
      `what_an_actor_does_not_offer_is_refused_with_a_reason`,
      `a_saved_prompt_is_not_kept_twice_and_leaves_only_as_a_new_one`,
      `without_a_way_to_the_actor_nothing_is_queued`.
    - For both kinds of session, with a fake worker:
      `a_queued_prompt_joins_the_turn_once_or_stays_where_it_was`,
      `a_row_that_did_not_join_the_turn_is_free_again`,
      `a_message_id_reaches_the_agent_in_one_way`,
      `a_message_that_ends_the_turn_is_next_and_passes_a_pause`,
      `an_interrupt_that_nobody_confirms_holds_the_queue_until_a_person_releases_it`;
      and `nothing_reaches_the_turn_if_the_ledger_does_not_take_it`.
    - `the_rows_of_an_actors_session_read_like_those_of_the_hub` for the Agent API.
    - For both kinds of session, over HTTP:
      `a_copy_over_http_is_the_same_for_both_kinds_of_sessions` (with the new
      session) and `a_native_fork_over_http_is_the_same_for_both_kinds_of_sessions`
      (from the point where that session exists).
    - For both kinds of session, with a fake worker that can end its turn early:
      `the_agent_is_asked_once_and_only_for_a_stored_message` and
      `the_agent_is_not_asked_for_another_turn`.

What the drains of an actor do not cover yet, each to be closed before the first
move:

- Other code still takes the Hub's queue for the queue of the session, which is
  empty for an actor: a fork, a context rollover, a wrap-up, a trigger, the
  superagent, the external intake, the re-pin of a missing Provider and the
  Agent API. Some of them start work when a session looks idle. **No session moves before
  this is closed.** Slice 3 gives
  each of them the actor's queue, with a list that a test keeps complete.
- While the ledger cannot be read, sessions of actors are left alone. If it could
  never be read since the start, the Hub's own waiting sessions stay as well,
  because nobody can tell which are its own.

`has_waiters` and the Machine page count an actor's prompt as it was last read, at
most one round ago. Test: `a_waiting_actor_counts_for_its_machine`. The normal
end of a turn, and a person's stop or retry, lift the hold on automatic starts
(H16) as `lift_automatic_hold` does, and wake the drafts that waited. Test:
`a_normal_turn_a_stop_or_a_retry_of_a_person_lifts_the_hold`.

**A message ID that is taken.** The dispatcher sends a prompt under a new message
ID when its own belongs to a prompt of another origin. For a prompt of an actor
that ID is not random but `attempt_cmid(session, generation, epoch)`, so a search
after a crash can compute it. The epoch is new for each send. No client can give
a message an ID of this form. If the ID of the attempt is on record already, that
attempt was made before: the prompt does not leave and gets no third ID, it is
uncertain and waits for a person. "No trace" is accepted only from somebody who
looked for every ID in `sought`. The Hub's own prompts keep random IDs. Tests:
`a_taken_message_id_gives_way_to_that_of_the_attempt`,
`a_renamed_claude_prompt_is_not_sent_again_after_a_crash`,
`a_search_for_a_renamed_prompt_needs_both_message_ids`,
`a_client_cannot_give_the_id_of_an_attempt`.

**A prompt that is offered twice.** The lane offers one attempt once, and the handler
does not rely on that. Before a send it looks for an earlier one: the ID of the attempt
on record; another attempt under the same message ID in the ledger that neither came
back nor became a draft; or a send of the same author that the dispatcher noted since
the actor decided this prompt. That note is written before the send and outlives the
process. Each of them makes the prompt uncertain, and nothing is written. After a proven
refusal the actor decides anew, and that attempt leaves under the same message ID. A
clock that was set back can make a new attempt uncertain. If it was set back between the
decision and the send, only the lane stops a second offer. The next format of the ledger
can close that: each note has an order number of its session (`dispatch_seq`), and the
decision would store the one it saw. Tests:
`a_prompt_that_may_have_left_is_not_written_for_a_second_offer`,
`another_attempt_that_may_have_left_holds_the_same_message_id`,
`a_new_attempt_after_a_proven_refusal_leaves`,
`an_attempt_on_its_way_is_not_taken_twice`.

What a refusal means does not change: some are shown as a wait and tried again,
others stay until a person acts (`retain_failed_dispatch`). The actor learns
which it was from the same function, as `passes`, and stores that with the prompt
that came back. Maintenance offers only one that `passes`, or that nothing
refused: after a start above all. A lasting refusal, or one of an unknown kind,
stays one after a restart. A person's send, the end of a turn or a change of the
queue offers it again, as in the Hub. Until 2026-12-23 the drains did not match
the Hub here: they offered every prompt that came back once in two seconds.
Tests: `a_lasting_refusal_is_not_offered_again_by_itself`,
`a_lasting_refusal_is_not_retried_but_a_person_can_send`, and both random
comparisons. The actor's handler
calls the same functions as `dispatch_one`, in the same order, so a new condition
inside one of them holds for both. A new condition beside them does not, and
that is what the fingerprints are for.

#### Slices

Each is dark: nothing outside tests calls it.

1. State, rows and transitions of queue, drafts, turn and holds. The same random
   commands go to the Hub and to the actor, and both must show the same queue,
   drafts, flight and dispatches. Two differences are intended. A prompt that
   comes back keeps its item ID, so an open editor stays with it. A client's
   cancel of the row that is open in the editor closes that editor; the Hub
   leaves it, and the queue then waits for an edit of a row that is gone. An
   editor of any other row still holds the queue. Test:
   `cancelling_the_edited_row_closes_only_its_own_editor`.
2. Dispatch with its handler and a fake Machine. Crash tests before and after
   each step, and the `claude_safety` suite on the actor.
3. Leases, notices, rounds, reservation; the fence with its triggers.
4. Import and return, on a private copy of the live database: every session in
   and out again, equal in every column and setting.
5. Clear, fork and handoff, configuration and pins, timers, drafts to and from
   the Trash.

#### Decisions on the Session actor

Made on 2026-12-23.

1. **Prompts of sessions have a lane of their own** in the scheduler: at most one
   in flight per session, paced by today's account gate and spacing. The Packs'
   lane keeps its limits (req-ab5309). Conditions:
   - Concurrency and spacing per account are exactly today's. A test runs many
     sessions of one account through the Hub and through the actor.
   - The scheduler itself refuses `claude-code` until Stage 8, whoever calls it.
   - At a start, prompts that were certainly not sent leave one at a time through
     the gate, as today.
   - The change to the scheduler is reviewed on its own before it is merged.
2. **Widgets, pinned documents and folders stay out of Stage 7.** They stay in the
   main Store, keyed by session and outside the fence. Experiments are moved by
   their own track. The session asks one function for its assignment.
3. **The first session of a Provider moves when every command that Provider offers
   works on the actor.** The list of commands per Provider is kept here, and a
   test compares it with the code, so a new command cannot be forgotten. It comes
   with the first slice.
4. **Context identity in worker frames is not part of Stage 7.** Today's limit
   stays (`src/core/runtime_epoch_fence.rs`) until the next worker release.
5. **IDs made by clients are remembered for the life of the session**, as Core
   rows. A very old repeat is refused, and the client sees that.

IDs that the Controller makes keep their rule of today:

| ID | Made from | Used again |
| --- | --- | --- |
| Notice, managed call, super-agent prompt | The completion, call or operation | Never. Remembered like a client's |
| Prompt without an ID of its own, code intelligence | A new UUID | Never |
| Wakeup (`__wake__`) | Session and time of the wakeup | Never for one wakeup. A second firing of the same time is a duplicate |
| Scheduled draft (`__sched__`) | Session and draft | When the owner schedules the same draft again |
| Retry of a turn | Session and the message that is retried | When the owner retries the same message again |
| Continuation (`__cont__`) | Written by old releases only | Never made any more |

Using one of the last two again cannot repeat an uncertain prompt. While a prompt
with that ID is in flight or unconfirmed, the session refuses a second dispatch
of it. It leaves that state only by evidence, or by becoming a draft without a
timer. After that, only the owner sends it, schedules it or retries it. Each
dispatch has its own effect ID, so two of them are never taken for one.

### Moving preferences

Preferences move as one domain, for all owners at once. Three tables of the main
Store move: `user_preferences`, `user_preference_operations` (receipts, kept for
ever) and `user_preference_owners` (only the owner's write lock today).

**Writers.** HTTP, MCP and the Portolan import all end in
`Store::update_preferences_as`. The Session supervisor has its own, below. The first holds the configuration
barrier of the process, so these writes already run one after the other. `store/copy.rs` copies the
tables to another database.

**Readers.**

| Reader | When | On an error today |
| --- | --- | --- |
| Context renewal (`session_context/rollover.rs`) | **Hot:** before each dispatch | No renewal |
| Superagent projects (`superagent.rs`) | **Hot:** each routine MCP authorization; reads one JSON path of a document of 90 KB | The call is refused |
| Superagent settings and owners | Wake scan, editing, supervision | No wake, or refused |
| Skill settings | Review and delegation routing | `preferences_unavailable` |
| Admission ceilings and budgets (`p10_management`) | Admission of agent work | Refused |
| Session supervisor choices | Every observer round; opening a session | No supervision |
| Trash retention, document translation | Sweep; translation of a page | Nothing deleted; translation off |
| Portolan baseline | Start, before the Home opens | Start fails |
| Retired card labels, receipts, HTTP and MCP reads, step-up | On request | Unavailable |

All are asynchronous reads of the Store. No synchronous path and no cache reads
them. Several run before the Home opens, so the new place must be readable then.

**Shape.** One Rust actor per owner, `principal:<user>`. Its state is only a
write counter: one document is 90 KB today, above the 64 KiB limit of a state, and a hot
read needs one document or one path of it. The documents and receipts are Core
rows (`core_preferences_*`), written by the actor's own transition. The rules are
one pure function (`store/preferences/rules.rs`) that the SQL path and the actor
both call, so old and new cannot differ. It stays in the Store crate, because it
needs the rules of the renewal, skill and superagent documents that live there.

`Store` keeps its interface. It has one source for preferences: the main tables,
the Home ledger, or **lost**. The ledger is read through its own read-only
connections, which work before the Home opens. Writes need the open Home and
otherwise fail without an effect. A moved domain that cannot be read is an error
for every reader. It never falls back to the old rows or to the defaults.

**The move.** With the barrier held and no read running, a mark in the main
Store closes its tables (the reserved owner `matrix.preferences` in
`user_preference_owners`: 1 moving, 2 moved). Then all rows are read. One ledger commit then stores the rows unchanged,
compares them with what was read, records the counts and a digest, and marks the
ledger as used with its format. **This decides.** A read of the main tables
fails when the mark is there, and so does a write. A
failure before the ledger commit removes the mark, and the move can be repeated.
At start the ledger decides: if it has the domain, the mark is set again; if it
does not, mark 1 is removed and mark 2 means lost. The old rows stay as they are.
A test kills the process (SIGKILL) after the mark, after the read, inside the ledger
commit and after it. This does not cover a loss of power.

**Confirmations and Portolan.** An approved change also writes an approval, and
with Portolan an audit row, in the main Store. The ledger commit decides. It
carries these rows as an open item. The main transaction commits next and the item
is closed. After a crash between the two, the item is completed before the next
preference write and at start. Until then only the approval or the export is late.

**Way back.** The move needs ledger format 2, "preferences are in the ledger".
A release first ships as a reader of format 2 (`READER` 2, `WRITER` 0) and does
not move anything. A later release adds 2 to `WRITES`. The host then records floor 2
and refuses every release that cannot read format 2; without that floor the move
is refused. From the move on, the way back is a release that reads format 2. A
release from before that would show the old rows, so the host does not
activate it. If one must run, a person has to export the rows first. No such
export is built. The transcripts have a format of their own. Reader 1 and 2 are
claimed by releases that cannot read transcripts.

**Known gap.** The host's floor file must stay. If it is deleted after the move,
the host starts and activates any release again. A release from `2c7ef4d0e` on
still refuses by itself, because it reads the mark in the ledger. An older one has
no such check and would show the old rows. No code covers this: do not delete the
file, and restore it with floor 2 before any release is activated.

A restore of only one database is closed too: main tables marked as moved without
the domain in the ledger are **lost**, and preferences stay unavailable until the
matching ledger is restored.

**The Supervisor scope.** `session_supervisor` holds one owner's choices per
session. It is written without a receipt, and an entry goes away with its
session. Both places use the same function for it
(`session_supervisor.rs::edited`). In the main Store the entry leaves in the
transaction that deletes the session. In the ledger the owner's actor removes it
right after; if that fails, the cleanup at the next start does it.

A direct write after the move would only reach the rows left behind. A test names
the files that may contain such SQL.

- Verified-by: `test:components/store/src/store/preferences/sequence.rs::the_answers_of_the_sql_tables_are_unchanged`
- Verified-by: `test:tools/source-scans/preferences.rs::only_these_files_name_the_preference_tables`
- Verified-by: `test:components/server-runtime/src/server/principal/tests.rs::the_actor_answers_like_the_tables_over_random_changes`
- Verified-by: `test:components/server-runtime/src/server/principal/tests.rs::each_preference_decides_the_same_and_closes_when_unreadable`
- Verified-by: `test:components/server-runtime/src/server/principal/tests.rs::supervisor_choices_are_the_same_in_both_places`
- Verified-by: `test:components/server-runtime/src/server/principal/tests.rs::nothing_moves_before_older_releases_are_refused`
- Verified-by: `test:components/server-runtime/src/server/principal/tests.rs::a_start_moves_exactly_what_this_release_puts_in_use`
- Verified-by: `test:components/server-runtime/src/server/principal/tests/restart.rs::a_killed_move_leaves_the_preferences_in_exactly_one_place`
- Verified-by: `test:components/server-runtime/src/server/principal/tests.rs::an_interrupted_move_is_undone_or_finished_by_what_the_ledger_has`
- Verified-by: `test:components/server-runtime/src/server/principal/tests.rs::a_moved_domain_is_read_before_the_home_opens_and_written_after`
- Verified-by: `test:components/server-runtime/src/server/principal/tests.rs::a_change_cut_off_between_both_databases_is_completed_once`
- Verified-by: `test:components/server-runtime/src/server/principal/tests.rs::a_dropped_request_leaves_no_half_change`

### Moving the library

Status: both switches have moved live on 2026-12-24, in one start. How that is asked
for, the result, and who still names the old rows: `domains.md`, "Switching the
library".

`library` is one Rust actor for the Home. It moves in two switches, and both
come before the first session becomes an actor.

| Switch | Moves | Needs | Format |
| --- | --- | --- | --- |
| **A. Orders** | The mixed sidebar order (`workspace_item_order`) and the session order (`sessions.position`) | Nothing else | `LIBRARY_ORDERS` |
| **B. Folders and Trash** | Folders, places, draft documents, Trash operations and their receipts | The Hub as a member that can reserve (below) | `LIBRARY` |

The table under [Rollback floor](#rollback-floor) has all formats.

**Why folders cannot go with the orders.** Four transactions of the main Store
write folders together with something else. Splitting one of them without an
operation would break "all or nothing".

| Transaction | Also writes |
| --- | --- |
| `trash_idle_sessions` | Trash marks, places and cascade of sessions, after a check of their work |
| `atomic_folder_trash_only` and its undo | Places of sessions, parents and revisions of draft documents, the receipt |
| `replace_session_folders` when a folder is removed | Parents and Trash marks of draft documents |
| `replace_agent` | The new agent in folder defaults, with agents, routes and the receipt |

`translate_agent_folder` writes folder defaults alone, at the start.
Two more read folders inside a transaction: an agent cannot be archived while a
folder uses it, and a draft change checks its parent. The orders are written
alone, and nothing decides on them.

**Live sizes** (Workshop, 2026-12-22, one owner).

| Data | Rows | Bytes |
| --- | --- | --- |
| Folders | 10, of them 6 in Trash | 1,867 |
| Mixed order | 5,375 keys in one row; 4,082 name sessions that no longer exist | 145,474 |
| Sessions not deleted | 1,184: 403 in a folder, 494 placed at the top level, 287 follow their project | |
| Sessions in Trash | 292, of them 111 in a folder; largest batch 97 | |
| `session_trashed_with`, `session_sidebar_detached` | 313, 1 | |
| Draft documents | 26, with 34 history rows, 172 operations and 26 Trash rows | 10.9 MB |
| Folder-only receipts, folder imports | 0, 0 | |
| Native purges, worktree deletions | 453 (451 open, all Antigravity), 574 | 143 KB |

**Shape.** The mixed order alone is above the 64 KiB limit of a state, and 512
folders with defaults can be too. So the state holds only a write counter.
Everything else is Core rows, written by the actor's own turn:
`core_library_orders` (one row per list), `_folders`, `_places` (one per session
that a user has put somewhere), `_operations` with the sessions of each, and
later the documents with their history, Trash data and receipts. One index allows
only one open operation. A move into the Trash raises the revision of the moved
folders only, a restore that of all folders of the owner, both as today. The folder rules are already one type without I/O
(`SessionFolders` in `components/store/src/session_folders.rs`). The Hub and
the actor call the same functions, so there is no second set of rules.

**Commands and operation IDs.**

| Command | Operation ID |
| --- | --- |
| Set an order (A) | Process start and number of the write; the last one wins, as today |
| Folder create, rename, move, reorder, remove, defaults; place sessions | `user / state / mutation id` of the client. The IDs that Matrix makes itself (`create:<folder>`, `continuation-folder:<session>`) stay |
| Place beside: folder and both orders in one commit | `beside:<session>` |
| Trash, restore | New ID per request, made before the record |
| Folder-only Trash, undo | The receipt ID, `undo:<receipt>` |
| Permanent deletion of folders and drafts, removing a folder | `purge:<item>:<exact Trash time>`; the removal of a folder has the ID of its change |
| Draft document change, transfer, restore | The client's `operation_id` with its request hash. All 172 receipts move |
| Agent archive or replacement | The operation ID of the replacement |

Today the seen mutation IDs of folders are in memory only. The ledger recognizes
a repeat after a restart too, and the Hub confirms it to the client. A refused
change does not use up its ID, as today.

**Folders of several owners.** Today, removing a folder that holds a folder of
another owner moves that one up in memory, but only the rows of the first owner
are written. After a restart it names a parent that is gone. The ledger writes
the folders of every owner who has a changed one, in the same commit. The import
puts a folder whose parent does not exist at the top level, where the sidebar
already shows it, and keeps its position. It counts and logs them and drops none.
A Home with one owner is not affected.

**Only the folder.** Its sessions, folders and drafts move up, and one commit
writes that with the receipt. The Hub passes the sessions that show in the folder
only because of its project, and those that this user may not move. An undo
brings back what has not moved since, once. The pinned documents are elsewhere, so clearing it stays a step of its own after the commit, as
today.

**Permanent deletion** compares exact Trash times. Drafts go in one commit:

- *Drafts of a user:* all that were confirmed, or none. One that is moving between
  a session and the Trash counts as changed. One that is there only because its
  folder is in the Trash waits for an open folder operation.
- *An expired draft:* only if it is in the Trash since the time it was judged by.

**Removing folders** is recorded, because their pinned documents are elsewhere.
This is for folders of the Trash with those below them, and for removing a live
folder:

1. *Record.* `library` stores which folders go. The Hub names those that still
   have a session, and they stay. While a move into the Trash or out of it is open,
   none is removed.
2. *Clear.* Their pins go to the top level, under the lock of the pin placements.
   Doing it twice is harmless.
3. *End.* The folders go, if they are still as recorded. Drafts left in a folder of
   the Trash go to the Trash themselves, as today.

An open removal holds up no folder change, of any user: if a folder is restored or
changed meanwhile, that wins and the removal ends without removing anything. Only
a pin into the folder and a second removal of it are refused. A clearing that
fails or takes over 5 seconds is tried 3 times in all. The ledger counts, so a
restart starts no new count. Then nothing is removed, the user sees why, and the
folder can be removed again later, also under the same ID. Pins that were cleared stay at the top level.
Moves into the Trash and back do hold all folder changes of the Home, as today.

Sessions keep their own deletion, and `Forget` removes their places afterwards.
A folder deletion that still waits for a session is in memory only, so a restart
forgets it, as today; the retention sweep removes the folder later. `library`
never asks for the deletion of a native conversation: only the permanent deletion
of its session or an owner's Clear does.

**The import** copies folders, places, drafts with their history and receipts, and
the folder receipts in one commit, compares them with their source, and marks the
ledger with format `LIBRARY` in the same commit. It is refused while a session is
reserved or a draft transfer is open. It only copies: the switch leaves a mark in the
main Store first, and runs in a start, before anything writes there.

The import checks for reserved sessions and open transfers before it reads, not
inside its commit. So the switch checks both again in the start that moves, where no
other writer exists yet, and gives up if one is there. Then nothing can start one
before the commit. At each start, before the first permanent deletion, it ends the
reservations and draft transfers that an earlier process left open. Open removals of folders are resumed at each start, those recorded
before the process started, and from time to time after that.

**Members in the Hub.** While a session is still in the main Store, the Hub
answers for it, for all members of one operation at once:

1. *Record.* The Hub works out the member list with today's rules (owner,
   cascade, project binding, exclusions) and passes it in. `library` checks the
   folder part and stores the operation. It needs a deadline only once members
   are actors: until then one task runs all steps, and a start ends the rest.
2. *Reserve.* Under its lock the Hub sets `trash_pending`. Then the write queue
   is flushed, and one SQL transaction runs exactly the checks of
   `trash_idle_sessions`. It writes the Trash marks and cascade at once,
   together with one new row per member that names the operation. All guards
   against new work already read that mark, so they hold from here on without a
   change. The list does not show it yet.
3. *Decide.* One ledger commit moves folders and places and makes the operation
   final, or aborts it.
4. *Apply.* The Hub shows the result and deletes the reservation rows. After an
   abort it first removes the marks it has written.

At start, each reservation row is settled by what the ledger says about its
operation: a move into the Trash before sessions are loaded, a restore after
that and before any timer is armed (see "Timers"). One that is still open or unknown there is
aborted.
If the ledger cannot be read, the members stay reserved and take no work.
A backup copies the main Store first, so a Trash move between the two copies
leaves the marks behind the ledger. After a restore either side can be the older
one, and nothing says which. So the ledger has the marks too, in
`core_library_trashed` (session, time, kept): from the import, from *Decide*, and
from a way out of the Trash, which the ledger stores before the main Store.

**Marks after a restore.** While the library is in the ledger, each start
compares both lists before the Hub reads anything, once the reservations are
settled:

| The session is in the Trash | Correction |
| --- | --- |
| In both, since the same time | None |
| In both, since different times | The later time counts |
| Only in the main Store | It stays there and is *kept* |
| Only in the ledger | It goes there with that time and is *kept*. With open work, or if it was busy, it stays live and the ledger drops its mark |
| Only in the ledger, and it was deleted | The ledger drops its mark |

No permanent deletion takes a *kept* session: not the retention, not the
deletion of its folder or of the session it went with, and not a direct one. This
is an exception to the retention time, and only a restore can cause it. The list
shows it as kept, with the reason, and a refused deletion tells the user to restore
it first and then delete it. Once its user has restored it, it is like any
other session. A mark is never taken away, so no timer becomes due and nothing is
sent; no worker starts.

The main Store is corrected in one transaction, which also stores who is kept
(`session_trash_kept:<session>` with the time). The ledger follows once the Home is
open. A start that ends in between repeats the comparison and comes to the same
result. If both sides cannot be compared, or the library is lost, nothing in the
Trash is deleted until the next start.

What this cannot know: a session that its user has restored since the older
backup goes back to the Trash, or stays there, until it is restored once more. And
a kept session has left the group it was moved with.

An older release would not know that a session is kept, and could delete it. The
format of the library already keeps every release out that lacks this comparison,
so it has to be in the release that first reads the format.

Restore uses the same steps and clears the marks in *Apply*. A reservation is
refused while a deletion has claimed the member. When a session becomes an
actor, only the member that answers changes.

**Timers.** A scheduled draft or wakeup that comes due in the Trash is never
sent; it stays as a draft without a time. A restore therefore settles the missed
timers in a write before the one that clears the marks, as today. A start that
finishes a decided restore keeps to the same order: the sessions load with their
marks, the Hub settles their timers, and only then are the marks cleared.
Otherwise the start would find the timers overdue and send them. A move into the
Trash that is aborted arms what came due meanwhile, as today.

**What stays in the main Store after B.** Session state, work and parent edges,
and the owner, status and project of a session. They reach `library` as input,
and the reservation checks them again. `trashed_at_ms` and
`session_trashed_with` stay there as a copy for the SQL guards. `position` and
`folder_id` are no longer read. Native purges and worktree deletions are not
moved. They go with the sessions, so B restarts none of the 451 open purges.

**Today's locks.**

| Today | With `library` |
| --- | --- |
| `folder_tx_lock`, `folder_tx_in_flight` | The open operation. A second one, or a folder change meanwhile, gets the same "in progress; try again" as today |
| `begin_folder_tx` around a direct deletion | Refused while an operation holds the session |
| `purging_draft_folders` | An open purge operation on the folder |
| `closing` | Set by the purge operation. While sessions are in the Hub, a restart ends the claim as it does today, so a start sends no new stop |
| `trash_idle_sessions` | Split into Reserve and Decide |
| `atomic_folder_trash_only`, its undo, and removing a folder | One ledger commit, because places and draft documents are there too. The list of sessions that sit in the folder by project binding comes from the Hub |
| `draft_transfer_locks` | An open transfer on the document. One session takes part in one transfer at a time |
| `ordered_folder_change` for agents | An operation that holds folder changes; see "Agents" below |
| Order of folder removal and pinned documents | The removal is recorded, the pins are cleared, then the folders go. The lock of the pin placements stays |

**Agents** stay in the main Store until after Stage 8, so B comes first. The
transaction of the agent decides a replacement, and the folder part is a step of
`library` that can be repeated:

1. *Record.* `library` stores the operation under the operation ID of the
   replacement: the digest of the request, the source agent, and each chosen
   folder with its revision. If the ID comes back with another digest, the answer
   is `agent_conflict`, as today. The new agent is not recorded: each try makes a
   new ID unless it adopts one. The receipt of the agent does not name the source, so this is stored
   before the agent transaction. From here until step 3 no folder changes. The
   answer lists **every** folder outside Trash that uses the source agent, with
   its revision, because the digest that the user confirmed covers all of them
   and not only the chosen ones. The preview reads the same list without a record.
2. *Decide.* The transaction of the agent takes that list where it reads the
   folder table today and compares it with the confirmed one. It writes agents,
   routes and its receipt, and no folder.
3. *Apply.* `library` asks for the receipt of this owner and operation. If its
   digest is the recorded one, `library` writes **the agent named in the receipt**
   as `default_agent_id` and `_agent_epoch` into the chosen folders and ends the
   operation in one commit. A receipt with another digest changes no folder: the
   operation ends with `agent_conflict`. Without a receipt it only ends. If the
   answer cannot be read, the operation stays open and folders stay closed. Then
   the Hub publishes the folders.

**"No receipt" counts only after the transaction of the agent has ended.** A
request can be dropped or time out while that transaction still runs and commits
later. Ending the operation then would replace the agent and leave its folders
behind. Step 2 runs in the task of the request, because the approval of the user
belongs to that task, and it ends with it. The hold of step 1 has a task of its
own: a dropped request leaves it stored or not, never in between. Step 3 then
runs by itself, at once and every five seconds until it succeeds.
The question for the receipt also waits for a transaction that still
runs: it takes the turn of the catalog, begins a write transaction, locks the row
of the owner in `provider_account_registries`, and only then reads the receipt.
On SQLite the write transaction is the wait, on PostgreSQL that row. Until the
answer is there the operation stays open.

No lock covers the time between step 1 and the begin of that transaction. So
step 3 of an operation never runs while its steps 1 and 2 are live in this
process, also not from a sweep. After a restart none is live. The same holds for
archiving, which has no receipt.

A trigger raises `folder_revision` on every update of a folder row, also for a
replacement. The rows of one owner are always written together, so each folder
change raises the revision of all folders of that owner. `library` does the same,
and a preview is refused after the same changes as today. Step 3 raises the
revision too, so a repeat cannot compare it with the recorded one. It is safe
because the folders and the end of the operation are one commit: an operation
that has ended is not applied again.

*Archiving* has the same hold, also when a Blueprint deletes the agent. It has no
folder part, but its check covers folders in Trash too. It gets that second list
as input, and step 3 only ends the operation.

*The migration of old agents* (`translate_agent_folder`) is one more writer. It
sets `default_agent_id` directly at every start where a folder has none. It
becomes a folder command that changes nothing if a value is there, and it leaves
`_agent_epoch` alone as today.

*Order of the locks,* as today: folder change (now the recorded operation),
automation ledger, Store transaction. The Hub is updated last.

*Start.* Open operations are settled before the agent migration, new sessions
and dispatch. If the ledger cannot be read, archiving and replacing are refused.

*After a restore* the ledger can be newer than the main Store. An open operation
without a receipt is ended. A folder that names an agent the main Store does not
have keeps the name and is shown as such; a session is not started from it with
another agent. An operation that `library` has as applied but that has no receipt
is refused when it is sent again.

The agent side provides the question for the receipt, and takes the two lists as
input. When agents move later, only the place of the decision changes.

While `library` has the folders, a change of the catalog owes the main Store no
folder: it must not read or repair that table. What an earlier change still owes
is repaired before the folders are imported. The preview of a replacement and the
list that is published afterwards come from `library` too.

The rows are in `store/library/agents.rs`, the steps in
`store/library/agent_folders.rs`. The Store asks by itself which side has the
folders, so the callers do not know. One operation is open at a time in a Home.
An operation that ended without a receipt does not use up its ID, so the user can
try again.
While the main Store has the mark "moved", replacing or archiving without the
list of `library` is refused with `library_moved`: the old rows never decide.
Without the mark a list is refused with `library_not_moved`, because `library`
does not have all folders yet.

Step 1 refuses a chosen folder that does not use the agent at the named revision,
because the main Store does not see that choice. If a folder differs in step 3
all the same, it keeps its agent, the error is logged, and the operation ends:
the agent is decided, and an error would hold all folders for ever. A receipt is
looked for when no other change is open any more, so the second of two equal
requests gets the answer of the first. The question for the receipt also locks
the row of the agent, which every archiving takes.

`fence_library` takes the turn of the catalog before it sets the mark. That
writes the folders which a replacement still owes, and none is owed again
afterwards. A later repair of the catalog would otherwise meet the trigger and
fail. The turn needs the catalog connected. The start that moves the library comes
before `connect_catalog`, so a move there is refused while the catalog is in the
ledger: the library moves first.

Loading and publishing the folders after a replacement, and the migration of old
agents with its list for the Hub, read from the side that has them.

**What B needs from the session side.** One interface, answered by the Hub now
and by the session actors later:

| Call | Meaning |
| --- | --- |
| `members(roots, reason)` | The sessions an operation covers, with owner, title and cascade root. It applies the exclusions of req-6d2x7c. `reason` is explicit Trash, retirement or failed start; only the first has a cascade |
| `reserve(operation, members, epoch, checks)` | All or none. It answers "reserved", or the first member that refuses with the reason shown to the user. Repeating it gives the same answer. From "reserved" on, no member starts work or takes a prompt |
| `release(operation, decision)` | "Final" shows the new state, "aborted" takes it back. Repeating it changes nothing |
| `reserved()` | At start: each reservation that is left, by operation |

The reservation is one new table of the main Store: `session_reservations
(session_id PRIMARY KEY, operation_id, direction, reserved_at_ms)`. It is built
in `components/store/src/store/session_trash/reservations.rs` and not used yet. The sidebar parent stays
a fact of the session. `library` neither stores nor changes it, and gets the
result of the parent rules only through `members`. So `session_sidebar_detached`
stays with the session.

**Drafts between a session and Trash.** `library` first records the transfer,
which hides the document. The Hub then changes the drafts of the session in one
SQL transaction. While sessions are in the Hub, **that transaction decides** in
both directions, and stores the answer under the ID of the transfer. A start
asks for that answer. `library` then shows or removes the document.
The two copies are never visible together.
From the SQL transaction until `library` has ended the transfer, the Hub must
keep a restored row from being edited or sent, also after a start. Otherwise the
row could be gone when a start looks for it, and the document would come back as
a second copy.

Each attempt has a transfer ID of its own, which is never used again. A client
may repeat its operation after an attempt was given up, so the operation ID does
not name one attempt. A repeat while an attempt is open gets the ID of that one,
and a late end of an earlier attempt changes nothing. A session that is an actor
keeps its answer under this ID. If a start asks for an answer that the session
does not have, the session first stores a refusal under the ID. A request that
arrives later then cannot move the draft. A session in the Trash, or one that is
reserved for an operation, refuses a transfer, as today.

**Condition for switching on.** `library` moves no draft into or out of a session
until both sides can hold the row: the Session actor, and the Hub for sessions
that have not moved. Both hold a restored row until `library` ends the transfer,
also after a restart. Meanwhile it cannot be edited, sent, deleted or archived
again, and a timer that comes due waits. Both keep their answer under the
transfer ID. They share one type for the hold, in `session-rules`. Until then
today's SQL transactions move these drafts.

The Hub writes its answers to `session_draft_transfers` in the main Store, in the
transaction that changes the drafts of the session. An answer without an end is
the hold. A start loads the holds before it arms timers and before clients can
write. Without the table, or with an empty one, there is nothing to hold. If an
answer is unreadable, its session holds all of its drafts, new ones too, and
takes part in no transfer: it is not known which draft the library still has. An
error in the log names the session and the transfer, and the other sessions work
as usual. If the table itself cannot be read, the start ends with an error. A
restored draft has no schedule, so no timer comes due while it is
held. The purge of a session waits until each of its transfers has ended.

Two hard conditions:

- The hold ships no later than the first release that reads the ledger format of
  folders, places, drafts and Trash (12). An older release ignores the hold, and
  only that format keeps it from starting.
- Once transfers are switched on, a start asks the sessions about every open
  transfer of `library` and ends it as they answer (`settle`). This is connected
  before the first purge after the switch.

**Texts stay out of the log.** The history of the ledger keeps each command. A
command therefore only names a draft change, with owner, document, operation and
digest. The change itself waits in memory beside it, for as long as its caller
does. A draft that is deleted for ever is then not readable in the log. The
receipts of `library` recognize a repeated request, with today's rules.

**Limits.** Those of today: 2 MiB of text, 100 attachments and 8 MiB for them.
The JSON reader accepts 128 levels. Reading, comparing and writing an attachment
recurse once per level, so this limit also bounds the stack. A stored draft is
never nested deeper than the request that brought it.

**The promises** req-6d2x7a to req-6d2x7f and req-6d2x7r do not change, and
neither do their tests. In req-6d2x7b the words "one SQL transaction" become
"one operation" with switch B. The retention sweep keeps its two minutes and its
60 s until sessions are actors.

**Switch A.** The Hub keeps the orders in memory and decides on them as today.
Its write queue sends the two order writes to `library` instead of the main
Store, and the start reads them from the ledger. A crash can lose the last
reorder before its write, also as today. All keys move unchanged, dead ones
too. Removing dead keys is a separate change.

That queue is one line for all sessions: a failing order write would stop the
writes of every session behind it. In the main Store both fail together, but the
Home can be closed alone. So an order for the ledger waits at most two seconds.
After that it stays pending in memory, is tried again every five seconds, and a
newer order replaces it. Before the Home closes, a stopping server waits up to
seven seconds for the last orders.

If the ledger cannot be read at a start, the sidebar shows its default order
until the next start, and no order is written meanwhile. The order in the ledger
is therefore never replaced by one that started empty.

**Both moves** work like the preferences: a mark closes the old tables, the
rows are read, and one ledger commit stores and compares them, records counts
and digest, and marks the format. That commit decides. `position` is a column of
`sessions`, which stays open. One function writes it, and it refuses when the
mark is set. A test names the files that may contain such SQL.

**Serving folders and places from either side** (`store/library/side.rs`). The
Hub keeps deciding in memory as today, and its write queue sends the same whole
lists: `Put` stores all folders of an owner and the places of sessions, and can
be repeated. Each function of the Store first asks which side has the rows. The
mark in the main Store and the ledger answer that together at each start:

| Mark | In the ledger | Then |
| --- | --- | --- |
| None | No | The main Store |
| None | Yes | Lost: a main Store from before the move |
| `moved` | Yes | The Home |
| `moved` | No, and a move had begun | It did not happen. The mark goes, the main Store has them |
| `moved` | No, or it cannot be read | Lost |
| `returned` | Either | The main Store. No change until the way back has ended |

*Lost* means that nothing is guessed: the sidebar shows no folders, and no folder
changes, until a start finds them. A row beside the mark says that a move has
begun. It is written before the mark and goes at the end.

*Into the Trash* (`store/library/moves.rs`): the Store records the move, reserves
the sessions, lets the library decide and releases them, in a task of its own. If
the request goes away before the decision, nothing moves. An answer that was lost
is asked for until it is known; folders and sessions stay held meanwhile. A start
releases the sessions before it reads them, and gives up an open operation once
the Home is open.

*Out of the Trash* nothing is reserved yet: the queue clears the marks and stores
the folders and places in separate writes, as today. The timers are settled
before, also as today. The reserved way back is for sessions that are actors.

*Removing a folder* keeps today's order: clear the pins, then remove the folder.
The recorded removal stays unused until after the switch.

*Drafts* (`store/draft_documents/sides.rs`). Each read and change asks the same
question, so the routes, the tools of agents and pinned documents do not know the
side. The rules, answers and order of the news are the same on both.

- A change brings the folders that the Hub shows, because the queue may not have
  written a new one yet. For a folder that the ledger knows, the ledger counts.
- A move between a session and the Trash (`server/library/moves.rs`) keeps
  today's steps in the Hub. The library records the move, the session answers in
  the main Store, and the library follows. Under the lock of the session, each
  such request first ends what an earlier one left open. If the end fails, the
  request fails and the end is repeated in the background. The same request then
  gets the answer that it would have had.
- A start ends open transfers before the first purge, and then turns draft
  folders of early releases into folders, by the rules of today.
- Without a readable side, every request gives the reason (503). A refusal of the
  library for the user is a conflict (409). A pinned draft counts as unavailable,
  never as deleted.

*Several owners.* If a change of an administrator touches folders of more than one
owner, the queue still stores only those of one owner, as today.

**The switch** (`store/library/switch.rs`). A person asks for it through the operator
command of the running Controller. That only leaves a note in the main Store. The next
start does it after the main Store is open and before the Hub reads anything: there is
no writer yet that would have to be stopped. It checks again that no session is
reserved and no transfer is open. If anything is refused or fails, the library stays
where it is and the start goes on; each start tries at most once, and a start that ended
during its try is followed by none until a person asks again. The writer of the ledger
that it uses is closed before the Home opens. It raises no epoch and settles nothing
there, and it refuses a ledger that no start has admitted. The way back is the same.
Commands, checks and times are in `domains.md`, "Switching the library".

**The fence of switch B.** Folders, places and drafts have more than thirty
statements that write them. So triggers in the main Store refuse them all while
`library_moved` has a row with the state `moved`: every insert, update and
deletion in the ten tables, and in `sessions` only a real change of `folder_id`
or a new row that has one. Any other write of a session stays possible, also
Trash, restore and permanent deletion. The triggers also bind a release that does
not know the move. Without the row nothing changes.

- The migration runs live for at least one release before the switch.
- The switch first repairs drafts of an earlier release, because a read cannot
  do that later. Then it sets the mark and imports. In PostgreSQL the mark waits
  for changes that have passed their trigger; SQLite has one writer anyway.
- If the import did not happen, the mark is removed. That is only allowed while
  the ledger has no library.
- **The way back** needs stopped writers and no open transfer, Trash operation or
  removal. One transaction of the main Store sets the state `returned`, replaces
  the rows of nine tables with those of the ledger and sets the places. Owners
  keep their row, and the times of the sessions stay. Then both are compared. If
  they differ, the state goes back to `moved` and the ledger counts. Otherwise one
  ledger commit removes the library there, and then the mark goes. It can end
  anywhere and is called again. A place whose session no longer exists is counted
  and left out.
- After the way back the ledger keeps its format, so an older release still does
  not start. The IDs of ended operations stay used.
- A library in the ledger without a mark is an error, for example after a restore
  of the main Store. Nothing then clears the ledger.
- `store-copy` refuses a main Store with a mark.

A write to a folder row pays one lookup of an empty table. The test
`the_cost_of_the_triggers` measures it.

**Claude.** Both orders and the places name Claude sessions, so the whole list
moves at once. Nothing of the session itself moves: no transcript, prompt,
queue, launch or account. Neither move sends anything to a Machine. Trash of a
Claude session sends the same single stop to its idle worker as today.

- Verified-by: `test:tools/source-scans/library.rs::only_these_files_name_the_stored_orders`
- Verified-by: `test:components/server-runtime/src/server/library/tests.rs::both_places_give_the_same_sidebar_over_random_changes_and_restarts`
- Verified-by: `test:components/server-runtime/src/server/library/tests.rs::nothing_moves_before_older_releases_are_refused`
- Verified-by: `test:components/server-runtime/src/server/library/tests.rs::a_killed_move_leaves_the_orders_in_exactly_one_place`
- Verified-by: `test:components/server-runtime/src/server/library/tests.rs::a_failed_move_can_be_repeated`
- Verified-by: `test:components/server-runtime/src/server/library/tests.rs::an_unreadable_order_is_neither_guessed_nor_replaced`
- Verified-by: `test:components/server-runtime/src/server/library/tests.rs::a_library_that_hangs_or_fails_holds_up_no_other_write`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/library.rs::moving_and_reordering_the_sidebar_sends_a_machine_nothing`
- Verified-by: `test:components/server-runtime/src/server/library/tests/folders.rs::folders_and_places_change_like_today_over_random_changes`
- Verified-by: `test:components/server-runtime/src/server/library/tests/folders.rs::folders_are_imported_once_or_not_at_all`
- Verified-by: `test:components/server-runtime/src/server/library/tests/folders.rs::removing_a_folder_stores_the_folders_of_another_owner_in_it`
- Verified-by: `test:components/server-runtime/src/server/library/tests/trash.rs::trash_and_restore_store_the_same_as_today_wherever_the_process_ends`
- Verified-by: `test:components/server-runtime/src/server/library/tests/trash.rs::a_decision_is_final_and_its_id_is_not_used_twice`
- Verified-by: `test:components/server-runtime/src/server/library/tests/trash.rs::a_kill_between_the_steps_moves_folders_and_sessions_together_or_not_at_all`
- Verified-by: `test:components/server-runtime/src/server/library/tests/drafts.rs::drafts_change_like_today_over_random_changes_and_restarts`
- Verified-by: `test:components/server-runtime/src/server/library/tests/drafts.rs::drafts_are_imported_once_and_repaired_before`
- Verified-by: `test:components/server-runtime/src/server/library/tests/drafts.rs::the_largest_and_deepest_draft_fits_a_default_stack`
- Verified-by: `test:components/server-runtime/src/server/library/tests/transfers.rs::a_restored_draft_waits_for_the_library_also_across_restarts`
- Verified-by: `test:components/server-runtime/src/server/library/tests/transfers.rs::a_session_keeps_its_first_answer`
- Verified-by: `test:components/server-runtime/src/server/library/tests/transfers.rs::a_kill_leaves_a_draft_in_exactly_one_place`
- Verified-by: `test:components/server-runtime/src/server/library/tests/transfers.rs::a_purge_waits_until_the_library_has_every_answer`
- Verified-by: `test:components/server-runtime/src/server/library/tests/transfers.rs::a_start_needs_no_transfers_but_ends_if_the_table_is_unreadable`
- Verified-by: `test:components/server-runtime/src/server/library/tests/transfers.rs::an_unreadable_answer_holds_all_drafts_of_its_session_and_no_other`
- Verified-by: `test:components/server-runtime/src/server/library/tests/folder_only.rs::a_folder_goes_alone_and_comes_back_like_today_over_random_changes`
- Verified-by: `test:components/server-runtime/src/server/library/tests/folder_only.rs::an_undo_brings_back_only_what_has_not_moved_since_and_only_once`
- Verified-by: `test:components/server-runtime/src/server/library/tests/folder_only.rs::a_folder_goes_alone_once_and_not_while_an_operation_is_open`
- Verified-by: `test:components/server-runtime/src/server/library/tests/purge.rs::drafts_and_folders_are_deleted_like_today_over_random_changes`
- Verified-by: `test:components/server-runtime/src/server/library/tests/purge.rs::nothing_that_still_moves_is_deleted`
- Verified-by: `test:components/server-runtime/src/server/library/tests/removals.rs::the_pins_are_cleared_before_a_folder_goes_and_twice_is_harmless`
- Verified-by: `test:components/server-runtime/src/server/library/tests/removals.rs::a_clearing_that_always_fails_ends_the_removal_and_holds_up_no_folder_change`
- Verified-by: `test:components/server-runtime/src/server/library/tests/removals.rs::a_restart_gives_a_failing_clearing_no_new_attempts`
- Verified-by: `test:components/server-runtime/src/server/library/tests/removals.rs::a_folder_that_changes_meanwhile_stays`
- Verified-by: `test:components/server-runtime/src/server/library/tests/import.rs::the_library_is_imported_once_as_a_whole_and_an_undo_still_works`
- Verified-by: `test:components/server-runtime/src/server/library/tests/import.rs::a_killed_import_stores_nothing_and_can_be_repeated`
- Verified-by: `test:components/server-runtime/src/server/library/tests/side.rs::both_sides_give_the_same_folders_over_random_changes_and_restarts`
- Verified-by: `test:components/server-runtime/src/server/library/tests/side.rs::a_killed_switch_or_way_back_leaves_one_side_with_every_row`
- Verified-by: `test:components/server-runtime/src/server/library/tests/startup.rs::a_controller_start_reads_the_contents_where_they_are`
- Verified-by: `test:components/server-runtime/src/server/library/tests/startup.rs::a_controller_start_reads_the_orders_where_they_are`
- Verified-by: `test:components/server-runtime/src/server/library/tests/startup.rs::a_controller_start_reads_the_whole_library_where_it_is`
- Verified-by: `test:components/server-runtime/src/server/library/tests/startup.rs::a_controller_start_without_the_ledger_replaces_no_order`
- Verified-by: `test:components/server-runtime/src/server/library/tests/side.rs::a_lost_library_is_neither_guessed_nor_replaced`
- Verified-by: `test:components/server-runtime/src/server/library/tests/moves.rs::both_sides_have_the_same_trash_over_random_requests_and_restarts`
- Verified-by: `test:components/server-runtime/src/server/library/tests/moves.rs::a_refusal_of_either_side_holds_and_moves_nothing`
- Verified-by: `test:components/server-runtime/src/server/library/tests/moves.rs::a_killed_move_into_the_trash_moves_all_or_nothing`
- Verified-by: `test:components/server-runtime/src/server/library/tests/marks.rs::a_mark_that_only_one_backup_has_never_leads_to_a_deletion`
- Verified-by: `test:components/server-runtime/src/server/library/tests/marks.rs::a_killed_correction_ends_the_same_at_the_next_start`
- Verified-by: `test:components/server-runtime/src/server/library/tests/marks.rs::a_killed_way_out_of_the_trash_deletes_nothing`
- Verified-by: `test:components/server-runtime/src/server/library/tests/marks.rs::a_session_with_work_stays_out_of_the_trash`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/broken.rs::a_broken_session_that_is_kept_stays_until_it_is_restored`
- Verified-by: `test:components/server-runtime/src/server/library/tests/marks.rs::nothing_is_deleted_while_the_marks_cannot_be_compared`
- Verified-by: `test:components/server-runtime/src/server/session_trash.rs::no_path_deletes_a_kept_session_or_only_a_part_of_its_folder`
- Verified-by: `test:components/store/src/store/storage_contract_tests/trash_cascade.rs::sqlite_marks_that_only_one_side_has_are_kept`
- Verified-by: `test:components/server-runtime/src/server/library/tests/draft_routes.rs::both_sides_answer_the_same_requests_the_same_way`
- Verified-by: `test:components/server-runtime/src/server/library/tests/draft_routes.rs::a_killed_request_is_ended_by_the_next_start`
- Verified-by: `test:components/server-runtime/src/server/library/tests/draft_routes.rs::without_a_ledger_every_request_gives_the_reason_and_sessions_start`
- Verified-by: `test:components/server-runtime/src/server/library/tests/draft_routes.rs::a_draft_of_an_earlier_release_moves_with_its_repair`
- Verified-by: `test:components/server-runtime/src/server/library/tests/fence.rs::only_the_mark_refuses_changes_and_only_of_the_library`
- Verified-by: `test:components/server-runtime/src/server/library/tests/fence.rs::the_way_back_returns_every_row`
- Verified-by: `test:components/server-runtime/src/server/library/tests/fence.rs::a_killed_way_back_loses_nothing_and_can_be_repeated`
- Verified-by: `test:components/server-runtime/src/server/library/tests/fence.rs::a_difference_leaves_the_library_in_the_ledger`
- Verified-by: `test:components/server-runtime/src/server/library/tests/agents.rs::a_replacement_changes_the_same_folders_as_today`
- Verified-by: `test:components/server-runtime/src/server/library/tests/agents.rs::an_operation_id_stands_for_one_request`
- Verified-by: `test:components/server-runtime/src/server/library/tests/agents.rs::a_refused_replacement_changes_no_folder_and_can_be_tried_again`
- Verified-by: `test:components/server-runtime/src/server/library/tests/agents.rs::a_live_replacement_is_never_ended_by_another`
- Verified-by: `test:components/server-runtime/src/server/library/tests/agents.rs::nothing_changes_a_folder_while_it_is_held`
- Verified-by: `test:components/server-runtime/src/server/library/tests/agents.rs::only_an_agent_without_folders_is_archived`
- Verified-by: `test:components/server-runtime/src/server/library/tests/agents.rs::an_early_folder_gets_its_agent_once`
- Verified-by: `test:components/server-runtime/src/server/library/tests/agents.rs::the_old_rows_decide_nothing_after_the_mark`
- Verified-by: `test:components/server-runtime/src/server/library/tests/agents.rs::a_request_that_goes_away_leaves_nothing_held`
- Verified-by: `test:components/server-runtime/src/server/library/tests/agents.rs::a_replacement_keeps_the_approval_of_its_request`
- Verified-by: `test:components/server-runtime/src/server/library/tests/agents.rs::the_mark_waits_for_folders_that_a_replacement_owes`
- Verified-by: `test:components/store/src/store/library/agents.rs::a_folder_that_differs_never_keeps_the_hold`
- Verified-by: `test:components/server-runtime/src/server/library/tests/agents.rs::a_kill_leaves_agent_and_folders_in_agreement`
- Verified-by: `test:components/store/src/store/storage_contract_tests/session_reservations.rs::sqlite_a_hold_writes_todays_marks_and_an_abort_removes_them`
- Verified-by: `test:components/store/src/store/storage_contract_tests/session_reservations.rs::sqlite_two_operations_never_hold_one_session`
- Verified-by: `test:components/store/src/store/storage_contract_tests/session_reservations.rs::sqlite_work_refuses_a_hold`
- Verified-by: `test:components/store/src/store/storage_contract_tests/session_reservations.rs::a_hold_and_its_marks_survive_a_restart`

### Moving notification deliveries

`docs/task-notifications.md` stays as it is, also its promise of at least one
delivery with at most 5 attempts.

**Occurrences stay in the main Store.** `notification_intents` is an outbox: the
event batch and the managed call write it in the transaction of their cause. It
goes away when its producers move. Push subscriptions with their keys stay Core
records of the main Store.

**Deliveries move** to `core_notifications_*`, written by `principal:<user>`. Each
pass takes the due occurrences: the actor stores one with its frozen audience, and
then the outbox row is marked as taken. After a crash in between it is taken again,
which changes nothing.

**One push is one effect** of the actor, for one device and one group as before. It
holds only its kind. The handler finds the claimed deliveries by the effect's ID,
asks again whether each is still wanted, sends, and reports an outcome for each.
The actor stores them. The effect never prompts an agent and is Class 1, so the
host repeats it after a lost outcome. The topic and tag come from the occurrence
and are the same each time. The scheduler refuses Class 1 for every handler that
can prompt (`a_pack_cannot_declare_a_prompt_repeatable`).

Pushes to different devices now run at the same time instead of one after the
other, at most 6 of them, so that a silent push service leaves room for other
effects. Delivery starts once the Home is open.

**The move** copies the pending deliveries, with their attempts, in one ledger
commit. That commit decides. The old rows are not read again and end with their
retention. The move needs the format `NOTIFICATIONS`. An older release would not send what the
ledger holds, therefore the host has to refuse it.

- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::a_push_is_repeated_until_it_is_accepted`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::what_was_seen_or_removed_meanwhile_is_not_pushed_again`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::a_push_cut_off_by_a_restart_is_repeated_under_its_topic`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::an_occurrence_taken_twice_is_pushed_once`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::the_switch_moves_pending_deliveries_with_their_attempts_once`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::nothing_moves_without_the_floor`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::a_move_between_two_passes_sends_each_push_once`
- Verified-by: `test:components/server-runtime/src/server/home_domains/tests/startup.rs::a_controller_start_finds_the_waiting_pushes_where_they_are`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::without_its_ledger_a_moved_store_delivers_nothing`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::a_refused_move_does_not_stop_delivery`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::late_expired_and_repeated_pushes_are_counted`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::a_replay_is_delivered_alike_in_both_places`

#### Switching notification deliveries

Moved on the live host on 2026-12-24 at 20:19 UTC, with b7891cec7, in 3 ms and without an
error. No delivery was pending, so none was carried over: the move of a waiting push is
proven by tests only.

Only a command moves them. No start and no release does. The format is 9.

1. **Reader.** A release with `readerSchema` 9 or more. It must be accepted, and the
   release that the host would fall back to must read 9 as well. Otherwise the host does
   not raise its floor and step 2 changes nothing.
2. **Writer.** The next release has `NOTIFICATIONS` in `WRITES` and `writer` 9. Its
   activation raises the floor to 9. As long as the floor is lower, the command answers
   `rollback_release_unverified` and nothing changes.
3. **Move.** `matrix operator home-domains --domain notifications --to home`, with the
   steps of [the placement](domains.md#switching-the-placement). It waits for the pass
   that runs, so no push is on its way, and the next pass uses the ledger.

A move that fails leaves delivery in the main Store and can be repeated. The move
compares what the ledger holds with what it read, in the same commit. If the ledger
cannot tell afterwards, nothing is delivered until the command is repeated or the
Controller starts again.

**Before and after:**

| Check | Expected |
| --- | --- |
| `…_notification_place` | 1 before, 2 after. 0 means that nothing is delivered; the log says why |
| `core_notifications_moved.deliveries` | The pending rows of `notification_deliveries` just before the command. Usually 0 or a few |
| `…_notification_overdue_seconds` | Near 0. Above 300 there is also a warning in the log |

**A lost push** shows as `overdue_seconds` while it waits, for example when a push
never reports, and as `expired_total` when its time ended first. `failed_total` is
a refusal, as before. **A double push** shows as `repeated_total`: the first try
ended without a report, so the device may have had it. The repeat has the same
topic and tag and replaces the banner. Any other double would have to pass the
primary key of an occurrence and device.

**The way back.** Any release that reads 9 keeps delivering from the ledger, also
with `WRITES` without 9. `notifications.delivery = false` stops all pushes at
once and keeps them pending. There is no move back into the main Store: a
waiting push is worth an hour at most, and `--to main` says so. The main Store keeps a note,
`notification_ledger:in_use`. A start that cannot open the ledger then delivers
nothing instead of sending the old rows again.

**After a restore.** An older main Store offers occurrences again that the ledger has
taken; the ledger knows them and sends nothing twice. If the ledger is from before the
move, the main Store delivers again. Its old rows are sent only if their time has not
ended, so a banner can come twice if the restore follows the move closely. No row is
deleted because the other side lacks it, only after its retention.

**Comparison.** `a_replay_is_delivered_alike_in_both_places` sends the same
occurrences through both places, and once more with the switch in the middle, to
a push service that accepts, refuses or drops them. Pushes and final rows must be
equal. `MATRIX_NOTIFICATION_REPLAY` names a file with recorded occurrences: key,
session, category, destination, marker and time, never subscriptions.

**A regular stop** starts nothing new and waits up to 5 seconds for pushes on
their way. A slower one, which may take 10, is cut off and repeated, as before.
Only a handler that says so is waited for, and never one that can prompt: those
are cut off at once. With no push on its way a stop waits for nothing, and before
this switch there is none. The host kills the process after 30 seconds. The last
transcripts are stored after this step and get up to 12, so the wait has to stay
well below the rest. The activation gives a release 90 seconds to become healthy,
counted from the end of the restart, so a longer stop takes nothing from it.

**Known and kept.** An effect whose report is parked keeps its deliveries claimed
until someone resolves it, and shows in `overdue_seconds`. It takes none of the 6
places.

- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/driver.rs::a_stop_waits_for_what_finishes_and_never_for_a_prompt`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/driver.rs::a_stop_with_nothing_to_finish_ends_at_once`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::a_push_that_ends_during_a_stop_is_not_repeated`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::a_reported_push_needs_no_place`

### Moving task acknowledgements

What a user has seen of a session's tasks moves from `task_acknowledgements` to
`core_acknowledgements_seen`. The user's actor, `principal:<user>`, writes it. The
API, the session bootstrap and the check before each push ask the same three
methods of the Store as before.

- **Format** `ACKNOWLEDGEMENTS`. A release that does not know it would report
  seen failures as new and push them again, so the host has to refuse it. Built, and neither read nor written by a release yet:
  `READER` and `WRITES` are unchanged.
- **The move** has the common steps of `store/ledger_place.rs`
  ([domains.md](domains.md#built-and-what-a-release-does)): a person starts it, and reads
  and writes wait until it is done. One ledger commit decides. A failed move
  leaves them in the main Store. There is no way back; the rollback floor is the
  protection.
- **Without the ledger** a moved Store answers neither yes nor no. An
  acknowledgement gets 503 and no push is sent, instead of an old answer.
- **With the session.** The foreign key removed them when a deleted session was
  purged. Now each purge and each start removes those whose session is gone from
  `sessions`. When `sessions` moves, this question has to move with it.

- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::acknowledgements_answer_alike_in_the_ledger`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::what_was_seen_stays_seen_when_acknowledgements_move`

### Moving incidents

Moved on the live host on 2026-12-24 at 22:39 UTC, with f220edf62: 7,737 incidents,
the same number before and after, without an error and without a restart.

`runtime_incidents` becomes `core_signal_incidents`. The Store's methods stay and
answer from either place. Core writes them, without an actor: the readers are the
overview, the digest, the performance query, the diagnostic log and Evals, and
none of them acts. The push about a crash comes from the event itself, not from
the row. The triage is in the digest's own file.

- **Format** `INCIDENTS`, 12. An older release would show old incidents as if they
  were all. A release that reads 12 has the common commit below: a rollback may select
  each of them, and without that commit a start would lose incidents. The writer raises
  the floor to 12, so the bootstrap release must read 12 before. While the floor is
  lower, the move answers `rollback_release_unverified` and nothing changes.
- **The move** is a command, `matrix operator home-domains --domain incidents --to home`,
  with the steps of [the placement](domains.md#switching-the-placement). It has
  [no way back](domains.md#built-and-what-a-release-does). It takes 7,700 rows with 2.5 MB
  of detail. It refuses PostgreSQL, which ends in Stage 11.
- **Independent of the event batch.** Incidents are written after the batch, each in
  a transaction of its own, so nothing that was atomic is split.
- **Without the ledger** a moved Store refuses to read incidents.
- **A lost incident stops nothing.** The ledger is another database than the
  events. So an incident of a session gets four tries within 2 seconds, or one
  within 100 ms for 10 seconds after a loss. Then it is given up, logged and
  counted: `incident_writes_lost` in `/api/metrics`, and
  `matrix_incident_writes_lost_total`. The event writer goes on. A lost recovery
  leaves the incident active until the session recovers again. While the main
  Store has the incidents, a failed write is repeated with the batch, as before.
- **Moved sessions.** Each start applies the last rows of moved sessions
  (`moved_rows::catch_up`) before the Home is open, and could not write their
  incidents. So with incidents and transcripts both in the ledger, the commit of a
  row also stores its incident (`runtime_incidents/with_rows.rs`). The two can move
  in either order.
  - The commit itself looks whether the ledger has the incidents, so a move of them
    cannot come in between. The session's Machine is read from the main Store before
    the commit, within 1 second or not at all.
  - Recoveries go into the same commit, in the order of the rows. Only rows from the
    stored position on count, so a repeated commit changes nothing.
  - An incident that fails for a reason of its own is rolled back alone, counted
    and logged, and the row is stored. If the whole commit fails, both come again.
  - `Step::Incidents` then only notifies the owner. While the ledger cannot be read
    it is an error, which keeps the position, and the rows are applied again.
  - The incidents move only when every moved session is caught up, that is, its
    `next_seq` is the position of the ledger. Before that the incident of a row can
    be in neither place. The commit of the move checks it and names the sessions that
    are behind; the command can be repeated. A session that stays held therefore stops
    this move until it is repaired or deleted.
- **A recovery ends only incidents from before its own event**, in every place. It
  can come again after a later crash of the same session, which is still open.
- **One writer needs the row.** A broken usage event of a Machine is stored whole as
  an incident, and only then acknowledged, after which the Machine deletes it. The
  incident is the only copy. So this write still fails with the ledger, and the
  usage of that producer waits on the Machine.
- **Retention: proposed, not decided and not built.** Today nothing is ever
  deleted. Proposal: once a day, delete incidents that were received more than 90
  days ago, in any state, in batches of 500. It starts after the move, so that it
  is written once and the move can compare all rows.

  | Live main Store, 2026-12-23 | Rows | Summary and detail |
  | --- | --- | --- |
  | All, the oldest from August 2026 | 7,730 | 3.0 MB |
  | Older than 30 days | 6,754 | 2.7 MB |
  | Older than 90 days | 3,541: 2,762 active, 552 recovered, 227 failed | 1.5 MB |

  - The state cannot decide. Incidents of a browser never recover, and 4,540 of the
    4,797 active rows are older than 30 days.
  - `provider_usage_invalid` is kept: it can be the only copy of a usage event.
    There is no such row today.
  - Only rows that Evals has read (`incidents_received`) are deleted. It keeps its
    own facts.
  - The reason is a limit on growth and on old error texts, not space.

- Verified-by: `test:components/store/src/store/runtime_incidents/tests.rs::the_ledger_answers_like_the_main_store`
- Verified-by: `test:components/store/src/store/runtime_incidents/tests.rs::the_move_and_the_way_back_keep_every_incident`
- Verified-by: `test:components/store/src/store/runtime_incidents/tests.rs::a_failing_ledger_costs_only_the_incident`
- Verified-by: `test:components/store/src/store/runtime_incidents/tests.rs::a_ledger_that_hangs_holds_up_nobody_for_long`
- Verified-by: `test:components/store/src/store/runtime_incidents/with_rows_tests.rs::a_commit_stores_the_incidents_of_its_rows_in_their_order`
- Verified-by: `test:components/store/src/store/runtime_incidents/with_rows_tests.rs::an_incident_that_cannot_be_stored_costs_neither_its_row_nor_the_others`
- Verified-by: `test:components/store/src/store/runtime_incidents/with_rows_tests.rs::a_refused_commit_leaves_no_incident`
- Verified-by: `test:components/store/src/store/runtime_incidents/with_rows_tests.rs::the_incidents_wait_until_every_row_is_applied`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/with_incidents.rs::a_crash_before_the_notification_loses_no_incident`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/with_incidents.rs::a_crash_before_the_position_loses_no_incident`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/with_incidents.rs::the_transcript_can_move_after_the_incidents`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/with_incidents.rs::incidents_do_not_move_before_the_last_rows_are_applied`
- Verified-by: `test:components/server-runtime/src/server/moved_rows_tests.rs::a_repeated_recovery_leaves_a_later_crash_open`
- Verified-by: `test:components/server-runtime/src/server/persistence_tests.rs::transcripts_are_stored_while_the_home_of_incidents_is_missing`
- Verified-by: `test:components/server-runtime/src/server/machine_events/usage_batch/tests.rs::broken_usage_waits_on_the_machine_until_its_incident_is_stored`

### Moving widgets and pinned documents

They look alike and are not: a widget belongs to a transcript, a pinned document
to a user. Slices 1 to 5 and the first part of 6 are built and not in use; the rest
is design.

**Widgets belong to their session.** Rows of 2026-12-23: 12 widgets with 18 kB, 4
clears, no interactions and no HTML versions.

| What ties them to the session | Where |
| --- | --- |
| Clear bumps the generation and tombstones the widgets in its own transaction | `session_widgets.rs::clear_transcript_projections_*` |
| A widget write is refused if the transcript was cleared after its admission | `session_widgets/order.rs` |
| A click becomes a prompt; its row says whether that prompt was delivered | `session_widgets/interactions.rs`, `managed_calls/notice_delivery.rs` |
| Background commands and worker tasks read the generation | `background_commands/queries.rs`, `worker_tasks.rs` |

They do not hold up the sessions (decision 2 on the Session actor): while a session
is an actor, its widgets stay in the main Store under its ID.

- **Clear** still commits in the main Store for such a session, and raises the
  generation and tombstones the widgets in that transaction. A stop after it leaves
  no widget behind.
- **Purge** deletes the row in `sessions`, and the widgets, their generation and
  their HTML versions go with it (`ON DELETE CASCADE`). A purge that starts in the
  ledger repeats that deletion at each start and sweep until the row is gone.
- **A click** is recorded here, and its prompt goes to the actor under the same
  message ID. The recovery after a start may offer it again, and the actor must know
  the ID. This has to be tested before the first session moves. Sessions of the Hub,
  so all Claude sessions, keep their path.

**The widgets of all sessions move at once** (decided 2026-12-24, the same rule as
for the work of Stage 9). Their rows stay in the main Store until the last session has
moved, the Claude sessions included. Then one explicit command moves the whole domain.
So a session takes no widget along when it moves or comes back, and no start moves
them by itself. Nothing of that move is built before the first release that moves
sessions is live. Its format is `WIDGETS`, provisional until its reader ships.

Before the first session moves, tests cover a moved session that has a widget: a
click, a Clear, the return and the purge.

After the move the documents and the interactions are rows of the commit of
`session:<id>`, and a large document is an Object. The `doc:<id>` actor is not needed
for them, and nothing writes the tables for HTML versions any more. How a Clear, which
is a commit of the main Store today, then reaches the widgets is part of that design.

**Pinned documents go to `principal:<user>`.** 46 documents, 60 snapshots with
1.8 MB, the largest 181 kB. Their rules are per user: at most 32 MB of referenced
snapshots, at most 24 active pins per session, and a snapshot goes when no pin
names it. Every write already takes a lock on the owner.

- Rows `core_pins_documents` and `core_pins_snapshots`. Each text, up to 4 MB, is
  an Object that its snapshot row holds. The row goes with the last document that
  names it, as `gc_snapshots_tx` does today.
- Three questions reach outside: the message a pin points to (`events`, by
  `Store::transcript`), whether the origin session was deleted (`sessions`), and
  the sidebar folder (`library`).
- Two foreign transactions change pins today: the purge of sessions
  (`purge_session_pins_*`) and the removal of a folder. The purge becomes a command
  after the deletion, repeated at each start and sweep, as for acknowledgements
  (`Store::forget_pins_of_purged_sessions`). The folder
  removal belongs to the operation of `library`, which already treats it as a step
  of its own.

**Slices**, each one change:

1. Pins: `events` and `sessions` are read through the transcript reader and one
   method of the session domain. A test names the files with SQL on the pin
   tables. No change of behavior.
2. Pins: record the answers of all methods over random changes, on both backends.
3. Pins: rules as pure functions, actor commands, rows and Objects, and the move
   with a format of its own. Not in use. The answers of slice 2 must be the same.
4. Pins: purge and folder removal as commands, with a test that stops between the
   two commits.
5. Widgets: the same record of answers, including Clear against a late write and
   a late click.
6. Widgets: into the rules of `session`, and one command that moves all of them after
   the last session. They are not part of the import of a session.

**How slice 3 works.** The caller decides first on the committed rows, so that a
refusal and a change of nothing never reach the ledger. It stages the text as an
Object and sends the actor only its digest and length. The actor decides again,
over all documents of the user, and its commit stores the rows and holds the
Object. The ledger format `PINS` (10) means "pinned documents are in the
ledger". Only a command moves them, never a start. `home_domains` moves the documents and brings them
back like the catalog; the way back refuses a document whose session was purged
meanwhile and can be repeated.

Requests before the Home is open can read moved documents, and a change is refused
as unavailable. Without the ledger every method is refused: the rows that a move
leaves behind never answer.

- Verified-by: `test:components/store/src/store/session_pinned_docs/sequence.rs::the_answers_of_the_pinned_documents_are_unchanged`
- Verified-by: `test:tools/source-scans/session_pinned_docs.rs::only_these_files_name_the_tables_of_the_pinned_documents`
- Verified-by: `test:components/server-runtime/src/server/principal/tests/pins.rs::the_recorded_answers_of_the_pinned_documents_come_from_the_ledger_too`
- Verified-by: `test:components/server-runtime/src/server/principal/tests/pins.rs::a_move_and_the_way_back_change_no_answer_about_pinned_documents`
- Verified-by: `test:components/server-runtime/src/server/principal/tests/pins.rs::pins_at_the_same_time_do_not_pass_the_limit`
- Verified-by: `test:components/server-runtime/src/server/principal/tests/pins.rs::a_late_command_does_not_write_to_a_ledger_without_the_documents`
- Verified-by: `test:components/server-runtime/src/server/principal/tests/pins.rs::without_the_ledger_no_old_pinned_document_answers`

**How slice 4 works.** Both foreign changes are commands that change nothing when
they are repeated. A purge that ended before the ledger heard of it is finished by
the next start or sweep. A folder removal clears the pins first, so a stop leaves
them at the top level and the folder in place. For `library` the step is
`clear_sidebar_folder_for_pinned_docs`, once for each removed folder with its
subfolders, between recording the operation and deciding it, under
`order_placements`. An error leaves the operation open. That lock stays after the
switch, and a placement then asks `library` whether the folder accepts it.
Moving only the folder to the Trash clears after its commit, as today.

- Verified-by: `test:components/server-runtime/src/server/principal/tests/pins.rs::a_purge_that_the_ledger_has_not_heard_of_is_finished_by_the_next_start`
- Verified-by: `test:components/server-runtime/src/server/principal/tests/pins.rs::a_folder_removal_that_ends_between_its_two_commits_can_be_repeated`

**After a restore from backups of different times.** A missing session does not prove
a purge: an older main Store has never heard of it. So a trigger of the main Store
notes every deleted session in `session_purges`, and a document goes only with that
note. If the ledger has documents of a session that is missing without one, all
pinned documents are refused (`pins_differ_after_restore`) and nothing is removed.
`matrix operator home-domains` lists the documents concerned. A person restores the
main Store that belongs to the ledger, or accepts exactly that list: then those
sessions count as purged. The notes stay for ever, so an older ledger is brought up
to date without a question. A choice for the old rows of the main Store does not exist,
because they lack every later change.

- Verified-by: `test:components/server-runtime/src/server/principal/tests/pins/restored.rs::an_older_main_store_removes_no_pinned_document`
- Verified-by: `test:components/server-runtime/src/server/principal/tests/pins/restored.rs::an_older_ledger_forgets_the_purged_sessions_again`

The copy from PostgreSQL to SQLite needs no change: only a SQLite Store has a ledger,
so nothing has moved away from its source.

**Widgets, slice 5.** Three random runs record every answer about widgets: what a
publish, an update and a click get back, also when they were admitted before a
Clear and arrive after it, the limits, whether a prompt may still be queued, and
what a start would deliver. The session actor has to give the same answers.

- Verified-by: `test:components/store/src/store/session_widgets/sequence.rs::the_answers_about_widgets_are_unchanged`

**Widgets, slice 6, first part.** The rules (`session_widgets/rules.rs`) and the rows
(`session_widgets/home.rs`, tables `core_widgets_*`) give every recorded answer. The
actor can ask what a write would get before it stores images and commits. Nothing
uses them outside tests, and they have no ledger format yet.

- Verified-by: `test:components/store/src/store/session_widgets/sequence.rs::the_recorded_answers_about_widgets_come_from_the_ledger_too`

The commands of the actor, the import and the return come after the switch of the
sessions. Agents present documents and widgets by tools, and a click sends
a prompt, so slice 6 also needs the comparison of what Claude observes.

### Artifacts and cache facts

Who should own what is left. The last two rows are built, the others are a proposal.

| Data | Owner | Why, and what it takes |
| --- | --- | --- |
| `artifacts/`, 2,400 files with 467 MB | The CAS. Each reference is held by the row that names it: transcript, managed call, widget, archived lineage | Today a sweep reads every payload to find what is still named. With holders the sweep ends. Three steps: new images go to the CAS while `/api/artifacts/<name>` reads both places; the import of each domain takes its images along; the directory goes with the last domain. The name is a hash of the content, so URLs in old transcripts stay valid. Owner of the first step: the transcript track, which writes nearly all of them |
| `turn_cache_facts` | Evals, projected from the transcript | As in `transcript-reads.md` |
| `turn_cache_backfill_state`, 1 row | Nobody. It has ended | Every start began the reconciliation again, so the cursor is in memory. The table stays for older releases, and nothing reads or writes it |
| `session_cache_events`, 74,000 rows with 49 MB, 30 days | Evals | Observations of requests, in no transaction with anything else. They already pass through a queue that may drop them, and no decision reads them. So they belong in `evals.sqlite`, not in the Home ledger, where they would be its largest table after the transcripts. The report for the cache heartbeat reads them there. Rows of the last 30 days are copied once |

**`session_cache_events` in `evals.sqlite`.** The table has the same columns and
keys there. On PostgreSQL the facts of Evals are in the main database, so
nothing changes. After each start the collector copies, in the background, the
rows of the last 30 days from the main database, and rows that are already there stay as they
are. Until that has succeeded there is no answer: a report with missing events
would be wrong, so it is an error, and the next use tries again. New events are
written only to `evals.sqlite`. The old rows expire in the main database, and
its table stays.

It needs no ledger format. An older release sees a gap in the heartbeat report
until the rows it writes itself fill it. The next start of a newer release
copies those rows.

The search for used session ids, `retained_session_ids` and
`next_session_number`, asks both places.

- Verified-by: `test:components/store/src/store/cache_events/tests.rs::the_cache_events_of_an_older_release_are_in_the_report`
- Verified-by: `test:components/store/src/store/cache_events/tests.rs::a_copy_that_fails_is_no_report_with_missing_events`

### Moving the translation cache

`doc_translation_cache` becomes `core_translations_entries`, written by the
Store's own methods. There is no actor: nobody decides anything about these rows.
Callers, answers and caps stay the same.

**No ledger format.** A key is the hash of the block, language, prompt version and
route, so an old row is as right as a new one. A release from before the move uses
the rows in the main Store and at worst translates a block again. The host
therefore has to refuse nobody, and `READER` and `WRITES` do not change.

**The move** happens at a start, before the first request: copy in batches, compare
each batch in its commit, then compare the counts and write
`core_translations_moved`. Without that row the next start begins again, and the
main Store keeps answering. The old rows stay until Stage 11.

**Switching on** is `MOVES` in `doc_translation_cache/ledger.rs`. It is off. A
release with `MOVES` off still uses a cache that has moved. Afterwards the numbers
of `GET /api/doc-translation/stats` must be the same as before.

**Clearing** empties both places, or the old rows would come back when a start has no
Home. While the Home is away, clearing only reaches the main Store.

**Known.** The caps stay at 256 MiB and 50,000 rows, and they now count towards the
Home ledger and its backup. The live cache has 365 rows and 45 kB.

- Verified-by: `test:components/store/src/store/doc_translation_cache/ledger.rs::the_ledger_answers_like_the_main_store`
- Verified-by: `test:components/store/src/store/doc_translation_cache/ledger.rs::the_move_keeps_every_translation_and_happens_once`

### Moving the catalog

Built: a release serves the catalog from wherever it is, and a person can move it
there and back (`matrix operator home-domains --domain catalog`). It is in the main
Store until then. The tables named "catalog" are four things.
Rows are from the live database of 2026-12-22.

| Tables | What they are | Rows | Goes to |
| --- | --- | --- | --- |
| `policy_profiles`, `skills`, `mcp_servers` | Revisions of what an Agent may use | 23, 25, 0 | `catalog:<user>`, together with `agents` |
| `routes` | Ordered Agents for one role | 0 | The same actor |
| `providers`, `models`, `offerings`, `custom_endpoints` | Supply of API models | 0 | The same actor, after accounts |
| `entitlements` | What an account identity owns | 8 | The accounts domain |
| `subagent_definitions` | Custom subagent types of one session | 0 | With `subagent_sessions` |
| `registry_*` | Change registry of the retired CI | 1 | Nowhere; dropped in Stage 11 |

**What stays a file.** The model catalog, prices and routing (`models/*.json`),
the Skill texts, the signed Plugin manifests with their presets and tools, and
the signed supply descriptors come with a release or a signature. They are
input, never actor state. A row may name one by ID and digest. The `skills`
rows hold a summary and requirements, not the text.

**Why the policy tables cannot move without `agents`.** Four transactions of the
main Store tie them together:

1. Saving an Agent writes its revision, the profile, Skill and MCP rows, the
   links between them and the Portolan audit row
   (`agents.rs`, `policy_profiles/registry.rs::index_resources`).
2. Creating a session locks the Agent's head, reads the linked rows and writes
   the intent (`policy_profiles/fence.rs::policy_bundle`).
3. A route is checked against live Agents, and an Agent in a route cannot be
   archived (`portolan/routes.rs`, `agents.rs::check_archive_tx`).
4. Changing the defaults of an Agent type writes `settings` and the shadow
   profile (`policy_profiles/defaults.rs::shadow_defaults`).

Supply is tied to accounts: an offering is shortlisted or granted only if its
account exists, checked in the same transaction. Only Agents of the Pi runtime
can have a shortlist, so supply is not on the path of a Claude launch.

**Readers on the path of a session start or a Claude launch.**

| Reader | When | Reads | On an error today |
| --- | --- | --- | --- |
| `agents/policy.rs::checked_inputs` | **Hot:** creation, admission of each queued prompt, launch, recovery, calls | `pinned_profiles`, `global_floor` | Refused |
| `policy_profiles/fence.rs::policy_bundle` | Creation, new context, handoff | Linked profiles, Skills and MCP servers | Refused |
| `agents/policy.rs`, `policy/live.rs` | Creation with a route; later checks of it | `routes` | Refused |
| `agents/resources.rs::skills` | Skill list of a session | Links and `skills` | Refused |
| `subagents.rs` | Start of a custom subagent | `subagent_definitions` | Refused |

A session keeps a frozen snapshot in `session_agents`, with its digest. MCP
bindings, and with them the tool list, come from that snapshot, not from the
catalog. The catalog still decides afterwards: every check reads the pinned
profiles again and refuses when they do not match. So a wrong or missing row does
not change a running Claude session, but it blocks its next prompt. 162 stored
Claude sessions have such a snapshot. The other readers (HTTP and MCP views,
cards, usage, tool grants, admission shadow, Portolan baseline, Store copy) are
not on this path.

**Shape.** One Rust actor per owner, `catalog:<user>`. Its state is a write
counter, as for preferences. Agents, revisions, resources, links, routes and
later supply are Core rows (`core_catalog_*`) that keep `payload` and `digest` as
the exact stored text; nothing parses and writes them again. The rules for
revisions, narrowing, archiving and adoption become pure functions that the SQL
path and the actor both call. One actor, and not one per Agent, because a profile
can be shared and a route names several Agents. It replaces the `agent:<id>` slot
that the table of actors plans.

The code is `store/agents/home.rs` (command, decision, import), `home/rows.rs`
(tables), `home/change.rs` (what one change makes of the rows) and
`server/catalog.rs` (the actor). A turn reads all rows of its owner, decides on a
copy, and stores the difference in its commit. The live owner has under 100 rows.

- The caller decides first, on what it read, with the same function. It mints the
  new IDs and sends them with the command. The actor decides again on the
  committed rows, so a command made from older rows is refused.
- The approval check for a wider pin stays where it was. The caller calls it
  during its decision, and only then does the command carry the digest of that
  adoption. The actor stores a wider adoption only with exactly that digest.
- The caller keeps what needs other tables: accounts and the slug from them,
  folders, the hold on automations, and the Portolan journal. The reply has the
  journal's texts in order.
- A name, slug or key that another Agent has gives `agent_conflict`. The SQL
  tables answer an edit like this with the database's own constraint error.

`Store` keeps its interface and gets one source: main tables, ledger, or
**lost**. Reads use the ledger's read-only connections, which work before the
Home opens. A moved catalog that cannot be read is an error for every reader. It
never falls back to old rows, to defaults or to "no policy".

**The copy.** Sessions, folders, accounts, automations, supply and the Portolan
journal stay in the main Store, and their transactions join the catalog. So the main
tables stay, as a copy that follows the ledger (`home/copy.rs`, `home/place.rs`):

1. A change runs its old transaction on the copy, with all its checks and the
   approval. Just before the commit, the rows of the owner are read from the ledger,
   and `decide` makes the new ones with the same IDs. If they are not equal to the
   rows in the transaction, nothing is written anywhere.
2. The actor commits to the ledger, with what the main Store is owed: approvals,
   journal texts and folder defaults (`core_catalog_owed`).
3. The main Store commits, then the actor removes what was owed.

If the process ends or the commit fails between 2 and 3, the ledger decides. The next
start, or the next use of the copy, makes the copy equal and records the journal once.
A caller that goes away does not stop its actor, so the repair first passes a command
through the lane of that owner's actor and reads the ledger after it. A copy that
differs refuses one change and is repaired by the next use. At a start, a copy that is not
an earlier state of this ledger is not repaired but refused, see "After a restore" in
`domains.md`.
Changes of the catalog run one at a time. A change that alters no row stays in the
main Store.

Reads of the catalog alone go to the ledger, with the same SQL text. A statement that
joins other tables uses the copy, and first waits for a running change and for the
repair. When the ledger is lost or unreadable, it is refused like the others.

**Creating a session** needs no barrier for this: it reads the copy in its own
transaction, under the same row lock on the Agent's head as before. After Stage 8 the
session's own command carries the pins.

**Folders and an open replacement.** A replacement preview holds the
`folder_revision` of each folder that names the Agent. A trigger raises that
revision on every update of a folder row, on both databases, so a replacement
raises it too. The Hub writes all folders of an owner together. So any folder
change of that owner refuses an open preview with `agent_conflict`. This stays:
the folder part of the check belongs to the caller, and the actor checks the
Agent, its aliases and its routes.

**Defaults** stay in `settings`. Their shadow profile is derived, and none exists
today. After the move the settings commit first and the profile follows. In between,
and until the next connect if the process ends there, a difference is refused as now.

**The seeds at start** (`index_catalog`, `index_agent_resources`) insert missing
rows, the first with fixed IDs. After the move the actor does it
(`Change::Seed`, `Change::Backfill`), with the same rows, when the Home connects.

**The move** follows preferences: a mark closes the tables, all rows are read,
one ledger commit stores and compares them and records counts and a digest, and
that commit decides. It can be repeated until then. The old rows stay. A person
starts it; no release or restart does. The way back first
settles what the ledger owes and then does the same in the other direction.

**Each move has a generation**, a fence and an end in one commit, in both
directions, like the work. The generation is in the row of the move in the ledger
and in the mark of the main Store, behind a colon.

- **Another generation.** A main Store and a ledger from two moves are never used
  together, also if they have the same rows. A person chooses, as after a restore.
- **The fence.** While the mark says `moving`, the main Store refuses to add, change or
  delete a row of the catalog. On the way back the rows are written first, then marked, then compared.
  A row that was deleted in between stops the way back, and the ledger gives it back.
  A choice after a restore is compared in the same way with what the person saw.
- **An end that cannot be noted** makes the catalog unavailable until the next start,
  which finds out where it is. A choice until then cannot change what was decided.
- **A ledger without rows** ends a move only if it is the one of that move. It notes the
  generation (`core_begun_moves`) before the mark. An older copy does not have it, so a
  person decides.
- **Choosing a side** works as for every other domain, see "The same choice for every
  other domain". No row of either side changes. The main Store can always go on; the
  ledger cannot if a session of the main Store is bound to an Agent that it lacks. What
  the ledger still owes goes in the commit that removes its rows, and not before.

PostgreSQL has no such fence. No installation there has moved its catalog.

- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored/orders.rs::a_copy_from_before_another_move_asks_a_person`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored/orders.rs::no_row_of_the_catalog_is_deleted_during_a_move`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored/orders.rs::a_row_deleted_before_the_fence_stops_the_way_back`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored/orders.rs::a_choice_does_not_cover_a_row_that_is_deleted_afterwards`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored/orders.rs::no_row_of_the_catalog_is_added_or_changed_during_a_move`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored/orders.rs::an_older_empty_ledger_does_not_end_a_move`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored/orders.rs::a_killed_choice_is_made_again`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored/orders.rs::a_failed_choice_changes_no_row`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored/orders.rs::an_end_that_is_not_noted_closes_the_catalog`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/restored/orders.rs::a_killed_way_back_leaves_all_rows_or_none`

**Ledger format** `CATALOG_MOVE` means "the catalog is in the ledger, and its moves have
generations". It is not `CATALOG`: releases that read only that one would write the mark
without the generation, so a rollback must not select them.
The move records it in its commit. It is not in `WRITES`, so the move
refuses with `rollback_release_unverified`. It also refuses until the host's rollback floor reaches it.

**Order.**

1. Done: `store/agents/sequence.rs` runs random changes, with errors and damaged
   rows, and compares all answers, rows and policy snapshots by digest. A test
   names the files with such SQL.
2. Done: `agents/rules.rs`, `policy_profiles/rules.rs` and `agents/source.rs`.
   Behavior the same, no move. Not in the source yet: reads that join other
   tables (supply, admission shadow, session agents, the target of a binding,
   Portolan baseline, Store copy).
3. Done: actor, rows and import, not connected. `agents` belongs to this track.
   `server/catalog/tests.rs` gives random changes to the tables and to the actor
   and compares all rows, refusals and journal texts. It also interrupts and
   kills the import at each point.
4. Done: the ledger as second source, the changes through the actor, the copy, and
   the move there and back. `server/catalog/tests/served.rs` runs the recorded
   changes on the ledger and compares the answers with the recorded digests. On a
   private copy of the live rows of 2026-12-23 (117 rows, 453 answers) all rows and
   answers were equal after the move, after a restart and after the way back.
5. Move, on request, after Claude sessions (Stage 8). Supply follows accounts.

**What proves that Claude sees the same.** `claude_safety_tests/launch.rs::a_claude_launch_from_the_catalog_is_unchanged`
records one launch from an Agent of the catalog: definition, resources, policy
snapshot with its digest, and the `StartSession` that a fake Machine gets.
`a_claude_launch_with_a_skill_and_a_server_is_unchanged` does the same with a
Skill and an MCP server, and records the tools that the Machine is asked for.
`store/agents/sequence/adoption.rs` shows when the approval for a wider pin is
asked, and that a refused adoption or replacement writes nothing. With the catalog in
the ledger:

- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/launch.rs::a_claude_launch_is_byte_identical_from_the_ledger`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/launch.rs::a_restart_launches_claude_alike_from_the_tables_and_the_ledger`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/launch.rs::an_unreadable_catalog_refuses_and_sends_nothing`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/served.rs::the_recorded_answers_come_from_the_ledger_too`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/served.rs::both_places_give_the_same_answers_over_restarts`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/served.rs::a_change_that_only_the_ledger_has_is_finished`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/served.rs::a_change_whose_caller_has_gone_reaches_the_copy`
- Verified-by: `test:components/server-runtime/src/server/catalog/tests/served.rs::a_copy_that_differs_is_repaired_by_the_next_change`

`just claude-boundary-check` stays unchanged, because no worker, launch or Plugin
source is touched.

### Moving calls, notices, watches, tasks and workflows

Design only; no actor is written yet. Lines are those of `0d06be085`, rows are
from the live database of 2026-12-23. Paths below `store/` mean
`components/store/src/store/`, paths below `server/` mean
`components/server-runtime/src/server/`.

| Tables | Rows | Goes to |
| --- | --- | --- |
| `managed_agent_calls` | 823, all ended. A document has 16 KB on average and 116 KB at most | `call:<id>`, as a Core row with the documents of today. The state of the actor stays empty |
| `managed_call_approvals`, `managed_call_approval_revisions` | 0 | `call:<id>`, as the state before `queued` |
| `managed_review_inputs`, `managed_review_sources` | 312, 312 | A Core row, input identity → call |
| `managed_call_notices`, `peer_notices`, `approval_notices`, `background_command_notices` | 812, 559, 0, 37, all settled | A row in the queue of the `session:<id>` that is told |
| `peer_watches` | 0 | State of the `session:<id>` that waits |
| `background_commands` | 38, all ended | `task:<id>` |
| `standalone_browsers`, `standalone_browser_operations` | 0, 6 | `task:<id>` with a K3 binding |
| `session_worker_task_observations` | 1944 | `task:<session>:native`. Reports of the session's current clear generation, also those of exited workers: the task list shows them. Of all other rows only the worker's ID, which refuses a late report |
| `workflows` and its four tables | 0 | `workflow:<id>` |

#### Who owns what

**A notice has two halves.** What happened belongs to the call, task or workflow.
Whether the parent was told belongs to the parent session, because only that
session knows its queue, its prompt in flight, the echo and the end of the turn.
Today both halves are one row beside the queue. So every step needs a
transaction over two tables, a lock and a set of claims in memory. The inventory
puts `managed_call_notices` with `call`. This design moves the delivery half to
`session`, and nearly all the shared transactions below disappear with it.

| Actor | Keeps | Never does |
| --- | --- | --- |
| Parent `session` | Work lease, the notice as a queue row, its delivery state, watches | Read the call to decide a delivery |
| `call` | State, request, result, deadlines, cancel, approval, "parent told" | Propose a prompt, a launch or a configuration change |
| Child `session` | The one prompt of the call, worker, configuration, turn, account gate | Know why the prompt was sent, apart from its origin |
| `task` | Command or browser, its Machine receipt, output reference | Prompt |
| `workflow` | Script, agents, phases | Prompt. Its agents are sessions like the child of a call |

**One call:**

1. The parent's turn takes the command. It checks Trash, the reservation, the
   limits of this owner turn and the repeated `request_id`. It grants a lease and
   sends `create` to `call:<id>`. That commit is the admission, and the caller
   gets its receipt after it.
2. `call` checks the rest: approval, target, review input. A refusal ends the call
   and the lease, and the parent gets a normal result.
3. `call` proposes Class 1 effects on the Machine: prepare the round, deliver a
   file, close the child. They have fixed IDs and may be repeated, as today.
4. `call` sends one message to the child, `call/<id>/round`: session settings,
   expected configuration, prompt, deadline.
5. The child starts its worker, confirms the configuration and sends the prompt
   as described in [Sending a prompt](#sending-a-prompt).
6. The child reports `started`, `refused`, `unconfirmed` or `ended` with a
   reference to the answer.
7. `call` stores the result and sends `call/<id>/told` to the parent, which ends
   the lease and adds the notice to its queue in one turn.

The ledger delivers each message once per operation ID, so none of these steps
needs a recovery loop.

#### Transactions of today

"Spans" names what one commit ties together. A transaction that stays inside one
table is replaced by the turn of the actor that owns the row; those are listed
last.

| Transaction | Spans | Replaced by |
| --- | --- | --- |
| `admit_managed_call`, `store/managed_calls.rs:486` | Parent not in Trash + call row | Step 1: the parent decides. The unique keys (`request_id` per parent, one active call per child) become the parent's Core index row and the child's own queue |
| `advance_managed_call_through`, `store/managed_calls.rs:507` | Call state + `managed_call_notices` + `notification_intents` | Turn of `call` with one message to the parent and one to the notification domain |
| `reserve_review_input`, `store/managed_calls.rs:300`, no transaction, up to 128 steps | Review input → original call | One Core row, checked and written in the commit of the call's turn |
| `adopt_legacy_call_notice_atomic`, `store/managed_calls/notice_delivery.rs:701` | Notice + `events` | Goes away: no notice from before the ledger is left |
| `begin_call_notice_dispatch`, `:798` | Claim of a notice before the send | The step "prompt in flight" of the parent. There is no separate claim |
| `call_notice_echo_outcome`, `:1114`, read only | Notice + `events` + `prompt_dispatches` | The echo is an input of the same session |
| `update_pending_with_notice_ops`, `:1220` | Session queue and drafts + notices + wakeup + widget interactions + retired dispatches | One turn of `session`. All five are its own state |
| `peer_notices::commit`, `store/managed_calls/peer_approval_notices.rs:616` | Peer notice + queue + removed watches | One turn of the waiting `session` |
| `peer_notices::withdraw_reminder`, `:684` | Reminder + queue | The same |
| `rebind_notice_delivery_cmid`, `:722`, two statements | Notice + new delivery ID | Goes away: a client cannot use an ID of an actor's message |
| `approvals::record`, `decide`, `locked_update`, `settle_failed`, `expire`, `prune`, `store/managed_calls/approvals.rs:595`, `707`, `804`, `911`, `988`, `1034` | Session lock + revision counter + approval + `approval_notices`; `locked_update` also looks for the call | Turns of `call`. The revision of the actor replaces the counter. "Allow for this session" is a message to the parent |
| `peer_watches::admit`, `store/agent_api_operations/peer_watches.rs:83` | Locks sender and target, checks Trash of both | The sender stores the watch and sends the prompt; the target accepts or refuses |
| `peer_watches::retarget`, `:160` | Watch moves to the session that took over | Part of the handoff, which moves open watches with the queue |
| Event batch, `store.rs:5886`, `store/sqlite.rs:4772`, calls `project_events_*` (`notice_delivery/projection.rs:393-425`) | Transcript + state of the notices in seven tables | The session's inbox. Stage 6 already splits this one, see below |
| Clear, `store/session_metadata.rs:292-344`, `store/sqlite/session_metadata.rs:51-109` | Transcript + notices + old calls + background commands + subagents + workflows | One turn of `session` clears its notices and raises its clear generation. A message tells each lease holder. A later `told` with an older generation is recorded as read and not queued |
| `trash_idle_sessions`, `store/session_trash.rs:130`, with `BLOCKS_TRASH` at `:152` | Sessions + approvals + all rows of the `session_work` view | `library` asks; the session says no while it has a lease |
| Purge, `store/session_lineage/sqlite.rs:624-700`, `pg.rs:650-698` | The same for deletion | The same leases |
| `session_work::upsert_wakeup`, `store/session_work.rs:128` | Session not in Trash + wakeup | Own state since Stage 7 |
| `admit_background_command`, `store/background_commands/queries.rs:144` | Session + clear generation + account registry + three limits | Session limits: the parent's lease. Owner limit and account: Core rows checked in the commit |
| `settle_background_command`, `:429` | Command + clear generation + notice | Turn of `task` with one message |
| `standalone_browsers`, `store/standalone_browsers.rs:321`, `436` | Browser + receipt + owner limit | Turn of `task`; the owner limit is a capacity row |
| `observe_worker_tasks`, `store/worker_tasks.rs:180` | Session exists + report of its worker | Message of the session to its `task` |
| `admit_workflow`, `store/workflows/queries.rs:351` | Machine capacity + account + parent + limits | The parent's lease and capacity rows |
| `settle_workflow_terminal`, `:669`; `try_consume_sync_wait_notice`, `:874`; `release_sync_wait_and_enqueue`, `:937`; `promote_orphaned_pending_sync_notices`, `:976` | End of the workflow + stop of its agents + notice, with or without a waiting caller | One turn of the Pack and one message. A caller that waits reads the state; the parent withdraws the queued notice when it hands out the result. `pending_sync` goes away |
| `mark_workflows_cancelling_for_parent`, `:1078`; `_for_account`, `:1116` | All workflows of a parent or account | A message to each lease holder |
| `admit_workflow_agent_run`, `store/workflows/agent_queries.rs:253` | Machine capacity over subagents, swarm and workflows + account | Capacity rows |
| Account revocation, `store/provider_accounts/revocation/completion.rs:16` | Account + running commands (`:56`) + workflows (`:82`) | A Core row per open task, workflow or worker with its account and generation; revocation counts those rows |
| Reservations of `store/admission_ledger.rs:22-56`, used by `server/managed_calls/p10_gate.rs` | Limits per owner and operation | Stays a Core record. It already has fixed IDs per call |

Inside one owner, and replaced by its turn: the rest of
`store/workflows/queries.rs` (`500`, `1037`, `1152`, about `1416`) and
`agent_queries.rs` (`145`, `402`, `630`, `708`, `842`, `985`, `1081`), and the
single statements that move a notice (`notice_delivery.rs:864-1108`).
Subagents (`store/subagents/queries.rs`, `cancel.rs`, `store/subagent_events.rs`)
follow in Stage 10 and use the same rules.

**Capacity rows.** "At most 8 active and 32 children per Machine"
(`store/child_capacity.rs`) and "at most N commands per owner" are shared by many
actors. An actor for each Machine would only be a slower lock. One Core table
holds a row per open item with Machine, owner, account and kind. A turn adds its
row, and the commit refuses the turn if the limit is reached. This is free of
races because the ledger has one writer. No limit gets higher.

#### Locks of today

| Lock | Protects | Afterwards |
| --- | --- | --- |
| `pending_commit_lock`, one per session (`src/core/hub_managed_calls.rs:96`), taken in about 20 files, among them `server/managed_calls/notice_delivery.rs:76`, `576`, `856`, `907`, `1002`, `runner/outcome.rs:513`, `552`, `server/background_commands.rs:751`, `798`, `server/workflows.rs:977`, `src/remote_runtime/notice_recovery.rs:807`, `1023`, `1229`, `prompt_tracking.rs:584` | Queue and notice row change together | Lane of the session |
| `notice_claims`, one for the whole Hub (`src/core/hub_managed_calls/types.rs`), taken after `sessions` in about 60 places | Who is dispatching, withdrawing or returning a notice | The prompt in flight of the session |
| `managed_calls.admission`, `server/managed_calls/coordinator.rs:92`, taken at `coordinator/limits.rs:39` | One admission at a time in the whole Controller; limits per owner turn | Lane of the parent |
| `child_lifecycle`, `retiring`, `coordinator.rs:102-104`, taken at `:1327` and `coordinator/preflight.rs:156` | A child is not continued while it is closed | Lane of the child, which refuses `round` once it is closing |
| `runners`, `coordinator.rs:96`; `changed`, `:97` | One task per call; wake waiting readers | Lane of the call; committed revision |
| `grants`, `coordinator.rs:94`; `observations`, `coordinator/observation.rs:41`, `54`; `cleared_workers`, `cleared_workers.rs:29` | Gateway access of a live worker | Stay in memory; they are rebuilt from the connections |
| `UPDATES`, `coordinator/turn_budget/creator_grants.rs:33` | Extra calls granted by the owner | State of the parent |
| `parents`, `launching`, `policy_locks`, `server/managed_calls/approval.rs:255-259` | Copy of the approvals; one launch per approval | State of the call |
| `WATCHES`, `GENERATION`, `server/peer_notices.rs:76-78`; `entries`, `publishing`, `inline_handoffs`, `peer_notices/registry.rs:70-75` | 256 watches at most; which start of the Controller a watch belongs to | State of the waiting session; the limit is a capacity row. A generation is not needed |
| `Waves`, `Wave::pending`, `Wave::driver`, `peer_notices/wave.rs:77-84` | Results of parallel work arrive as one notice | A rule on the watches of one session with one wake |
| `refusals`, `slots.counts`, `quota.owners`, `sol_delegation/gate.rs:37`, `gate/slots.rs:10`, `gate/quota.rs:173` | Old Sol delegation | State of the parent; quota facts come from `quota:<account>` |
| `inflight_starts`, `sessions_with_bg`, `server/background_commands.rs:46-50` | Start whose answer is missing | Open effect of the task |
| `order_session_clear`, `store/session_widgets/order.rs:131` | Clear against the end of a command (`background_commands.rs:717`) | Clear generation |
| Statics in `server/workflows.rs:53-55`, `workflows/reconcile.rs:46-49`, `workflows/rpc.rs:36`, `workflows/spawn.rs:31` | Waiting callers, committed events, free capacity | Committed revision and messages |
| `LOG`, `server/execution/writes.rs:122` | Cache of the last written files, not durable | Stays a cache |

The order `sessions` → approval revisions → approvals → notices, and Machine →
account → sessions → members in `child_capacity.rs`, is needed only because one
transaction locks rows of several owners. No turn does that, so no order is left.

#### Calls to a Claude session

A call can send a prompt to a Claude child, and its notice can start a turn of a
Claude parent. Both keep the way of a prompt that the user typed.

| Today | Afterwards |
| --- | --- |
| Admission: `agents::initiated::selected_call_refusal`, limit per owner turn, reservation (`coordinator.rs:935`, `limits.rs:30`, `p10_gate.rs`) | The same checks, in the turn of the parent and in the prepare step |
| Launch and prompt pass the account gate at the last moment (`native_admission.rs:741-763`, `account_gate.rs:83`), which also spaces the starts of one account | Unchanged until accounts move. Then the send gate of the account |
| The dispatch loop checks the account (`provider_accounts::controls::handoff_refusal`), stores `prompt_dispatches` and only then sends (`background_jobs/dispatch.rs`) | Prepare, `MayHaveSent`, frame |

Rules that make a second or extra prompt impossible:

- **One sender.** Only a `session` actor proposes prompts. `call`, `task` and
  `workflow` have no prompt effect. The scheduler refuses one from them, also
  when an error in their rules proposes it.
- **One prompt per call.** `call/<id>/round` is one operation ID. A second message
  with it gets the old receipt. A call that wants another round is a new call.
- **An unknown outcome stays unknown.** The child reports `unconfirmed`. The call
  shows that, keeps running and waits for an echo, the end of the turn, the end of
  the worker or a cancel. It has no timer that sends.
- **A held account holds.** The prompt waits in the child, as today. The call does
  not fall back to another account or provider and does not ask again.
- **A start sends nothing new.** Import, move and return create no message. A
  prompt or notice that was certainly not sent may go out after a start, as today,
  one at a time and through the gate.
- **No more parallel turns.** The limits per owner turn, child and account are
  copied as they are.

**What the code does today about a missing prompt.** After 15 s without a trace
of its prompt a running call submits it again under the same ID
(`runner.rs:1321-1339`). This does not repeat an uncertain prompt: the dispatch is
stored before the send, a start loads the last 256 dispatches of each session,
and `submit_inner` treats a known ID as a duplicate
(`hub_queue/submit.rs:627-651`). So only a prompt that was never dispatched goes
out. The other side of it: if the Controller stops between the stored dispatch and
the send, the second submission is a duplicate, its answer is ignored, and the
call stays `running` until someone cancels it or its child crashes. The
`unconfirmed` report makes this visible. Until then it is a known gap that costs a
stuck call, never a second prompt. This was read in the code, not reproduced.

#### Watches

A watch asks "tell me when the turn of my message to session T ends". Today a
task per watch looks every 2 s (`peer_notices.rs:641`) and reads the target's
memory, because nobody tells it.

- The message to T carries the address of the sender. T answers once:
  `finished`, `stopped`, `withdrawn` or `gone`. A deleted T answers through
  "undeliverable".
- T also reports a new question or approval. The "no activity for 30 minutes"
  reminder needs the time of the last output, which is not committed. A wake of
  the waiting session reads it from memory. It is a hint, so a lost one is harmless.
- `settle` (`peer_notices.rs:1122`), `restart_action` (`recovery.rs:660`) and
  `waits_for_runtime` (`:817`) are already pure. After the move, a start of the
  Controller is no event for a watch, so the last two and the text "Controller
  restarted while watching" go away.
- Several results become one notice: the first one that may wait sets a wake at 15
  minutes. The last open watch, a result that may not wait, a new message of the
  owner or the wake sends all of them. The ID stays the digest of its members
  (`wave.rs`, `batch_cmid`).
- A watch ends silently after 24 h, as today. That is a wake.
- An answer in the same call (`inline.rs`) reads the committed state of the
  sender. If the caller is gone, the row is still there and becomes a notice.

#### Notifications, route receipts and the model audit

These three belong to calls as well. No code exists for them yet. It comes after
the bridge.

**Writers of `notification_intents`.** The deliveries are an actor's work already
("Moving notification deliveries"). The table is the outbox in front of it, and it
ends with its last writer:

| Writer today | Occurrence | Writer after the move |
| --- | --- | --- |
| Event batch (`store.rs:5933`, `sqlite.rs:4816`), in its transaction | Permission request; end of a native subagent | `session`. From **Stage 6** on the transcript track writes them for a moved session, in the commit of the main Store that advances `next_seq`. It takes them from the rows, because the inbox has no entry for the end of a subagent. `project_moved_notices` settles notices only |
| End of a call (`managed_calls.rs:536`), in its transaction | `call`: completion or failure | `call`, in the commit that ends it |
| Approval of a call (`coordinator.rs:1136`, `approval/recovery.rs:124`, `astra_gate.rs:248`), queued through the Hub | `approval` | `call`, in the commit that asks |
| Advice about a watched session (`peer_notices/advisories.rs:107`), on its own | Peer needs input or is idle | `session` that owns the watch |
| Incidents (`background_jobs.rs:235`, `323`, `790`), after the incident | `incident` | `signal`, with the incidents themselves (their own track) |
| Session supervisor (`session_supervisor/notify.rs:74`), on its own; it needs to know whether the row is new | A session waits for its owner; sessions with one cause share a row | The Supervisor slice. The answer to its message says whether the operation was new |

Each sends one message to `principal:<user>` with today's `dedupe_key` as
operation ID, so a repeated one changes nothing. The sender decides what its row
decides today: a system session or one without an owner sends nothing. The
actor takes over the due time, the expiry and the later expansion. Until its last
writer has moved, both ways exist, and the operation ID keeps an occurrence that
takes both from being pushed twice.

**Route receipts.** `route_receipts` says why a route was advised. A receipt is
written once, after the admission and outside of its transaction, and a failed
write is only logged. One reader exists: a later request that names an execution
in `escalated_from` (`review_routing.rs:1461`).

- For a call the receipt becomes a field of `call:<id>`, sent as its own message
  after the admission. An admission never waits for it.
- 575 of the 1366 rows are of the kind `delegation`, and their ID is a session.
  Those belong to the `session` that was created, not to a call.
- The reader asks the owner of the ID and checks the parent, as the query does
  today. A missing receipt stays "unavailable", which refuses the escalation.
- **Import.** A receipt is copied with its owner: that of an ended call into the
  call's index row (step 4 of "Move and return"), that of a delegation with its
  session. Until then the reader asks the main Store.
- **Receipts that nobody can read are not copied.** The query wants the parent
  that asks, so a receipt whose parent is gone has no reader. On 2026-12-23 these
  were all 54 of calls that are gone, and 33 of delegations. The import counts
  them, reports the number and leaves them where they are. They end with the old
  Store; nobody deletes them before. If the parent exists and the owner of the
  receipt does not, the import stops: today there is no such row.

**The daily model audit** opens the database file itself
(`.agents/skills/model-intel/scripts/`), so every move takes rows away from it
without an error:

| Reads | Breaks in | Needs |
| --- | --- | --- |
| `events`, to see whether `turn_cache_facts` is complete, and as a fallback (`cache-telemetry.ts:640-805`) | **Stage 6**: new turns of a moved session are not in `events`, so the check no longer notices a missing fact | The Store's own answer whether the projection is complete. No fallback to rows. Done by the track of `signal`, not here |
| `turn_cache_facts` with `sessions` | Stage 7 | The same answer, same track |
| `managed_agent_calls` (`field.ts:225-285`) | Stage 9: only old calls | A page of completed calls |
| `provider_usage_events` | When usage moves | With usage, not here |

A read-only subcommand of the Controller binary replaces the direct reads. It
opens the main Store and the ledger read-only and prints JSON. There is no route
and no new credential: the audit may read these files today, and nothing more is
granted. The subcommand

- works while the Controller runs, takes no write lock, creates and migrates
  nothing;
- refuses a ledger format that it does not know;
- reads old rows and moved calls through the index of calls, in one order.

It gets two parts:

| Part | Before | Prints |
| --- | --- | --- |
| Cache facts | The first transcript moves (Stage 6) | `moved_turns_without_facts` for a start time: a number or `null` |
| Completed calls since a time, by page | The first call moves (Stage 9) | What `field.ts` reads: creation time, provider, purpose, model, effort, declared risk, selection, tokens, run time, verdict, number of findings, whether the result was reused. No instruction, result text, path or ID |

- It is `model-audit cache-facts --database-url … --home … --since-ms …`. `--home`
  is the `state_dir` of the Home configuration.
- The number is `Store::moved_turns_without_facts(since, until)`, which writes
  nothing. 0 means complete, more than 0 incomplete.
- `until` is five minutes ago. The fact follows the turn, so a turn that has just
  ended may lack it, and the audit would be "incomplete" by chance.
- A ledger that is missing or has no transcripts gives 0, unless the main Store
  has the mark of a moved session. Then it is an error.
- An error of the method is printed as `null`, never as 0, and explained on
  stderr. If the stores cannot be opened or the ledger is damaged or too new, the
  subcommand fails.
- Once a session has moved, the audit reports `null`, a missing field and a failed
  subcommand as "unknown". It still checks `events` itself for the other sessions.
- It reads the transcripts of all moved sessions, so only the audit asks for it,
  never a metric or a poll.
- `model-audit completed-calls` takes the same stores, `--since-ms`, `--limit` and
  `--after`, which is the `next` of the page before. The last page has `next: null`.
  A call that cannot be read ends the command; it is never left out.
- Before the first call moves, this command must read the index of calls too. Until
  then an older release refuses the ledger, because its format is too new.
- For the calls, the audit compares both ways once before it switches. If the
  subcommand fails, it reports "unavailable", as it does today without a database,
  and never counts what is left.

- Verified-by: `test:components/store/src/transcript/tests/deletes.rs::the_store_knows_which_turns_of_moved_sessions_lack_their_facts`
- Verified-by: `test:components/server/src/model_audit_tests.rs::cache_facts_are_a_number_unknown_or_refused`

With `--controller` and `--home`, the rollover report and periodic audit
ask `model-audit moved-events` for the transcript fields used in their queries.
The reports replace all rows of each listed session in a temporary view, even
when its transcript is empty. Session IDs stay local to the join. The periodic
audit also asks `model-audit usage` for gateway measurements. An unsettled move
or mismatched generation makes usage unavailable.

#### Before Stage 9: what Stages 6 to 8 break

Calls stay in the main Store while transcripts and sessions leave it. These must
work before the first session that uses calls moves:

| Stage | Breaks | Bridge |
| --- | --- | --- |
| 6 | `project_events_*` runs in the commit of the event batch. A moved transcript has no such commit | The Hub applies the same decisions when it reads the inbox. They may be read twice, so each must change nothing the second time. One of them also looks for rows between echo and end of the turn (`projection.rs:264-285`) and must read the ledger, with the rule of `echo.rs::outcome` |
| 6 | `call_notice_echo_outcome`, `has_peer_notice_echo` and the prompt evidence read `events`. Without rows they say "no echo", and recovery turns a delivered notice into `dispatch_unconfirmed` or `transcript_cleared` | They read through `Store::transcript` (`matrix/transcript-reader-b`). A session that is not readable is an error and never "no echo". Still missing: tests that recovery of call, command and peer notices, the dispatch gate and the digest write and send nothing meanwhile, and go on afterwards |
| 7 | The fence refuses every write to `sessions.queue`: `notice_delivery.rs:1220`, `peer_approval_notices.rs:616`, `684` | The notice row stays in the main Store as an outbox. It becomes a command to the session with the completion ID as operation ID. The session's answer settles the row |
| 7 | Admission locks the parent's old row (`managed_calls.rs:486`, `queries.rs:144`, `peer_watches.rs:83`), which no longer knows about Trash | First take the lease from the session, then insert. A lease without a call ends at its deadline |
| 7 | `submit_managed_prompt`, `managed_turn`, `discard_managed_prompt` reach into the Hub | The same three as commands of the session, with `round` as above |

Places that still tell the end of something only to the Hub, found by reading. For a
session with an actor each of them is safe: nothing is sent twice. But the actor learns
the end late or never. They are decided in Stage 9, each with a test that has the Hub
and an actor side by side:

| Where | What happens for a session with an actor | Effect |
| --- | --- | --- |
| `recover_pending_prompts_on_disconnect` in `src/remote_runtime/notice_recovery/teardown.rs` | It skips a notice that was already written | The actor calls the notice unconfirmed only when its effect gives up, after 240 seconds |
| `settle_event_undelivered` in `src/remote_runtime/notice_recovery.rs` | A worker that was replaced returns a notice it did not deliver. The report is dropped | The actor never learns it. The notice stays unconfirmed and needs a person |
| `server/subagents.rs`, `server/background_commands.rs` and `managed_calls/runner/outcome.rs`, where a result was read | They end the claim and the queued copy in the Hub only | The actor may still send the notice once, though its result was read. It has to be told to drop it, as part of the commands and calls of such sessions |
| `graceful_shutdown` in `src/remote_runtime.rs` | It may call a written prompt "returned" when the Machine is away. Only tests run it | Nobody in production. It goes with the Hub's path |

The inbox has no entry for the echo of a prompt. The Hub therefore settles
notices from the rows themselves: `project_moved_notices(session, next_seq)`
after the ledger commit and before the commit of the main Store that advances
`next_seq`. It may start again from any earlier row. At start it runs after
`settle_transcript_marks` and before the Hub restores sessions, and it is done
before a clear, Trash, deletion or fork is committed.

- **A row that this release cannot decode** does not stop the others. The Hub
  warns once and goes on. A notice whose echo or end of turn it may be becomes
  unconfirmed. It never counts as "no echo", and nothing releases the notice for
  another send. All other notices settle as usual.
- **A row or transcript that cannot be read now** is an error. Nothing changes,
  and the Hub tries again.

The calls track builds the bridge. The rows of Stage 6 must work before that
stage switches, those of Stage 7 before the first session with calls moves.
With this bridge a call no longer cares who owns a session. Stage 9 then changes
only the call's side.

#### Messages to a session that has moved

Agreed with the session track. Calls, commands, watches and notices are still
rows of the main Store. The commands and their answers are in
`components/session-rules/src/work.rs`, and the session's side is in the design
of the session actor. The calls side is
`components/server-runtime/src/server/managed_calls/moved_session.rs`, tested
against a fake session. Nothing in production uses it yet. Its rules:

- **Admission** is lease, insert, keep, start. The work starts only after `Kept`.
  If the lease is gone, the work ends without having started, so a slow
  Controller cannot leave work that the session does not know. After a crash the
  row exists and `Keep` is repeated; without a row the deadline ends the lease.
- **Both ends hold.** The parent has a lease as owner. The child of a call and the
  target of a watch have one as participant, because both block Trash today.
- **`unknown`** means that the session never took the command. Only then is it
  given again after a crash, under the same ID.
- **`unconfirmed`** is final for sending. Neither side sends that prompt or notice
  again. Later rows of the transcript may still settle it.
- **Echo, answer, usage and end of the turn** are read from the transcript.
  Notices settle as with `project_moved_notices`. For peer and approval notices,
  the origin that the Controller stamps on the echo takes the place of the
  `prompt_dispatches` row, which such a session does not write. An echo without
  an origin settles none of them.
- **An error or no answer** changes nothing. The Controller looks and tries again.
- **An echo that nobody can read.** It cannot be decoded and names no message, so
  its notice would wait for ever. The session says when the turn that could have
  used the notice is over. The Controller then reads the transcript to its end. A
  row that still waits without an echo becomes `unknown` with the reason
  `echo_unreadable`. Nothing is sent again. A readable echo that is found later
  still marks it as arrived.
- **The owner closes such a notice.** The view says that delivery was never
  confirmed. Closing is a task acknowledgement of its own kind, not the "seen" of
  a finished task. Only a person may do it, and only for `echo_unreadable`. The
  row stays `unknown`, and the session is not told.

##### Recovery skips moved sessions

**Hard condition for Stage 7:** no session with calls moves before this holds.

The recovery of today reads every `enqueued` or `dispatch_unconfirmed` notice,
whoever owns the session, and acts through the Hub. For a moved session the actor
does this work. If both did it, two sides would settle one row, and the Hub could
queue a notice that the actor has sent.

- Before it reads or writes a notice, recovery asks who owns the session. An owner
  that cannot be read means "not now", never "the Hub".
- This holds for all of them: calls (`notice_delivery.rs`), peer and approval
  notices and the sweep of unconfirmed ones (`notice_delivery/s3.rs`), approvals
  (`approval/recovery.rs`, `approval/launch.rs`), background commands, subagents
  and workflows (their `reconcile.rs`), and the return of prompts by a Machine
  (`src/remote_runtime/notice_recovery.rs`).
- One test runs both sides against one moved session: every recovery above and
  the actor, in either order and again after a restart. Each notice is queued
  once, only the actor's side changes its row, and the Hub queues nothing. The
  test needs the owner table of the session actor and is written with it.

##### Work of a session with an actor

Decided by the coordinator on 2026-12-24. **The rows of work stay in the main Store
until the last session has moved**, those of Claude included. Only then does the
format `WORK` come into use. So a session of the Hub keeps the
path of today, and a session with an actor uses the same rows with a lease.

The kinds come one at a time: commands, watches, calls with their approvals, then
workflows. A kind that is not ready is refused with `session_has_moved`. Subagents
and swarms are refused until Stage 10.

**Two databases, one order.** The ledger has the lease and the notice, the main Store
has the row of the work and the row of its notice. No commit covers both. The ID of
the work is new, and every step can be repeated:

| Step | Where | A crash after it |
| --- | --- | --- |
| 1. `Lease`, with a deadline | Ledger | There is a lease and no row. The start ends the lease; without a start its deadline does. Nothing has started |
| 2. The row, `starting` | Main Store | The start gives `Keep`. The Machine does not know the command, so the reconciliation of today ends it as lost and forbids its start for good. The agent is told |
| 3. `Keep` | Ledger | The same. If the lease is over, the row ends and nothing has started |
| 4. Start on the Machine | Machine | The reconciliation of today finds out whether it runs. Nobody gives a second start |
| 5. The end, and the row of the notice | Main Store, one commit | The start finds the waiting notice and goes on with 6 |
| 6. `Tell`, which ends the lease in the same commit | Ledger | The session knows the ID and queues nothing again. Its own state settles the row of 7 |
| 7. The row of the notice ends, by what the session and its transcript say | Main Store | Repeated |

- **The start of the work needs both**, the row and the answer `Kept`.
- **The lease follows the row.** One function compares them and may run at any time:
  no row means `End`; an open row `Keep`; a row that is over, but whose process is not
  cleaned up, `Cleanup`; a row that is over `Tell`, or `End` if nobody has to be told.
  It runs after each change, at the start, and with the reconciliation of every 30 s.
  It leaves out work that this process is about to record.
- **One owner of each notice.** Who has the session decides, asked each time: the Hub
  queues for its own sessions only, and this function tells only sessions whose mark
  says that they have moved. If the owner cannot be told, nothing happens until it can.
- **An end waits** in the main Store while the session is held or moves, and while its
  actor cannot be reached. A session in the Trash, or one that is paused, takes the
  notice and sends it when it may. The end is never dropped.
- **Taken back.** If the agent reads the result first, the session gets `Untell`. Only
  if it has not sent the notice, the row ends as read.
- **A move** is refused while there is work or a notice that is not settled, on both
  sides. The way to the actor asks `session_work`. The way back asks for the leases
  and notices of the session, and for rows of the main Store that still wait: a notice
  that the session has withdrawn would otherwise be sent again by the Hub.
- **The mark lets no other row in.** Only the transaction that records leased work
  passes the fence, and only while the mark says `moved`.
- **The wait for the way back ends.** The refusal is `work` or `notice`, shown like all
  others. The command ends by itself or is stopped; the notice ends with its turn, when
  the agent reads the result, or when a person takes it out of the queue.
- **A deletion for good** first asks whether the session can come back. Only if nothing
  but its work and notices keeps it, its commands are stopped and its notices taken
  back. So a deletion that is refused for another reason stops nothing. If the owner
  has restored the session meanwhile, nothing is stopped either. After a crash the next
  round of the Trash does the rest.

Built for commands:

- Verified-by: `test:components/server-runtime/src/server/background_commands/leased/tests.rs::a_command_starts_with_a_lease_and_its_end_is_told_once`
- Verified-by: `test:components/server-runtime/src/server/background_commands/leased/tests.rs::a_crash_at_any_step_of_a_start_starts_nothing_and_leaves_no_lease`
- Verified-by: `test:components/server-runtime/src/server/background_commands/leased/tests.rs::a_start_without_an_answer_is_found_and_not_given_again`
- Verified-by: `test:components/server-runtime/src/server/background_commands/leased/tests.rs::a_crash_while_an_end_is_told_tells_it_once`
- Verified-by: `test:components/server-runtime/src/server/background_commands/leased/tests.rs::an_end_waits_while_the_session_is_held_or_moves`
- Verified-by: `test:components/server-runtime/src/server/background_commands/leased/tests.rs::a_result_that_was_read_takes_the_notice_back`
- Verified-by: `test:components/server-runtime/src/server/background_commands/leased/tests.rs::a_stop_ends_the_lease_and_tells_nobody`
- Verified-by: `test:components/server-runtime/src/server/background_commands/leased/tests.rs::the_lease_lasts_until_the_command_is_cleaned_up`
- Verified-by: `test:components/server-runtime/src/server/background_commands/leased/tests.rs::a_deletion_ends_the_commands_and_drops_their_notices`
- Verified-by: `test:components/server-runtime/src/server/background_commands/leased/tests.rs::a_session_of_the_hub_has_no_lease`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/commands.rs::a_session_goes_home_and_back_between_two_commands`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/commands.rs::a_session_goes_home_after_the_turn_of_a_notice`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/commands.rs::a_session_goes_home_after_a_notice_that_nobody_can_confirm`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/commands.rs::a_deletion_leaves_the_commands_of_a_restored_session`
- Verified-by: `test:components/server-runtime/src/server/background_commands/leased/tests.rs::nobody_starts_or_tells_anything_while_every_session_is_held`

**Watches.** A watch has two sessions, the sender who waits and the target. Each may
be with the Hub or with an actor, so there are four pairs. The row stays in
`peer_watches`, and whoever looks at the target goes on as today. Only these differ:

- **Who has a lease.** Each of the two that has an actor: the sender as owner, the
  target as participant. A session of the Hub has none, and the transaction that
  records the row checks its old row as today. Two sessions of the Hub take the path
  of today, unchanged.
- **The lease ID** is a digest of target, prompt and `generation`, so it follows from
  the row. The sender is not in it: if another session takes the watch over, the
  lease of the target stays as it is.
- **The prompt is there before the watch.** A refused watch therefore starts nothing
  and takes nothing back. The receipt says, as today, that no notice will come.
- **An open row whose lease is over goes on**, which differs from commands. This can
  happen when a Controller ends between the row and `Keep` and is away for longer than
  the deadline. Giving the watch up would lose an end that somebody waits for. What is
  missing then is only that the watch keeps its sessions out of the Trash.

| Step | Where | A crash after it |
| --- | --- | --- |
| 1. `Lease` of each actor | Ledger | No row, so the next start ends the leases. The receipt was not given |
| 2. The row | Main Store | The next start gives `Keep` and looks at the target |
| 3. `Keep` of each actor | Ledger | The same |
| 4. The outcome, in the row | Main Store | The next start goes on with 5 |
| 5. The notice, and the row goes | Main Store, one commit | For a sender with an actor, the next start finds the waiting notice and goes on with 6. For one of the Hub, as today |
| 6. `Tell` | Ledger | The session knows the ID and queues nothing again |
| 7. `End` of each lease | Ledger | The next start finds a lease without a row and ends it |

- **One notice may settle several watches**, so `Tell` ends no lease here. The notices
  of a session are told first, the leases end after that. A lease that ends too early
  would lose nothing: the notice itself refuses the way back.
- **A reminder** is a notice too, but it ends no watch. If the target moves again, the
  session gets `Untell`. The other notices with this path, a digest and one that is
  passed on, reach an actor in the same way.
- **Nobody has the session** (it is held or on its way): the watch waits, whichever of
  the two it is. Nothing is concluded from a target that is not there, and no row goes.
- **Replaced.** The successor grants its lease before the row names it. If it cannot,
  the watch stays with the old one, and its end is passed on from there.
- **A notice that waits at the actor of a replaced session** goes over in this order,
  so that never two agents get it. The row says who gets it and keeps the text. The
  session gives it back. The successor gets its copy. The row ends as `handed_off`. If
  the notice was on its way already, the session says `Late`; then it stays, and nobody
  else gets it. If its agent has read the result before the session gives it back, the
  row ends as read. If a person takes it out of the queue in that moment, the successor
  still gets it: both look the same to the session. A start and each round go on from the row, also if the owner continues
  in the old session by then. If the successor was deleted before it had the copy, the
  next one gets it, or else the old session itself, under a new ID. Such a row does not
  move to the ledger before this is over.
- **The way back** is refused as long as the session has a lease (`work`), is the sender
  of a watch (`watch`), or has a notice that waits (`notice`). It goes on when the turn of
  the target has ended and the notice is settled, or after a day, when every watch ends.
- **A deletion for good** drops the watches that the session has. Those of others that
  watch it stay as they are, and only its lease for them ends, so that it can come back
  first. When the Hub has deleted it, they hear so as today. If the deletion is refused
  after all, they go on, hear the end of the turn, and nothing false was said. A notice
  that is on its way to a successor arrives there first.

Built for watches:

- Verified-by: `test:components/store/src/store/session_fence_tests.rs::a_watch_passes_the_fence_only_with_the_lease_of_each_actor`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/tests.rs::a_watch_has_a_lease_of_the_actor_only_and_its_end_is_told_once`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/tests.rs::a_crash_at_any_step_of_a_new_watch_leaves_both_or_nothing`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/tests.rs::a_crash_while_an_end_is_told_tells_it_once`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/tests.rs::a_watch_waits_while_one_of_its_sessions_is_held_or_moves`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/tests.rs::a_notice_waits_until_the_session_has_an_actor_again`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/tests.rs::a_watch_whose_lease_is_over_goes_on`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/tests.rs::a_reminder_is_told_and_taken_back`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/tests.rs::a_watch_moves_to_an_actor_that_takes_over`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/tests.rs::a_deletion_drops_only_the_watches_that_the_session_has`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/relay/tests.rs::a_notice_goes_to_the_session_that_took_over`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/relay/tests.rs::a_crash_at_any_step_of_a_relay_neither_loses_nor_doubles_the_notice`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/relay/tests.rs::a_notice_that_is_on_its_way_stays`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/relay/tests.rs::a_notice_that_was_given_back_goes_over_although_the_old_session_goes_on`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/relay/tests.rs::a_notice_that_nobody_else_can_get_comes_back`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/relay/tests.rs::a_notice_that_the_owner_removed_goes_nowhere`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/relay/tests.rs::a_notice_that_was_read_meanwhile_goes_nowhere`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/leased/relay/tests.rs::a_deletion_first_ends_what_is_on_its_way`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/watches.rs::a_target_whose_deletion_was_refused_is_still_watched`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/watches.rs::the_hub_watches_the_hub_as_before`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/watches.rs::an_actor_watches_the_hub`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/watches.rs::the_hub_watches_an_actor`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/watches.rs::an_actor_watches_an_actor`

**Calls.** The order was decided by the coordinator on 2026-12-25. The steps are those
of the table above, with these differences.

- **Who holds.** The parent has the lease as owner. A new child belongs to the Hub, and
  its open call keeps it there. Afterwards it is an ordinary session, and may move. If it
  has moved and the parent continues it, it has a lease as participant, also when the
  parent is in the Hub.
- **Start.** The lease, the row `queued`, `Keep`. The runner gives `Keep` again before it
  claims the call, so a crash between two steps is found there. If a lease is over, the
  call ends with `parent_unavailable`, and no child starts. While nobody has one of the
  two sessions, or it does not answer, the call waits. It can be cancelled then.
- **End.** The call and the row of its notice are one commit, as today. Then the session
  gets `Tell`, which ends the lease. Without a notice it gets `End`. The child's lease
  ends too. The recovery of the Hub skips such a session.
- **A result that was read** takes the notice back, as for commands.
- **A deletion for good** cancels the calls that the session began, and takes their
  notices back. A call that has started ends first, and the next round does the rest.

| An approval | Where | A crash after it |
| --- | --- | --- |
| 1. The row `waiting`, without a lease. The mark must say `moved` | Main Store | The start shows it again |
| 2. A person decides | Main Store, one commit | As today. A refusal and the row of its notice are one commit |
| 3. The launch: every check of a new call, then the lease | Ledger | There is no call. The launch is tried again under the same request ID |
| 4. The row of the call. The same transaction asks whether the approval still stands, for this request | Main Store | The next try finds the call, and settles the approval |
| 5. The approval is `dispatched` | Main Store | Repeated |
| 6. `Tell` of a refusal or a failed launch, without a lease | Ledger | Repeated under its ID |

- **An approval blocks a move**, both ways, while it waits or its launch does. The reason
  that `session-moves` shows is `pending_approval`, so a person can answer or cancel it.
  Nobody cancels one, or lets it run out, so that a session can move. The way back looks
  once more after the mark says `moving`, because no approval gets in after that.
- **An approval alone starts nothing.** The launch goes the way of every new call: the
  account and its state, the agent policy, the limits of the turn and of the account, the
  readiness of the target. What refuses a call there ends the launch with that reason, and
  the agent is told. What makes it wait there, makes the launch wait. The prompt of the
  child then waits for holds and for the spacing of starts like every prompt of the Hub.
- **A waiting launch** is a row, so it survives a restart. Its owner sees it in the place
  of the question, and can cancel it. Cancelling and the row of the call are two
  transactions of one database, so only one of them happens. A session that is held or
  moves makes the launch wait. It is neither lost nor failed.
- **At most one start.** The request ID admits one call, and only one runner claims it. A
  call whose child may have its prompt already never gets a second one.
- **A deletion for good** goes as in the Hub, which refuses the Trash while an approval is
  open, and deletes the session for good all the same when somebody asks for that. The
  approvals are taken back first, in a step of their own. From then on none of them starts
  a call: an answer comes too late, and a launch finds that its approval does not stand
  any more. A call that was faster has its lease and is cancelled next. After a crash
  between this step and the deletion, the session is still there without those approvals,
  and the deletion can be asked for again. So a notice in the transcript comes before that
  step, stored, which a person then finds. The agent is not told, and nothing is sent to
  it: it can ask again. No move, and no way into the Trash, takes an
  approval back.
- **Who may approve:** a person, through the request that the approval prompt sends. No
  message of an actor, a Pack or an agent decides one.

Built for calls, with the approvals in the main Store and in the ledger. In the ledger the
commit of the call looks at the approval, and the commit of a withdrawal by a person looks
for the call.

- Verified-by: `test:components/server-runtime/src/server/managed_calls/leased/tests.rs::a_call_starts_with_a_lease_and_its_end_is_told_once`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/leased/tests.rs::a_crash_at_any_step_of_an_admission_starts_a_call_at_most_once`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/leased/tests.rs::a_crash_while_the_end_of_a_call_is_told_tells_it_once`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/leased/tests.rs::a_call_waits_while_its_session_is_held_or_moves`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/leased/tests.rs::no_call_starts_while_every_session_is_held`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/leased/tests.rs::a_queued_call_without_its_lease_fails_and_does_not_start`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/leased/tests.rs::a_result_that_was_read_takes_the_notice_of_the_call_back`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/leased/tests.rs::a_child_with_an_actor_grants_a_lease_of_its_own`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/leased/tests.rs::a_call_of_the_hub_has_no_lease_and_takes_the_ordinary_way`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/leased/tests.rs::a_deletion_cancels_the_calls_and_drops_their_notices`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/approval/waiting_launch/tests.rs::an_approved_launch_waits_for_its_session_and_starts_once`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/approval/waiting_launch/tests.rs::a_launch_that_was_recorded_is_not_repeated`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/approval/waiting_launch/tests.rs::a_person_can_take_a_waiting_launch_back_and_nothing_else`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/approval/waiting_launch/tests.rs::a_declined_call_is_told_once_by_the_actor`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/approval/waiting_launch/tests.rs::only_a_person_approves`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/approval/waiting_launch/tests.rs::nothing_but_the_answer_of_a_person_decides`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/approval/waiting_launch/tests.rs::a_deletion_takes_the_approvals_back_first`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/approval/waiting_launch/tests.rs::a_crash_after_the_approvals_were_taken_back_starts_no_call`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/calls.rs::a_deletion_for_good_takes_the_approvals_of_the_session_with_it`
- Verified-by: `test:components/store/src/store/managed_calls/approvals/launch_tests.rs::a_launch_and_its_withdrawal_exclude_each_other`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/calls/approvals.rs::a_launch_in_the_ledger_and_its_withdrawal_exclude_each_other`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/calls/approvals.rs::moved_approvals_answer_as_they_did`
- Verified-by: `test:components/server-runtime/src/server/session_actor/import/tests.rs::a_session_with_a_pending_approval_stays_on_either_side`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/approved_calls.rs::approved_calls_start_one_by_one_after_a_hold`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start/calls.rs::a_session_goes_home_and_back_between_two_calls`

**The format `WORK` after that.** Decided by the coordinator on 2026-12-24: notices,
watches, tasks, calls and workflows are one format, because the end of a work and its
notice are one commit, so no ledger may have only some of them. The code has one
constant for it, `ledger_format::WORK`.

- The move at a start by itself goes away. One explicit command moves all five.
- The command refuses while any session is in the Hub. It has to check that itself:
  new work asks the actor of its session for a lease, so a session of the Hub could
  begin nothing any more.
- It refuses when only some of the five are in the ledger.
- **Condition of this writer: with approvals in the ledger a waiting launch can be
  cancelled, and a deletion for good takes the approvals back.** Built, as two steps of
  the actor of the approvals. Each step and the row of the call exclude each other, and
  the agent hears once of what a person took back.

**How the work moves.** Decided by the coordinator on 2026-12-25: both ways only while
nothing is open, and only for a request (`components/store/src/store/notices/asked.rs`).

1. `matrix operator home-domains --domain work --to home` stores a request. It is only
   on the operator socket of the host; no tool and no API of an agent has it. The socket
   accepts a request from the host user, as for the moves of sessions. A request only
   asks for a move. The log records it with its time, and so its withdrawal and each
   try. It is refused while the Hub has a session, and below the floor of `WORK`. Naming
   the place where the work is withdraws it.
2. Without a request nothing moves, also at the first start of a release that can write
   `WORK`.
3. A request lasts 24 hours. Each start in that time tries it once, before the first
   runner, and `home-domains` shows how often, and why nothing moved. It never stops,
   holds or cancels work. If a start ends during its try, no start tries again by
   itself; a person asks again.
4. Open is: a row of the kinds of `WORK` in `session_work`, a browser that is being
   deleted or cleared, and a lease or a notice of a session that has not ended. One of
   them is enough.
5. The check and the move are one step. First the main Store refuses every change of
   this work, then the check reads it there, and the leases and notices of the sessions
   are checked in the ledger commit itself. So work that starts meanwhile is refused,
   or stops the move.

- **Why without open work.** Every session is an actor by then, and may have an open
  notice already. With nothing open the move carries only what is over, so no notice,
  lease or start can be repeated by it, in either direction.
- **How often that is.** Counted live over 14 days: nothing was open for 30 to 42 % of
  the time, watches included, and on two days for only 3 to 4 %. The range is there
  because the end of a third of the watches is not recorded. Half of the others lasted
  20 minutes or less, the longest ten hours. So no way for an open watch is built.
- **The way back** (`components/store/src/store/ledger_place/together_back.rs`) is asked
  for with `--to main`. It needs no floor. It is refused like the way there: while one of
  these is open in the ledger, a push about an end is not taken yet, or a message to or
  from an actor of this work has not arrived.
  1. One commit gives the main Store every row of the five. It refuses all other changes
     of them before and after it. Rows that the ledger removed go. The columns that only
     the main Store has are kept, or written as the ledger answers for them. The text of a
     notice that an actor wrote is empty: its session has had it.
  2. The rows are read again and compared.
  3. One ledger commit checks again that nothing is open and nothing has changed, and
     removes all rows. Only this commit decides. Before it the ledger has the work,
     whatever the main Store contains.
- **The sessions stay with their actors** on the way back. They find their calls in the
  main Store, and new work uses its rows with a lease again. So that path stays until
  Stage 11, which also ends this way back.
- **Each move there has a generation** (`core_<name>_moved` and the mark in the main
  Store have the same one). The work can go there and back again and again, so an older
  copy of either store could look right. If a start finds work in the ledger with another
  generation than the mark, or without a mark, all of it is unavailable, as without a
  ledger. The five are judged together before one of them is used, so one mark or one
  generation that does not fit closes all of the work, and nothing is changed
  (`ledger_place/fits.rs`). A person then puts back the two stores that belong together. A copy of the
  same move is not recognized, as with every restored ledger.
- **No row is deleted while both stores have it.** From the first mark until the end is
  noted, the main Store refuses each deletion of a row of this work, and of what it
  belongs to. Otherwise a row could be nowhere after the way back, or come back after the
  way there. Later a deleted session takes its old rows with it, as before.
- **The end is noted in one commit** for all five, in either direction. If that fails,
  this process uses none of them. The next start asks the ledger and notes it.
- **The ledger keeps its format mark** after the way back. So a release that does not
  read `WORK` still refuses that ledger.
- **No open row is taken over.** An earlier import of open notices and watches, for
  sessions of the Hub, is removed. No release could reach it. The move stops at the
  first look, before it writes a mark, a trigger or a table. The rows of open calls,
  commands and workflows can still be copied, as described with their actors, but only
  tests do that, to get open work into a ledger. `Resume` stays: each start sends it for
  results that wait in the ledger.

- Verified-by: `test:components/store/src/store/notices/asked_tests.rs::nothing_moves_without_a_request`
- Verified-by: `test:components/store/src/store/notices/asked_tests.rs::a_request_needs_a_release_a_host_and_no_session_in_the_hub`
- Verified-by: `test:components/store/src/store/notices/asked_tests.rs::open_work_is_waited_for_and_never_touched`
- Verified-by: `test:components/store/src/store/notices/asked_tests.rs::a_request_ends_after_a_day_or_when_it_is_withdrawn`
- Verified-by: `test:components/store/src/store/notices/asked_tests.rs::work_that_starts_meanwhile_is_refused_or_stops_the_move`
- Verified-by: `test:components/store/src/store/notices/asked_tests.rs::a_killed_start_leaves_the_work_on_one_side`
- Verified-by: `test:components/store/src/store/notices/back_tests.rs::every_column_comes_back`
- Verified-by: `test:components/store/src/store/notices/back_tests.rs::what_the_actors_did_comes_back_too`
- Verified-by: `test:components/store/src/store/notices/back_tests.rs::a_session_with_an_actor_goes_on_after_the_way_back`
- Verified-by: `test:components/store/src/store/notices/back_tests.rs::open_work_in_the_ledger_refuses_the_way_back`
- Verified-by: `test:components/store/src/store/notices/back_tests.rs::work_that_starts_during_the_way_back_stops_it_or_is_refused`
- Verified-by: `test:components/store/src/store/notices/back_tests.rs::a_killed_way_back_leaves_the_work_on_one_side`
- Verified-by: `test:components/store/src/store/notices/orders_tests.rs::a_copy_from_before_another_move_is_not_taken`
- Verified-by: `test:components/store/src/store/notices/orders_tests.rs::no_row_is_deleted_during_a_move`
- Verified-by: `test:components/store/src/store/notices/orders_tests.rs::an_end_that_is_not_noted_leaves_no_half_view`
- Verified-by: `test:components/store/src/store/notices/orders_tests.rs::one_mark_that_does_not_fit_closes_all_of_the_work`
- Verified-by: `test:components/server-runtime/src/server/work_commands/tests/startup.rs::a_controller_start_takes_the_work_there_and_back`

##### Revoking an account of a session with an actor

The agents of a session are in the ledger while an actor has its state, and on the way
back. Its row in `sessions` still has the owner and the Machine.

- A revocation, and each stop of it, reads those agents from the ledger. It does so in
  its transaction, after the lock of the owner's account registry. Whoever adds an agent
  there or changes its account holds the same lock, and never waits for the main Store
  while it writes the ledger.
- An agent counts by its own account. A session without agents in the ledger has agent 1
  with the account of its row.
- If the ledger is not open, contradicts the mark of a session, or has rows that cannot
  be read, or while every session is held, the account is off all the same, for new prompts, starts and leases, and stays
  off after a restart. The plan names each such session with an agent number that no agent has,
  so a release without this rule can read the plan and does not end it. The agents that are known
  are stopped. Until those sessions are settled the revocation is unfinished, and
  no credential is erased. The recovery of revocations asks again by itself.
- The report of the revocation names each such session with the reason: the ledger cannot
  say its agents, one of them is about to change, or the session was deleted. A deleted one
  stays open, because nobody can prove any more that its worker has ended.
- No step that erases something on a Machine begins while one of them is open. This is also
  true for the browser profile of the account.
- The profile stays only on a Machine where an agent, a subagent or a background command of
  the account can still run. On all others it goes at once. The report says what it waits
  for, and the next pass after the confirmed end of that removes it. No time limit does.
  If the subagents or the commands cannot be read, all of its Machines wait.
- The end of one agent proves nothing for another one of the same session.
- A subagent has ended when the Machine of its environment and the Machine of its worker
  have both said so, or when its session was never registered, so that no Machine got it.
  If one of them is away, or the Hub does not have the session, it stays open and the report
  names it. The same is true for a registered session of which nothing says where its
  environment is. The worker has ended when its Machine took the stop: a refused stop or a
  session that the broker only knows proves no end. If the Machine connects again before it
  has answered, it gets the stop again, and only the answer on the new connection counts.
- A Machine that took the stop starts nothing more for the session, but the process can still
  be ending, for about half a minute at most. So this ends only the wait for the subagent.
  Its session stays in the plan, also when it is deleted, and the profile, the native sign-out
  and the end of the revocation wait for the Machine's proof that its processes are gone.
  Outside of a revocation nobody has that proof.
- `matrix operator end-subagent --subagent ID --it-has-ended` is for a person who
  knows that it has ended. Nothing does this by itself. It ends only the wait for the
  subagent, not for the stop of its session. One that failed stays failed, and its parent
  still hears of it.
- A registry or a plan that cannot be read, also as text, stops the recovery of its own
  revocations only.
- Not live: agents change in `session_agents/advance.rs`, which is compiled only for tests.
  There a damaged operation of another account does not stop the change of an agent. If it
  can be the revocation of an account of that change, the change is refused.
- **Order of the move:** a release with this rule has to be live for one full release
  before a session with a named account moves to an actor. The release before
  it does not look for agents in the ledger, so it would leave them out of a new plan. The
  recovery skips a plan that it cannot read and says so; the account of that plan stays off, and the other revocations go on.
- A session with a pending advance to the account counts as one with unknown agents: the
  account is off at once, and the revocation goes on after the advance has ended. An advance
  that has not reached the Machine cannot go forward any more, only end as aborted. One that
  has goes on to its commit, and its new agent is stopped. An actor must not begin an
  advance until that is seen here as well.
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::an_agent_that_only_the_ledger_knows_is_in_the_plan_and_is_stopped`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::a_moved_session_without_agents_has_the_one_of_its_row`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::a_closed_ledger_stops_the_account_at_once_and_ends_the_revocation_later`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::a_session_with_unknown_agents_keeps_the_revocation_open`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::a_pending_change_to_the_account_stops_it_at_once_and_ends_the_revocation_later`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::a_deleted_session_with_unknown_agents_is_named`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::agents_in_a_ledger_that_does_not_fit_the_mark_are_unknown`
- Verified-by: `test:components/server-accounts/src/server/standalone_browsers/lifecycle_tests.rs::a_profile_of_an_account_stays_where_an_agent_can_still_run`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::a_machine_is_busy_with_whatever_runs_there`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::the_agents_of_all_sessions_are_unknown_while_every_session_is_held`
- Verified-by: `test:src/remote_runtime/worker_end.rs::a_worker_has_ended_only_when_the_machine_took_the_stop`
- Verified-by: `test:components/store/src/store/subagents/tests.rs::one_that_failed_stays_failed_when_a_person_ends_it`
- Verified-by: `test:components/store/src/store/subagents/tests.rs::a_failure_that_is_confirmed_meanwhile_is_not_made_a_kill`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::a_child_that_took_its_stop_still_needs_the_proof_of_its_exit`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::names_that_cannot_be_read_do_not_hide_the_revocations_after_them`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::a_mark_counts_also_when_the_ledger_has_no_parts`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::no_agent_changes_to_an_account_whose_revocation_is_damaged`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::a_plan_that_cannot_be_read_does_not_hold_up_the_others`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::the_end_of_one_agent_does_not_free_the_machine_of_another`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::subagents_that_cannot_be_read_hold_every_machine_and_are_named`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/revocation.rs::a_subagent_is_not_over_before_its_machine_says_so`
- Verified-by: `test:components/server-runtime/src/server/subagents/reconcile.rs::a_child_is_not_over_before_its_machines_say_so`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/revocation/sandbox/tests.rs::no_sandbox_is_removed_while_the_agents_of_a_session_are_unknown`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/revocation.rs::no_cleanup_begins_while_the_agents_of_a_session_are_unknown`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation/moved_tests.rs::a_session_whose_agents_are_here_gives_the_same_plan`

##### The actor `notices:<session>`

Built, and not in use: no Home has it, and no release reads or writes `WORK` yet. The code is `components/server-runtime/src/server/notice_actor.rs`
with `notice_actor/`, and the rows are `components/store/src/store/notices/`.

It is an actor of its own and not a part of `session:<id>`. The session decides
when its agent gets a notice. This actor keeps what became of it, and the watches.
So the rules of the session stay as they are, and this one can move first.

- **It cannot prompt.** It has no effects. A notice is one message to the session.
  The same message goes out again only after the session said that it did not take
  it (`reserved`, `closing`), under the same operation ID.
- **Uncertain stays uncertain.** `unconfirmed` ends as `dispatch_unconfirmed`. Only
  a later row of the transcript changes that, and nothing sends it again.
- **Rows of the transcript** come in order and without a gap. A row that comes
  twice changes nothing. A question about older rows changes nothing until it is
  answered.
- **Taken back.** A result that was read, or a reminder that is wrong now, ends
  only when the session says that it had not sent the notice.
- **Watches.** Whoever looks at the target says what it saw. The actor keeps the
  watch, the results that wait for others, the reminders, the end after a day and
  the limit of 256. Only a new watch is refused at the limit. One that moves
  between sessions always arrives. A notice and the end of its watches are one commit. The rules
  for waves are shared with the tasks of today (`notice_actor/wave.rs`).
- **A replaced session** hands its open watches over by message. If the new one is
  gone, the watch comes back. The old one keeps its lease, and a copy, until the new
  one has said that it has the watch.

What moves:

| Kind | Moves | Refused while | Afterwards the main Store |
| --- | --- | --- | --- |
| Notices | All notices of the five kinds, with every column. All are over | One is open, or cannot be taken over as it is | Takes no new row and no change |
| Watches | None, because one that is over has no row | One is there | Takes no new row and no change |

**One commit for all.** They move together with the tasks, calls and workflows, in one ledger commit
(`components/store/src/store/notices/moving.rs`). Either all of them move, or none
does and the old tables stay in charge. Once the notices are gone, no row of the main
Store could commit its end any more, because its notice is written in the same commit.
Nothing is handed over from the main Store to an actor later. All have the one format
`WORK`. If one kind is not ready, the switch waits. No release writes `WORK` yet, so the
move is always refused today.

The move happens while a Controller starts, before `Coordinator::start`. From then on
this process may have a call, a command or a watch in hand, and the move is refused.

Notices of subagents and swarms move with their owners in Stage 10.

**Every start looks where they are**, before the Hub reads a session
(`locate_notices`). It moves nothing and sends nothing. Then the open Home is
connected (`connect_notice_rows`). `matrix operator home-domains` shows the five places
under `at_start`. As long as the host still activates releases that cannot read these
formats, no ledger can have the rows. So a damaged ledger then does not stop calls and
tasks, unless the main Store has the mark of a move. Afterwards it makes them
unavailable, and nothing is taken for new.

- Verified-by: `test:components/store/src/store/notices/moving_tests.rs::a_start_finds_them_where_they_are`

**The start that moves.** `hold_notices` comes before the dispatcher, the scheduler and
`spawn_runtime_reconciliation`. While it is held, no notice is claimed, and neither the
end of a turn that was cut off nor a history that is read again settles one. They wait
as long as the Home needs to open. The move takes the hold, so it cannot run later.
Without a hold nothing waits, as today.

- **Copies in the queue of the Hub** cannot be sent any more. A start that finds the
  notices in the ledger removes each copy. Nothing else in the queue changes, so the
  messages behind a copy go on as usual. A copy that shows up later, with a prompt that
  came back or a session from the Trash, is an old one, and the dispatcher drops it. If
  a hold keeps a copy in the queue, the recovery tries again.
- **The main Store** still takes the events of a transcript. It no longer settles the
  moved notices by them (`Kinds` in `notice_delivery/projection.rs`).
- **Differs from today.** Several results of one session that waited arrive as one
  notice after a restart. Today each is a notice of its own. An unconfirmed notice stays
  `dispatch_unconfirmed`. The main Store later calls it `dispatch_irrecoverable`.

**What works after the move.** Calls, tasks, browsers, workflows, watches, notices
and approvals have one place, the main Store or the ledger, and one move takes all.
This part is built and connected. It changes nothing while the main Store has them.

- **The start looks for the place** of all of them before the Hub is restored from the
  Store. No writer runs earlier. If the ledger has them but cannot be read, questions
  about them fail. Nothing answers with the old rows.
- **Every reader asks the right place:** lists, cards, `session_work`, the cache
  advice, anchors, Trash, retained session IDs, purge guards and the end of a
  revocation. Old rows stay behind after the move and are never read again.
- **`Read` of a result** goes to the actor of the call, which takes back a notice that
  was not told.
- **Clear** has to change both stores. Its commit in the main Store leaves a note with
  the new clear generation (`work_ledger:clear:<session>` in the settings). After the
  commit the actors do the rest, and the note goes when all have answered. Each step
  may be repeated. If the Controller stops in between, or no Home is open, the next
  start does it from the note. The store queue never waits for the ledger.
- **After a Clear** a call goes on, and its parent hears of it, as today. A running
  command is stopped, a workflow is cleared, and a notice of either that was not told
  ends as `session_cleared`. A notice that already has the new generation stays.
- **Purge:** the rows of a session in the ledger go after its row in the main Store is
  gone. The start and the purge sweep look for rows without a session, so a crash in
  between leaves nothing behind. They delete only with the note in `session_purges`. A
  session without it stays, because the main Store can be an older copy. The
  acknowledgements of tasks follow the same rule.

**How the work changes after the move.** This too is built and changes nothing while
the main Store has the work.

- **The start holds and moves.** It holds the notices only if somebody has asked for a
  move, or if the Home that is not open yet has them. Otherwise nothing waits. Once the
  Home is open, all five kinds move before their first use. If the move is refused or
  fails, all stay in the main Store and the start goes on as today.
- **Every change goes to the actor:** of a call, a workflow, a background command, a
  standalone browser and an approval. The callers are the same. They get the answers
  that the main Store gives.
- **Approvals** have the actor `approvals:<parent>`. It asks, decides and expires. A
  declined or failed one is told through `notices:<parent>`. It launches nothing.
- **One lock for all new children.** Calls and workflow agents count each other, and
  after a move they are in different places. So each admission of a child holds one lock
  from the count to the commit. The limits are those of today.
- **The transcript settles the notices.** After each commit of rows that can settle
  one, a loop reads them to `notices:<session>`. The actor says from where on it needs
  them, so nothing is lost when the Controller stops in between. The loop sends nothing.
- **"The turn is over" can come before the rows of that turn.** So the loop first waits
  until everything that the Hub had for this session is stored. Only then may a notice
  end because its echo is missing.
- **Watches.** Whoever looks at a target goes on as today, and tells the actor of the
  waiting session what it saw. A start takes the open watches from the ledger, looks at
  their targets again and sends `Resume` once. Slots of Codex delegations count them.
  When another session takes over, the watch gets the creation time of that session.
- **New work takes a lease first** (`work_commands/new_work.rs`): of the session that
  asks, and of the target of a watch or the child of a call that goes on. Then the actor
  records the work, the sessions keep the lease, and only then may it start. While no
  session belongs to an actor, new work is refused.
  - A refused lease records nothing. The caller gets the answer it gets today for a
    session in the Trash.
  - A repeated request gets the work that it started first, and its new lease ends.
  - If the session gives the lease up before it is kept, the work ends without a start
    and without a notice. The runner asks again before it starts a call.
  - After an error nobody knows whether it was recorded. Nothing has started then, and a
    repeat of the request finds the row.
- **The prompt of a call** (`managed_calls/runner/actor_child.rs`) goes to the actor of
  the child with `Round`, if there is one. A new child gets the lease of the call first.
  The runner then asks the actor how far the prompt is.
  - A prompt that nobody could confirm ends the call as `prompt_unconfirmed`, once no
    worker can still show it. Only its own echo proves that it arrived.
  - A call ends only after the actor has said that the prompt will not start, or that it
    has left. Without that answer the runner comes back.
  - If the actor refuses the prompt for good, the call ends as `child_removed`.
- **The start of a command** (`background_commands/start.rs`) is an effect of its actor.
  The caller waits as long as today. An answer that got lost is never followed by a
  second start. The effect's handler (`start_effect.rs`) takes the whole start from
  memory, asks once more whether the account may start one, and sends it once.

Before either is switched on:

1. The import of a session has to leave out the queued copies of moved notices that are
   still there. The
   prompt of a call that it finds in the queue needs a row in `core_session_notices`, or
   `Drop` does not find it.
2. The session's side: it takes `Tell` and `Untell` as messages, answers them, and
   reports later states. The messages are `Message` and `Report` in
   `notice_actor.rs`. It also takes `Lease`, `Keep`, `Cleanup` and `End` as
   messages, and nobody waits for those answers. This needs Slice 3 of the session
   actor.
3. What the actors of tasks, calls and workflows need before their switch, as listed
   with each of them.
4. A notice that the session already has in its queue is taken back by a Clear only
   when the session answers `Untell`.
5. Whoever records a handoff of a session of the Hub has to say `Replaced` to
   `notices:<old>`, and repeat it until the answer is `Done`. This is built, see "When
   the session is replaced". `peer_notices/handoff.rs::relay_notices` still moves the
   notices of the main Store.
6. For the notices, a private read-only proof on the live Store that no ID occurs
   twice in one session, with counts only. In the ledger one key spans the five old
   tables: the notice ID and the delivery ID, each within a session. A duplicate would
   fail the import, which leaves the notices in the main Store.
7. A failed first start is still tidied up through the Hub
   (`note_startup_failure_cleanup`), which waits for the notice with the ID of this
   watch alone. If its result leaves together with others, or the Hub does not see the
   echo, the failed session stays until a person removes it.

- Verified-by: `test:components/server-runtime/src/server/work_commands/tests/startup.rs::a_controller_start_finds_the_work_where_it_is`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/in_ledger/tests.rs::a_start_tells_the_same_from_the_ledger`
- Verified-by: `test:components/server-runtime/src/server/work_commands/tests/new_work.rs::new_work_needs_the_word_of_its_session`
- Verified-by: `test:components/server-runtime/src/server/work_commands/tests/new_work.rs::a_lost_answer_records_nothing_twice`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/runner/actor_child/tests.rs::the_actor_gets_the_prompt_once`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/runner/actor_child/tests.rs::an_earlier_answer_is_not_taken_for_this_one`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/runner/actor_child/tests.rs::a_call_ends_only_after_its_prompt_is_taken_back`
- Verified-by: `test:components/server-runtime/src/server/background_commands/start_effect.rs::only_a_clear_answer_is_an_outcome`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/follow.rs::rows_of_the_main_store_settle_moved_notices`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/tasks/through.rs::a_moved_store_answers_as_it_did`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/calls/approvals.rs::moved_approvals_answer_as_they_did`
- Verified-by: `test:components/server-runtime/src/server/work_commands/tests.rs::read_clear_and_purge_do_what_they_do_today`
- Verified-by: `test:components/store/src/store/notices/reads_tests.rs::every_question_has_the_same_answer_after_the_move`
- Verified-by: `test:components/store/src/store/notices/reads_tests.rs::notices_and_approvals_have_the_same_answer_after_the_move`
- Verified-by: `test:components/store/src/store/notices/reads_tests.rs::only_open_work_in_the_ledger_holds_a_session`
- Verified-by: `test:components/store/src/transcript/tests/notices.rs::the_rules_settle_the_notices_as_the_main_store_does`
- Verified-by: `test:components/session-rules/tests/session_notices.rs::no_order_tells_a_notice_twice`
- Verified-by: `test:components/session-rules/tests/session_notices.rs::a_call_that_takes_its_prompt_back_never_starts`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/session.rs::a_call_gives_its_prompt_once_and_finds_its_turn`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/session.rs::the_session_and_its_notices_agree_in_any_order`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/session.rs::a_full_session_gets_a_notice_later`
- Verified-by: `test:components/server-runtime/src/server/notice_actor/tests.rs::an_answer_means_the_same_as_in_the_main_store`
- Verified-by: `test:components/server-runtime/src/server/notice_actor/tests.rs::a_state_means_the_same_as_in_the_main_store`
- Verified-by: `test:components/server-runtime/src/server/notice_actor/tests.rs::a_withdrawal_ends_as_in_the_main_store`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices.rs::no_order_sends_a_notice_twice`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices.rs::the_transcript_is_read_without_a_gap`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/wave.rs::the_actor_makes_the_same_waves`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices.rs::a_result_is_told_once`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices.rs::time_ends_what_waits`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices.rs::an_idle_target_is_told_once`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices.rs::a_watch_is_not_lost_on_its_way`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices.rs::a_purge_after_a_move_loses_no_watch`
- Verified-by: `test:components/store/src/store/notices/ledger_tests.rs::an_open_notice_keeps_all_in_the_main_store`
- Verified-by: `test:components/store/src/store/notices/ledger_tests.rs::notices_are_held_only_before_anything_has_one`
- Verified-by: `test:components/store/src/store/notices/ledger_tests.rs::a_move_that_fails_leaves_the_main_store_as_it_was`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/notice_delivery/moved_tests.rs::only_the_copies_of_moved_notices_leave_a_queue`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/notice_delivery/moved_tests.rs::a_copy_that_is_held_goes_with_a_later_recovery`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/notice_delivery/moved_tests.rs::a_home_that_opens_slowly_holds_the_notices_until_the_move_is_decided`
- Verified-by: `test:components/store/src/store/notices/ledger_tests.rs::settled_notices_move_with_every_column`
- Verified-by: `test:components/store/src/store/notices/moving_tests.rs::all_that_writes_notices_moves_in_one_commit`
- Verified-by: `test:components/store/src/store/notices/moving_tests.rs::one_row_that_does_not_fit_keeps_everything_where_it_is`
- Verified-by: `test:components/store/src/store/notices/moving_tests.rs::one_format_alone_moves_nothing`
- Verified-by: `test:components/store/src/store/notices/moving_tests.rs::a_start_of_this_release_moves_no_work`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/moved.rs::open_watches_go_on`

##### Messages between `notices:<session>` and `session:<id>`

Agreed with the session track, except for what is marked as open. The calls
side and the session side are built for everything up to the replacement. The
types are `Message` and `Report` in `notice_actor.rs`, around those of
`components/session-rules/src/work.rs`.

**To the session:** `{operation, command}`. The operation ID is
`session/<id>/<verb>/<kind>/<item>`, for example
`session/s1/tell/notice/call-notice:c1`. The ledger gives each delivery an ID of
its own, so the session tells a repeat by its row in `core_session_notices`, never by
the ID of the turn.

| Command | Answer |
| --- | --- |
| `Tell`: notice, text, source, clear generation, lease that ends with it | `Told` with `queued`, `cleared`, `withdrawn` or `refused` |
| `Untell`: notice | `Untold` with `withdrawn`, `late` or `refused` |
| `Lease`, `Keep`, `Cleanup`, `End` | None |

**From the session:** `Told {notice, answer, revision}`,
`Untold {notice, answer, revision}`, and `State {notice, state, revision}` when a
notice that it took changes: `waiting`, `sending`, `sent` with or without
`turn_over`, `unconfirmed`, `dropped`, `withdrawn`. Only `session:<id>` itself is
believed.

- **Revision.** It counts per notice and rises with each change of the session's
  row. Reports may overtake each other, so a report that is not newer than the last
  one taken says nothing. The revision of `refused` and `late` does not count and is
  not kept, because they do not name a state. Otherwise a `late` that overtakes
  `unconfirmed` with the same revision would make that report look old, and the
  notice would stay open.
- **Once.** The first command that is not refused is answered, and a repeat of it
  gets no answer. `Untell` before `Tell` is remembered, so the `Tell` answers
  `withdrawn` and queues nothing.
- **"Did not take it"** is an explicit answer `refused`, and nothing else. A refusal
  is not stored, and nothing was queued. The actor gives the same command again
  under the same operation ID: after 2 s for `reserved`, after 60 s for `trashed`,
  `closing`, `full` and `no_lease`. A session in the Trash takes a notice, so `trashed` is
  not expected for `Tell`.
- **Back to `waiting`** means that the notice certainly did not leave. The session
  still has it and sends it itself. It never asks for the `Tell` again.
- **`late` is not the last word.** The notice was being sent or was sent. The actor
  keeps its mark that it wants the notice back, and the session remembers the
  `Untell`. If the notice then certainly did not leave, the session reports
  `withdrawn` instead of `waiting`, and that counts as the withdrawal.
- **A result that was read** settles its notice as `consumed`, as today, also when
  it is not known whether the notice arrived. Nothing is sent for that. A notice
  that may still leave is taken back first.
- **Silence is not a refusal.** Without an answer the actor waits. It has no timer
  that repeats a command.
- **A deleted session.** `refused: deleted`, or a `Tell` that cannot be delivered,
  ends the notice as `unknown`, reason `withdrawn`. After an `Untell` it changes
  nothing, because the session may have sent the notice before.

**When the session is replaced.** The side of the notices is built, in
`notice_actor/replaced.rs`. A session that belongs to an actor cannot hand over: it
comes back to the Hub first. So the Controller says both, in
`session_context/passing.rs`, and does nothing while the main Store has the notices:

- It compares who has the work in the Hub with what `notices:<old>` was told last, at
  every pass of the settlement, before a replaced session goes to the Trash, and in
  "Continue here". What is new gets the last number of that actor plus one. So the Hub
  needs no number of its own, a crash before the message changes nothing, and one after
  it repeats the same number.
- `by` is the first live session on the way to the one that has the work.
- A purge waits: every session that was told to pass its notices to a purged one gets
  its new successor, then the purged ones get `Drain`. If that does not end in 10 s,
  nothing is deleted. A session in the Trash stays listed with the reason, and the next
  round tries again.
- **Condition for moving the notices:** a session of the Hub takes no `Tell`. A notice
  that goes to a successor in the Hub waits there, unsent, until that session has an
  actor. So the notices move only once new sessions belong to actors too.

- Verified-by: `test:components/server-runtime/src/server/session_context/passing/tests.rs::a_session_back_in_the_hub_passes_on_what_it_never_got`
- Verified-by: `test:components/server-runtime/src/server/session_context/passing/tests.rs::a_purge_waits_for_what_is_on_its_way`
- Verified-by: `test:components/session-rules/tests/parent.rs::each_hop_leads_to_the_session_that_has_the_work`

Agreed:

1. The turn of `session:<old>` that records the accepted handoff sends
   `Replaced {by, revision}` to `notices:<old>`. `by` is the direct successor only,
   and `revision` is that of the handoff. `by: None` means "Continue here". An older
   revision changes nothing.
2. From then on the old session starts no turn for a notice. It still takes a
   `Tell` and holds it (hold H13), and it answers an `Untell`.
3. The old actor takes each open notice back with `Untell`.
4. Only `withdrawn`, as an answer or as a later `State`, passes a notice on. It
   **keeps its ID** in every session, so a repeat is the same notice. A reminder is
   not passed on, because its watch moves and reminds again. The row keeps the text
   until the notice settles.
5. `sent`, `unconfirmed` and `late` pass nothing on. The notice settles in the old
   session, and the new one is not told: nobody can prove that the old agent did
   not get it.
6. Each session passes on its own notices. In a chain A, B, C, the actor of A knows
   only B, and the actor of B passes on what it got from A.
7. A notice carries the sessions that had it. If the successor is one of them, the
   notice is **held** in the session where it is. This is decided before the
   `Untell`, since a withdrawn notice cannot be told to the same session again. The
   comparison with the Hub names and counts these cycles separately. They are the
   only difference that it allows; random chains of handoffs test it in Slice 5.
8. Open watches go to `notices:<new>`, which takes the lease of its own session.

| Message | From, to | Meaning |
| --- | --- | --- |
| `Pass {notice, subject, kept}` | `notices:<old>`, `notices:<new>` | The notice is yours. `kept` has the text, the source and the sessions that had it |
| `Taken {notice}` | `notices:<new>`, `notices:<old>` | It is in my rows. Only now does the old actor end its row, which said "moving to" until then |
| `Following {revision}` | `notices:<old>`, `session:<old>` | The answer to `Replaced`. It is given once nothing that was passed to an earlier successor lacks its `Taken` |
| `Drain {revision}` | `session:<old>`, `notices:<old>` | The session is to be purged. Say when nothing is left |
| `Drained {revision}` | `notices:<old>`, `session:<old>` | Everything passed on is `Taken`, and no `Untell` is open. Held and uncertain notices do not count |

- **Why `Taken`.** The ledger drops the messages of a deleted sender. Without it, a
  purge right after `Pass` could lose the notice.
- **Purge of B in a chain A, B, C.** First A gets `Replaced {by: C}` with a higher
  revision and answers `Following`. From then on nothing new reaches B from A. Then
  B gets `Drain` and answers `Drained`, and only then is B purged. A crash repeats
  the step it was in. While a step cannot finish, the purge waits.
- **What was passed is never passed again** to another successor. The actor of A
  waits for `Taken` from B instead, because B may already have sent the notice.
- **Purge with held or uncertain notices.** They are recorded and end as `unknown`,
  as every open notice of a purged session does today. Otherwise a cycle would
  block the purge for ever.
- **Clear generation.** A `Tell` for a passed notice has `ends: None`. The generation
  of the old conversation means nothing in the new one, and the actor may know an
  older one. So `clear_generation` becomes optional in `work.rs`, and `None` is the
  conversation as it is when the `Tell` first arrives. A repeat finds its row and
  does not read the generation again. Reminders can use the same, since
  today they take the generation at the time of sending.

- **The host can say it too.** `Replaced` and `Drain` are also commands, for a session
  of the Hub. The answer is `Done` or `Waiting`, and the host asks again.
- **What was held** goes to a later successor that did not have it. It certainly did not
  leave.
- **Watches** go with `Move`, which whoever looks at the target says, as today. The new
  session answers with the lease ID of the watch, as with `Taken`. Until then the watch
  counts for `Following` and `Drained`, so a purge right after a `Move` loses nothing.

- **"Continue here" while an `Untell` is open.** The notice does not go to the
  successor that was named last: a notice never starts a turn in a session that the
  user just left. It is held unsent, and the user sees it.

- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/replaced.rs::a_replaced_session_passes_on_what_it_never_sent`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/replaced.rs::the_host_may_say_that_a_session_was_replaced`

Open, to be decided in Slice 5 with the comparison against the Hub: whether the old
session may take such a notice again. It could do so only from `withdrawn`, which
proves that the notice did not leave, and only with a `Tell` that names a newer
handoff than the withdrawal. Every other `Tell` stays a repeat.

##### The actor `task:<id>`

Built, and not in use: no Home has it, and no release reads or writes `WORK`
yet. The code is `components/server-runtime/src/server/task_actor.rs` with
`task_actor/`, and the rows are `components/store/src/store/tasks.rs` with `tasks/`.
The ID is that of a background command or of a standalone browser.

**A background command**

- **It cannot prompt.** The end goes as one message to `notices:<session>`. That
  actor believes a task only about its own end.
- **The start is its only effect,** and goes out once. `Begin` records the command,
  the session keeps its lease, and `Start` proposes the effect. If no answer comes,
  the command stays `starting`, and the next question to its Machine tells. A
  command that was stopped or found missing before `Start` never starts.
- **The ledger never has the whole command,** only its first 512 bytes, as today.
  They are shown and never executed. The whole start is in memory (`starts.rs`), and
  the effect names only the ID. After a restart there is nothing to send, so the
  command ends as `failed`. Its session gets the usual notice with the reason
  "Matrix was restarted before this command was sent. It did not run."
- **The host asks the Machine as today:** one request every 30 s for all commands of
  a Machine, and the stop that a caller waits for. It gives each answer to the
  actor. There are no new questions. A command whose start is on its way is left out
  of the list, which replaces `inflight_starts`.
- **A refused start** is told to the session only if the caller does not say within
  5 s that it knows. Today the same is decided by whether the caller still waits. So
  this notice comes up to 5 s later than today.
- **Limits** are the same three. They are counted again in the commit of `Begin`,
  and only there.
- **Lease.** It ends when the command is over and its cleanup is confirmed, in the
  same commit as the notice if there is one. Over without that, it becomes
  `Cleanup`.

**A standalone browser**

- Requests of the owner keep their operation ID, answer and revision check. The
  limit is 8 for each owner, and is counted again in the commit.
- A deletion and a Clear data request stay in the row with their ID until the
  Machine has confirmed them. The host drives them under the lifecycle lock, as
  today. The start page is claimed once.

What moves of the tasks, in the one commit with the notices: all commands, browsers
and receipts, open ones too, each as it is. Nothing is started, stopped or asked by
the move. Afterwards the main Store takes no new row and no change. Rows are still
deleted with their session.

- **A command that is `starting`** may or may not have reached its Machine. It counts
  as asked, so `Start` never sends it again. It stays `starting` until the next
  question to the Machine, as today.
- **A running, stopping or not yet cleaned command** goes on with the next answer of
  its Machine.
- **A browser** keeps its open deletion or Clear data request with its ID. The host
  repeats that request, as today.
- **Refused:** a command that is not over although its session has a notice of its end,
  or two owners who have a browser with the same ID.

Before it is switched on:

1. Formats `SESSIONS` and `WORK`. The session takes `Cleanup` and `End` as
   messages. This needs Slice 3 of the session actor.
2. The handler of `command.start`. It checks the account again right before it
   sends. The account registry stays in the main Store, so a revocation that began
   after `Begin` is seen there, and one that begins later finds the row.
3. The start of a command goes through the actor. Every later change, Clear, purge and
   all readers do already, and so does everything about browsers.
4. A private read-only proof, with counts only, that no two owners have a browser
   with the same ID. The ledger finds a browser by its ID alone. A duplicate would
   fail the import, which leaves everything in the main Store.

`task:<session>:native`, the tasks that a Provider reports itself, is not built yet.

- Verified-by: `test:components/store/src/store/tasks/tests.rs::the_rules_do_what_the_statements_do`
- Verified-by: `test:components/store/src/store/tasks/tests.rs::the_commit_counts_again`
- Verified-by: `test:components/store/src/store/tasks/tests.rs::open_tasks_move_as_they_are`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/moved.rs::open_commands_end_as_they_do_today`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/tasks.rs::a_command_does_what_it_does_today`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/tasks.rs::a_command_starts_once_or_never`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/tasks.rs::a_cut_command_is_never_started`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/tasks.rs::a_task_speaks_for_itself`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/tasks/browsers.rs::a_browser_does_what_it_does_today`

##### The actor `call:<id>`

Built, and not in use: no Home has it, and no release reads or writes `WORK`
yet. The code is `components/server-runtime/src/server/call_actor.rs`, the rows are
`components/store/src/store/managed_calls/ledger.rs`, and the decisions that today's
code shares are in `managed_calls/rules.rs`.

- **It only records.** The host runs the call as today and says what happened. The
  actor has no effects and no wakes, so it can never prompt, launch or ask again. An
  unknown outcome stays as it is until the host or a person says more.
- **A change names what it saw:** revision and digest of the call. If the call is
  different now, nothing changes and the caller hears `stale`. Several steps commit
  together or not at all. The rules are `Record::accepts`, as today.
- **The end is one commit:** the result, the message to `notices:<parent>`, the end of
  the parent's lease (with the notice if there is one) and of the child's lease, and
  the push for the owner. Today the row for the push is written into the outbox of the
  main Store. Here it is a row in `core_calls_occurrences`, and the notifications have
  to take it from there.
- **An admission** needs both leases. The same request again gets the first call. A
  child has one active call. A refusal writes nothing.
- **Review inputs** are reserved in the turn of the review and read again in its
  commit. If two reviews ask at once, the later one is refused and asks again.
- **Reading the result** takes the notice back once.
- **A clear** hides the same calls as today. A call that still runs gets the new clear
  generation, because its parent hears of the end today too. An earlier version of
  this plan said that such a notice is dropped. That would have changed what users
  see.
- **Documents stay in the row,** not in Objects. A change replaces them together with
  the revision, readers need no second lookup, and all calls together have about
  13 MB. A result of 1 MiB was tested.

What moves of the calls, in the one commit with the notices: calls, review inputs
and their sources, with the bytes of their documents, and all approvals with the prompt
revision of each parent. Afterwards the main Store takes no new row and no change.

**Open calls move too, in the state that they have.** They move while a Controller
starts. At that moment an open call is only a row: no runner has it in hand. One
ledger commit takes all calls. The import sends and runs nothing. An approval that is
still asked, or allowed and not used yet, moves as it is, and no call is made for it. Then the recovery
of the same start finds the calls in the ledger and goes on as today. What is
uncertain stays uncertain. There are no readers that merge both places: every
question goes to the one place that has the calls.

- **When:** in `start_home_actors` (`components/server/src/server.rs`), before
  `agents::startup` and `start_session_recovery`.
- **All or nothing.** The main Store keeps all calls, and stays in charge, if one call
  cannot be read, is open although its parent has a notice of its end, or has a
  document that this release would write in another way.
- **An open call also gets** the owner who gets the push (nobody for a system session)
  and the clear generation that its parent has now. The parent hears of a call that
  outlives a clear, as today.
- **The parent is told once.** The actor tells it in the commit of the end, so
  `notify_parent` does nothing for a call in the ledger, or if its place is unknown.
- **No answer about the place is an error**, never an empty list.

Before it is switched on:

1. `SESSIONS` and `WORK`, and the leases of both sessions (Slice 3).
   The import of the sessions has to give parent and child of every open call their
   lease, because the import of the calls sends nothing. It leaves out the queued copy
   of a notice only if the ledger has that notice. Otherwise it refuses the session.
2. A call that has ended with an open notice counts as told. Only the recovery of the
   notices goes on with it.
3. The start looks for the place of the calls, connects the actors and calls the
   import. Runner, cancel, the list and `dismiss` use `store/managed_calls/place.rs`,
   which asks the right place. `result` (`Read`), Clear and purge are connected.
   A new call is refused until the session gives leases.
4. The notifications take the ends from the ledger. `Take` may be repeated.
5. The audit's `completed-calls` and Evals read the ledger.
6. The launch of an allowed call needs the leases of a new call. Until then the approval
   stays allowed and is tried again. Route receipts do not move yet.

- Verified-by: `test:components/store/src/store/managed_calls/ledger/tests.rs::open_calls_move_as_they_are`
- Verified-by: `test:components/store/src/store/managed_calls/ledger/tests.rs::a_call_that_does_not_fit_keeps_all_in_the_main_store`
- Verified-by: `test:components/store/src/store/managed_calls/ledger/tests.rs::a_killed_move_leaves_all_calls_or_none`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/runner/recovery/import_tests.rs::imported_calls_recover_as_they_do_today`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/runner/recovery/import_tests.rs::calls_move_only_before_the_first_runner`
- Verified-by: `test:components/store/src/store/managed_calls/ledger/tests.rs::the_commit_looks_again`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/calls.rs::a_call_does_what_it_does_today`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/calls.rs::a_call_outlives_a_clear`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests/notices/calls.rs::a_call_speaks_for_itself`

##### Retired workflows

The runner and its actor are retired. Keep the original WORK schema readable.
A move refuses legacy rows that require reconciliation. Startup reports unfinished
runs and children without launching or closing any of them. An account with
unconfirmed cleanup keeps its sign-in until a person verifies the stop.

- Verified-by: `test:components/store/src/store/notices/back_tests.rs::retired_orchestration_reopens_the_original_work_schema`

#### Crash points

| The Controller stops after | State | What a start does |
| --- | --- | --- |
| Admission in the parent | Lease and message exist, no call | Delivers `create`. Nothing was sent |
| `create`, before the Machine answered | Call `starting`, effect open | Repeats the preparation; the Machine returns the same receipt for the call ID |
| `round` stored in the child, prompt not started | Prompt in the child's queue | Sends it once, when the account allows |
| `MayHaveSent` of the prompt | Outcome unknown | Nothing. The child reports `unconfirmed`. Later evidence settles it |
| End of the turn stored in the child | Message to the call waits | Delivers it |
| Call ended, parent not told | Message to the parent waits | Delivers it. Lease and queue row change in one commit |
| Notice in the parent's queue | Ordinary queue row | Goes out once with the other rows |
| `MayHaveSent` of the notice | Unknown | Nothing. The result can still be read |
| Result read by the parent while the notice waits | One turn: read and withdrawn | Nothing |
| Cancel stored in the call, not at the child | Message waits | Delivers it. If the prompt still waits in the queue, the child removes it and says "never started" |
| Start of a background command, no answer | Effect unknown | Asks the Machine by command ID, as `background_commands/reconcile.rs` does. It never starts a second one |
| Clear of the parent before the result | The call gets the new clear generation | The result is stored, and the parent is told, as today |

The unclear case of today, "claimed but not confirmed", exists in only one place
afterwards: a prompt with `MayHaveSent`.

#### Move and return

Notices and managed calls move at once, at a start, as described for the actors
`notices:<session>` and `call:<id>`. So do watches, commands and browsers. The steps
below are the plan for kinds that cannot move open. A running one has no idle point like a session,
and new ones start all the time. So its owner is decided **when it is created and
never changes**:

1. One release can read and write calls, tasks and watches in the ledger. The
   floor is set. The format `WORK` gets its number with that reader.
2. One ledger commit records "new calls are actors". Before it, a mark in the
   main Store closes the old tables for inserts. The mark is taken under the
   admission lock, so no old admission is under way.
3. Calls, commands and watches from before end in the old code. They can still
   change, but no new ones appear. A watch ends after 24 h at the latest.
4. When no old one is open, the tables are fenced. Ended calls are copied as Core
   index rows with Objects, compared by count and digest, and one commit makes the
   ledger the source. Lists read both until then.
5. Only then are `session_work`, the recovery loops and the locks deleted.

Kinds move one after the other: background commands, browsers, watches, calls,
workflows. Calls whose child runs on Claude are the last kind of call, with their
own mark.

**Return.** Until step 4, a commit takes back "new calls are actors". Calls that
are actors end as actors; new ones are old rows again. Their results are written
back when they have ended. No open call changes its owner in either direction, so
there are never two possible senders. After step 4 the export of the ended calls
comes first, and then the same commit. Calls that cannot be read are "lost": they
give an error, and never old rows.

#### What can be deleted

| Part | Where |
| --- | --- |
| Loops | `managed_calls/runner.rs` (`recover`, `drive`, 500 ms), `wait_observation.rs` (30 min), `approval/recovery.rs` (30 s), `peer_notices/recovery.rs`, `notice_delivery.rs::recover` and `s3.rs`, `background_commands/reconcile.rs::recover_unsettled_notices`, `workflows/reconcile.rs` (10 s), `background_tasks.rs::repair_call_anchors`, reaping of old children (becomes a wake) |
| Hub | `hub_managed_calls.rs`, `types.rs`, `withdrawals.rs` (claims, two-step withdrawals and requeues), `hub_peer_notice.rs`, `src/remote_runtime/notice_recovery.rs` except the return of prompts that were not sent |
| Store | `notice_delivery.rs`, `tables.rs`, `projection.rs`, `peer_approval_notices.rs`, `approvals.rs`, `peer_watches.rs`, `session_work.rs` and its view, `restore/pins.rs`, `child_capacity.rs` when subagents and swarm have moved |
| Stays | The Machine reconciliation of background commands (it asks a Machine for facts), gateway access, reservations, targets, presets, reviews and texts of notices |

#### Preparation without a change of behavior

Each slice first records the old behavior in tests, then moves a decision into a
pure function that the old code calls, and compares both on random input.

| Slice | Decision | From |
| --- | --- | --- |
| 1 | What recovery does with an unsettled notice: evidence, state, claim, parent → action | `server/managed_calls/notice_delivery.rs:643-880`, `s3.rs` |
| 2 | Changes of a notice: state and event → state. The SQL keeps its guards; a test runs random events against both databases and the function | `notice_delivery.rs`, `tables.rs`, `projection.rs` |
| 3 | Next step of a call: record, turn, time → advance, submit, stop, wait | `runner.rs`: `drive`, `launch_source`, `observe` |
| 4 | Fields that follow from a state change, cancel, end of a turn | `runner.rs::advance_record`, `coordinator.rs:1198-1250`, `runner/outcome.rs` |
| 5 | Which claim a returned notice belongs to; today written twice | `src/core/hub_managed_calls.rs` |
| 6 | Watch: outcome of an observation, wave, reminders | `peer_notices.rs`, `wave.rs`, `reminders.rs` |
| 7 | End of a workflow and which notice it gives | `store/workflows/queries.rs:669-1000` |
| 8 | Approvals: decide, expire, launch | `approvals.rs`, `approval/launch.rs` |

#### Decided

- The delivery half of a notice belongs to `session`. The queue row there gets a
  delivery state.
- The owner of a call is fixed when it is created, see "Domains" above.
- The bridge is part of this plan and a need of Stages 6 and 7.
- Reports of native tasks: those of exited workers are read.
  `worker_task_observations` returns every report of the current clear
  generation, and `session_tasks/projection.rs` lists their tasks, with a task
  that was still active as interrupted. A row also refuses later reports of its
  worker (`worker_tasks.rs`, `observe_worker_tasks`).

- The transcript track writes the occurrences of moved sessions. Incidents and
  the cache part of the model audit, which breaks in Stage 6, belong to the track
  of `signal`. The session supervisor belongs to its own slice.

#### Open points

1. **Capacity rows and the index of calls** are new Core tables; track 1 owns the
   ledger schema.
2. **Repeated events.** The guards in the SQL are made so that an event read twice
   changes nothing, but no test shows it. Stage 6 must not rely on it before.
3. **Recovery of command notices is weaker than that of call notices.**
   `reconcile_one_bg_notice` (`background_commands/reconcile.rs:411`) writes
   without checking the state it has read, and does not look for a claim of this
   Controller. At worst a delivered notice shows "unconfirmed". It sends nothing.
   To be fixed after the bridge for Stage 6.
4. **A stuck call** after a crash between dispatch and send, see above. It must
   end visibly and never send the prompt again. To be fixed after the bridge for
   Stage 6.
5. **PostgreSQL** needs no actor. Its locks (`FOR SHARE`, advisory locks) go away
   with it in Stage 11.

### Moving accounts, auth and Machines

Nothing moves before Stage 8. The first steps of the order below are built,
without a change of behavior. Every statement with file and line is in `inventory.md`, "Accounts, auth and Machines:
writers and readers". Rows are counts from the live database of 2026-12-23.

These domains are **Core records**, not Packs: a Pack must not decide who may use
an account or where a credential goes. `quota:<account>` stays a Pack actor for
policy, with two corrections to the inventory:

- `provider_account_controls` and `provider_account_stops` with their agent stops
  are listed as `quota` state. They belong to the account records. The Claude hold
  has to be read by the last check before a send, also when no Pack runs.
- `provider_usage_producers` is listed with accounts, its events with the usage
  projection. One transaction writes both, so they move together.

#### What there is and where it goes

`SA/` is `components/server-accounts/src/server/provider_accounts`, `RT/` is
`components/server-runtime/src/server`.

| Group | Tables | Rows | Goes to |
| --- | --- | --- | --- |
| Registry | `provider_account_registries` (one JSON document per owner, also with the Claude accounts), `account_metadata`, `provider_accounts`, `identities`, `entitlements`, `quota_pools`, links | 1, 11, 8, 8, 8, 8, 0 | `core_accounts_*` |
| Logins and grants | `provider_login_operations`, `provider_native_generations`, renewals, grants, routes | 22, 3, 0, 0, 0 | `core_accounts_*` |
| Hold and fences | `provider_account_controls`, `provider_account_restores`, `provider_account_unobserved_files`, `provider_account_fences` | 1, 0, 0, 0 | `core_holds_*` |
| Revocation | `provider_account_operations`, `provider_account_stops`, agent stops | 46, 40, 1 | `core_accounts_*` |
| Browsers | shares, members, bindings, placements, navigations | 1, 3, 4, 4, 0 | `core_accounts_*` |
| Quota actions | reset schedules, scheduled actions, action logs | 0, 0, 28 | `quota` wakes and effects |
| Admission policy | `p10_*`, `specialized_tool_*`, `passive_spend_ledger` | 1 in total | `quota`; `p10_account_grants` is a Core record |
| Usage | `provider_usage_events` with `provider_usage_producers`; `usage_execution_machines` | 100, 4, 4 | Usage projection, with the watermark in the same commit |
| Machines | `machines`, `machine_enrollment_tokens` | 5, 5 | `core_machines_*` |
| Auth | `users`, sessions, devices, tokens, passkeys, ceremonies, logout IDs, audit, leases, waiters, `cardea_*`; also `browser_device_bindings`, which bind a sign-in to a device and no browser | 1 user, 75 sessions, 27 bindings | `auth.sqlite3`, a Core file of its own, see "Decided" |

Credential vaults, signing keys and seeds are files and stay where they are. No
step of this plan reads them.

**State in memory.** It is not moved. Each entry is built again as it is today.

| State | Writer | Reader | After the move |
| --- | --- | --- | --- |
| `Cache` in `SA/controls.rs`: controls, fences, pending signals, `loaded` | `refresh`, `enter`, `raise`, signals | Launch, dispatch and send checks | The same, loaded from the ledger |
| `claude_paces` (`SA/controls/claude_pace.rs`) | Controller start, Machine connect, cut-off, starts | `start_wait`, `send_gate` | The same, in memory |
| `quota_holds` (`account_controls/quota_hold.rs`) | Signals, `RT/quota_actor.rs` | `decide_quota`, dispatch | State of `quota`; the stored limit still decides when it is missing |
| `UsageService`, `OWNER_REFRESHES`, `WAITING` | Collector | Usage views, collector | The same |
| `BACKOFF`, `NUDGE`, `PENDING_CONTRADICTIONS` (`RT/provider_auth_flow/reconciler.rs:65`) | Login reconciler | The same | The same |
| `LOCKS` (`RT/machine_handshake.rs:217`), `TARGETS`, Machine links, snapshots, auth sync flights, desired sets | Machine connection | Runtime | The same |
| OIDC transactions, handoffs, device authorizations | Auth routes | Auth routes | The same |

#### Transactions that span domains

| Today, in one main transaction | Where | Replacement |
| --- | --- | --- |
| **Creation and send.** Locks registry and Machine, checks login receipt, generation and key fingerprint, stores the session, and holds the transaction while the frame is written | `provider_accounts/logins/native_admission.rs:777-920,923`, `provider_accounts/portable.rs:288,324`; callers in `src/remote_runtime/native_admission.rs` and `native_donor.rs` | Account generation and send gate. The session turn and the account check are one ledger commit; then the frame is written under the shared gate |
| **Commands, subagents, workflows.** Lock the registry and refuse if the account is not available | `child_capacity.rs:140-230`, `background_commands/queries.rs:276-305` | `Accounts::admit(tx, account)`: the same pure decision on Core rows, called in the commit of the caller's actor |
| **Account hold.** Control, revision and stop fences | `account_controls.rs:241,291` | One Core commit with the same rows |
| **Quota outage.** The limit is a control; parked sessions wait on the cache, not in SQL | `SA/controls/quota.rs`, `SA/controls/dispatch.rs`, `RT/quota_actor.rs` | The control stays Core. `quota` gets a copy by message in the same commit and may only add a refusal |
| **Usage ingest.** Checks that the Machine is not revoked and its connection epoch is current, stores events and watermark, then acknowledges | `RT/machine_events/usage_batch.rs`, `store/usage/ingest.rs`, `store/usage/sqlite.rs` | One `Stream` commit with the same check. Acknowledged only after it |
| **Enrolment.** Consumes the token and writes the Machine | `sqlite/machine_status.rs`, `RT/machine_api.rs`, `RT/machine_handshake.rs:321` | One Core commit |
| **Machine revocation.** Machine and its tokens | `sqlite/machine_status.rs` | One Core commit under the gates of its accounts. The link is closed after it, as now |
| **Account revocation.** Registry, receipt, logins, grants, shares; reads sessions, agents and placements | `provider_accounts.rs:506-640` | Gate alone, generation raised in one commit, gate released. Stops are effects |
| **End of a revocation.** Reads commands, subagents, swarms and workflows before it reports success | `provider_accounts/revocation/completion.rs:16-105`, `revocation/stops.rs:139,266` | Succeeds when each open effect and lease of the old generation has ended |
| **Login and logout of a person.** Session, device, lease and waiters; revocation and audit | `sqlite.rs:2415,2554,2924,3083` | One commit inside auth, wherever auth lives. No other domain joins it, except the step-up check of `portolan.rs:635` |
| **Supply and Agents.** An offering or an Agent needs an existing account | `supply/extensions.rs`, `agents.rs:296-342`, `agents/replacement.rs` | With the catalog: same ledger, same commit |

#### What has to move together

Checked by reading each writing transaction, not only the table names. Two tables
are tied when one transaction **writes** both. If it writes one and only reads or
locks the other (`SET revision=revision`), they can move apart: a barrier in the
process takes the place of the lock. Who writes the fact holds it alone; who
decides on the fact holds it shared from the read to its own commit. No commit
then spans two databases.

| Group | Rows | Tied by | Can it move alone? |
| --- | --- | --- | --- |
| **A. Registry**: registry, metadata, identities, entitlements, pools, links, logins, generations, renewals, grants, receipts, stops, browsers | 168 | See below | No smaller part. One commit |
| **B. Hold and fences** | 1 | `account_controls.rs` writes only these two tables. Others only read the state (`child_capacity.rs`, `background_commands/queries.rs`, `portable.rs:134`) | Yes |
| **C. Machines, enrolment tokens, usage** | 114 | Usage only reads `machines`, but refers to it by foreign key. No transaction of A writes a Machine; its 14 no-op updates only lock the row and check "not revoked", mostly also the key | Yes. Usage before or with Machines |
| **D. Reset schedules and actions** | 28 | Only themselves | Yes, with `quota` |
| **E. Admission policy and tool grants** | 1 | They write their own rows and read A (`p10_management/grants.rs:259`) | Yes, after A |
| **F. Auth** with device bindings | about 1,200 | Only themselves. `portolan.rs:635` reads a session for a confirmation | Yes |

Group A holds together through these writes:

- `mutate_provider_accounts` (`provider_accounts.rs:509`) writes registry, receipt
  and metadata. A revocation also writes logins, grants, links, identities, share
  members and stops.
- `mutate_browser_shares` (`browser_shares.rs:688`) raises the registry's revision
  with the shares and stores the receipt. `browser_revocations.rs:47` writes
  receipt, placement and navigations.
- `bind_native_login_identity` (`logins/native_binding.rs:8`) writes registry, login and
  renewal. A grant writes registry and grant (`grants.rs:263-265`).
- `ensure_custom_endpoint_account` (`supply/extensions.rs:747`) writes registry,
  metadata, identity, entitlement and pool.

All its rows belong to one owner, so it could move owner by owner; there is only
one. An "owed" item as for preferences could split off browsers or pools, but
12 or 8 rows less do not pay for a second kind of half-finished revocation. The risk of
A is in its code, not in the number of rows. So each file moves behind the single
source first, one small commit each, and is compared there.

**When.** A does not technically need Stage 8: creation and send only read it. With
the barrier it could move earlier. That would replace the check in front of every
Claude send while Claude still uses the old path, so it waits for Stage 8 by
choice. B waits for the same reason. C has to wait for the last session, because
`sessions` refer to `machines`; a Machine enrolled in the ledger could not get a
session in the main Store. `users` have the same limit through `sessions` and
`experiments`.

Plugin installs and uninstalls follow C in a move of their own. Resolving one only
reads the connection of the Machine (`plugin_operations.rs:372`), but completing an
uninstall also deletes its sessions, so they need Stage 8 as well.

The end of a revocation reads commands, subagents, swarms and workflows. Either
they moved in Stage 9, or the check reads them in the main Store under the barrier.

#### Claude stays exactly the same

**The hold.** Today `refusal_recorder` first parks the account in memory, then
stores the control, and only then is the worker's event acknowledged. If storing
fails, the Machine keeps the event and sends it again. After the move this is the
same code with another `Store` source. Four rules for the move:

1. It holds `Cache.writes`, so no control can change meanwhile. A refusal that
   arrives waits: its account is already parked and its event not acknowledged. If
   a signal is pending at the start of the move, the move does not begin.
2. State, reason, end, `updated_at_ms` and `revision` are copied as they are. A
   new revision or time would look like a new release and start another round of
   spacing, and would detach the holds that `quota` keeps for that revision.
3. A control that cannot be read closes: `loaded` is false and every Claude send
   is refused. "No row" means "ok" only after a complete read of a source whose
   move is recorded with its count and digest.
4. The move releases nothing, writes no fence and sends nothing to a Machine.

Storing a hold must not wait for a frame. Today a send to an existing session reads
from a snapshot and does not block the writer of the control. Therefore the barrier
of B covers a decision and its commit, never the frame. The check in memory, which
sees a refusal at once, stays the last one before the frame.

**The spacing** is in memory: 15 s between first starts, a round of at most 24 h
after a release, and recovery after a start or connection. It depends on the start
of the process and on the control's release time. Rule 2 keeps that time, so the
move adds no round and skips none. The move runs at a start that happens anyway;
its spacing is that of every start.

**Known behaviour: a refused Machine can be chosen for a usage read.** For a
native login the choice puts Machines that the host policy refuses last but does
not leave them out. If no other Machine can serve, a refused one is chosen, and
the refresh refuses it afterwards, before anything is sent. The account then has no
new reading. The extracted rule keeps this as it is.

**The usage collector** has its own loop (`SA/usage.rs::run`, one pass every
60 s, accounts one after another, oldest first). Whether an account is asked is
decided by `usage-rate-limits.json`. A reservation is written and synced before the
request. A missing file means a quiet window of 5 minutes, an unreadable one means
no request at all. This file and `usage-renewals.json` do **not** move with the
accounts. They follow alone, last, with these rules:

- One commit takes over all timestamps, failures and backoffs. Nothing starts at
  zero. The reservation is committed before the request, never as background work.
- The old file is not deleted and not written again. A ledger without the record
  of the move is closed; it is not "missing", which would allow a request after
  5 minutes.
- The loop, its interval, the limits and the order stay. The wake of `quota` may
  not replace the loop for Claude accounts in the same release.
- `just claude-boundary-check` fingerprints this code. The change of the limiter's
  storage has to be named there as an intended change.

#### Why a rollback cannot lose a hold

| Moment | Where the hold is | What a restart or rollback finds |
| --- | --- | --- |
| Before the ledger commit | Main Store | The main rows. A mark without a commit is taken back |
| A refusal during the move | Memory, and unacknowledged at the Machine | The Machine sends the event again; it is stored where the domain is then |
| After the ledger commit | Ledger | This release or a newer one reads the ledger |
| Rollback to a release that reads the format | Ledger | The same hold, same revision |
| Rollback to an older release | Ledger | Refused by the host's floor, and by the release itself. Otherwise it would show the old rows, perhaps without the hold |
| Only one database restored | Lost | Closed. No Claude send until the matching file is back |

A restore of both files from an older backup can miss a newer hold. That is so
today as well. Therefore all Claude accounts start held after a restore, see
"Decided".

#### Order and crash points

1. Write down today's answers as tests, and take the decisions out of the SQL as
   pure functions (hold, outage, placement). No move, no change.
2. One source for each domain: main tables, ledger, or **lost**. A test names the
   files that may contain the SQL. The other domains call its functions. The
   slices, in this order, each on the main tables only:

   | Slice | Source | State |
   | --- | --- | --- |
   | Usage: events, producers, execution Machines | `store/usage/` | Built |
   | Machines: reads and status writes, enrolment, revocation and the binding of the encryption key | `store/machines/` | Built |
   | Admission policy and tool grants, with passive spend | `store/admission_ledger/`, `store/p10_management/`, `store/supply/tool_grants.rs` | Built |
   | Auth and push subscriptions. Only the source, the rows stay in the main tables | `store/auth/`, `store/push_subscriptions.rs` | Built |
   | Holds and fences | `store/account_controls.rs` | Built |
   | Reset schedules and the log of resets | `store/account_reset_schedules.rs`, `store/reset_actions.rs`, `store/restored_resets.rs` | Built |
   | Registry | — | Last: it is one document per owner, with the Claude accounts in it |

   Some statements on `machines` stay where they are, because they belong to a
   transaction of another domain: the accounts lock the row and check the key, the
   Plugin journal and usage compare the epoch, a session writes the reserved local
   Machine. The test in `store/machines.rs` names these files. They change with
   their own domain.

   Passkeys of the Core, device bindings, Cardea and the security record had a source
   of their own before. The test in `store/auth.rs` names them, and the few files that
   join a sign-in or a browser with their own rows. Which sign-ins and requests are
   accepted is recorded in the two `auth_decisions_tests.json`, taken from the code
   before the slice.

   Three transactions of other domains read a hold: child agents and workflows,
   background commands, and the readings of an account. They ask through `ReadHold`
   on their own transaction, and a state that is not known refuses. What every gate
   and every reader answers for each hold, and for each way of not knowing it, is
   recorded in `hold_gate_tests.json` and `hold_reader_tests.json`.

   What the timer does with a scheduled reset in each state (sends it, waits, counts
   a refusal or withdraws it, and what it writes in the log) is recorded in
   `routes/tests/usage_restart/reset_timer.json`. The timers are unchanged.

   The collector of Claude usage has to give the same results before and after each
   slice (decided by the owner). What it sends and shows is recorded in
   `usage/native_target_tests/collected.json`. The diagnostic views of PostgreSQL
   still join usage with other tables in `store.rs`; they end with PostgreSQL in
   Stage 11.
3. Core tables, import and comparison, not connected. Generation and gate, first
   used by moved sessions of other providers next to the old protected write.
4. A release that reads the new format. Then the host records the floor.
5. After Stage 8, each at a person's request, each its own commit with its own
   record of the move, and with some days in between:
   1. **C**, usage and Machines, after the last session. No rule about accounts changes. It uses the barrier
      first, where a mistake cannot open an account.
   2. **A**, the registry.
   3. **B**, hold and fences. One row, compared by eye as well.
6. **E** and supply. **F** into `auth.sqlite3`, at any time after its children.
7. **D**. The limiter stays a file.

If C is late, A and B can go before it; the barrier works in both directions.

Each move of step 5 follows preferences:

| Crash | After it |
| --- | --- |
| Before the mark | Nothing happened |
| After the mark, before the ledger commit | Start finds no record in the ledger, takes the mark back and serves the main rows |
| After the ledger commit, before the mark says "moved" | Start finds the record, completes the mark and serves the ledger. Nothing is copied again |
| While a login, revocation, wipe or fence is under way | Its receipt is copied with its state. The reconciler continues it with the same operation ID. An uncertain one stays uncertain |
| While a send is under way | The move takes the gates and the barrier alone and waits. If one does not come free within its limit, the move is given up and the mark taken back |

The way back is the release from step 4, not an older one. There is no export.

**Format.** A, B and C need a number each, because a release may read one and not
the other, and after a move the floor must exclude every release that cannot. One
reader may ship for all three. Quota actions need one more. The numbers are those
of the table under "Rollback floor". Auth is not in the ledger: `auth.sqlite3` has
a format of its own, and the host's floor has to cover it as well. `READER`
may rise only in a release that serves everything of the format. For B that means
the hold in every check, not only in the views.

#### Decided

By the owner on 2026-12-23. Point 2 is built and switched off
(`accounts.hold_after_restore`), the others are not built.

1. **Auth has a file of its own**, `auth.sqlite3`, apart from the ledger and all
   other data. It needs its own backup and its own restore drill, and file
   protection that is the same as today's main Store or stricter.
2. **After a restore from a backup all Claude accounts start held.** Only an
   explicit action of the owner releases them, never a timer and never a
   successful probe. No probe is sent.
3. **Old rows with token hashes** are erased only after the new system has run
   stably and a restore drill has passed, and only after asking the owner again.
   The erasure itself is not approved.
4. **The usage limiter stays a file.** What is said above about moving it
   describes what a move would need; there is none. `usage-renewals.json` was not
   part of the question. It stays a file as well unless there is a reason.
5. **Enrolling and revoking a Machine from the command line** needs a signed-in
   owner. One local emergency path remains. It works only on Workshop itself, is
   logged, and cannot be reached over the network.

What follows for the design, still to be worked out and reviewed before a merge:

- *Restore.* Built in `controls/claude_restore.rs`, on "Recognising a restore"
  under "Backup and restore". If the main Store or the ledger was restored, every
  named Claude account gets the hold `restored_from_backup`, also one that only a
  session knows. The holds and the restore dealt with, for each file
  (`provider_account_restores`), are one transaction, so one restore holds once.
  - A block or a hold that a person ends stays as it is. Only the hold of a
    rejected sign-in is replaced, because a newer sign-in would end it.
  - The owner's "Clear state" on the account releases it. An agent cannot do
    that, and cannot change the switch. The sessions then start in turn, as after
    every release. No session gets a notice; its queue shows the reason.
  - The controls start before the Home opens the ledger. Until both files were
    looked at and the holds are stored, every Claude account is closed.
  - A file that a start could not observe holds once
    (`provider_account_unobserved_files`). The next start in the same state does
    not undo the owner's release. A restore meanwhile is not seen until the file
    is observed again; then its epoch differs and holds. The last restore dealt
    with is kept for that.
  - Without a Home there is no ledger, so it does not count. The main Store is
    then never observed, nor is PostgreSQL: it holds once, and a later restore
    holds nothing. For such a Service the switch is no protection.
  - Switching it on counts a restore from before as not dealt with, however long
    ago: all accounts are held at once. Only the owner's release says that it is
    dealt with; nothing marks it so silently. The text of the setting says this.
  - The default account of the Service has no control record, so nothing holds it.
    On 2026-12-23 no Claude session used it.
  - The usage reading and scheduled resets stop for such a hold as well, see
    "A held account is not asked". That also holds until this start has dealt with
    the restore.
- *Enrolment tokens* are hashes of secrets and so auth data, but consuming one
  writes the Machine in the same transaction today. With two files this needs an
  order that is safe to repeat. It has to be settled before group C.

#### Scheduled resets after a restore

Built in `store/restored_resets.rs`; the start calls it. A scheduled reset is a row
in the main Store. The timer deletes the row, then sends the reset. A main Store
restored from a backup of before that has the row again. The timer would then send
the reset a second time, if the start is at most one hour after its time. A
held account waits first, but the reset is sent if it is released in time. The same
holds for a schedule the owner cancelled or moved after the backup. The second
request has the same request ID, but takes the next free grant. Whether the
Provider refuses it is not known and must not be tried out.

1. After a restore of the main Store, every schedule is withdrawn unsent, before a
   timer runs. That includes the schedules of the Service's own logins, which have
   a timer and a table of their own with the same fault. Each gets a line in the
   log of resets. The owner sets it again if it is still wanted.
2. The withdrawal, its log and the restore dealt with (settings key
   `reset_schedules:restore`) are one transaction.
3. Only a proven restore withdraws. If the check fails, or the file of an SQLite
   main Store was not observed, the Controller starts, the schedules stay, and
   neither timer runs in that process. An error is logged, and each schedule gets a
   `failed` line in the log of resets that says why. The next start checks again.
   A Service with an SQLite file but without a Home is never observed, so it sends
   no scheduled resets.
4. Nobody can observe a PostgreSQL main Store. There the schedules stay and the
   timers run, so a restored one can still repeat a reset.
5. The timers are not changed, only whether they are started. This can only make
   fewer resets happen.

#### A held account is not asked

Decided by the owner on 2026-12-24, built in `controls::usage_held`. While an account
is on hold for a verification or a suspension, nothing is asked of its Provider: no
usage reading, neither by the poller nor by a person's Refresh, and no due reset.

- A refusal that is still being stored, a Store that does not answer and an open
  restore count as such a hold. It is asked before anything is reserved, and once
  more from memory when the request is handed to the Machine.
- The last figures stay, are marked as old and name the hold as the reason
  (`account_on_hold`).
- A due reset waits without counting as a try. It is sent if the hold ends within
  its hour, and otherwise withdrawn with the hold as the reason.
- The release starts nothing by itself. The next pass reads once, under the usual
  limits.
- Every other state is read as before, also a blocked account with a native login.
  A reset that a person confirms by hand is not stopped either. Neither was part
  of the decision.
- A due automatic reset also waits while the account is blocked, refused from its
  location, refused for an unknown reason or in need of attention, by the same
  rules. The usage view says so (`reset_notice`). It does not wait for a rate limit,
  which is what a reset is for. An account has at most one schedule, so its release
  sends at most one, under the usual spacing of the Provider.

#### Holds in the ledger

`store/account_controls/ledger.rs` serves the holds, the fences owed to Machines and
the restores dealt with from `core_holds_*`. Nothing can move them there: the format is
provisional, only tests move them, and no start looks for them yet. The registry of the
accounts is not a part of this.

- The recorded answers of the main Store (`hold_gate_tests.json`,
  `hold_reader_tests.json`) and its contracts are the same from the ledger, except for
  the readers of point 2 below, which are closed.
- A move holds the place of the holds alone. A refusal that arrives waits, and is
  stored where the move left the others. Another process gets an error from the mark
  on, so its Machine keeps the event.
- The ledger decides where they are. If it is missing, older, damaged or not
  readable, every read and write fails, and each gate takes that for a hold. Unlike
  for other new domains, a host without the floor is no exception.
- A transaction of another domain that reads the old rows reads the mark first. From
  the mark on it finds every account held.
- Each move has a generation, as for the work. A ledger with holds of another generation
  than the mark, or a main Store without the mark, holds every account. A person puts
  back the two stores that belong together. Nothing is stored in the ledger before the
  main Store has `moved`. So if the process ends between the commit and that mark, and an
  older ledger without the holds comes back, the old rows are still complete.
- A start that cannot read the ledger and finds no mark leaves the mark `unreadable`. No
  ledger that is found later takes it back, also not one that can be read and has no
  holds. Only a person does, see "A person settles holds and Machines".
- A mark that a start finds out comes in one commit with the triggers that refuse every
  change of the old rows.
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests.rs::after_a_ledger_that_could_not_be_read_only_a_person_opens_the_accounts`
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests.rs::an_older_ledger_after_a_kill_loses_no_hold`
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests.rs::nothing_reaches_the_ledger_before_the_move_is_noted`
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests.rs::a_found_mark_is_never_there_without_its_guards`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_holds.rs::a_doubt_about_the_holds_opens_no_account`

Before a release can move them:

1. A start looks for them before the controls load, and gives them the open Home before
   the check after a restore.
2. The two readers of other domains ask the ledger instead of being closed, see
   "What the owners of the other readers change". The usage reading and the promotion of
   a native sign-in (`portable/sign_in.rs`, both of its steps) do so already.
3. `accounts.hold_after_restore` is on, which the owner decides, see "What the owner
   sees after a restore". If the main Store is put back to before the move and the
   ledger is gone as well, no mark is left, and only this holds the accounts.
4. The owner hears the alarm below, whose words are approved. The control plane that knows
   them and the Matrix that writes the list are live first, and the reporter on the host
   that reads it comes last.
5. The lease of a running workflow (`workflows/reconcile.rs`) is renewed when the hold
   cannot be read. That is so today, sends nothing by itself, and is not changed here.

##### A person settles holds and Machines

A restore can leave a main Store and a ledger from different times, or no ledger at all.
Then every account is held and no Machine may connect, until a person has chosen. This
is the same for both domains. No start asks for either of them yet, so today nothing can
be in doubt.

`matrix operator home-domains` shows `holds` or `machines` only while they are in doubt,
also without an open Home, and the error in the log names this command. Under
`difference` it shows both sides without keys, tokens or their hashes, what each choice
loses, and `accept`. The choice is
`matrix operator home-domains --domain holds --to main --accept <accept>`, or
`--to home`, and `--domain machines` for the other one.

- `accept` stands for all rows of both sides and the restore of the ledger, also for what
  is not shown. If any of it has changed, the choice is refused.
- What a choice loses comes from the rows that would go on, for both sides: also the
  commands to a Machine that are dropped or become a Stop.
- If the ledger is there and cannot be read, nobody can choose. The command says that the
  file has to be repaired, restored or put aside first.
- If the ledger is not there, only the main Store can go on. The command says that
  whatever was written since a move is lost, and that nobody knows of a hold or a
  revocation of that time.
- A ledger that was put back from a copy can lack a hold or a revocation, although its
  move is the right one. It also puts both in doubt, at the first start and at each later
  one until a person has chosen. The file witness beside the ledger tells: a backup has
  a mark, and any other copy an older start. Not noticed: a copy without the mark that is
  taken after a start and put back before the next one. The backups all have the mark.
- Each read and write compares the generation of the move in its own transaction. A
  ledger that takes the place of the right one later is refused, and once the Home opens
  with it, the domain is in doubt. So is one whose rows cannot be read later. An older copy
  is looked for until the Home is open. Not noticed: a file that is replaced under the
  running Controller.
- After 30 seconds in doubt the owner gets an alarm: kind `domain_unavailable`, priority
  P1, reason `holds_unavailable` or `machines_unavailable`. It goes through the list that
  the host program reads, and needs neither a ledger nor an open Home. What was told is in
  the settings of the main Store before it is told, so a restart goes on with the same
  alarm, and its end is told once, after the choice. The receiver has the sentence that names the command.
- After either choice every named Claude account is held as after a restore. Only its
  owner releases it, and nothing is asked of the Provider. If both sides have a state of
  an account, of any Provider, the stricter one goes on.
- An account whose units may not run gets a new Stop on each Machine that either side
  knows, with a revision above both sides. The Machine refuses an older one.
- A Machine that either side has revoked stays revoked. If the sides have different keys,
  one of them is revoked, and no clock says for certain which: the Machine enrols again.
- A used token stays used. A revocation removes it, so an open token goes on only if it is
  open on both sides, and without a ledger none does.
- For the main Store: its rows and what the ledger protects come in one commit, with the
  mark `unreadable`. Then the ledger loses its rows, then the mark goes. For the ledger:
  the mark `unreadable`, one commit there, then the mark `moved` with its guards. A crash in between leaves the
  domain in doubt, and nothing that protects is lost.
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests/settle_tests.rs::either_choice_keeps_the_stricter_state_and_holds_every_claude_account`
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests/settle_tests.rs::without_its_ledger_only_the_main_store_can_go_on`
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests/settle_tests.rs::a_kill_during_a_choice_opens_no_account`
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests/settle_tests.rs::an_older_ledger_of_the_same_move_opens_no_account`
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests/settle_tests.rs::another_ledger_in_its_place_opens_no_account`
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests/settle_tests.rs::a_backup_put_in_place_during_a_start_opens_no_account`
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests/settle_tests.rs::a_choice_of_the_same_move_that_breaks_off_opens_no_account`
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests/settle_tests.rs::a_blocked_account_is_stopped_after_everything_that_a_machine_got`
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests/settle_tests.rs::a_choice_names_the_commands_that_it_drops`
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests/settle_tests.rs::a_choice_is_refused_if_anything_has_changed`
- Verified-by: `test:components/store/src/store/account_controls/ledger_tests/settle_tests.rs::a_late_choice_blocks_nobody`
- Verified-by: `test:components/store/src/store/machines/ledger_tests/settle_tests.rs::an_older_ledger_of_the_same_move_brings_no_machine_back`
- Verified-by: `test:components/server-runtime/src/actor_runtime/guard/tests.rs::the_owner_is_told_of_unavailable_holds_without_a_home_and_once`
- Verified-by: `test:components/server-runtime/src/actor_runtime/guard/tests.rs::the_owner_is_told_of_holds_only_what_the_next_process_knows`
- Verified-by: `test:components/server-runtime/src/actor_runtime/guard/tests.rs::the_owner_is_told_of_holds_that_fail_after_the_start`
- Verified-by: `test:components/store/src/store/machines/ledger_tests/settle_tests.rs::either_choice_keeps_every_revocation_and_used_token`
- Verified-by: `test:components/store/src/store/machines/ledger_tests/settle_tests.rs::no_key_goes_on_if_both_sides_have_another_one`
- Verified-by: `test:components/store/src/store/machines/ledger_tests/settle_tests.rs::a_token_that_was_used_before_a_revocation_does_not_come_back`
- Verified-by: `test:components/store/src/store/machines/ledger_tests/settle_tests.rs::a_choice_is_refused_if_a_key_has_changed`
- Verified-by: `test:components/store/src/store/machines/ledger_tests/settle_tests.rs::a_choice_that_breaks_off_brings_no_machine_back`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/moved_holds.rs::a_choice_between_two_stores_releases_no_account`
- Verified-by: `test:components/server-runtime/src/server/local_operator/tests.rs::lost_holds_are_shown_and_settled_without_a_home`
- Verified-by: `test:components/server-runtime/src/server/local_operator/tests.rs::holds_and_machines_are_not_settled_without_a_doubt`

##### The same choice for every other domain, and the purge of a session

Every domain that moves with a generation uses the choice above, also the catalog.

- A person can always go on with one side. A domain refuses a choice only while work goes
  on that ends by itself, never for what its rows say. If both sides have different rows
  of one ID, the kept side goes on. What has begun there becomes uncertain, and nothing
  repeats it.
- No such domain moves, in either direction, unless the main Store refuses every change of
  all its tables while both stores have the rows. Domains that move together all have
  generations.
- Before anything changes, the main Store notes the choice with the generation, and a
  file in `before-choices` beside the ledger gets the rows of both sides. It is in no
  backup of Matrix. The purge of a session removes its rows there too, and the file goes
  after 30 days. For Machines and holds it has only what a person is shown, without a key,
  a token or a digest of one. A file that nobody can read, or without a time, stays and
  is reported until a person acts. No purge can then promise what is in it.
- Once a move has ended, the main Store refuses to change the old rows of a session, but
  the purge of the session takes them along. The ledger removes its rows in the commit
  that decides the purge, if an actor has the session. Otherwise it does so once the main
  Store has noted the purge. Without that note, or with an actor, they stay.
- Verified-by: `test:components/store/src/store/ledger_place/model_tests.rs::a_person_can_always_choose_one_side`
- Verified-by: `test:components/store/src/store/ledger_place/model_tests.rs::a_choice_is_refused_after_a_change_and_during_work`
- Verified-by: `test:components/store/src/store/ledger_place/model_tests.rs::no_domain_has_forgotten_a_table`
- Verified-by: `test:components/store/src/store/ledger_place/model_tests.rs::a_domain_does_not_move_with_another_fence`
- Verified-by: `test:components/store/src/store/ledger_place/model_tests.rs::a_move_that_is_not_allowed_changes_no_schema`
- Verified-by: `test:components/store/src/store/ledger_place/model_tests.rs::a_domain_without_generations_takes_no_other_along`
- Verified-by: `test:components/store/src/store/ledger_place/model_tests.rs::a_purge_goes_through_after_the_move`
- Verified-by: `test:components/store/src/store/ledger_place/model_tests.rs::a_purge_goes_through_after_a_choice`
- Verified-by: `test:components/store/src/store/ledger_place/model_tests.rs::rows_stay_without_a_purge_and_with_an_actor`
- Verified-by: `test:components/store/src/store/ledger_place/copies.rs::a_purged_session_leaves_every_file_and_each_file_has_an_end`
- Verified-by: `test:components/store/src/store/ledger_place/copies.rs::a_copy_of_an_earlier_release_has_the_same_end`
- Verified-by: `test:components/store/src/store/ledger_place/copies.rs::a_file_without_a_time_or_that_nobody_can_read_stays_and_is_reported`
- Verified-by: `test:components/store/src/store/ledger_place/copies.rs::no_pass_removes_a_file_that_is_being_written`

##### The same choice for one session

Some parts move with each session, not as a whole. The mark in the main Store and the row
in the ledger are then those of the session, both with the generation of its last move.

- If the two do not belong together, only this session is closed until a person chooses.
  Every other session goes on, and so does the start. A person can always go on with one
  side.
- A session that is purged needs no choice. Its rows, its marks and its part of the files
  in `before-choices` go by themselves.
- A restored ledger asks once for each session that it had at that time. It does not ask
  for one that moves later.
- Every transaction on its rows in the ledger asks first whether this file is still the
  one of the move, and not a copy that was put back. The code offers no other way to them,
  and a check of the sources refuses one.
- What either side has begun and not ended is held as uncertain after a choice. Nothing
  sends it again.
- Verified-by: `test:components/store/src/store/by_session/model_tests.rs::one_session_can_always_be_chosen`
- Verified-by: `test:components/store/src/store/by_session/model_tests.rs::an_uncertain_delivery_stays_held_after_a_choice`
- Verified-by: `test:components/store/src/store/by_session/model_tests.rs::both_files_agree_after_a_crash_and_offer_a_choice_after_a_restore`
- Verified-by: `test:components/store/src/store/by_session/model_tests.rs::a_purge_goes_through_without_a_choice`
- Verified-by: `test:components/store/src/store/by_session/model_tests.rs::a_session_with_open_work_does_not_move`
- Verified-by: `test:components/store/src/store/by_session/model_tests.rs::a_host_that_was_restored_once_asks_only_for_what_had_moved`
- Verified-by: `test:components/store/src/store/by_session/model_tests.rs::one_operation_asks_for_several_parts_while_a_move_waits`
- Verified-by: `test:components/store/src/store/by_session/model_tests.rs::a_move_replaces_the_fence_of_another_release`
- Verified-by: `test:components/store/src/store/by_session/model_tests.rs::an_older_copy_of_the_same_move_answers_no_reader`
- Verified-by: `test:components/store/src/store/by_session/choice_tests.rs::every_part_reaches_its_rows_through_the_handle`

##### Who decides by a hold and commits in the main Store

Today the lock of the main Store covers both. With the hold in the ledger that lock says
nothing, so `Store::decide_by_holds` gives a `Deciding`. While it exists no hold changes
in the ledger, and the holds do not move. Whoever refuses the account meanwhile waits
for the commit, as for the lock of the main Store today.

- Take it before the transaction begins, take it once, and keep it until the commit. A
  second one in the same task can wait for itself.
- `Deciding::hold` asks the ledger, or the transaction of the caller while the holds are
  in the main Store. There nothing is locked besides, so nothing changes today.
- If nobody can say where the holds are, there is no `Deciding`, and the account is
  held.
- Nothing slow happens while it is held. A refusal by Anthropic waits for it.

##### What the owners of the other readers change

Until this is done both readers refuse every account once the holds have moved. Nothing
is sent by mistake, but no named account of any Provider could start a child or a
command.

1. `child_capacity.rs`
   - `Admission` gets a field `holds: Deciding<'a>`, which `Store::admission` takes last,
     after `workflows`. It lives as long as the `Admission`, so until the commit.
   - `check_account_active_pg` and `check_account_active_sqlite` get a parameter
     `holds: &Deciding<'_>`, and ask `holds.hold_shared(&mut **tx, account)` instead of
     `tx.hold_shared(account)`. `Deciding::hold_shared` is `Deciding::hold` with
     `hold_shared` on the main Store. It is added with its first caller.
   - The registry is still read and locked first, so the answers keep their order.
   - `subagents.rs`: `admit_subagent_start` and the admission of a turn have the
     `Admission` already, and pass `&admission.holds` on to `subagents/queries.rs`.
   - `workflows.rs`: `admit_workflow`, `admit_workflow_agent_run` and
     `admit_workflow_agent_turn` take no `Admission` while the workflows are in the main
     Store. There each takes `decide_by_holds` before its transaction, and passes it on
     to `workflows/queries.rs` and `workflows/agent_queries.rs`.
   - `workflows/moved.rs`: `may_work` gets `&Deciding`. `add_agent` and `add_turn` pass
     the one of their `Admission`. `admit` takes one itself, and keeps it until
     `new_work` has answered. `may_work` ends its transaction before the ledger commits,
     so already with the holds in the main Store a refusal can land between the two.
     With the `Deciding` that ends once both have moved.
2. `background_commands/queries.rs`
   - `check_account_admission_tx` gets `holds: &Deciding<'_>` and asks it in the same way.
     Its two callers are `admit_background_command` and `account_refusal`.
   - `background_commands.rs`: `admit_background_command` and
     `admit_leased_background_command` take `decide_by_holds` before the transaction. If
     the commands have moved, `admit_background_command` keeps it until `new_work` has
     answered, and passes it to `background_command_account_refusal`.
   - The code stays `account_suspended`. An unreadable place is an error, not a refusal,
     as an unreadable row is today.

The rule for both: the account is asked while the `Deciding` is held, and the row that
starts the work is committed before it is dropped.

Tests that each owner adds or changes:

- `hold_reader_tests.rs`: the ledger variant expects the recorded answers for `child` and
  `command`, no longer `false` and `account_suspended` for every line.
- `moved_holds::the_row_left_behind_starts_nothing_for_an_account_that_was_held_since`
  stays as it is. After the release of the account it then also expects
  `[true, true, true]`.
- One test for each admission as
  `no_block_lands_between_the_decision_and_the_commit_of_a_promotion`: a refusal that
  arrives after the decision is stored only after the commit. It has to fail when the
  `Deciding` is dropped after the question.

##### What the owner sees after a restore

This describes `accounts.hold_after_restore`, which is off. Whether it is switched on is
a decision of the owner.

| Event | Which accounts wait |
|---|---|
| The start finds that the main Store or the ledger was put back from a backup | Every named Claude account, also one that only a session knows |
| The start cannot tell for one of the two files | The same, once for that file |
| The switch is turned on, and a file was put back at any time before | The same, at once |
| A start without a restore, a deployment, a crash, a rollback of the release | None. Until both files were looked at, all Claude accounts are closed for the first moments of the start |
| Accounts of other Providers, the default account of the Service | None |

- Each waiting account shows "Verification required" and "Matrix was restored from a
  backup. Check this account, then clear this hold". A waiting session says "Matrix was
  restored from a backup; check this Claude account, then release it" at its queue.
  No session gets a notice.
- Prompts stay in their queues. No worker, usage reading or due reset starts for the
  account. Old usage figures stay and name the hold. A reset whose hour passes meanwhile
  is withdrawn.
- The owner looks at the account at Anthropic, and then presses "Clear state" on its card
  in the settings, once for each account. An agent cannot do it. A new sign-in, a timer
  or a new start does not do it either.
- After that the sessions of the account start one after the other, with the usual
  time between them. Nothing that was sent before the restore is sent again by this.
- An account that the owner blocked stays blocked, with its own reason. The same holds for
  any other hold that only a person ends.
- Before it is switched on, the diagnostics of the Home (`origins`) say whether a file
  counts as put back. If one does, all Claude accounts wait from that moment on.
- Turning it off again releases nothing.
- With PostgreSQL, or without a Home, a restore of the main Store is not seen. The
  accounts wait once, and never again.

#### Moving auth

Agreed by the owner on 2026-12-24, see the answers below. The rows go
to `auth.sqlite3`, as decided, and not into the ledger. What is said here about a
source that does not answer holds for either.

**What moves**, in one step: group F with the push subscriptions, their capabilities
and the automation preferences of a browser. No part can stay behind: a sign-out
writes sign-in, client, waiter and audit in one commit.

The settings with the roles, the administrator (password hash and sign-ins), the
registration and the session limits are auth as well (`inventory.md`, "Core auth").
They are read from the settings in memory today. They move in
a step of their own after the tables, because the role of a request comes from them.
Until then they stay as they are, also in the backup of the main Store.

**What stays in the main Store:** a row in `users` with ID and name, because
`sessions` and `experiments` refer to it and lists show the name. After the move
nobody asks this row whether a person may sign in or is disabled.

**The source** has three states, like the other domains, and no fourth:

| State | When | Every check answers |
| --- | --- | --- |
| Main | No mark | As today |
| File | The mark and the file name the same move | From `auth.sqlite3` only |
| Lost | Anything else: no file, another move ID, a newer format, damage, no answer in time | Refused |

**Refuse, never allow:**

1. "Lost" is an error, never "no row". An error is 503, as today when the Store does
   not answer. It is not 401, so a browser keeps its cookie and is signed in again
   when the file is back.
2. The old rows are never a second source. They would accept a sign-in, device or
   token that was revoked after the move.
3. No answer is kept in memory for the time without a source. Nobody is let in
   because he was let in before.
4. "Lost" does not mean that a user is gone. What follows a deletion (experiments,
   sessions) waits.
5. "Lost" or an empty file does not mean a new instance. The first setup
   (`instance_needs_setup`) opens only if the main Store has no user row and no mark.
   Otherwise losing the file would let whoever has the setup token become owner.
   An error of the Store refuses with 503 and is never "needs setup".
6. A request that needs no sign-in today needs none then. No other request is added
   to that list, also not for the repair.
7. The Controller starts without the file, so that health and logs can be read.
   Running workers go on. A sign-in, a new device and a new token are refused.

**Transactions that touch both files:**

| Today | After the move |
| --- | --- |
| A confirmation reads the sign-in and writes the approval (`portolan.rs`) | It holds the gate shared, from the read until its request ends, which is after the commit in the main Store. Whatever ends a sign-in or disables a user takes the gate alone, before its commit. So nothing is approved with a sign-in whose revocation was answered. A confirmation that gets no gate in 5 s is refused; a revocation is never given up for it. One gate for all users: both are rare and short |
| Deleting a user removes sign-ins and sets `owner_user_id` to empty | First auth, then the main row, with the note that experiments already use. A crash between them leaves a name without a sign-in, and the start finishes it |
| Changing a push subscription or its preferences writes the journal (`portolan_audit` and outbox) | The journal rows are prepared in the main Store, the file commits first and keeps them as "owed" (`auth_owed`), then the main Store commits. After a crash between them, the next change or start hands them over, once |
| Adding a user | First the row with the name, then auth. A crash leaves a name that cannot sign in; the next user of that name replaces the row and does not get what the old one owned |

Locks are taken in one order: main Store, gate, file. If a request is dropped while
its commit in the main Store is running, the gate opens a moment early. That sign-in
was valid when it was asked.

If the file is lost, the start goes on without the passkeys of the core, and the
journal keeps the preferences of browsers as it has them.

A second process cannot take the gate. No command of the CLI writes these tables
today, and none may be added.

**Order:**

1. This slice: one source, no change.
2. `auth.sqlite3` with its schema, import and comparison, on made-up data only. File
   mode 0600, WAL, `synchronous=FULL` and foreign keys on. It takes part in
   "Recognising a restore". Built in `store/auth/file.rs`.
   The statements choose their database in `store/auth/place.rs`. The recorded
   answers are the same from the file, with poisoned rows left behind. Each start
   asks for the mark (`Store::locate_auth`); nothing sets it yet.
3. A backup of its own and a restore drill. Before that, no switch.
4. A release that reads the file. It serves the main tables. Then the host's floor.
5. The move, at a start and at the request of the owner. No request is served
   meanwhile. It sets the mark, copies in one transaction, compares count and digest
   of each table, stores the move ID in the file and completes the mark. A log or
   report has counts and "equal" or "not equal", never a row or a digest.
6. Some days later, and only then, the question of decision 3.

| Crash | The next start |
| --- | --- |
| Before the mark | Main |
| After the mark, before the commit in the file | Finds no move ID in the file, removes the unfinished file, takes the mark back. Main; nobody could sign in or out meanwhile |
| After the commit, before the mark is complete | Completes the mark. File |
| Mark complete, file gone or an older one | Lost: refused |

The rows, their number, their digest and the move ID are one commit in the file, so
an unequal copy is never committed. An error during the move ends it the same way as
the next start would.

"Lost" names its reason. Beside the rows of the table above it is: a link or a file
that others can read; damage; another database; a newer format; a file whose move the
main Store does not know, because the main Store is a copy of before the move; and a
file whose origin cannot be told, because the witness cannot be read or written.
Nothing in the file is changed then. With the right file back, everybody is still
signed in.

**What a restore of the file ends**, in the commit that takes its mark away:
sign-ins, devices with their refresh tokens, API tokens, connected and waiting
clients, passkey ceremonies that had begun, and push subscriptions with their
preferences. The journal learns at the same start that these preferences are gone,
also those that are younger than the backup. What stays, and so is as old as the backup: users with password and
"disabled", passkeys, the audit, the list of used sign-in receipts.

The sign-ins of administrators, the token of the first setup and the invitations for
registration are in the settings of the main Store, so a restore of either file ends
them. An invitation that was used up would work again. The accounts and the rule who
may register stay. The main Store keeps the restore epochs of both files that they have survived (`auth.admin`
beside the mark), in the commit that ends them. A crash after the commit in the file
is made good at the next start, and if this fails, the start does not go on. If the
start cannot tell where the main Store comes from, that counts as a restore, with one
exception: a lock of another process is no sign of one, so such a start ends with that
reason and changes nothing. Before
the move, a restored main Store keeps them, as today.

The place is found out right after the migrations. A start is refused if something
asked for a sign-in before that and so got the rows left behind.

While the mark is there, the main Store refuses new and changed rows in the tables
left behind. Only the row of a user can still be added and deleted.

**The switch** (`store/auth/switch.rs`) works like that of the library:

    matrix operator home-domains --domain sign_ins --to home

It only leaves a note, `auth.asked`. The next start moves the sign-ins after the
migrations and before it looks for them, off the runtime's thread, before any
background work. `--to main` takes the request back while they are still there.

- No release can do it yet. `ledger_format::AUTH` is provisional, so the request gets
  `rollback_release_unverified`. The release that may do it needs the number in
  `WRITES`, and the host's floor has to rule out every release that reads the old rows.
- One request is one try. After a refusal, or a start that ended during it, the note
  says why, and no later start tries again until somebody asks again.
- A request from a backup does not count: the note names the last restore of the main
  Store. If it is not known whether that was restored, nothing moves.
- The note has the number of rows of each table and the time it took, and no name.

Who has to sign in again:

| Step | Who |
| --- | --- |
| The request, the move, a refused or interrupted move | Nobody. As at any restart, a sign-in that is just going on starts over |
| The restart after the move | Nobody |
| The main Store is locked at a start after the move | Nobody. That start ends with the reason |
| `auth.sqlite3` is missing, damaged or of another move | Nobody, but every request with a sign-in gets 503 until the file is back |
| The main Store is restored from a backup after the move | Administrators. Invitations are void |
| The main Store is restored from a backup before the move, the file is not | Every request with a sign-in gets 503: the file does not belong to it. Both have to come from the same backup |
| `auth.sqlite3` is restored, or its origin counts as restored because the record in the Home is gone | Everybody, also devices, API tokens and push subscriptions. Invitations are void |

**The way back** is the release from step 4, which reads the file. An older release is
refused by the host's floor. The rows are not copied back, and the mark is not
removed by hand: the main rows are as old as the move, so every sign-out,
revocation, removed passkey and disabled user since then would be undone. If the file
is damaged, the way is its backup.

**A restored `auth.sqlite3`** has the same fault in small: what was revoked after the
backup is valid again. So all of them are void after a restore, see the first answer
below.

**The drill** uses `matrix auth-move-drill --database <copy> --home <copy>`, which does
only the move, on a private copy. It refuses the directories of a Service (known by
their inode), a copy that a Controller holds, one without the mark of a backup, and one
that has an `auth.sqlite3`. It prints the number of rows per table.

**What has to be proven:** both recordings give the same answers from the file; the
same requests against a file that is gone, locked, of another move or of a newer
format, and none of them passes; a kill at each point of the table; a revocation
against a confirmation at the same time; the old rows changed on purpose after the
move, and no answer changes.

**Answers of the owner** (2026-12-24):

1. After a restore of this file, all sign-ins, devices and API tokens are void.
   Everybody signs in again. Passwords and passkeys come from the backup, so a
   passkey removed since then is back; the start says so and names the time of the
   backup.
2. If the file is lost and there is no backup, there is no new way in. Setting up a
   user again is work at the host.
3. The tokens for enrolling a Machine move with the Machines, so consuming one and
   writing the Machine stay one commit.
4. An error in the check for the first setup closes the setup. Built.
5. A full restore drill with a real backup is allowed: in an isolated place, without
   network and Machines, with private file modes, and all copies are deleted
   afterwards. The script is tried with made-up data first and shown before the run.
6. The move may run once 1 to 5 are done and the drill has passed.

Not decided: enrolling and revoking a Machine from the command line.

#### Machines in the ledger

`store/machines/ledger.rs` serves Machines and enrolment tokens from
`core_machines_*`. Nothing can move them there: the format is provisional, only
tests move them, and no start looks for them yet.

- A token is used in the commit that writes its Machine. A revocation removes the
  token of its Machine in the same commit.
- `machines/answers.json` has the answers of the main Store to a fixed list of
  requests, recorded before. The ledger gives the same ones.
- From the mark on, the main Store refuses every change of both old tables. This
  covers other processes, and the statements with which accounts and Plugins lock a
  Machine. So the command line cannot revoke an old row and report success. It gets
  an error, until it is decided how it reaches the Controller.
- A ledger that is lost or cannot be read refuses each request. No Machine is taken
  for current or for unknown.
- The generation, the mark `unreadable` and its guards work as for the holds. The one
  difference: while the host's floor shows that no release could have moved them, a
  ledger that cannot be read says nothing, and the old rows are used.
- Verified-by: `test:components/store/src/store/machines/ledger_tests.rs::no_other_ledger_brings_a_revoked_machine_back`

Before a release can move them:

1. A start looks for them before anything asks for a Machine.
2. Accounts, Plugins and usage ask one function whether the Machine is current and
   has this key. Eight places read the old rows without a lock or before it, where
   the fence does not stop them: `portable.rs` (two), `portable/sign_in.rs`,
   `browser_pending_navigations.rs` (two), `browser_share_resets.rs`,
   `account_removals.rs`, `native_admission.rs`. So do `session_dimensions.rs` and
   both files of the usage.
3. `sessions` and `usage_execution_machines` refer to `machines` by foreign key. A
   Machine enrolled after the move is not there, so they have to move first.
4. The reserved local Machine is written with a session (`policy_profiles/fence.rs`).

For the owner: after a restore, a Machine that was revoked since the backup is
admitted again. That is so today, with the main Store, and would be so with the
ledger. Whether a restore should close Machines is not decided.

#### Open points

The receipts in group A name identities and key fingerprints. Step 2 of the order
has to confirm that they hold no secret.

For other tracks:

| Track | Request |
| --- | --- |
| Ledger | Format numbers as above. A Core commit that can check another domain's Core rows. The barrier between both databases. A shared gate per account that is held over a frame write, with a time limit |
| Session rules | The session turn carries account, generation and Machine, and stores them in the commit that proposes the send |
| Queue | "Account held", "outage" and "next start" stay inputs. They never remove or resend a queued prompt |
| Calls, commands, subagents, workflows | Call one function for the account check instead of SQL of their own. Open work names its account generation, so that a revocation can count it |
| Catalog, Agents | `entitlements` move with the registry. Offerings and `agents.rs` stop writing `account_metadata` directly |
| Subagents | One function each for "how many workers run on this Machine" and "does this account still have one", swarm workers included |
| Plugins | The Catalog keeps the signed releases that logins were made with. It reads the login receipts for that (`sqlite.rs:5063`) and needs a function instead |

#### Left over from other domains

**Swarms and automations in the account checks.** `child_capacity.rs` and
`revocation/completion.rs:75` still count `swarm_members`. No code writes that
table any more. They must **not** ask the ledger instead: a worker of a swarm is
started through the subagent path (`RT/swarms/effects.rs::start`) and is a row of
`subagent_sessions` with its account and Machine. Both checks count that row
already. Counting the actor's members as well would count each worker twice, and
would fill the limit of a Machine with half of its workers.

A run of an automation is a session. A revocation captures the sessions of the
account when it begins, and each needs a confirmed stop; `completion.rs` never read
`automation_runs`. A run without a session yet cannot get one, because the
creation finds the account revoked.

So both follow the subagents: the terms for `swarm_members` go away together
with the table, and the count of `subagent_sessions` changes its source when
subagents move. A test has to show first that a swarm's worker takes a place on
its Machine and holds back the end of a revocation.

**Push subscriptions** (`web_push_subscriptions`, capabilities, automation
preferences; no rows). They hold the keys of a browser and an address that anyone
can send to, so they count as secrets and belong to group F. The three tables move
together: the generation of the subscription guards the other two and the late
"gone" answer of a push service. A sign-out removes them in a second transaction
after the session (`product_auth_api.rs:1003`); in one place both are one commit,
and a crash can no longer leave a signed-out browser subscribed. A removal also
writes the Portolan outbox, which stays an "owed" item until `catalog` has it. The
delivery handler reads one subscription at the moment of the push. No key enters
an effect, a message or the state of `principal:<user>`. The VAPID key stays a
file.

**Commands that open the Store themselves** (`components/cli/src/cli.rs`):

| Command | Today | Before group C moves |
| --- | --- | --- |
| `machine-enroll`, `machine-revoke` | A second process migrates the main Store and writes `machines` or a token | They ask the Controller. A second process is outside the barrier, and after the move it would write the rows left behind: a revocation would report success and revoke nothing |
| `store-copy` | Copies PostgreSQL into a new SQLite file | It refuses a source with a mark of a moved domain, because the copy would be without the ledger's part. Ends with PostgreSQL in Stage 11 |

Until the first two can ask the Controller they have to fail, with a clear text,
as soon as the mark is set. Today access to the file is enough to use them. Asking
the Controller needs an identity, so this is a question of access for the owner.

**Known gaps today**, found in the review of Studio and not caused by this plan. Both
are for a later fix of the Machine, which this change does not touch:

- A Machine replaces a worker after a rollout by itself
  (`try_admit_rollout_cutover` in `machine_broker/crashed_drain.rs`). It asks its
  own admission, not the Controller's hold. So the worker of a held account can be
  stopped and started again. Neither the hold nor its move covers this.
- `authentication_failed` (a 403) and a disabled account, reported as
  `invalid_request`, are no hold (`claude_hold.rs::classify`). If a start fails
  with one of them, the Machine can still start a second time with its previous
  generation (`machine_broker.rs`, "worker generation failed; falling back").

The move copies the rules as they are. It neither closes these gaps nor may widen
them.

**What has to be proven before step 5.** These tests do not exist yet:

- The same answers from both sources over random changes, errors included.
- A kill at each crash point, with a Claude hold set before, during and after.
- A fake Machine sees the same frames at the same times, over a move, a restart
  and a rollback; a held account gets none.
- The collector asks a fake provider no more often than without the move.
- For each barrier: a revocation, an enrolment or a hold against a decision that
  runs at the same time. The result is one of the two orders, never a mix.

### Moving plugins, projects, subagents, receipts and experiments

Design only, in [domains.md](domains.md), one section for each. Plugins and the
placement of projects move with the Machine registry in Stage 10 and send nothing
to a Machine. Observed subagents move with the transcript of their parent, Agent
API receipts and the assignment to an experiment with their session, managed
subagents with calls.

### What the live switch still needs

The writer, its tables and the projection exist and no live path uses them.
Stage 6 connects them. It needs the following from the other tracks.

**From the ledger:** done. `sqlite::store` publishes large rows and decisions as
Objects and then commits through `Ledger::core` as `WriteClass::Stream`, which a
backup does not refuse. A session's unsaved changes are cut into commits of about
1 MiB. After Stage 7, `turn_with` with `CoreRows` lets the actor consume a
decision in the commit of its turn.

**From the queue rules** (`matrix/session-rules-queue`):

| Need | Why |
| --- | --- |
| The dispatch rule returns "arm this `cmid`, origin and block count" as an effect before the send, and "withdraw" when the send did not happen | `HubChange::Dispatch` has to be durable before the prompt leaves. Otherwise the echo after a crash shows the owner's prompt as unverified |
| An uncertain send is a state of its own that neither withdraws nor sends again | Withdraw would disown an echo that still comes; a second send is forbidden |
| Turn end, permission and worker stop as commands with the decision's `source` as identity, and a repeated command changes nothing | The Hub keeps its cursor in the main Store, so after a crash it can read one decision again |
| No decision starts more than one dispatch, and decisions read after a restart start none by themselves | A backlog in the inbox must not become a burst of prompts |
| `next_seq` and the log out of `Session` | The writer assigns the sequence |

**What the host connects:**

- `images::prepare` before each event, also one of the Controller, and then
  `keep_images`. After an error the event waits with its worker. It must not
  count towards the retry cap.
- `Store::read_ledger_images_with`, with `sqlite::images`. Until then a Store
  that has seen an import collects no image at all. A Controller from before
  this change does not know the Store's note and would delete images that only
  the ledger names, so the rollback floor has to exclude it.
- `Reading::Discarded` for an event that admission refuses, or that the retry cap
  gives up. The writer stores the reason, and a returned prompt still reaches the
  inbox.
- `held` and the decision `OutputHeld` in the interface, with a way to accept the
  gap (`accept_missing`). Nothing accepts it automatically.
- `import::copy` and `import::finish`, the latter under the advance gate. A new
  session goes through `finish` as well, before its first output: that commit is
  the record that the ledger keeps its transcript.

**Ledger format** `TRANSCRIPTS` means "transcripts are in the ledger". `finish` records it in
the commit that moves the first session, and `copy` and `finish` refuse until the
release lists it in `WRITES` and the host's floor covers it. The host allows a rollback
to every release that claims it. Such a release, with nothing moved yet:

- opens a moved session at start from the ledger and stores its new output there;
- reads pages, forks, search, exports, widgets and every other query of `events`
  from the ledger for such a session, or refuses it with an error, and never
  answers from the old rows;
- connects the image collector.

Both the running and the rollback release must read this format before the first
session moves.

**Condition for the first move:** the model audit gets the answer of
`Store::moved_turns_without_facts` (see "The daily model audit" under
"Notifications, route receipts and the model audit"). Without it nothing would
notice a turn of a moved session that lacks its cache facts. The calls track
builds the way there. Until it exists the audit says "unknown" once a session has
moved.

Every read goes through `Store::transcript` (`store/transcripts.rs`), which finds
out for each session where its rows are. A mark in the main Store, written before
the commit that moves a session, closes the old rows: without the ledger the
session is unavailable. [transcript-reads.md](transcript-reads.md) lists the
queries that still go to `events` directly. A release names the Providers that it
may move, now only `codex`. A session that uses or used `claude-code`,
`matrix-pi-anthropic` or `claude-deepseek` is refused by name, before anything is
written, also when a release lists them by mistake.

- Verified-by: `test:components/store/src/transcript/tests/import.rs::no_session_moves_before_older_releases_are_refused`
- Verified-by: `test:components/store/src/transcript/tests/reads.rs::a_moved_session_is_never_read_from_its_old_rows`
- Verified-by: `test:components/store/src/transcript/tests/reads.rs::a_failed_move_keeps_the_session_readable`
- Verified-by: `test:components/store/src/transcript/tests/lineage.rs::a_fork_of_a_moved_session_shows_the_same_beginning`
- Verified-by: `test:components/store/src/transcript/tests/reads.rs::a_session_that_used_an_anthropic_account_does_not_move`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/live_move.rs::sessions_on_anthropic_accounts_are_refused_by_name`
- Verified-by: `test:components/store/src/transcript/tests/rehearsal.rs::the_rehearsal_takes_codex_only_and_finds_no_difference`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start.rs::a_controller_start_finds_a_transcript_in_the_ledger`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/real_start.rs::a_controller_start_finds_a_transcript_that_came_back`
- Verified-by: `test:components/store/src/transcript/tests/purges.rs::a_crash_at_any_step_is_finished_by_the_next_pass`
- Verified-by: `test:components/store/src/transcript/tests/purges.rs::a_missing_session_without_a_purge_keeps_its_rows`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/broken.rs::a_session_that_a_restart_holds_again_can_be_given_up`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/broken.rs::a_session_that_the_ledger_lost_can_be_given_up`

The operating plan of the first moves and the known limits are in
[transcript-reads.md](transcript-reads.md#the-first-moves).

**Still open in this track:**

- Before any session moves: every Machine that runs moved sessions accepts
  `Frame::Replay` from the Controller (branch `matrix/machine-session-replay`).
  Without it a pause can last until the Machine connects again.
- The same Machines answer a request for a worker that they do not have with the
  session's current snapshot (same branch). Without that, a worker whose process
  dies during a pause keeps its session paused until the Machine connects again.
- A message whose save may have been stored, in a session of which the Store takes
  no more writes, stays "sending" until a restart.
- A fork that the main Store records without a hold in the ledger is not repaired:
  its beginning cannot be read, and a fork of it is refused.
- A Clear while the Controller does not know the worker of the session cannot name
  its epoch. After a restart only its native ID keeps such a worker out.
- A purged transcript stays in the ledger, with a warning at each pass, when the
  ledger does not hold the rows of one of its forks.
- No session moves with a Controller from before the pause (batch 18 and older):
  there a large replay can overrun the store queue, and the lost row holds the
  session.
- The Hub changes a status before the projection (refusal hold, clean recycle,
  lost sandbox). A replay has to give the same answer, so its inputs must be in
  the event or in stored state, not in the Hub's memory.
- A scheduled wakeup and a rejected command also have an effect outside the
  transcript, and have no inbox entry.
- Archived rows of deleted parents stay in the main Store, and forks read them
  there.

### Backup and restore

A backup takes `evals.sqlite`, the main Store, `home.sqlite3`, the CAS and then
the manifest. No session moves while it runs, so both databases agree on the
owner. The Workshop backup already includes the ledger and its referenced Objects.
Before Stage 6 switches, close the gaps listed in
`specs/changes/chg-zvd8v2-actor-abi-v1/spec.md` (size limits, checkpoints, copy
order, incomplete sets) and test one full restore.

After a restore, deleted sessions must not come back:

- The Controller keeps a list of deleted actor IDs beside `home-epoch.json`,
  outside the backup, and applies it at start.
- Machine journals hold plain session IDs
  (`components/machine/src/machine_broker/deletions.rs:34`). They are translated
  to full actor IDs. A plain ID would match nothing.
- Sessions on a remote Machine stay closed until that Machine has connected and
  told which of them it has deleted. This needs a new question in the Machine
  protocol, so Studio cannot answer it. There a session stays closed until the user
  opens it, and the Machine refuses an ID that is in its journal.

#### Recognising a restore

One component, `components/store/src/file_origin.rs`, for the main Store, the
ledger and later `auth.sqlite3`. Decided on 2026-12-23.

1. **The copy says that it is one.** The backup marks each finished copy with
   SQLite's `application_id` and one row with the snapshot ID and its time; the
   live file never (Columbus, `home-backup.py`). The start that opens a marked file
   records the restore and removes the mark in one transaction of that file,
   before anything else writes to it. This also finds a file that was put back alone
   and a backup of the start that is still running.
2. **A witness for other copies.** Each start counts up in the file, with a random
   ID, and writes the same to `file-witness.json` beside the ledger. No backup
   contains it. Another value, or no witness, means restored. The witness is
   written before the file and settled after it, so a crash between the two is no
   difference.
3. **The first start with this mechanism** is a case of its own. A file without a
   counter is accepted only if the witness has nothing about it, and if there is no
   witness at all only in a Home that has its `home-epoch.json` or is being set up.
   Every other file without a counter was restored.
4. **A new Home** opens after the main Store was observed, so its directory already
   has a witness. It counts as new only if nothing else is in the directory, the
   witness knows no ledger and the main Store was not restored. A main Store with a
   counter and no witness had a Home before; the missing floors are then refused.

`restored_since(file, epoch)` compares the last restore of the file with the epoch
the domain has dealt with, which the domain keeps in its own rows. It compares for
equality, because a restore can also bring an older epoch back. What could not be
observed counts as restored.

Automations use it for the ledger: after a restore all are paused until the owner
resumes them, waiting runs are settled as not run, and one notice says so. Two
limits are accepted: a start that cannot observe the ledger file pauses them every
time, and a push notice that was pending in the backup can go out again. For the
other domains it only records so far and is shown as `files` in the diagnostics of
the Home. How the ledger recovers does not change: that is still
decided by `home-epoch.json`.

The witness is a file of its own because the record in `home-epoch.json` refuses
unknown fields. With a new field in it, a rollback to an earlier release would not
start.

Not recognised: a copy without a mark that is put back before the next start, and a
copy from before this mechanism put back after the witness was lost as well. A main
Store in PostgreSQL and a Controller without a Home are not observed.

### Stages and tracks

Sizes: S is one change, M a few, L about ten, XL more. A stage may be developed
before its needs are met; only its switch waits.

| Stage | Result | First changes | Size | Switch needs |
| --- | --- | --- | --- | --- |
| **1. Ledger for volume** (`matrix/ledger-volume`) | Budget table met in the Rust host | Empty old Log rows and release Objects; "undeliverable" instead of abort; reads and CAS outside the lock, then lanes and Rust slots | L | `swarm-actor` |
| **2. Session rules** (`matrix/session-rules`) | Hub calls the crate; behavior the same | Crate, state type and dependency check; queue and dispatch rules; then the slices below | L | — |
| **3. Transcript reducer** (`matrix/transcript-reducer`) | Reducer with open parts and reload, no I/O | Move `EventReducer` to its own crate; save and load its state; test that a reload at any event gives the same rows | M | — |
| **4. Claude check** (`matrix/claude-safety`) | A command that passes or fails a Controller release for Claude | Record the baseline; compare launch fields and Studio desired set; compare commands sent to a fake Machine on start, handover and rollback | M | — |
| **5. Rollback floor** (Matrix and Columbus) | Activator refuses releases that cannot read the ledger | Declare the reader in `source.json`; add the floor; open the ledger in `--check-startup-admission`; return after repeated failed starts | M | 1 for the final format |
| **6. Transcript switch** | No output lost when the Controller is killed; not yet for Claude | Writer with `D` and inbox; Hub reads the inbox by cursor; sealing and copy of old rows; worker limit on Workshop and Attic | L | 1, 3, 4, 5, backup; the Stage 6 rows of the bridge for calls |
| **7. Library and sessions** | All sessions except Claude are actors | `library` with folders, places and draft documents; fence, move and return; provider by provider. Widgets, pinned documents and experiments move on their own | L | 2, 6; before the first session with calls, the Stage 7 rows of the bridge for calls, and recovery that [skips moved sessions](#recovery-skips-moved-sessions) |
| **8. Claude sessions** | Transcript and sessions of Claude are actors | Run the Claude check; move one idle session; move the rest | S | 7 with all other providers moved |
| **9. Calls and work** | Calls, notices, watches and tasks are actors | Move notices and watches; move tasks; move calls and workflows and remove `session_work` and the old locks | L | 8 |
| **10. Domains** | Each domain in the ledger | Swarm and automation first; then plugins, catalog with agents; preferences once Rust slots exist; then accounts, auth and Machines, Claude rows last | XL, in parts | 1, 4, 5; leases from 2; Claude rows need 8; preferences need Rust slots of 1 |
| **11. Close and delete** | Gone-test holds | Open the main Store read-only; delete Hub and old Store; delete migrations and PostgreSQL | M | 8, 9, 10 and all old rows copied |
| **12. Attic Home** | Attic works with Workshop down | Message link with numbering; account lease; client shows two Homes | L | 7 and accounts, auth, Machines, catalog, projects of 10; chg-24jrxg |
| **13. Worker limit on Studio** | Same worker everywhere | Only if still wanted. One release, nothing else in it | S | All others; comparison passed; own approval |

CI is not a domain any more. Fleet runs it, and its code is removed.

Three domains wait, although their tables are empty or small:

- **Workflow moves with calls in Stage 9.** The end of a workflow and the notice
  to its parent are one SQL transaction today, and the notice uses the delivery
  of call notices. Capacity and account checks share transactions with
  subagents and calls. Moving it earlier would
  need a bridge that Stage 9 deletes again. Clearing a transcript also updates
  workflow rows, in the transaction that clears every session, Claude's
  included. Account revocation counts them too. All five tables are empty and
  no session is offered workflows, so an earlier move would gain nothing.
- **Preferences wait for Rust slots.** The `principal` actor is a Rust slot, and
  the runtime loads only Packs so far. The Supervisor also reads preferences
  inside the Controller, so a Pack would put a workerd call on that path.

- **Experiments are moved by their own track.** A session is assigned to its
  experiment in the transaction that creates the session, and the native Claude
  login path uses that transaction too. So the move must leave session creation
  for Claude as it is. The safety stop is read together with the assignment.
- **The next worker release gives worker frames a context identity.** Today a
  Clear fences the worker epochs that the Controller has seen, and the native IDs
  it discarded. After a restart, a worker from before the Clear can still write
  frames without an ID into the new context until it reports its old native ID.
  A frame that names its context closes this. It changes the worker protocol, so
  it is not part of Stage 7 and is released with its own Claude boundary review.
  Until then the limit is documented in `src/core/runtime_epoch_fence.rs`.

**Claude and automations.** No plugin may declare an automation profile for
`claude-code` until all three hold, and a test checks its manifest:

1. Live: stopping a run withdraws its launch and prompt if they were certainly not
   written to the Machine. What may have been written is settled as uncertain.
2. Live: the first prompt of a run takes a turn. It starts at least one gap (15 s)
   after the run before it and after the last spaced start of a session, and
   waits while a session waits for its turn. A session never waits for a run.
   By design, a session may therefore start right after a run.
3. The coordinator of this change has looked at the declaration.

Until then a run for Claude fails before it gets a session.

**Automation and agents.** An automation revision copies the agent revision and
binding it was approved with, so the approval never depends on agent tables
that change later. One Controller lock covers an agent edit or archive and the
automations that use the agent. It is always taken before the Store, and never
held across a prompt or a network call. An agent edit first stages the pending
revisions, then commits the edit. If the Controller stops between the two, the
approved revision keeps running, the pending one cannot be approved, and the
next start or edit marks it "stage again" for the owner.
If an automation may do less than its agent, the narrower agent revision is
also saved as a private row in the agent tables, until agents move themselves.

Slices of Stage 2, each a separate change:

| Slice | From | About |
| --- | --- | --- |
| Queue, dispatch, turn end | `hub_queue`, `hub_in_flight`, `hub_dispatch_origin` | 4,500 lines |
| Drafts, timers, wakeup | `hub_queue/drafts`, `draft_transfers`, `hub_wakeup` | 1,900 |
| Status, crash, wrap-up | `runtime_reconciliation`, `runtime_epoch_fence`, `startup_failure`, `hub_wrap_up` | 2,700 |
| Configuration, Provider pins | `hub_config`, `hub_provider_pins` | 3,100 |
| Context, fork, lineage | `session_continuation`, `clear_conversation`, `session_fork`, `context_rollover` | 6,000 |
| Trash, parent, notices | Rules for one session from `session_trash`, `session_parent`, `hub_peer_notice`; leases | Part of 7,000 |

This works because most Hub methods already take the lock, change one `Session`
and send the results afterwards; `drain_decision` is already a pure function
(`src/core/hub_queue.rs:253`). Each slice also makes its writing calls async, so
that they can wait for a commit later. That replaces a separate stage to change
all callers. Existing tests stay and run against the Hub. No second rule set
exists, so no shadow comparison is needed. One check remains: at idle points the
Controller loads a session from its rows and compares it with memory. It proves
the import on live data before anything moves.

**At the same time now:** 1, 2, 3, 4, 5 and the empty domains of 10. **Then:** 6
beside the rest of 10. **Then:** 7, 8, 9, 11 in order. 12 runs beside 9 to 11.
Longest chain: 1, 6, 7, 8, 9, 11.

| Track | Owns these files |
| --- | --- |
| 1 | `components/store/src/actor_ledger/`, `components/server-runtime/src/actor_runtime/`, `home_admission_http/` |
| 2 | The session rules crate, `src/core.rs`, `src/core/` except `hub_events.rs` |
| 3, then 6 | The reducer crate, `components/store/src/persistence.rs`, `src/core/hub_events.rs`, `src/remote_runtime/highwaters.rs`, `src/worker.rs`, a new transcript module |
| 4 | The Claude check and its fixtures. It reads Machine code and does not change it |
| 5 | `startup_restore.rs` (startup check), release metadata in `flake.nix`; in Columbus `infra/machines/internal/matrixrelease/` |
| 10 | One domain directory each, with its Pack or crate |

Two tracks meet in few places. Stage 6 needs `next_seq` and the log out of
`Session`; track 2 does that as its first change. Track 1 owns the ledger schema,
and others ask it for tables.

### Deletion list

| Stage | Goes away |
| --- | --- |
| 6, 8 | `StoreWrite::AppendEvent`, acknowledgement before commit, history loading in `session_residency.rs` |
| 7, 8 | For moved sessions: `StoreWrite`, dispatch loop, scheduler, startup restore |
| 7 | `folder_tx_lock`, `draft_transfer_locks`, the SQL Trash transaction |
| 9 | `session_work` view, call and notice recovery loops |
| 10 | One reconciler and its tables per domain, `with_portable_account`, the Evals capture queue |
| 11 | `src/core.rs`, `src/core/` (48,300 lines with tests, less the extracted rules), the way back, main Store code, both migration trees, PostgreSQL support, the write inventory |

A test is deleted only when a crate or ledger test covers the same behavior.

**Gone-test.** `just verify` keeps these true after Stage 11:

1. `src/core.rs` and `src/core/` do not exist. No code names `Hub` or
   `StoreWrite`.
2. The Controller starts and passes its tests with no main Store file.
3. On Workshop no process opens the main Store for writing.
4. Only `HomeWriter` opens `home.sqlite3` for writing.
5. Every old transcript range is in the ledger or CAS, with equal count and
   digest, and no read uses the old tables. This is checked before anything is
   deleted.

### Living requirements that change

| Requirement | Change | Stage |
| --- | --- | --- |
| req-ab5304, req-ab5305, req-ab5309 | History limit, main Store in the backup order, "undeliverable" | 1, 6 |
| req-ab5307 | Ledger floor and return after failed starts | 5 |
| req-69cxxv, req-9z05jr | Residency replaced by committed state in memory | 7, 8 |
| req-6d2x7b, req-6d2x7e | Same promises, by operation instead of SQL transaction | 7 |
| req-e1000a, req-e1000b | Uncertain prompt is an effect outcome | 7 |
| req-6d2w4a to req-6d2w4h, req-v8rdhq, req-rs7tq2 | End with the main Store | 11 |

### Risks

| Risk | Proposed solution |
| --- | --- |
| The single writer is too slow under load | Measure in Stage 1 before anything depends on it. Fallback: the transcript in its own file, read through the same inbox |
| A rule in the Hub depends on two sessions or on lock order | Pass the other session's facts in as input. What cannot be passed stays in the Hub until `library` or `call` takes it |
| A Controller release changes Claude's tools or instructions by accident | The Claude check blocks the release |
| Many Controller restarts reach Claude through usage reads or renewals at start | The check counts commands at start. Combine switches into few releases |
| A write path is missed by the fence | Triggers in the database, not a list of callers |
| The state of a newer release is not readable after a rollback | One release reads before the next one writes; test with a file written by the newer one |
| Output fills the worker while the Controller is down | The worker pauses the provider at its limit. On Studio the present behavior stays |
| The Workshop disk is lost with the list of deleted sessions, and Studio cannot list its own | Copy the list to a second host on every purge. Until then restored Studio sessions are marked "restored, check before use" |
| Mixed ownership lasts long because of Claude | Stage 8 follows Stage 7 directly |

### Decisions for the owner

1. **PostgreSQL** support ends in Stage 11. The ledger is SQLite only and Workshop
   runs SQLite. Recommended: yes.
2. **The old main Store file** (2.9 GB) can be deleted after one restore from the
   new backup has worked. Deleting cannot be undone. Recommended: yes, then.

Decided on 26 December 2026:

- **Storage interface.** The Hub is removed first. Then the Store methods that the
  crates above it call are counted again, and the owner decides whether they get a
  storage interface. There is no new crate for it now.
- **Checks on rented machines.** They first run only independent work, such as the Mac
  checks and the build of the shell formatter to WASM. Their results are advisory and
  never replace the gate. [req-cp1a06](../../architecture/core-principles.md) goes to
  other projects only after it has worked for these two.

## Delta

### ADDED req-hs7a01: One owner writes a session at any time

The ledger records which side owns a session, with a generation. One ledger
commit decides a move, and after a crash the ledger alone decides the owner.
While a session moves, the main Store refuses every write to its rows. A session
moves only when no turn runs and no effect is open. No accepted command is lost
or done twice, in either direction.

- Verified-by: manual:Stop the Controller after each step of a move in both directions. Check that one side accepts a command and that queue, drafts and receipts are equal.

### ADDED req-hs7a02: Agent output is stored before it is acknowledged

Core acknowledges Machine output only after its rows, its position and its inbox
entry are committed together. Raw deltas are never written to SQLite. An open
block is saved at most once per second. The owner of the session handles inbox
entries in order and once. Acknowledging never blocks other sessions.

- Verified-by: manual:Kill the Controller at each step between receive and acknowledge. Check that every row appears once and that the turn end is handled once.

### ADDED req-hs7a03: An uncertain prompt is never sent again by Matrix

A prompt is one effect with a stable ID. A refusal before sending returns it to
the queue with a reason. A possible send without a receipt is shown as unknown
and waits for the user. After a revocation has been confirmed, no send with the
old account generation can start.

- Verified-by: manual:Cut the Machine link before the send, after it and before the receipt, and revoke the account at the same points. Check that no second prompt and no late prompt is sent.

### ADDED req-hs7a04: Work across sessions has one deciding commit

An operation and its member list are stored before any member is asked. One
commit decides it. A refusal, a deleted member or the deadline aborts it and
changes nothing. New work and Trash for a session are ordered by that session,
so they never both succeed. No client sees a partial result.

- Verified-by: manual:Trash a folder with nested sessions while one starts a task and another is deleted. Stop the Controller after each message. Check that all moved or none did and that no reservation stays.

### ADDED req-hs7a05: Every release that can run understands the ledger

The host refuses to activate, or roll back to, a Controller release below the
ledger's reader floor. The Controller uses a new kind of ledger data only when
the floor covers it. A rollback to any release above the floor keeps all sessions
usable without an export.

- Verified-by: manual:On a copy of a Home with moved sessions, activate the oldest release above the floor and one below it. Check that the first serves every session and the second is refused.

### ADDED req-hs7a06: The migration does not change what Claude can observe

No migration stage deploys to a Machine that runs Claude. For an equal session,
the binary, arguments, environment, unit, instructions, tool schema, credentials
and egress of a Claude launch stay equal. No start, move or rollback sends a
Claude prompt, probe or poll that the release before would not have sent. The
limits per Claude account do not rise. Claude sessions and accounts move after
all other providers. No test uses a live Claude account. A Controller release of
this migration is refused if the check fails.

- Verified-by: manual:Run the Claude check of Stage 4 on every release. Compare launch fields, the Studio desired set and all commands sent to a fake Machine at start, handover and rollback with the accepted release.

### ADDED req-hs7a07: The legacy server stays gone

After Stage 11 the gone-test holds. The repository check refuses a new writer
outside the ledger.

- Verified-by: manual:Run the gone-test on a clean checkout and on Workshop.

### ADDED req-hs7a08: Every durable item has a named target

Each table, settings key, data file, shared in-memory coordinator and background
loop of the Controller has a row in the inventory with its target. The check
reads the code registries. A new item without a row fails it.

- Verified-by: manual:Add a table, a settings key, a data file and a shared static in a scratch branch. Check that each one fails the inventory check.

### ADDED req-hs7a09: A restore does not bring deleted sessions back

After a restore, all sessions that were deleted since the backup stay deleted.
Deletions are matched by full actor ID. Sessions of a remote Machine are not
opened before that Machine's deletions are known or enforced by the Machine.

- Verified-by: manual:Delete sessions on a local and a remote Machine, restore an older backup and check that neither returns, with the remote Machine first offline.

## Verification

- Verified-by: manual:Restore the full Workshop backup set to an empty Home before Stage 6 and compare counts and digests.
- Verified-by: manual:Before Stage 7, load every session from its rows at idle and compare it with memory. Require no difference.
