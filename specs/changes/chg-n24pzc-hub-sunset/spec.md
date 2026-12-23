# Run Matrix on actors and retire the legacy Hub

## Context

**What "sunset" means here.** The legacy Hub (`src/core.rs`, `src/core/hub*.rs`
and its in-memory state) and all direct writes to the main Store go away.
Rust Core keeps the ledger, effects, resources, auth, the HTTP and WebSocket
edge and the Machine connections, as chg-zvd8v2 says. Everything else is an
actor, or an effect or a projection of one.

**Rules for the work.** Go fast and in parallel. A short interruption, such as
a Controller restart, is fine. A full outage is not. Wait only where the wait
protects data or accounts. The migration must never raise the risk of a Claude
account ban; that rule wins over speed (see [Claude accounts](#claude-accounts)).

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

Matrix runs Claude Code only on OVH. What Anthropic can see must not change
because of this migration. "Claude" means every session, account and Plugin of
the Anthropic vendor, including `matrix-pi-anthropic`.

| Rule | How it is kept |
| --- | --- |
| Machine host, worker, Claude Plugin, launch and egress on OVH stay byte for byte the same | No stage deploys to OVH. The desired component and Plugin set for OVH is compared before and after each Controller release and must be equal, because a published automatic component reaches a connected Machine by itself (`docs/machine-component-convergence.md`) |
| Binary, arguments, environment, unit, instructions and tool schema stay the same | The Controller also supplies instructions and the MCP tool list. The check compares all fields of `PassthroughBaseline` (`components/machine/src/passthrough_policy/equivalence.rs`) for a Claude launch built by the old and the new Controller |
| Credentials stay where they are | The credential vault files are not moved or rewritten. No login, refresh or renewal is part of any stage |
| No uncertain Claude prompt is sent again | It ends as "unknown" and waits for the user |
| No new automatic traffic | No new prompt, probe, poll or keepalive. A handover, start or rollback sends nothing by itself and wakes no worker. The check starts old and new Controller against a fake Claude Machine with the same data and compares every command it receives; the new one may not send more |
| No higher concurrency per account | All current limits stay. The effect scheduler sends Claude prompts one at a time per account, in queue order, and never runs more turns per account than the recorded peak of today |
| Quota limits do not get looser | A limit on a Claude account keeps holding the whole account. Holds per model group (`quota-hold-enforce`) are only for Antigravity |
| Claude moves last | Transcript, sessions and account rows of Claude move only after every other provider has moved and works |
| Tests never use a live Claude account | Fakes, recordings or other providers only |

If a change on OVH is truly needed, it goes last and alone, after a passed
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
| `doc:<id>`, `project:<id>`, `principal:<user>` | Widget bodies; project defaults; preferences | Rust |
| `catalog`, `plugin:<id>`, `agent:<id>`, `signal` | Models, routes, installs, agent definitions, incidents | Rust |
| `quota:<account>`, `swarm:<id>`, `workflow:<id>`, `automation:<id>`, `experiment:<id>` | Policy and orchestration at a low rate | TypeScript Pack |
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
- Only the Controller gives commands. The HTTP turn endpoint reaches Packs only.
- Effects run through the same handlers and rules as those of a Pack. A prompt
  is Class 3, goes out once and spaced, and passes the account gates.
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

Sessions therefore do not depend on workerd. Stop works in Core: it fences the
worker generation, stops the process and then tells the actor.

### Transcript and live output

Live numbers from Hawk, seven days to 2026-12-22, counted per minute:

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
is off by default, and it is released only to Hawk and Falcon. OVH keeps its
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

**Moving a draft.** The source hides the row and stops its timer. The target
stores a hidden copy or refuses. The source then gives the row away in one
commit; this is the decision. The target shows it and starts the timer with a
new generation. A refusal, a deleted target or the deadline returns the row to
the source. The two copies are never visible or due at the same time.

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
Actor IDs carry the Home. An account belongs to one Home. Another Home may use it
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

| Situation | Way back |
| --- | --- |
| A candidate does not start or is not healthy | The activator returns to the previous release, which knows the ledger. No person needed; exists today |
| A release fails later and restarts again and again | New in Stage 5: after five failed starts the host returns once to the last accepted release above the floor |
| One session makes the rules fail | That session stops with a clear error, Stop still works, others go on. Its last good states are kept for 72 hours |
| Something is wrong with the actor path for a group | Its sessions go back to the Hub (below). No release change |
| Both releases fail | A person selects a repair release, as today |
| The ledger is damaged | Restore from backup, as for the main Store today |

**Format numbers.** A reader of format N reads every format up to N, so a number
is used once. Take the next free one, here and in `ledger_format.rs`, before
writing code. Only 2 is in use.

| Format | Constant | What is in the ledger | Owner |
| --- | --- | --- | --- |
| 1 | None | Nothing. Claimed by early releases; stays unused | |
| 2 | `PREFERENCES` | Preferences of all owners | Preferences track |
| 3 | `TRANSCRIPTS` | Transcripts | Transcript track |
| 4 | `NOTIFICATIONS` | Deliveries of notifications | Notifications track |
| 5 | `LIBRARY_ORDERS` | Order of the sidebar and of sessions | Library track |
| 6 | Reserved | Folders, places and Trash | Library track |
| 7 | `CATALOG` | Agents, what they may use, and routes | Catalog track |
| 8 | `ACKNOWLEDGEMENTS` | What users have seen of their sessions' tasks | Leftover domains |
| 9 | `INCIDENTS` | Incidents | Leftover domains |

**What is lost:** from the first floor on, no release from before the ledger can
run on this data. That is the exact point after which going back that far needs
an export. No such export is built. The way back to the Hub ends when Stage 11
deletes the Hub.

### Moving a session

The ledger records `(session, owner, generation)`. No record means Hub. A
session can move when no turn runs and no effect is open. Queue and drafts move
with it. A running turn never moves; the session moves right after it.

1. The Hub holds new commands and empties its write queue. A fence row for the
   session goes into the main Store. Triggers on all tables that move with a
   session refuse every write while the fence exists, whoever writes. The same
   transaction checks again that the session is idle.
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
Hawk before Falcon, one provider after the other. Sessions of the Anthropic
vendor, including `matrix-pi-anthropic`, move last, in Stage 8, after every other
provider has moved and works. The same rules apply to them, and three more:

- One idle session moves first, and the Claude check compares every command that
  its Machine receives. The move itself must send none.
- No Claude worker is stopped, restarted or prompted to make it idle or to learn
  `H`. If the broker on OVH does not meet the first condition, its sessions wait;
  the broker is not updated for this.
- The worker on OVH keeps its output without a limit until it is acknowledged.
  Its acknowledgement now waits for the commit, so the switch alarms when `D`
  stays behind for more than a minute.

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
export is built. The transcripts have a format of their own, 3. Reader 1 and 2 are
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
- Verified-by: `test:components/store/src/store/preferences/source.rs::only_these_files_name_the_preference_tables`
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

Status: switch A is built and does not run yet. B is a design.

`library` is one Rust actor for the Home. It moves in two switches, and both
come before the first session becomes an actor.

| Switch | Moves | Needs | Format |
| --- | --- | --- | --- |
| **A. Orders** | The mixed sidebar order (`workspace_item_order`) and the session order (`sessions.position`) | Nothing else | 5 |
| **B. Folders and Trash** | Folders, places, draft documents, Trash operations and their receipts | The Hub as a member that can reserve (below) | 6 |

The formats are the next free numbers when the code lands: 3 is transcripts and
4 is notifications.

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

**Live sizes** (Hawk, 2026-12-22, one owner).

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
folders with defaults can be too. So the state holds only a write counter and
the open operation. Everything else is Core rows, written by the actor's own
turn: `core_library_orders` (one row per list), `_folders`, `_places` (one per
session, with its Trash time), `_documents` with history and Trash data, `_operations`, `_members`
and `_receipts`. The folder rules are already one type without I/O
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
| Permanent deletion | `purge:<item>:<exact Trash time>` |
| Draft document change, transfer, restore | The client's `operation_id` with its request hash. All 172 receipts move |
| Agent archive or replacement | The operation ID of the replacement |

Today the seen mutation IDs of folders are in memory only. In the ledger a
repeat after a restart gets the first answer.

**Members in the Hub.** While a session is still in the main Store, the Hub
answers for it, for all members of one operation at once:

1. *Record.* The Hub works out the member list with today's rules (owner,
   cascade, project binding, exclusions) and passes it in. `library` checks the
   folder part and stores the operation with its deadline.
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
leaves the marks behind the ledger. After a restore the start therefore corrects
the marks from `_places`.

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
| Order of folder removal and pinned documents | The operation is recorded, the pins are cleared, then it is decided |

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
behind. So steps 2 and 3 run in a task of their own that a dropped request does
not stop. The question for the receipt also takes the row lock that the agent
transaction takes first, and so waits for one that still runs, also after a lost
connection or a restart. Until the answer is there the operation stays open.

A replacement does not raise `folder_revision`, and this stays so. A repeated
step 3 therefore recognizes its own work by `default_agent_id` and
`_agent_epoch`, not by the revision.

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

These tests do not exist yet; they come with the folders in `library`:

- An operation ID that comes back with another digest gets `agent_conflict`, before
  and after the first one has ended, and changes no folder.
- After a second try with a new agent ID the folders name the agent of the receipt.
- A request dropped while the agent transaction is held open, which then commits:
  the operation stays open until then, and the folders get the new agent. If the
  transaction rolls back, the operation ends and no folder changes.
- A kill after each of the three steps, and between the commit of the agent and
  step 3: after the start, agent and folders agree.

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
both directions: at start, the draft row or its fixed `cmid` in the session
tells if the transfer happened. `library` then shows or removes the document.
The two copies are never visible together.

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
and digest, and marks the format. That commit decides. `position` and
`folder_id` are columns of `sessions`, which stays open. One function writes
each of them, and it refuses when the mark is set. A test names the files that
may contain such SQL.

**Claude.** Both orders and the places name Claude sessions, so the whole list
moves at once. Nothing of the session itself moves: no transcript, prompt,
queue, launch or account. Neither move sends anything to a Machine. Trash of a
Claude session sends the same single stop to its idle worker as today.

- Verified-by: `test:components/store/src/store/library.rs::only_these_files_name_the_stored_orders`
- Verified-by: `test:components/server-runtime/src/server/library/tests.rs::both_places_give_the_same_sidebar_over_random_changes_and_restarts`
- Verified-by: `test:components/server-runtime/src/server/library/tests.rs::nothing_moves_before_older_releases_are_refused`
- Verified-by: `test:components/server-runtime/src/server/library/tests.rs::a_killed_move_leaves_the_orders_in_exactly_one_place`
- Verified-by: `test:components/server-runtime/src/server/library/tests.rs::a_failed_move_can_be_repeated`
- Verified-by: `test:components/server-runtime/src/server/library/tests.rs::an_unreadable_order_is_neither_guessed_nor_replaced`
- Verified-by: `test:components/server-runtime/src/server/library/tests.rs::a_library_that_hangs_or_fails_holds_up_no_other_write`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/library.rs::moving_and_reordering_the_sidebar_sends_a_machine_nothing`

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
retention. The move needs format 4, `NOTIFICATIONS`. 3 is for the transcripts, so
`READER` rises to 4 only after their reader has landed. An older release would not
send what the ledger holds, therefore the host has to refuse it.

- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::a_push_is_repeated_until_it_is_accepted`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::what_was_seen_or_removed_meanwhile_is_not_pushed_again`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::a_push_cut_off_by_a_restart_is_repeated_under_its_topic`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::an_occurrence_taken_twice_is_pushed_once`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::the_switch_moves_pending_deliveries_with_their_attempts_once`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::nothing_moves_without_the_floor`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::without_its_ledger_a_moved_store_delivers_nothing`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::a_refused_move_does_not_stop_delivery`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::late_expired_and_repeated_pushes_are_counted`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::a_replay_is_delivered_alike_in_both_places`

#### Switching notification deliveries

The code is in place and does nothing until a release writes format 4.

1. **Reader.** A release with `READER` of at least 4, and `WRITES` without 4. It
   may come only after the transcript reader, because a reader of 4 has to read 3
   as well. It must be accepted, and so must the release the host would fall back
   to. Otherwise the host does not raise its floor and step 2 changes nothing.
2. **Writer.** The next release adds `NOTIFICATIONS` to `WRITES` and sets
   `writer` to 4 in `ledger_format.json`. If transcripts are not switched on yet,
   3 stays out of `WRITES`; the number 4 only says what a reader must know. The
   activation raises the floor to 4 before it starts the release, so the first
   start moves the deliveries, before the first pass.

A move that fails is logged and leaves delivery in the main Store. The next start
tries again. The move compares what the ledger holds with what it read, in the
same commit.

**Before and after:**

| Check | Expected |
| --- | --- |
| `…_notification_place` | 1 before, 2 after. 0 means that nothing is delivered; the log says why |
| `core_notifications_moved.deliveries` | The pending rows of `notification_deliveries` just before the restart. Usually 0 or a few |
| `…_notification_overdue_seconds` | Near 0. Above 300 there is also a warning in the log |

**A lost push** shows as `overdue_seconds` while it waits, for example when a push
never reports, and as `expired_total` when its time ended first. `failed_total` is
a refusal, as before. **A double push** shows as `repeated_total`: the first try
ended without a report, so the device may have had it. The repeat has the same
topic and tag and replaces the banner. Any other double would have to pass the
primary key of an occurrence and device.

**The way back.** Any release that reads 4 keeps delivering from the ledger, also
with `WRITES` without 4. `notifications.delivery = false` stops all pushes at
once and keeps them pending. There is no move back into the main Store: a
waiting push is worth an hour at most. The main Store keeps a note,
`notification_ledger:in_use`. A start that cannot open the ledger then delivers
nothing instead of sending the old rows again.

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

- **Format 8**, `ACKNOWLEDGEMENTS`. A release that does not know it would report
  seen failures as new and push them again, so the host has to refuse it. Built, and neither read nor written by a release yet:
  `READER` and `WRITES` are unchanged.
- **The move** happens at a start, before the first request: read, note
  `acknowledgement_ledger:in_use` in the main Store, then copy, compare and mark
  in one ledger commit. That commit decides. A failed move leaves them in the main
  Store until the next start.
- **Without the ledger** a moved Store answers neither yes nor no. An
  acknowledgement gets 503 and no push is sent, instead of an old answer.
- **With the session.** The foreign key removed them when a deleted session was
  purged. Now each purge and each start removes those whose session is gone from
  `sessions`. When `sessions` moves, this question has to move with it.

- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::acknowledgements_answer_alike_in_the_ledger`
- Verified-by: `test:components/server-runtime/src/server/notifications_delivery_tests.rs::what_was_seen_stays_seen_when_acknowledgements_move`

### Moving incidents

`runtime_incidents` becomes `core_signal_incidents`. The Store's methods stay and
answer from either place. Core writes them, without an actor: the readers are the
overview, the digest, the performance query, the diagnostic log and Evals, and
none of them acts. The push about a crash comes from the event itself, not from
the row. The triage is in the digest's own file.

- **Format 9**, `INCIDENTS`. An older release would show old incidents as if they
  were all. Built, and neither read nor written by a release yet.
- **The move** is one ledger commit at a start, before the first request, with
  the same steps as the acknowledgements (`store/ledger_place.rs`). It takes 7,700
  rows with 2.5 MB of detail. It refuses PostgreSQL, which ends in Stage 11.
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
- **One writer needs the row.** A broken usage event of a Machine is stored whole as
  an incident, and only then acknowledged, after which the Machine deletes it. The
  incident is the only copy. So this write still fails with the ledger, and the
  usage of that producer waits on the Machine.
- **Nothing is ever deleted**, as before. A retention is still to be decided.

- Verified-by: `test:components/store/src/store/runtime_incidents/tests.rs::the_ledger_answers_like_the_main_store`
- Verified-by: `test:components/store/src/store/runtime_incidents/tests.rs::the_move_keeps_every_incident_and_happens_once`
- Verified-by: `test:components/store/src/store/runtime_incidents/tests.rs::a_failing_ledger_costs_only_the_incident`
- Verified-by: `test:components/store/src/store/runtime_incidents/tests.rs::a_ledger_that_hangs_holds_up_nobody_for_long`
- Verified-by: `test:components/server-runtime/src/server/persistence_tests.rs::transcripts_are_stored_while_the_home_of_incidents_is_missing`
- Verified-by: `test:components/server-runtime/src/server/machine_events/usage_batch/tests.rs::broken_usage_waits_on_the_machine_until_its_incident_is_stored`

### Moving widgets and pinned documents

Design only. They look alike and are not: a widget belongs to a transcript, a
pinned document to a user.

**Widgets go with their session.** Rows of 2026-12-23: 12 widgets with 18 kB, 4
clears, no interactions and no HTML versions.

| What ties them to the session | Where |
| --- | --- |
| Clear bumps the generation and tombstones the widgets in its own transaction | `session_widgets.rs::clear_transcript_projections_*` |
| A widget write is refused if the transcript was cleared after its admission | `session_widgets/order.rs` |
| A click becomes a prompt; its row says whether that prompt was delivered | `session_widgets/interactions.rs`, `managed_calls/notice_delivery.rs` |
| Background commands and worker tasks read the generation | `background_commands/queries.rs`, `worker_tasks.rs` |

A move on its own would split Clear over two databases, and could deliver a
decision of a cleared widget as a prompt. So the generation and the index of
widgets are state of `session:<id>`, and Clear stays one commit. The documents and
the interactions are rows of that commit, HTML versions are Objects. The
`doc:<id>` actor is not needed for them.

**Pinned documents go to `principal:<user>`.** 46 documents, 60 snapshots with
1.8 MB, the largest 181 kB. Their rules are per user: at most 32 MB of referenced
snapshots, at most 24 active pins per session, and a snapshot goes when no pin
names it. Every write already takes a lock on the owner.

- Rows `core_pins_documents`; each snapshot, up to 4 MB, is an Object that its
  document holds. The Object goes with its last holder, which replaces
  `gc_snapshots_tx`.
- Three questions reach outside: the message a pin points to (`events`, by
  `Store::transcript`), whether the origin session was deleted (`sessions`), and
  the sidebar folder (`library`).
- Two foreign transactions change pins today: the purge of sessions
  (`purge_session_pins_*`) and the removal of a folder. The purge becomes a command
  after the deletion, repeated at each start, as for acknowledgements. The folder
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
6. Widgets: into the rules of `session`, and into its import. This is part of
   Stage 7 and 8, not a move of its own. **No Claude session before Stage 8.**

Slice 3 waits for the transcript reader (slice 1). Slice 6 waits for the
session actor. Agents present documents and widgets by tools, and a click sends
a prompt, so slice 6 also needs the comparison of what Claude observes.

### Artifacts and cache facts

Who should own what is left. A proposal; nothing is built.

| Data | Owner | Why, and what it takes |
| --- | --- | --- |
| `artifacts/`, 2,400 files with 467 MB | The CAS. Each reference is held by the row that names it: transcript, managed call, widget, archived lineage | Today a sweep reads every payload to find what is still named. With holders the sweep ends. Three steps: new images go to the CAS while `/api/artifacts/<name>` reads both places; the import of each domain takes its images along; the directory goes with the last domain. The name is a hash of the content, so URLs in old transcripts stay valid. Owner of the first step: the transcript track, which writes nearly all of them |
| `turn_cache_facts` | Evals, projected from the transcript | As in `transcript-reads.md` |
| `turn_cache_backfill_state`, 1 row | Nobody. It ends | The cursor of the projection replaces it. Not imported: a new projection starts from the beginning |
| `session_cache_events`, 74,000 rows with 49 MB, 30 days | Evals | Observations of requests, in no transaction with anything else. They already pass through a queue that may drop them, and no decision reads them. So they belong in `evals.sqlite`, not in the Home ledger, where they would be its largest table after the transcripts. The report for the cache heartbeat reads them there. Rows of the last 30 days are copied once |

`next_session_number` looks for used session numbers in both `turn_cache_facts`
and `session_cache_events`. It has to stop, or ask Evals, before they leave.

Moving `session_cache_events` needs no ledger format. An older release would
see a gap in the heartbeat report until the rows it writes itself fill it.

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

No actor is written yet. The old answers are recorded, and the rules and most
reads outside a change are in one place each. The tables named "catalog" are four things.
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

`Store` keeps its interface and gets one source: main tables, ledger, or
**lost**. Reads use the ledger's read-only connections, which work before the
Home opens. A moved catalog that cannot be read is an error for every reader. It
never falls back to old rows, to defaults or to "no policy".

**Creating a session** spans two databases while sessions are in the main Store.
Today the lock on the Agent's head keeps it current until the intent is stored. A
barrier of the process replaces it: a creation holds it shared from the
catalog read to the commit of the intent, a catalog write holds it alone. It is
never held across a prompt, a network call or a Machine call. Pins are immutable,
so only "is this still the head" and "is it archived" need it. After Stage 8 the
session's own command carries the pins and the barrier goes away.

**Defaults** stay in `settings`. Their shadow profile is derived, and none exists
today. After the move the reader computes it, and a difference is refused as now.

**The seeds at start** (`index_catalog`, `index_agent_resources`) insert missing
rows with fixed IDs. After the move the actor does it, with the same IDs.

**The move** follows preferences: a mark closes the tables, all rows are read,
one ledger commit stores and compares them and records counts and a digest, and
that commit decides. It can be repeated until then. The old rows stay. It needs a
new ledger format, and the rollback floor must first refuse releases that cannot
read it. A person starts it; no release or restart does.

**Order.**

1. Done: `store/agents/sequence.rs` runs random changes, with errors and damaged
   rows, and compares all answers, rows and policy snapshots by digest. A test
   names the files with such SQL.
2. Done: `agents/rules.rs`, `policy_profiles/rules.rs` and `agents/source.rs`.
   Behavior the same, no move. Not in the source yet: reads that join other
   tables (supply, admission shadow, session agents, the target of a binding,
   Portolan baseline, Store copy).
3. Build actor, rows and import, not connected. `agents` belongs to this track.
4. Add the barrier. Run both sources side by side in tests.
5. Move, on request, after Claude sessions (Stage 8). Supply follows accounts.

**What proves that Claude sees the same.** `claude_safety_tests/launch.rs::a_claude_launch_from_the_catalog_is_unchanged`
records one launch from an Agent of the catalog: definition, resources, policy
snapshot with its digest, and the `StartSession` that a fake Machine gets.
`a_claude_launch_with_a_skill_and_a_server_is_unchanged` does the same with a
Skill and an MCP server, and records the tools that the Machine is asked for.
`store/agents/sequence/adoption.rs` shows when the approval for a wider pin is
asked, and that a refused adoption or replacement writes nothing. Step 3 adds the
comparison of both sources:

- `agents/policy/parity.rs::a_claude_launch_is_byte_identical_from_both_catalogs`:
  random Agents, profiles, Skills, bindings and routes. Compares the bytes of the
  frozen snapshot, its digest, the `StartSession` that a fake Machine gets, the
  MCP server and tool list, and the help and status of the session.
- `agents/policy/parity.rs::each_check_decides_the_same_from_both_catalogs`: the
  same admission or the same refusal code for a queued prompt, launch, recovery,
  handoff and call.
- `agents/policy/parity.rs::an_unreadable_catalog_refuses_and_sends_nothing`: no
  prompt reaches the fake Machine, and the refused prompt is not sent later by
  itself.

`just claude-boundary-check` stays unchanged, because no worker, launch or Plugin
source is touched.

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

**Ledger format 3** means "transcripts are in the ledger". `finish` records it in
the commit that moves the first session, and `copy` and `finish` refuse until the
release lists 3 in `WRITES` and the host's floor is 3. `READER` stays 2 until a
release can serve a moved session completely, because the host allows a rollback
to every release that claims it. That release, with nothing moved yet:

- opens a moved session at start from the ledger and stores its new output there;
- reads pages, forks, search, exports, widgets and every other query of `events`
  from the ledger for such a session, or refuses it with an error, and never
  answers from the old rows;
- connects the image collector.

Both the running and the rollback release must read format 3 before the first
session moves.

Every read goes through `Store::transcript` (`store/transcripts.rs`), which finds
out for each session where its rows are. A mark in the main Store, written before
the commit that moves a session, closes the old rows: without the ledger the
session is unavailable. [transcript-reads.md](transcript-reads.md) lists the
queries that still go to `events` directly. A session that uses or used
`claude-code` does not move in this release; `copy` and `finish` refuse it.

- Verified-by: `test:components/store/src/transcript/tests/import.rs::no_session_moves_before_older_releases_are_refused`
- Verified-by: `test:components/store/src/transcript/tests/reads.rs::a_moved_session_is_never_read_from_its_old_rows`
- Verified-by: `test:components/store/src/transcript/tests/reads.rs::a_failed_move_keeps_the_session_readable`
- Verified-by: `test:components/store/src/transcript/tests/reads.rs::a_session_that_used_claude_code_does_not_move`

**Still open in this track:**

- The Hub changes a status before the projection (refusal hold, clean recycle,
  lost sandbox). A replay has to give the same answer, so its inputs must be in
  the event or in stored state, not in the Hub's memory.
- A scheduled wakeup and a rejected command also have an effect outside the
  transcript, and have no inbox entry.
- The way back from the ledger to the main Store.
- Archived rows of deleted parents stay in the main Store, and forks read them
  there.

### Backup and restore

A backup takes `evals.sqlite`, the main Store, `home.sqlite3`, the CAS and then
the manifest. No session moves while it runs, so both databases agree on the
owner. The Hawk backup already includes the ledger and its referenced Objects.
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
  protocol, so OVH cannot answer it. There a session stays closed until the user
  opens it, and the Machine refuses an ID that is in its journal.

### Stages and tracks

Sizes: S is one change, M a few, L about ten, XL more. A stage may be developed
before its needs are met; only its switch waits.

| Stage | Result | First changes | Size | Switch needs |
| --- | --- | --- | --- | --- |
| **1. Ledger for volume** (`matrix/ledger-volume`) | Budget table met in the Rust host | Empty old Log rows and release Objects; "undeliverable" instead of abort; reads and CAS outside the lock, then lanes and Rust slots | L | `swarm-actor` |
| **2. Session rules** (`matrix/session-rules`) | Hub calls the crate; behavior the same | Crate, state type and dependency check; queue and dispatch rules; then the slices below | L | — |
| **3. Transcript reducer** (`matrix/transcript-reducer`) | Reducer with open parts and reload, no I/O | Move `EventReducer` to its own crate; save and load its state; test that a reload at any event gives the same rows | M | — |
| **4. Claude check** (`matrix/claude-safety`) | A command that passes or fails a Controller release for Claude | Record the baseline; compare launch fields and OVH desired set; compare commands sent to a fake Machine on start, handover and rollback | M | — |
| **5. Rollback floor** (Matrix and Columbus) | Activator refuses releases that cannot read the ledger | Declare the reader in `source.json`; add the floor; open the ledger in `--check-startup-admission`; return after repeated failed starts | M | 1 for the final format |
| **6. Transcript switch** | No output lost when the Controller is killed; not yet for Claude | Writer with `D` and inbox; Hub reads the inbox by cursor; sealing and copy of old rows; worker limit on Hawk and Falcon | L | 1, 3, 4, 5, backup |
| **7. Library and sessions** | All sessions except Claude are actors | `library` with folders, places and draft documents; fence, move and return; provider by provider; experiments move with them | L | 2, 6 |
| **8. Claude sessions** | Transcript and sessions of Claude are actors | Run the Claude check; move one idle session; move the rest and their experiment assignments | S | 7 with all other providers moved |
| **9. Calls and work** | Calls, notices, watches and tasks are actors | Move notices and watches; move tasks; move calls and workflows and remove `session_work` and the old locks | L | 8 |
| **10. Domains** | Each domain in the ledger | Swarm and automation first; then plugins, catalog with agents; preferences once Rust slots exist; then accounts, auth and Machines, Claude rows last | XL, in parts | 1, 4, 5; leases from 2; Claude rows need 8; preferences need Rust slots of 1 |
| **11. Close and delete** | Gone-test holds | Open the main Store read-only; delete Hub and old Store; delete migrations and PostgreSQL | M | 8, 9, 10 and all old rows copied |
| **12. Falcon Home** | Falcon works with Hawk down | Message link with numbering; account lease; client shows two Homes | L | 7 and accounts, auth, Machines, catalog, projects of 10; chg-24jrxg |
| **13. Worker limit on OVH** | Same worker everywhere | Only if still wanted. One release, nothing else in it | S | All others; comparison passed; own approval |

CI is not a domain any more. Fleet runs it, and its code is removed.

Three domains wait, although their tables are empty or small:

- **Workflow moves with calls in Stage 9.** The end of a workflow and the notice
  to its parent are one SQL transaction today, and the notice uses the delivery
  of call notices. Capacity and account checks share transactions with
  subagents and calls, and large bodies need Objects. Moving it earlier would
  need a bridge that Stage 9 deletes again. Clearing a transcript also updates
  workflow rows, in the transaction that clears every session, Claude's
  included. Account revocation counts them too. All five tables are empty and
  no session is offered workflows, so an earlier move would gain nothing.
- **Preferences wait for Rust slots.** The `principal` actor is a Rust slot, and
  the runtime loads only Packs so far. The Supervisor also reads preferences
  inside the Controller, so a Pack would put a workerd call on that path.

- **Experiments move with the sessions in Stages 7 and 8.** A session is assigned
  to its experiment inside the transaction that creates the session, and the
  native Claude login path uses that transaction too. The assignment refers to
  the experiment row, and the safety stop is read together with the assignment.
  Moving experiments earlier would change session creation for Claude before
  Claude sessions move.
- **Stage 7 gives worker frames a context identity.** Today a Clear fences the
  worker epochs that the Controller has seen, and the native IDs it discarded.
  After a restart, a worker from before the Clear can still write frames without
  an ID into the new context until it reports its old native ID. The session
  actor closes this: a frame names the context it belongs to, and the actor
  refuses one from another context. This changes the worker protocol, so it is
  released with its own Claude boundary review. Until then the limit is
  documented in `src/core/runtime_epoch_fence.rs`.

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
3. On Hawk no process opens the main Store for writing.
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
| Output fills the worker while the Controller is down | The worker pauses the provider at its limit. On OVH the present behavior stays |
| The Hawk disk is lost with the list of deleted sessions, and OVH cannot list its own | Copy the list to a second host on every purge. Until then restored OVH sessions are marked "restored, check before use" |
| Mixed ownership lasts long because of Claude | Stage 8 follows Stage 7 directly |

### Decisions for the owner

1. **PostgreSQL** support ends in Stage 11. The ledger is SQLite only and Hawk
   runs SQLite. Recommended: yes.
2. **The old main Store file** (2.9 GB) can be deleted after one restore from the
   new backup has worked. Deleting cannot be undone. Recommended: yes, then.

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

- Verified-by: manual:Run the Claude check of Stage 4 on every release. Compare launch fields, the OVH desired set and all commands sent to a fake Machine at start, handover and rollback with the accepted release.

### ADDED req-hs7a07: The legacy server stays gone

After Stage 11 the gone-test holds. The repository check refuses a new writer
outside the ledger.

- Verified-by: manual:Run the gone-test on a clean checkout and on Hawk.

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

- Verified-by: manual:Restore the full Hawk backup set to an empty Home before Stage 6 and compare counts and digests.
- Verified-by: manual:Before Stage 7, load every session from its rows at idle and compare it with memory. Require no difference.
