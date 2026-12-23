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
actor. It is allowed only for the transcript, auth, accounts and their browsers,
Machines and their desired set, push endpoints, Home admission and session
ownership.

### Actors

| Actor | Owns | Runs as |
| --- | --- | --- |
| `session:<id>` | Queue, draft index, in-flight prompt, holds, turn state, configuration, wakeup, widget index, lineage, work leases, reservation | Rust |
| `library` | Folders, order and place of top-level sessions and drafts, Trash and purge operations. One per Home | Rust |
| `call:<id>`, `task:<id>` | Managed call; background command, subagent or browser job | Rust, taken from existing code |
| `doc:<id>`, `project:<id>`, `principal:<user>` | Draft and widget bodies; project defaults; preferences | Rust |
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
lock order and no deadlock. The next one starts when the first is decided, at
most 10 s later. Slow work comes after the decision: a purge that waits for an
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
- **Widgets and drafts** are `doc` actors. The 24 KiB limit and "never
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

### Moving the catalog

Design only; no actor is written yet. The tables named "catalog" are four things.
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

1. Record the old behavior: answers of every function that touches these tables,
   over random changes, with errors; a test that names the files with such SQL.
2. Take out the pure rules and the single source. Behavior the same, no move.
3. Build actor, rows and import, not connected. Needs `agents` in the same track.
4. Add the barrier. Run both sources side by side in tests.
5. Move, on request, after Claude sessions (Stage 8). Supply follows accounts.

**What proves that Claude sees the same.** These tests do not exist yet. Step 1
writes them against the old code, and step 3 runs them against both sources:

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

### Moving accounts, auth and Machines

Design only. Nothing here is built, and nothing moves before Stage 8. Every
statement with file and line is in `inventory.md`, "Accounts, auth and Machines:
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
| Hold and fences | `provider_account_controls`, `provider_account_fences` | 1, 0 | `core_holds_*` |
| Revocation | `provider_account_operations`, `provider_account_stops`, agent stops | 46, 40, 1 | `core_accounts_*` |
| Browsers | shares, members, bindings, placements, navigations | 1, 3, 4, 4, 0 | `core_accounts_*` |
| Quota actions | reset schedules, scheduled actions, action logs | 0, 0, 28 | `quota` wakes and effects |
| Admission policy | `p10_*`, `specialized_tool_*`, `passive_spend_ledger` | 1 in total | `quota`; `p10_account_grants` is a Core record |
| Usage | `provider_usage_events` with `provider_usage_producers`; `usage_execution_machines` | 100, 4, 4 | Usage projection, with the watermark in the same commit |
| Machines | `machines`, `machine_enrollment_tokens` | 5, 5 | `core_machines_*` |
| Auth | `users`, sessions, devices, tokens, passkeys, ceremonies, logout IDs, audit, leases, waiters, `cardea_*`; also `browser_device_bindings`, which bind a sign-in to a device and no browser | 1 user, 75 sessions, 27 bindings | Core auth; **where is a decision of the owner**, see below |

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
| **Usage ingest.** Checks that the Machine is not revoked and its connection epoch is current, stores events and watermark, then acknowledges | `RT/machine_events/usage_batch.rs`, `usage_ingest.rs:76`, `sqlite.rs:5609` | One `Stream` commit with the same check. Acknowledged only after it |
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
today as well. After such a restore Claude accounts should start held until a
person releases them; this is a change and therefore an open point.

#### Order and crash points

1. Write down today's answers as tests, and take the decisions out of the SQL as
   pure functions (hold, outage, placement). No move, no change.
2. One source for each domain: main tables, ledger, or **lost**. A test names the
   files that may contain the SQL. The other domains call its functions.
3. Core tables, import and comparison, not connected. Generation and gate, first
   used by moved sessions of other providers next to the old protected write.
4. A release that reads the new format. Then the host records the floor.
5. After Stage 8, each at a person's request, each its own commit with its own
   record of the move, and with some days in between:
   1. **C**, usage and Machines. No rule about accounts changes. It uses the barrier
      first, where a mistake cannot open an account.
   2. **A**, the registry.
   3. **B**, hold and fences. One row, compared by eye as well.
6. **E** and supply. **F** as decided by the owner, at any time after its children.
7. **D**, then the limiter and renewals. Claude last.

C needs the owner's first answer below. If it is late, A and B can go before C; the
barrier works in both directions.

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
reader may ship for all three. Quota actions with the limiter need one more, and so
would auth. 2 to 4 are taken and the catalog also needs
one, so the numbers are given when the readers ship. `READER`
may rise only in a release that serves everything of the format. For B that means
the hold in every check, not only in the views.

#### Open points

For the owner. None of these is decided or implemented here:

1. **Auth in the ledger.** Hashed tokens, passkeys, enrolment token hashes and
   Cardea proofs are in the main Store today. In `home.sqlite3` they would be in
   its backups and next to Pack state. Options: `home.sqlite3`; a small Core file
   `auth.sqlite3` with its own backup rule; keep them until Stage 11. Recommended:
   the separate file. One commit with other domains is hardly needed. `machines`
   holds public keys and its enrolment tokens; the same answer applies to them.
   Group C needs this answer first, groups A and B do not. The receipts in A name
   identities and key fingerprints; step 2 has to confirm that they hold no secret.
2. **Hold after a restore.** Start Claude accounts held after a restore from a
   backup? Recommended: yes. It is a change of who may send.
3. **The old rows** still contain token hashes and login receipts after a move.
   When are they erased? They also are the only comparison if something is wrong.
4. **The limiter.** It may also stay a file for good. That is the least risk for
   Claude, at the price of one more file in the backup. Recommended: leave it.

5. **Who may enroll and revoke a Machine from the command line?** Now whoever can
   open the Store file. Afterwards a signed-in owner, or also the local operator
   for the case that nobody can sign in? Needed before group C.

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

**Known gaps today**, found in the review of OVH and not caused by this plan. Both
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
