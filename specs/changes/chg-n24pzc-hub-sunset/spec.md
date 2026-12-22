# Run Matrix on actors and retire the legacy Hub

## Context

**What "sunset" means here.** The legacy Hub (`src/core.rs`, `src/core/hub*.rs`
and its in-memory state) and all direct writes to the main Store go away.
Rust Core keeps the ledger, effects, resources, auth, the HTTP and WebSocket
edge and the Machine connections, as chg-zvd8v2 says. Everything else is an
actor, or an effect or a projection of one.

**Where we are.** One actor runs in production, `quota:<account>`, in shadow
(`components/server-runtime/src/server/quota_actor.rs`). Everything else still
runs on the Hub:

- `HubInner` (`src/core.rs:1677`) holds all sessions under one lock. `Session`
  (`src/core.rs:538`) holds queue, drafts, in-flight prompt, holds, wakeup and
  history.
- Writes leave through the `StoreWrite` queue (`src/core.rs:1311`) after the
  state has changed in memory.
- 381 files outside `src/core` call 584 different Hub methods.
  `tools/session-mutation-inventory.json` lists 3,293 write edges in 417 files.
- Agent output is acknowledged to the Machine after the Hub has seen it, not
  after the Store has committed it (`src/remote_runtime/highwaters.rs`). A
  crash in between can lose the last batch.

**What this change replaces.** It supersedes the open phases (5a, 2b, 2, 3, 4,
5b, 6) of `docs/architecture/session-mutation-actor.md`. Phases 1 and 2a stay
as shipped. The plan keeps that document's command table, timer revisions,
worker watermarks and Trash scope rules as input for the session actor.

**What this change needs first.** Three branches are in progress:
`quota-hold-enforce`, `durable-idle-dispatch` and `swarm-actor`. The last one
adds several Packs per Home, the message and wake driver and the effect
scheduler. Stage 1 starts from it.

The full list of tables, settings, Hub fields, write messages and loops, each
with its target and the stage that retires it, is in
[inventory.md](inventory.md).

## Options & Trade-offs

### The session as one actor

The idea holds. Queue, draft index, in-flight prompt, holds, notices, wakeup,
widget index, configuration and lineage become the state of one actor. One K1
transition then replaces the shared main Store transaction. Moving these parts
one by one would need a transaction across two database files, so that path is
rejected.

Four things do not fit and get their own design:

| Does not fit | Reason | Answer |
| --- | --- | --- |
| Agent output | Too many events, and no decision is needed for most of them | Rust Core appends it to the Log outside a Pack turn |
| Work across sessions | One K1 transition covers one actor | Messages with a coordinator actor that owns the decision |
| Account truth | Today a lock is held around Hub code (`components/store/src/store/provider_accounts/portable.rs:288`) | A generation that Core checks when it claims an effect |
| Large bodies | Drafts reach 460 KB; a Pack turn body is limited to 64 KiB | Objects, with only the reference in actor state |

### Other choices

| Choice | Decision | Best alternative and why not |
| --- | --- | --- |
| Session rules in TypeScript or Rust | TypeScript Pack. A rule change then needs no Controller restart, and there is one way to write an actor. | A native Rust actor behind the same ABI. It is about 1 ms faster and could reuse Hub code. It would add a second executor and tends to keep the Hub alive under a new name. It is the fallback if Stage 1 misses its budget. |
| Transcript storage | `home.sqlite3`, with closed parts sealed into Objects | A separate `stream.sqlite3`. It removes writer contention, but output and the message to the session actor could no longer commit together. |
| Several sessions at once | Reserve, decide, commit by message | One K1 transaction over several actors. Simple in one file, but it breaks actor isolation and cannot work across Homes. |
| Cutover | Per session, with one owner at a time | One switch for all sessions. It needs a maintenance window and has no partial way back. |
| Caller change | One session port in front of both owners | Change 381 files at cutover. Too large to review or revert. |

## Decision & Invariants

### Final shape

| Part | Holds | Writer |
| --- | --- | --- |
| `home.sqlite3` | Actors, Log, messages, wakes, effects, transcript, Core records | `HomeWriter` only |
| CAS | Sealed transcript, attachments, large drafts, widgets, artifacts | Core, bytes before references |
| `views.sqlite3` | Session list, search, session work, reports | One projector; can be deleted and rebuilt |
| `evals.sqlite` | Evals facts | Evals projector; can be rebuilt |
| Memory (K3) | Live output, sockets, Machine links, terminals | Core; lost on restart by design |

A **Core record** is a row in `home.sqlite3` that Rust owns because a Pack must
never see or decide it: credentials, passkeys, device tokens, Machine
identity, the deletion journal position. It uses the same writer, operation ID
and receipt as an actor. New domains may not use Core records without a reason
from the "why Rust" column below.

### Actors

`<home>/` prefixes every actor ID, so a second Home cannot collide.

| Actor | Owns | Hosted | Why |
| --- | --- | --- | --- |
| `session:<id>` | Queue, draft index, in-flight prompt, holds, turn state, configuration, wakeup, widget index, lineage, child list, Trash state | Pack | Product rules |
| `library:<user>` | Folders, order and place of top-level sessions, Trash and purge operations | Pack | Decides operations over several sessions |
| `call:<id>` | A managed call: target, approval, budget, result, notice | Pack | Long process with waits |
| `swarm:<id>`, `workflow:<id>`, `automation:<id>` | Members, tasks, runs, schedule | Pack | Same |
| `task:<id>` | Background command, subagent, browser or worktree job | Pack | One lifecycle, one notice rule |
| `quota:<account>` | Quota holds and account controls | Pack | Exists already |
| `project:<id>` | Drafts, defaults, pinned documents, workspace preparation | Pack | Shared by several sessions |
| `doc:<id>` | Draft document or widget body | Pack (MutableDoc) | Exists as a rich Pack |
| `principal:<user>` | Preferences, notification settings, acknowledgements | Pack | Per user |
| `catalog`, `plugin:<id>`, `agent:<id>` | Models, offerings, routes, releases, installs, agent definitions | Pack | Versioned data with effects |
| `experiment:<id>` | Revisions, assignment rule, guardrails | Pack | Product rules |
| `ci:<job>`, `signal` | CI jobs; runtime incidents | Pack | Low rate |
| Account registry, auth, devices, passkeys | Credentials and grants | **Rust** | Secrets; must work when Packs are down |
| Machine registry and links | Identity, lanes, epochs, deletion journal | **Rust** | Security boundary and K3 owner |
| Home admission, Pack deployment | Budget, releases | **Rust** | A Pack cannot admit itself |

Emergency Stop also stays in Rust. Core fences the worker generation and stops
the process without a Pack turn, then tells the session actor. A broken Pack
can therefore never keep an agent running.

If the Pack pool is down, Core still stores a user's prompt as a Message and
returns "accepted". The session processes it when the pool returns.

### Hot path

Live numbers, Hawk main Store, read-only, seven days to 2026-12-22:

| Measure | Value |
| --- | --- |
| Raw events per active minute | p50 92, p90 385, p99 1,778, max 16,655 (about 278/s) |
| One session, raw per minute | p50 30, p99 554, max 14,646 |
| Raw events per stored row (all time) | 6.84 |
| Stored rows per active minute | p50 19, p99 103, max 193 |
| Active sessions per minute | p50 3, p99 9, max 16 |
| Stored row size, recent | average 5.7 KB, p50 812 B, p99 94 KB, max 1.53 MB |
| Turns; dispatches; API operations | 2,386; 2,971; 856 in seven days |

Rates are counted per minute, so shorter bursts can be higher. Decisions are
estimated at about 2,000 per day, with a peak near one per second.

Benchmark on a scratch ledger (fast0, workerd 1.20261217.1, SQLite 3.54.1,
host load about 45 on 24 cores, one run). It is a Bun script that runs the
ledger SQL and the workerd HTTP call. It does not include the Rust host, so
Stage 1 must repeat it there.

| Step | p50 ms | p99 ms |
| --- | --- | --- |
| workerd call, 4 / 32 / 128 KiB state, new connection | 0.90 / 1.03 / 2.31 | 4.5 / 8.3 / 7.3 |
| Same, kept connection | 0.35 / 0.59 / 1.67 | 4.4 / 3.5 / 5.7 |
| K1 commit with fsync, 4 / 32 / 128 KiB | 0.43 / 0.46 / 1.15 | 6.5 / 3.7 / 7.1 |
| Whole turn, one at a time | 2.05 / 2.25 / 4.10 | 13 / 30 / 34 |
| Whole turn, 16 sessions at once, 4 KiB | 10.5 | 160 |
| Append 1 / 20 / 200 rows of 1.2 KB in one commit | 0.26 / 0.80 / 2.91 | 4.1 / 7.2 / 8.8 |
| Append one 1.5 MB row | 5.8 | 156 |

One actor at a time gives about 300 turns per second. The 16-session case
shares one JavaScript thread and is an upper bound for latency.

The decision has three tiers:

1. **Live only (K3).** Text and thinking deltas, tool progress and terminal
   bytes go from the Machine to Core and to clients. They never reach SQLite.
2. **Append by Core, no Pack turn.** Core joins deltas into the same stored
   rows as today and writes them in one group commit for all sessions: every
   50 ms, or at 256 KiB. The same commit moves `D`, the last durable position
   for that session and worker epoch. Core acknowledges to the Machine only up
   to `D`. A row above 64 KiB becomes an Object first.
3. **Transition.** User commands, turn start and end, permission requests,
   lifecycle and crash, configuration, native identity, child results, wakes
   and effect outcomes. Core appends the row and queues one message to the
   session actor in the same commit.

Sending every raw event through a transition is rejected. At 278 events per
second it would use nearly all of the writer, and with 8 KiB of state it would
copy about 1.5 GB per day into the Log.

| Budget, measured in the Rust host on Hawk | Limit |
| --- | --- |
| Sustained transitions beside a peak append load | 20/s |
| User command, receive to commit | p50 10 ms, p99 50 ms |
| Append commit | p99 25 ms |
| Added delay for a live delta | None; it never waits for a commit |
| Session state | Target 8 KiB, hard limit 64 KiB |
| Hot (not sealed) transcript | 512 MiB |

Output never waits for a Pack turn or an account lock. The flow-control
problem that blocked phase 5a of the old plan therefore does not arise here.

### Ledger changes this needs

| Today | Change |
| --- | --- |
| Each commit writes the whole state to `actors` and again to `log` (`components/store/src/actor_ledger/ledger.rs:415-424`); `log` is never pruned | The Log keeps the input and the change. Keep a state snapshot every 64 revisions and prune entries older than the last two snapshots once all readers have passed them |
| Two turns on one actor race and one fails with "stale revision" (`components/server-runtime/src/actor_runtime/turn.rs:510-573`) | One serial lane per actor. A user command joins the lane ahead of background work |
| A new TCP connection for each turn (`components/server-runtime/src/actor_runtime/workerd_executor.rs:18-65`) | Kept connections |
| A turn body is limited to 64 KiB (`components/server-runtime/src/server/home_admission_http.rs:196`) | Text above 4 KiB travels as an Object reference |
| Only a Pack turn can write | A Core `append` operation, fenced by worker epoch. A transition may also add rows, such as the user's prompt |
| A restart without a deletion journal is allowed because nothing deletes actors | Startup supplies the Machine deletion journal |

The Log primitive covers the transcript. No seventh primitive is added.
req-ab5304 keeps stream data off SQLite. This plan reads that as live deltas,
not the joined rows that make up history. Stage 1 makes that wording explicit
in chg-zvd8v2.

**Sealing.** When a turn has ended and its rows are no longer the newest part,
Core packs them into one compressed Object and keeps an index row with the
sequence range and digest. A fork refers to its parent's Objects, which
replaces `archived_lineage_*`. This keeps the ledger file small, so backups
and checkpoints stay short. In the benchmark one checkpoint of about 920 MB of
WAL took 4 s.

### Sending a prompt

1. Core stores the command under the client's `cmid` and runs the session
   turn. The turn adds the user row, puts the prompt in flight and proposes one
   effect. The client gets its receipt after this commit.
2. Core prepares the effect: account generation, quota hold, Machine, MCP
   bindings. A refusal here is provably not sent and returns to the actor with
   its reason. The actor holds the prompt and waits for a wake or a message.
3. Core commits `MayHaveSent` and sends. The effect ID is the worker command
   ID.
4. The effect is class 2 while the worker can report its receipt. If the
   worker is gone and there is no receipt, the outcome is unknown. Matrix shows
   that to the user and never sends the prompt again by itself.

### Work across sessions

| Work | Design |
| --- | --- |
| Managed call | `call` asks for a child session, sends the prompt and waits for the child's turn-end message. It sends one notice to the parent. All operation IDs derive from the call ID, so a repeat has no effect. |
| Peer notice and watch | The watched session sends a message at turn end. The receiver stores it in its own queue. This replaces recovery scans. |
| Trash | `library` sends `reserve(op)` to each root session, and a session asks its children. A working session refuses. When all accept, `library` commits the operation. That single commit is the decision. Then members receive `commit`, or `abort` after any refusal. While reserved, a session queues new work instead of starting it. A wake ends a reservation without a decision by asking `library`, never by guessing. |
| Restore | The same operation in reverse, with the recorded member list. |
| Purge | `library` claims the operation. Effects stop the worker, purge the native conversation and write the Machine deletion journal. Then the actor is deleted and leaves a tombstone. Old epochs are fenced. |
| Draft move between sessions | The source marks the draft "moving" under a transfer ID and sends it. The target stores it and answers. The source then removes it. A crash shows it once, as moving. |
| Account stop, logout, revoke | Core raises the account's generation in one commit. No later effect can be claimed with the old one. Core then stops effects that were already claimed. Sessions are told by message. This replaces the lock held around Hub code. |
| Quota hold | `quota` sends its revision to sessions with waiting work. Core checks the current hold again when it claims the effect, so a late message cannot send a parked prompt. |

The session list treats a session as trashed from the moment `library` commits.
Clients never see half of a folder moved.

### Reads

One projector reads the ledger in commit order. It stores its position in the
same transaction as its rows, so a crash repeats no work and loses none.

| Read | Served from | Rebuilt from |
| --- | --- | --- |
| Session list, folders, counts | `views.sqlite3`, with an in-memory copy for live clients. Replaces `src/core/session_broadcast.rs:118-192` | Actor state |
| Open session: queue, drafts, state | The session actor's committed state | It is the source |
| Transcript page | Ledger rows, then sealed Objects by sequence | It is the source |
| Live tail | K3 buffer, then ledger from `D` | Machine replay after `D` |
| Search | Full-text index. Today history pages are scanned backwards (`components/server-agent-api/src/server/agent_api/event_reads.rs:202-262`) | Transcript |
| `session_work` | View table, same columns as the SQL view | Actors |
| MCP reads | The same views and actor reads; no second path | — |

A command's receipt carries its commit position. A read that must see its own
write waits until the projector has passed that position, for at most one
second, and otherwise reports that the view is behind. No admission decision
reads a view.

Clients keep today's wire format. After a Controller restart, live positions
above `D` are not valid any more. The stream generation changes and the client
takes a new snapshot. This is the existing reconnect path.

### Stream, Evals, Zion and widgets

- **Stream** is K3. The transcript is its durable form.
- **Evals** is an asynchronous projection. Capture reads the ledger position
  instead of the in-memory queue that can drop facts
  (`components/store/src/store/eval_facts/capture.rs`). It never blocks a turn.
- **Zion relay** stays in Rust Core as a request without durable state, and it
  may fail without stopping a turn
  (`components/server-runtime/src/server/memory_relay.rs`). Memory learning
  after a turn is a class 1 effect of the session.
- **Widgets and draft documents** are `doc` actors, with the body as an Object.
  The session holds only the list and order. The 24 KiB widget limit and
  "typed JSON, never executable" stay.

### Falcon as a second Home

Each Home has its own ledger, actors and views. A session belongs to the Home
that created it. A message to another Home is an effect there and back: the
sender retries under one operation ID and the receiver's `seen_ops` removes
repeats. Each Home keeps its own `quota` actor. The account's own Home sends
control revisions to the other. A Home that cannot be reached keeps the last
known control, and a stop from there takes effect when the link returns. The
client merges the two session lists. Moving a session between Homes uses the
same export and import as the cutover below.

## Migration / Compatibility

### The session port

Stage 2 adds one typed interface: `command(session, op_id, command)`, `read` and
`subscribe`. At first the Hub is its only implementation. Callers move to it in
small changes, and a ratchet lets the inventory only shrink. At cutover a router
behind the port selects the owner. Coordinators such as `call` and `library`
also use the port, so they can move before sessions do. The Hub side of the port
stores a Trash reservation in the main Store and applies each `commit` once by
operation ID, so a coordinator can rely on it after a crash.

### Moving one session

The owner of a session is recorded in the ledger as `(session, owner,
generation)`. No record means Hub.

1. The session is idle: no turn, no open edit, no uncertain effect, no
   reservation. The router holds new commands for this session.
2. The Hub flushes its write queue, marks the session "handing over" in the
   main Store and drops it from memory.
3. Core reads the session, builds the actor state and moves large bodies to
   Objects. The command IDs that the Hub already accepted go into `seen_ops`, so
   a client that repeats a command gets the old receipt.
4. One ledger commit creates the actor and sets the owner. **This commit is the
   decision.** Held commands then go to the actor.

After a crash the ledger decides. If the commit exists, the actor owns the
session. If not, Core removes the mark and the Hub continues. There is never a
moment with two writers. Commands wait briefly and are not refused. A held
command has no receipt yet, so a client sends it again after a crash.

A **running turn never moves**. The session moves after the turn ends. New
sessions move first, because they need no import. Then idle sessions move in
the background, newest activity last. A session that is never idle at a check
moves at its next turn end, before the next prompt is taken from the queue.
Trashed sessions move like idle ones.

Old transcript rows are not part of the handover. A background job seals them
from the main Store into Objects, checks row count and digest, and then changes
the index. Until then reads go to the old rows.

**Before the switch: shadow.** The Pack gets a copy of every command and event
that the Hub handles. It commits to a shadow actor that has no effects and no
messages. A checker compares queue, draft index, in-flight prompt, holds, turn
state and configuration at every turn end. It records field names and digests,
never text.

**No manual steps.** The Controller moves groups by itself: one new session,
then 1, 10 and 100 percent of new sessions, then idle ones. Each step needs a
clean comparison and no failed handover in the group before. One mismatch stops
the rollout and returns that group to the Hub.

### Going back

The **mirror** writes everything that has moved to the old tables, in the old
format, from the ledger. It starts with the transcript in Stage 3 and stops in
Stage 8. During this time Core acknowledges
output to the Machine only when both the ledger and the mirror have it. This
adds no delay for users, and an old release finds no gap.

| Situation | Way back |
| --- | --- |
| Before a session moves | Turn off the group. Nothing else changes. |
| Session moved, new release runs | Reverse handover at idle: the actor commits "released" with a new generation, the mirror catches up, the Hub loads the session. |
| Whole release must go back | Drain the mirror, then activate the old release. It reads the old tables. |
| New release cannot start | A small exporter in the release finishes the mirror from the ledger, then the old release starts. The activator runs it; no person is needed. |
| New release returns later | Triggers on the old session tables mark rows that the old release wrote. Marked sessions are imported again with a new generation. |
| A domain with no old format (new Swarm work) | Its rows wait in the ledger until the new release returns. |

**The exact point of no return is the first ledger commit after the mirror is
turned off (Stage 8).** Before it, every state can go back without an export by
hand. After it, going back needs a full export from ledger to the old schema.
The code for that export is kept until Stage 9 and is then deleted.

### Stages

Sizes: S is one reviewable change, M a few, L about ten, XL more than that. Each stage
can be deployed alone and keeps the old path working. No stage stops a running
agent.

| Stage | Result you can see | Gate | Size | Needs |
| --- | --- | --- | --- | --- |
| 0. Finish the open branches | Quota holds decide dispatch; accepted prompts survive a crash; Swarm runs as an actor | Their own gates | — | — |
| 1. Ledger for volume | Snapshots and pruning, lanes, kept connections, Core append, sealing | Budget table above met in the Rust host under backup and peak append load | L | 0 |
| 2. Session port | Callers use commands and views, not Hub methods | Direct Hub callers outside the port: zero; behavior tests unchanged | XL | — |
| 3. Transcript in the ledger | A killed Controller loses no agent output | Kill test at every step between receive and acknowledge; row digests equal to the old table | L | 1 |
| 4. Views | List, search, session work and MCP reads come from views | Views equal old reads on a copy of the live Store; deleting the file rebuilds it | L | 2, 3 |
| 5. Coordinators | Calls, notices, Trash, purge and draft moves run as actors through the port | Kill test at every message; Trash is all or nothing; Trash and task admission never both succeed | L | 1, 2 |
| 6. Sessions | First new, then all sessions are actors; mirror on | 1,000 turns in shadow without an unexplained difference; handover, reverse handover and old-release start tested | XL | 3, 4, 5 |
| 7. Other domains | Accounts, automations, workflows, tasks, preferences, documents, plugins, catalog, experiments, auth and Machine records | For each domain: shadow equal, switch, mirror, way back tested | XL | 1; session-bound ones need 6 |
| 8. Close the main Store | Mirror off; main Store opened read-only | All sessions and domains moved; full export and import test on a copy; two later releases ran without using the way back | M | 6, 7 |
| 9. Delete | Hub, old Store and migration code are gone | The gone-test below | L | 8 |
| 10. Falcon Home | Sessions can live on Falcon with Hawk down | Two-Home test with a cut link; no operation runs twice | L | 6; chg-24jrxg |

Can run in parallel: 1 with 2; 3 with 5; 4 with 5 once 3 has landed; the domains
of 7 with each other and, apart from session-bound ones, with 3 to 6; 10 with 7
to 9. The longest chain is 1, 3, 4, 6, 8, 9.

Swarms, workflows, automations, subagents and session policy intents have no
rows in the live Store. They move without an import and can go first in
Stage 7.

### Deletion list

| Stage | Goes away |
| --- | --- |
| 2 | Public Hub methods without a caller; tests that use Hub fields directly move to the port |
| 3 | `StoreWrite::AppendEvent` as the durable path; acknowledgement before commit; in-memory `highwaters` as authority |
| 4 | `session_broadcast.rs` list building, history page scan, `session_work` SQL view, eager and cold history loading, Evals capture queue |
| 5 | Managed-call coordinator recovery, peer notice recovery and waves, `folder_tx_lock`, `draft_transfer_locks`, the Trash transaction |
| 6 | Shadow checker after the last group; for moved sessions all of `hub_queue`, `background_jobs` dispatch and startup restore are unused |
| 7 | Reconciler and retention loops per domain, `with_portable_account`, `external_intake` memory ledger |
| 8 | The mirror, its triggers and the reverse handover |
| 9 | `src/core.rs` and `src/core/` (48,311 lines with tests), session writers in `components/store/src/store` (156,340 lines in all; readers that views or actors still use move first), all legacy tables, both migration trees, PostgreSQL support and its 120 test files, the exporter, `tools/session-mutation-inventory.json` |

About 2,400 tests sit in files that use the Hub. A test is deleted only when a
port, Pack or ledger test covers the same behavior. Each stage records that
mapping.

**Gone-test.** All of these hold, and a check in `just verify` keeps them true:

1. `src/core.rs` and `src/core/` do not exist, and no code names `Hub` or
   `StoreWrite`.
2. The write inventory is empty and its checker rejects any new entry.
3. The Controller starts and passes its tests with no main Store file.
4. On Hawk, no process has the main Store open for writing. The file's digest
   does not change over a full day of use.
5. Only the `HomeWriter` module opens `home.sqlite3` for writing.
6. Deleting `views.sqlite3` and `evals.sqlite` loses nothing except time.

### Living requirements that change

Each stage updates these on its own branch, together with the code.

| Requirement | Change | Stage |
| --- | --- | --- |
| req-ab5304 | Live deltas stay off SQLite; joined history rows are allowed | 1 |
| req-ab5305 | Views file, transcript and journal added to backup and restore | 1, 4 |
| req-69cxxv, req-9z05jr | Hub residency replaced by actors and views | 6 |
| req-6d2x7b, req-6d2x7e | Reserve and commit by message; same promise to the user | 5 |
| req-e1000a, req-e1000b | Uncertain prompt is an effect outcome | 6 |
| req-6d2w4a to req-6d2w4h | Main Store rules end; ledger rules replace them | 9 |
| req-v8rdhq, req-rs7tq2 | Read admission and persistence custody move to the ledger | 6, 9 |

### Risks

| Risk | Proposed solution |
| --- | --- |
| Writer contention or fsync pauses exceed the budget | Group commit, user commands first, Objects above 64 KiB. If Stage 1 still misses: move the transcript to its own file with its own writer, and send the actor message after that commit, repeated from `D` |
| Session rules in the Pack differ from the Hub | Shared test vectors, as for quota holds; shadow at every turn end; one mismatch stops the rollout |
| The port hides a caller that depends on Hub lock order | Move callers by command family; race tests for each family before the ratchet drops |
| Pack pool failure stops all sessions | Core accepts and stores commands; Stop needs no Pack; last known good Pack; 10 s turn deadline |
| A bad Pack release corrupts state | Versioned state schema; the candidate replays recorded inputs before it gets traffic; snapshots allow a return to an older revision |
| Ledger grows or backup gets slow | Sealing, pruning, a 512 MiB alarm; background work pauses at the WAL limit as today |
| Mirror falls behind | Machine acknowledgement waits for it, so the worker keeps the output. Stop moving more sessions when lag passes one second. Worker retention limits are tested in Stage 6 |
| The Home's daily budget limit parks prompts | Prompt and internal effects reserve zero. Provider spending stays with `quota` |
| Purged text stays in sealed Objects for the seven-day grace | An Object with one owner is deleted at purge without grace. A shared fork prefix stays while a fork uses it |
| Session state grows past its limit | Queue and drafts keep only references; the limit gives a clear refusal, never a cut |
| A stop from Hawk cannot reach Falcon | Falcon keeps the last control and shows that the link is down. The user can stop on Falcon directly |

### Decisions for the owner

1. **PostgreSQL.** The ledger is SQLite only, and Hawk runs SQLite. The plan
   ends PostgreSQL support in Stage 9. Recommended: yes.
2. **Old data.** After Stage 9 the old main Store file (2.9 GB) is an archive
   that nothing reads. Deleting it cannot be undone. Recommended: keep it until
   one restore from the new backup has been tested, then delete it.

## Delta

### ADDED req-hs7a01: One owner writes a session at any time

The ledger records which side owns a session, with a generation. A handover
happens only when the session is idle, and one ledger commit decides it. After
a crash the ledger alone decides the owner. A writer with an older generation
changes nothing. A running turn never moves. Users need no action and see no
refused command.

- Verified-by: manual:Stop the Controller before and after each handover step, in both directions. Check that exactly one side accepts a command and that queue, drafts and the in-flight prompt are unchanged.

### ADDED req-hs7a02: Agent output is durable before it is acknowledged

Core acknowledges output to the Machine only after its row and position have
been committed. Live deltas go to clients without waiting and are never written
to SQLite. A row that needs a decision commits together with one message to the
session actor. Rows from an old worker epoch are refused.

- Verified-by: manual:Kill the Controller during a long answer at each step between receive and acknowledge. Check that the transcript has every row once after reconnect.

### ADDED req-hs7a03: A prompt is sent at most once without proof

A prompt is one effect of the session actor with a stable ID. A refusal before
sending returns the prompt to the queue with a reason. A possible send without
a receipt is shown as unknown and is never repeated by Matrix.

- Verified-by: manual:Cut the Machine link before the send, after the send and before the receipt. Check for no second prompt and an unknown state only where a send was possible.

### ADDED req-hs7a04: Work across sessions has one deciding commit

A coordinator actor owns each operation over several sessions. Members reserve,
the coordinator commits the decision, and members apply it. A refusal or crash
before the decision changes no member. No client sees a partial result. A
reserved session starts no new work.

- Verified-by: manual:Move a folder with nested sessions to Trash while one member starts a task. Stop the Controller after each message. Check that all members moved or none did.

### ADDED req-hs7a05: Views are rebuilt, never trusted

Views follow the ledger in commit order. No admission decision reads them. A
deleted or damaged view file is rebuilt from the ledger and Objects while
sessions keep running. A read reports when its view is behind.

- Verified-by: manual:Delete the view file under load. Check that commands still work and that the rebuilt list, search and session work equal the old ones.

### ADDED req-hs7a06: Stop works without a Pack

Core can fence and stop a session's worker while the Pack pool is down. It
stores new user commands and runs them when the pool returns.

- Verified-by: manual:Stop the Pack pool during a turn. Stop the session, send a prompt, restore the pool and check that the prompt runs once.

### ADDED req-hs7a07: The legacy server stays gone

After Stage 9 the six points of the gone-test hold. The repository check
rejects a new writer outside the ledger.

- Verified-by: manual:Run the gone-test on a clean checkout and on Hawk after a full day of use.

## Verification

- Verified-by: manual:Before Stage 6, start the previous release on a copy of a Home with moved sessions and check that every session opens with its queue, drafts and full transcript.
- Verified-by: manual:Before Stage 8, export a full Home to the old schema and import it again, then compare row counts and digests.
