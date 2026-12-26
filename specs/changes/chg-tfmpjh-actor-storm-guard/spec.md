# Limits, alarms and tests against actor storms

Status: approved by the owner on 2026-12-25, in the form with format 14 before the first
move. Two review rounds are worked in and the design is closed; slice 1 is being built.

| Decided by the owner | |
| --- | --- |
| Scope | Slices 0 to 2 before the first move, slice 3 before the mass move |
| Signal code | `actor.work_held`, exactly as below |
| Release | Only by the owner. No time, restart or build releases a hold. Lanes that are slowed and not held go on by themselves |
| A person's prompt | Passes automatic prompts held by **this** limit only. Behind any other hold the order stays as it is |

## Context

The other pitfalls of the actor model met so far are in [pitfalls.md](pitfalls.md).

In a test, two actors kept each other busy for ever. `notices:X` told `session:X`
something; the session answered "refused, not mine yet"; `notices:X` set a wake and told
it again. Every turn succeeded, so the limit of ten failed attempts and the daily budget
for effects never applied, and nobody was told. The wake waits 2 s. The test made it due
at once, so the test was fast. **In production the same loop is slow**: 90 turns a
minute, about 130,000 turns and 93 MB a day for each notice.

| Measured | Value | What it cannot show |
| --- | --- | --- |
| The storm in the test, 956 s | 129,554 turns, at most 151 in a second; one entry waiting at any time | |
| Live ledger, 3.6 days | 362 turns; at most 39 an hour for one actor; no message, wake or effect | Sessions are not actors yet |
| Agent turns, 30 days | One session at most 12 in 10 min, 33 an hour, 120 a day | How many ledger entries one agent turn makes. This design assumes at most 20 |
| Prompts, 28 days, highest 10 min / 1 h / 24 h | Session 13 / 38 / 146. Account 21 / 72 / 577. Claude account 18 / 55 / 446 | Deleted sessions are missing; the owner's prompts are included |
| Worker starts | Not measured | No table counts them |

## Options & Trade-offs

| Idea | Verdict |
| --- | --- |
| Depth counter on each message | No. It stops honest timers or misses this loop, does not see fan-out, and is lost through effects |
| Turns per minute | No. A slow loop stays under any such limit |
| Let the turn commit and cut its output | **No.** It leaves protocols half done: a prompt that is "leaving" for ever blocks its session, and a lease is given away but never arrives |
| Pause the whole actor | No. A person, and all others who use that actor, would wait too |
| Refuse the turn, park its input | Better, but later inputs of the same sender would overtake the parked one |
| **Stop serving one lane before its next turn** | Chosen. Nothing runs, so nothing is half done, and the inputs keep their place and order |

What mature systems teach, from a wider comparison:

| System | Lesson taken |
| --- | --- |
| [AWS Lambda](https://docs.aws.amazon.com/lambda/latest/dg/invocation-recursion.html) | Loop protection is on by default, stops the event and not the function, and tells the owner. Its counter misses paths that do not pass it on |
| [Erlang supervisors](https://www.erlang.org/doc/system/sup_princ.html) | Give up after a limit instead of trying for ever |
| [Temporal](https://docs.temporal.io/cloud/limits) | A limit on the total catches slow storms. Here the slow refill does that |
| [Orleans](https://github.com/dotnet/orleans/blob/main/src/Orleans.Runtime/Configuration/Options/SiloMessagingOptions.cs) | Its queue limits are off by default. Such limits protect nobody |
| [Pekko](https://pekko.apache.org/docs/pekko/current/typed/mailboxes.html) | Mailboxes that drop or block solve a full queue, not a loop. Here one entry was waiting |

No system was found that has the whole: a durable limit on turns that succeed, which
spares the rest of the actor.

## Decision & Invariants

### One mechanism: lanes with a durable balance

A **lane** is one actor together with one source of its input: another actor, its own
wakes, reports of its effects, a domain of Core, the host, an agent, or a person. So
`session:X` has one lane for `notices:X` and another for its owner.

Each lane has a balance. A turn pays for what it **adds**: 1 point for each message,
wake and effect, plus 1 for each full 16 KiB of payload. A turn that takes an entry and
adds nothing is free, because the queue got shorter. A turn that came by a direct call
and not from the queue pays 1 more, since no queue bounds such calls. An endless storm
must add entries or call directly, so it must pay.

| Balance | Size | Refill | At zero |
| --- | --- | --- | --- |
| Lane of another actor | 600 | 5 a minute | **Held** until the owner releases it |
| Lane of own wakes | 600 | 10 a minute | **Slowed**: served as points come back |
| Lane of Core or an agent | 600 | 5 a minute | Slowed |
| Lane of effect reports or the host | 3,000 | 30 a minute | Slowed |
| Lane of a person | 3,000 | 60 a minute | Slowed: "busy, retry" |
| New actors made by a message, whole Home | 500 | 10 a minute | Messages for actors that do not exist yet are held |
| Whole Home, without persons | 10,000 | 5 a second | Messages and wakes wait for points. Effect reports and direct calls do not |

**Why only messages are held.** A message waits in the ledger and loses nothing. All
else can be the end of something: the report of a prompt that was sent, the end of a
turn, the deadline of a lease. Held, it would keep the session's place taken, and the
owner's next prompt would wait for ever. Slowed, it comes seconds later. The maximum is
as hard: size + 1,000 + refill.

This table is about sessions; automations and swarms follow below. The owner decided on
26 December that a session's own wakes, effect reports and host calls are slowed and not
held, and that automatic prompts stay held.

| Lane at zero | What waits | What never waits for the owner's release |
| --- | --- | --- |
| Other actor | Its notices, leases and answers. An open lease stays open, so the session cannot be purged or moved meanwhile | A person's prompt, the running turn and its end |
| Own wakes | Timers, 6 s each | The same |
| Effect reports, host | Reports, 2 s each | The same |
| Agent, Core | Their calls get a stable error or an answer "held" and can be repeated | The same |

The test for this table puts **every** lane of a session at zero and lets a person send.
The prompt leaves, and its end frees the place, 8 to 12 s after the turn is over.

**What a slowed lane can still do.** Per session, at most:

| Lane at zero | Entries an hour | In the first hour, with what it held | Prompts or worker starts it can cause |
| --- | --- | --- | --- |
| Own wakes | 600 | 1,200 | Only paid ones, see below |
| Effect reports | 1,800 | 4,800 | The same |
| Host | 1,800 | 4,800 | The same |

These entries are turns inside the Controller. They reach no Provider. A session actor has
one kind of effect only, the one that sends a prompt, and the commit that creates it takes
the point from the **limit on prompts**. That limit is held and not slowed: after 40
automatic prompts of a session, or 60 of an account (50 for Claude), the rate is **zero**
until the owner releases it, however many wakes, reports and calls come. So the choice
between "slowed" and "held" for these lanes changes no number of prompts or starts.

**Automations and swarms hold instead.** Their actors have effects that prompt outside
of a session: `automation.start_run`, `swarm.start_worker` and `swarm.wake_member`. No
limit on prompts covers these before slice 3, so for them the choice does change the
number of prompts. The owner chose to hold. At zero, the own wakes and the effect
reports of the actors `automation`, `automation-body` and `swarm` wait for the owner,
like messages. The report of an effect is still stored at once; only the turn that reads
it waits. Lanes of sessions stay slowed.

This does not bound everything. Calls of the host to these actors are slowed only,
because persons use the same lane. A storm driven by the host is bounded by the spacing
that all these effects share: one at a time, 30 s after the end of the last, so 120 an
hour at most. Hence the condition under Migration.

Rules:

1. **Before a turn**, its lane must not be held or at zero. The choice of the next entry
   of an actor leaves such lanes out, before it takes the first entry and before any
   limit on their number, so that a held entry never hides another one. The writer looks
   again in the commit. Its refusal is no failure: the entry keeps its place, its time
   and its count of tries.
2. **In the same transaction** the points are taken. There are only four ways to add an
   entry, and each one pays: a turn pays for its messages, wakes and effects; a message
   from Core pays from the lane of its receiver; the report of an effect pays when the
   effect is settled or given up. A replay is free. Returning the messages of a deleted
   actor is free, because each one replaces an entry.
3. The last turn may bring the balance below zero. One turn may add at most 1,000
   points; more is an error of that turn.
4. At zero the same commit stores that the lane is held or slowed, and the alarm.
5. A direct call on a lane at zero is refused before anything is written, with a stable
   error. Its caller still has its input. Each caller of the host is listed with what it
   does then.
6. The settlement of an effect is never refused. Rows of Core never fail because of a
   hold: a message to a held receiver is not stored, and the caller learns that and
   still owes it. No caller in production sends such messages today.
7. Only the owner releases a held lane, by an operator command. Held automatic prompts are
   released by a button in the session and nowhere else: the operator command lists that
   hold and refuses to end it (`owner_releases`).
   That fills its balance. **There is no "discard"**: a message can be the end of a
   lease, which nobody would send again.

Today `Foreground` means "someone waits" and is also used by agents and the host. The
source is therefore a new, explicit value that defaults to the host. Only a signed-in
request can say "person".

**The loop above** adds one entry in each of its three lanes per round, so a lane between
the two actors is held after about 600 rounds: some 15 s in the test's form, about 25
minutes with the 2 s wake, sooner with several notices. That costs some 1,900 turns
instead of 130,000 a day. Own wakes get points back faster than messages, so that a loop
of both ends in a hold and does not settle at a slow pace. The session, its owner and
the notices of other sessions go on.

What goes on for ever: a loop of messages below 5 additions a minute, 7,200 a day, about
5 MB; and a loop of own wakes or effects alone, which is slowed to 10 or 30 a minute with
an alarm, but not stopped. The report by age below finds the first.

**A named weakness.** A lease request that waits longer than its 60 s deadline is
answered "ended", so the work does not start and its owner is told, as today after a
long delay. One case is worse: a watch that moves to another session is taken there
before its new lease is kept. If that lane is held, the new watch has no lease. Notices
and watches become actors only with their own ledger format, after the first sessions.
Before that, the old session must keep its lease until the new one says "kept". That
belongs to that change, about two hours. Until then no such lane exists in production.

### Exact balances, restart and rollback

Balances and holds are one small table in the ledger: lane, points, time, hold, reason,
told. A row is removed when its balance is full again and nothing is held. A crash or
restart gives no credit, because points and turns are one commit. Refill uses the wall
clock but never exceeds the size, so a jump forward gives at most one full balance.
The guard has one stored time for the refill, the holds and the spacing. It never goes
back, so a jump back and forth gives nothing, however often. Its cost: after a jump
forward that is corrected, nothing comes back and slowed lanes wait until the wall clock
has caught up. Persons are not held, and a release by the owner fills a balance as always.

`user_version` stays at 1, because the tables only add. That alone is **not** safe for a
rollback: an older release would ignore the holds and go on with the loop. So the guard
is a kind of ledger data with a **format number**. `READER` is 13 today, so the next
free released number is **14**. The provisional numbers (1001 to 1003 in main, others on
branches) do not take it. The planned kind `WORK` then gets 15, unless it is released
first; numbers follow the release order.

| Step | Release | Rollback then |
| --- | --- | --- |
| 1 | R1 reads 14 and does not write it. The guard counts and raises alarms, but **holds and slows nothing** until 14 is marked. It refuses every session move until the floor is 14 (`session_rows/gate.rs` asks for 13 today) | To a release without the guard. Nothing is held, so nothing is let go |
| 2 | The bootstrap release of the Controller on the host is one that reads 14 | The same |
| 3 | After R1 is accepted, activation of R2, which may write 14. Running release, rollback target and bootstrap read 14, so the host sets its floor to 14 | To R1 |
| 4 | The first attempt to move a session marks 14 in the ledger, together with 13, in a commit before the move. From that commit on the guard holds and slows, also if the move is refused or cut short and no session has moved | Releases without the guard are refused by the host and by the ledger |

That is two activations and one change of the bootstrap pin. R1 can travel with the next
planned batch, so it costs **one extra activation**, two if it travels alone. This slice
is required.

### Attempts that add nothing

- An effect that may have been sent and cannot be verified is never repeated. That
  stays.
- Other effects, reconciliations and deliveries that fail use the counter that their row
  already has. Delays double up to 5 minutes. After 300 attempts, about a day, the row
  is held and the owner is told. Its outcome stays "unknown". It never becomes "not
  sent" by a limit.
- Failures that are not counted today (`unavailable` in `driver.rs`: 1 s or 30 s for
  ever) count too, with the same delays, but apart from the ten failures of the entry
  itself. A backup that pauses writing, or a full queue, offered nothing and does not
  count.
- Waiting for a known hold, or for a Machine that is not connected, is no attempt if
  nothing was offered. It is looked at each 5 minutes at most, or when the event comes.
- A delivery that is itself wrong still parks after ten attempts, and now raises the
  same alarm.

### Prompts

The same table has balances for **automatic** prompts. A prompt is a person's only if
both its content and its trigger are the owner's (`compute_dispatch_origin`). Unknown
counts as automatic.

| Automatic prompts | Size | Refill | Most in 10 min / 1 h / 24 h |
| --- | --- | --- | --- |
| Per session | 40 | 12 an hour | 42 / 52 / 328 |
| Per account, any Provider | 60 | 45 an hour | 67 / 105 / 1,140 |
| Per Claude account | 50 | 35 an hour | 55 / 85 / 890 |

- For a session actor the point is taken in the commit that marks the prompt as leaving.
  Only a prompt that was refused **before it got to the dispatcher** gives its point back,
  once and in the same commit. From there on a Machine may have been asked for a worker,
  also over a connection that came and went, so it stays paid; otherwise a worker that
  fails at each start would be free. A point goes back only into the balance it came from:
  one that was full since, or that the owner released, gets nothing. Sending the same frame again in the transport is no new prompt. If the ledger cannot store it, the automatic prompt waits.
- At zero only **automatic** prompts of that session or account wait, with a reason that
  people see, until the owner releases them. This hold is its own. It never touches an
  account hold or a manual pause, and it ends neither.
- A person's prompt passes the automatic ones that wait, and pays nothing. It passes them
  when it leaves; the stored order and requests stay as they are. Persons do not pass each
  other. A program that asks to send something now is refused (`prompts_held`), and nothing
  changes. All present
  gates and account holds still apply to it. They are asked first and are not loosened.
- A prompt that waits here sets no timer.
- **The button.** The session shows held automatic prompts at its composer while something
  is queued, and names a Claude account as one. The button asks the present route
  `delivery-hold/release` for exactly the holds that were shown. The session itself carries
  a number that stands for the holds that apply to it, so every open client hears of a hold
  of the account, of a second hold beside the first, and of a release. The route takes only a person who is signed in to the app and
  owns the session: no agent, automation, queue or device credential. A second press, also a
  late one, changes nothing.
- **After a release**, also of one session only, the automatic prompts of the whole account
  leave at least 30 s apart, for an hour and across restarts. Without this, all its sessions that waited would send at the same
  moment. When the last one left is kept apart from the points for these 30 s: a refund, a
  full balance or another release does not change it. The pace of Claude accounts is older, stays as it is and applies too. A prompt that
  may have arrived is not sent again.
- **A change of the agent** takes the queue to a new session with a balance of its own. If
  something held the prompts that does not hold those of the new session as well, the new
  session gets a hold of its own in the commit that takes them over, also beside one of its
  account. They wait there for the same button.
- **The slow retry** of a refused notice (once an hour, ten times) goes on after a hold as
  before: other prompts that pass do not end its wait, and only a try that was sent counts.
  Each notice has its own tries and hour while it is queued. One rule of the session,
  asked when a prompt is about to leave, says what sends it: its slow retry when that is due;
  the return of its Machine, or of its worker from any stopped state to a running one; and a
  person who asks for it. Nothing else does: no end of a turn, change of the queue, repeated
  or stopped status, request of a program, or command that maintenance decided earlier.
  Admission and the preview of maintenance use the same rule.
- **For a person's prompt a refused notice is not there.** It passes it always, with a hold
  or without. The stored order stays, and automatic prompts behind the notice wait with it.
- Sessions of Claude have no slow retry, so nothing of the last two points applies there. A
  refused notice leaves as it does in the Hub, also at the end of a turn.

Every path that can carry a prompt, and when the limit covers it:

| Path | Before the first move | Before the mass move |
| --- | --- | --- |
| Queue of a session actor, with its notices, wakeups and calls | **Yes** | Yes |
| The same session after it went back to the Hub | **It does not go back while its prompts are held**, with the reason `automatic_prompts_held`; the commit that decides looks again. After the release: no, as today | Yes |
| Queue of any other Hub session (`dispatch_one`): notices, wakeups, scheduled drafts, call rounds | No, as today | Yes |
| Prompts that a Pack asks for (`automation.start_run`, swarms) | No, as today: one at a time with a pause | Yes |
| Direct prompts: automations, workflows, external intake, local session API, start of a call | No, as today | Yes |
| Superagent follow-ups | No, as today | Yes |
| Steers (`send_delivery.rs`), also those of agents | No, as today | Yes, an automatic one pays |
| Side questions (`BtwAsk`) | No, as today; only a signed-in client can ask | Yes: needs the mark of a person, else it pays |
| Recovery or restart that sends a stored frame again | Same command: free | Same |
| Requests that a native agent or its subagents make inside a prompt | **Never**. Matrix does not see them in advance | Never |

For the last column, sending needs a permit value that only the balance or a signed-in
request can make. The point is always taken in the ledger, also for prompts whose record
is in the main Store. The order is: all present gates and account holds; then the point,
durably; then the record in the main Store; then the transport. A crash after the point
loses it. No crash can give a prompt without a point. A Home without a ledger keeps the
same table in its main Store. `RemoteRuntime::reserve_for_write` refuses a prompt or
steer without a permit, and `RemoteRuntime::btw`, which has a channel of its own to the
Machine, does the same for side questions.

**Claude.** Session actors send no prompt to Anthropic at all; `session_lane.rs` refuses
it until Stage 8. So an actor storm cannot reach a Claude account through a session
actor. The first session is chosen idle and without open calls or watches between it and
other sessions. Its agent can still start calls and write to Hub sessions, exactly as
today and through the Hub's gates; those get this limit with the last column. Stage 8
must not begin without it.

### Worker starts: what the Controller can promise

The Machine is frozen for this migration. The Controller can bound the **start
commands** that it gives out. One such command can cause up to six launches inside the
Machine (three tries for changed credentials, in two generations). The Machine does not
restart a worker on its own (`Restart=no`), but a cutover of worker generations, a roll
of a Provider or a reset starts declared workers again. Those follow a command of the
Controller, with one command for many sessions.

A session actor asks for a worker only to send a prompt, and that prompt is paid whether
the worker comes or not. So its automatic starts are bounded by the limit on prompts.

For all other paths the promise is only: before the mass move (slice 3), start commands are counted
durably per session and account, and an alarm is raised at 20 in 10 minutes for one
account. **Nothing is held**, because no normal value was ever measured, and a deploy or
a Machine that comes back legitimately starts many workers. A limit follows later on the
measured numbers. The brake for a Controller that crashes in a loop is separate work.

### What a host caller does after a refusal

A refused direct call wrote nothing. Checked in the code: no caller drops input that it
would keep after another error of the ledger, and none repeats faster than each 2 s,
except the one immediate second try of a client's command.

| Caller | After a refusal |
|---|---|
| Client command to a session | Tried once more, then the ledger is asked: "not stored". The client may repeat it with its ID |
| Queue maintenance of a session | Error. The next look, 2 s later, decides anew from the state |
| Reports of the Hub and the Machine | Kept in memory in their order, tried each 2 s. A stop loses them as it does today |
| Leases and notices from rows of the main Store | Error. Before the row exists the lease is given up or ends at its deadline; after it the follower repeats |
| Prompt of the superagent | Error, nothing sent. Its next round decides anew |
| Pause and view at the start; settling of moved drafts | Noted in the Store or the ledger, and repeated at the next start or round |
| Move of a session | The ledger is asked who has it, as after any failed commit |
| Catalog, library, preferences, calls, tasks, workflows | Error to the caller. Recorded removals and transfers are resumed |
| Notifications | The row stays due, and the next round takes it |
| Automations, swarms | Error to the caller. Only "stale revision" is repeated at once |
| Session supervisor, quota | Error. The next observation carries the whole state again |
| Admission of a session | Error to the caller, who repeats it with its ID |

### The alarm

An alarm is a row of its own, written in the commit that stores the hold. A thread outside
the actor runtime reads the rows that are not told each 5 s. It

1. logs the signal;
2. hands the alarm to a **receiver**, with a priority and an ID that is the same at every
   try. It uses no actor, no effect and no notification place, sends no web push, and does
   not care whether a client is open;
3. writes the incident as a best effort with a 2 s limit, so it cannot delay the alarm.

Core knows only the interface of a receiver. The first one is a file for a program of the
host, because that way exists already:

```text
Matrix ── owed/list.json ──▶ reporter, each minute ──▶ control plane ──▶ Hermes
       ◀── stored/list.json ──┘         (its signed report)   (its outbox)
```

Matrix marks the row told when the control plane says that it has **stored** the alarm: it
has committed it to its durable storage before it answers. From then on the control plane
owes it to Hermes and tries until Hermes accepts it. An alarm that is owed is never dropped. So Hermes has
it at most 90 s after the hold, while the cloud is reachable: 5 s to the file, 60 s to the
next report, the rest for the requests. After a start of the host it is one minute more.
Each step may be repeated, and `(incident, state)` keeps it one message. A confirmation
of something that Matrix does not offer means nothing, and none ever releases a hold.

The host makes both directories. Each side reads the file of the other and cannot write
it. Without them Matrix runs as always. A missing or old file is reported as "could not be
read", never as "no alarms", and is an alarm of the control plane after 10 minutes. The list
has at most 100 alarms and a report 8 KiB; the most urgent go first.

| Alarm | Priority |
|---|---|
| The whole Home is slowed, or the writer stands still | P1 |
| Work waits for the owner; a try or turn gave up | P2 |
| A lane is only slowed; only counted, because the format is not marked | P3 |

Whether work waits for the owner is copied from the hold into the row.

**The end.** The commit that removes a hold also writes the end of its alarms: of the note
and of the hold. That is a release by the owner, the next use of a lane that has half of its
balance back, or the thread, which looks for such lanes that nobody uses. It never ends a
hold that waits for the owner. The end is told after the beginning was, with the same
incident, and closes the episode in Hermes. Alarms without a hold (`attempts`,
`failed_turns`) are never ended by a program, and their text says that a person closes them.

While nobody confirms an alarm, the hold stays in force and the row stays untold, also after
a release. An untold row is never removed, nor one whose end is still to come. The operator
command lists the holds and, apart from them, every alarm that is still untold. Nobody is
reached in that time; the log says so. In the client, only held automatic prompts are shown, see "Prompts".

A second, independent task watches the writer in memory only: work that waits or runs, and
the last successful commit. After 30 s without one its alarm is in the same file, also while
the ledger cannot be read. It ends after an hour without another stop. After a restart of
Matrix the control plane ends it, as soon as the file says that the new process has changed
the ledger and committed that. The new process itself says that it is over only after such a
commit; that its writer does not stand still is not enough. A restart alone ends nothing: if nobody had taken the alarm yet, the new process reads it
from its own last list and goes on offering it, with the same incident. That alarm and its
end always have a place in the list, however many others wait. If the whole process is dead, the
missing health check is the alarm of the control plane.

An alarm has closed words, numbers and times only: no session, account, title or message.
The control plane has the sentences, one for each kind of hold:

- **Automatic prompts** (`prompts`): "Open the session in Matrix and press *Let automatic
  prompts go on*."
- **Any other hold that waits**: it waits until the owner releases it on the host of the
  Home.

Both say that the owner's own prompts still go through. The first sentence is released
after the button, never before it.

**Slow storms.** Once an hour the same task lists each open item (notice, lease, call,
effect) that is older than 24 h and has been tried in the last hour, and each lane that
used more than half its size. This reads the ledger. It is new code, not part of the
present digest.

**New signal code, approved.** All fields already have a projection:

```toml
[codes."actor.work_held"]
level = "error"
channel = "tracing"
owner = "components/server-runtime/src/actor_runtime/guard.rs"
disposition = "fix"
description = "work of an actor was stopped and waits for the owner"
fingerprint = ["reason", "operation"]
fields = { "reason" = "scalar", "operation" = "scalar", "session_id" = "scalar", "count" = "scalar", "pending" = "scalar", "age_ms" = "scalar" }
```

`reason`: `lane`, `new_actors`, `home`, `prompts`, `attempts`, `failed_turns`, `starts`,
`writer_stuck` or `slow`. `operation`: the two kinds, such as `notices>session`.
`count`: points used. `pending`: entries that wait.

### Limits cannot be weakened by configuration

The numbers are constants in Rust Core, each with a test that pins it. A setting or a
Pack may lower them, never raise them. Business actors in TypeScript get the same
limits, because the writer applies them.

### Prevention

1. **Bounded test helpers.** Those that run "until nothing is left" stop after 2,000
   turns and print the busiest lanes.
2. **Search for livelocks.** A seeded test runs real actors with a virtual clock, random
   order, crashes and refusals. It then stops all input, leaves each outside condition
   as it is, and lets 24 hours pass. No lane may use more than half its size. The guard
   only reports here, so that it cannot hide a loop. First for sessions, notices,
   watches and calls.
3. **One retry function**, `retry(key, attempt, policy)`: doubling delays up to 5
   minutes, and one waiting wake for each key. Actors with many waiting items use one
   wake for all.
4. **Declared connections.** Each kind of actor lists what it sends to which kind. Each
   cycle names its stop condition and its test. An undeclared connection fails the tests
   and the deployment of a Pack.

## Migration / Compatibility

| Slice | Content | Before |
| --- | --- | --- |
| 0 | The fix of the known loop, which exists on a branch; bounded test helpers | The first move |
| 1 | Lanes, Home and new actors; attempts; automatic prompts of session actors, with a person's prompt passing them, and no way back to the Hub while they are held; one wake for all overdue timers of a session; alarm; operator command; button for held automatic prompts; tests below | The first move |
| 2 | Format 14: R1, R2 and the floor | The first move |
| 3 | Permits on every prompt path; count of start commands with its alarm; hourly report; search for livelocks of the four kinds | The mass move |
| 4 | Declared connections, retry function, an overview of all holds, limit on start commands | Later, or before the first business actor in TypeScript |

**Before the first move of one idle Codex session** these must be shown, not waited for:

- the present ledger copy and the recorded load of 28 days of sessions cause no hold. At
  double load at most the holds listed below occur, all of them of automatic prompts;
- the loop of this document, in its fast and slow form, is held, with one alarm;
- a Machine away for an hour with 40 overdue timers, and 100 waiting notices for one
  session, hold no lane.

**Before the first automation or swarm moves**, a hard condition: `automation.start_run`,
`swarm.start_worker` and `swarm.wake_member` take their point from the limit on prompts
(slice 3), **or** every lane that can cause them waits for the owner. Today neither is
true in full, because the lane of the host is only slowed. The code holds the other two
lanes by the kind of the actor (`PROMPT_UNPAID`). A kind leaves that list only in the
change that makes it pay. A new kind of actor outside of sessions whose effects prompt
goes on the list first; no test finds one that is missing.

An earlier version said that 100 waiting notices cause no hold at all. That is wrong. Each
notice is a prompt of its own, so 40 leave by themselves, then the limit on prompts holds
the rest and the owner is told. That is what the limit is for, and the owner releases it.

| Proof | State |
| --- | --- |
| Known loop, 40 rounds a second | Recorded: 112,822 turns of the test in which it was found. Both lanes are held after 13 s |
| Known loop with its 2 s wake | Held in under 30 minutes, with a clock of the test |
| The same loop asking each 5 minutes, at double load, for a week | Not held and not slowed. 12 rounds an hour are no storm. Only the hourly report of slice 3 tells |
| Machine away, 100 notices | Waiting costs nothing: the balances stay the same. No lane is held |
| 40 overdue timers | With the separate fix of the timers. Without it they make 780 wakes, which can slow the lane of own wakes and never holds it |
| Present ledger at double load | No hold, every lane at 0%. **It proves almost nothing**: 590 turns in 3.9 days, all calls of the host, because no session has actors yet |
| Recorded load of 28 days, from the times of the sessions | No hold. The highest are the prompts of one session with 45%, of one Codex account with 40%, and the whole Home with 36% |
| The same at double load | Three balances of automatic prompts are held, of sessions and of Codex. No Claude account (60%). The whole Home reaches 72%, no other lane more than 6% |

**The derived load.** `tools/guard-load.py` reads times and kinds of rows from the main
Store, never contents, and turns them into what the handlers would add. The costs per
prompt, call and restart are assumed, and are above those measured with the fake Machine
(`a_prompt_and_a_restart_cost_no_more_than_the_derived_load_says`). The last 7 days: 619
sessions, 3,346 prompts, 1,694 of them automatic, one restart in the busiest hour. "50 at
once" lays the busiest hours of 50 sessions over each other, which did not happen.
Highest use in percent of the limit:

| Balance | As it was, 1x / 2x | 50 at once, 1x / 2x |
| --- | --- | --- |
| Whole Home | 16 / 33 | 8 / 45 |
| Host to notices | 3 / 6 | 3 / 6 |
| Notices to session, session to notices | 2 / 5 | 2 / 5 |
| Call to notices | 1 / 3 | 1 / 3 |
| Host to session | 0 / 2 | 0 / 2 |
| Agent to session | 0 / 1 | 0 / 1 |
| Effects to session, person, host to call | 0 / 0 | 0 / 0 |
| Automatic prompts of one session | 17 / **100** | 17 / **100** |
| Automatic prompts of the Claude account | 22 / 60 | **134 / 402** |
| Automatic prompts of the busiest other account | 13 / 38 | 16 / 85 |

- **False holds.** Over the real order of 7 days, and also of 28, none of the three limits
  on prompts would have been reached. At double load in 7 days one session is held once.
  In 28 days sessions are held twice and accounts twice, if the owner releases each hold
  after an hour, so that one balance can be held again.
- The first session is held at 1.99 times its load, the Claude account at 2.57 times.
- 50 busy sessions at once reach the limit of the shared Claude account already at 1x: 29
  of them make 101 automatic prompts in an hour. In random draws, 15 such sessions never
  reach it, 20 in 1% and 25 in 74% of the draws. The limit
  stays: so many at once on one account are what it is there to stop.
- **What the owner sees and does.** One alarm says that automatic prompts wait, and the
  session says it too, with the reason and since when. The session still takes the owner's
  own prompts. The owner presses *Let automatic prompts go on* there and confirms once, which
  fills that balance again. An operator can do the same on the host of the Home (`GET` and
  `POST /api/home-admission/v1/deliveries`), and has to for every other hold.
- **Not in the data**: edits of drafts, inserts into the queue, repeated sends of one
  message, retries, wakes, and sessions that were purged. The load has no wakes at all.

**Before the mass move**, instead of a week: at least 100 finished agent turns on at
least three moved sessions, among them a call, a watch, a notice while the session
works, one restart of the Controller and one lost connection of the Machine. No hold,
and no lane above half its size. Events that do not come by themselves are caused on a
test session. It is a condition on what was seen and can be met in one or two days. If a
lane is above half, its cause is found first; the number is not simply raised.

**Rollback.** See the three steps above. Holds need no conversion.

### Proof by removal

Each protection has a test that fails when only that protection is taken out:

| Remove | Test that must fail |
| --- | --- |
| Balance of a lane | Two actors that answer each other are held after 600 answers each |
| Check before the turn | At zero, a turn that would send a prompt or give a lease changes no row; after release it runs once |
| Counting in the savepoint | Messages of Core and settled effects in a loop reach zero. A replay: free. A failed commit: no points lost |
| Free turns without additions | 5,000 waiting messages that add nothing are all served |
| Lanes instead of actors | Every lane of `session:X` at zero: a person's prompt leaves and its end frees the place |
| Choice before the limit | 16 actors whose first entry is held: the entries of all others, and the other lanes of the 16, are served |
| Refusal is no failure | An entry refused in the commit keeps its place, time and tries |
| Alarm row of its own | Release before the task looks: Hermes still gets it, and a late mark silences no later alarm |
| Marked format | Without mark 14 the same storm is only counted and told |
| Stored balances | A kill after each commit of the storm: the total stays the same as without kills |
| Limit on new actors | A chain that makes a new actor in each turn is held; an existing session is served as before |
| Attempts | An effect whose answer is always "try again" is held after 300, outcome unknown |
| Limit on prompts | Lanes switched off, a storm that asks for prompts: the fake Machine gets 41 in the first 5 minutes at most, also with a restart after each. A person's prompt still leaves |
| Release by the owner only | An agent, an automation, the queue, a token of a person and another person are refused, and the hold stays. MCP refuses before it asks |
| Spacing after a release | Three sessions of one released account: one prompt leaves, the next after 30 s, also after a restart. One released session: another of its account waits as well |
| Time that never goes back | An hour that was paid out is not paid out again when the clock goes back and returns; the spacing holds too |
| Generation of a balance | Ten late refunds after a release leave the new balance as it is |
| Second look at the way back to the Hub | A hold that comes between the look and the commit keeps the session |
| Hold that goes along | The agent changes while prompts are held: the message of the person leaves, the held prompt waits in the new session |
| Tries of a refused notice | Twelve hours with a hold use up no try; after the release it leaves once |
| End of a turn is no try | A person's prompt passes a refused notice and the hold ends: the end of that turn, a pause and a repeated status send nothing |
| One rule for a refused notice | All pairs of 14 causes and 3 kinds of head, for notices and prompts, with Claude and without: exactly four causes send a refused notice |
| Judged at the actor | Maintenance decides, the Machine refuses, the late command comes: nothing leaves |
| A person passes it | No hold: the person's prompts leave at once and at the end of each turn, the order stays, the automatic one behind the notice waits |
| Commit before the end of the writer's alarm | The new process has committed nothing: the alarm stays open for hours, and ends after a write |
| Time of the last departure | The only prompt after a release is refunded and the process starts again: the next one of the account still waits its 30 s |
| Own hold beside that of the account | The hold of the new account is released elsewhere: the session that brought its own still waits |
| Tries of each notice | Two refused notices take turns at the head for 100 hours: ten tries each |
| Number of the holds | A hold comes beside another and then replaces it: three different numbers |
| Place of the writer's alarm | 150 open alarms: the next process still finds it, open or ended |
| Last list of alarms | The process ends before anybody has the alarm of the writer: the next one offers it with the same incident |
| Alarm outside the actors | All places busy, `principal:` held: the receiver has it. Nobody confirms: the hold stays, the row stays untold, and it is told once when somebody does. The control plane ends right after it stored the alarm: Hermes still gets it, once |
| Format 14 | A release that reads 13 refuses a ledger in which a session has moved |

### Not covered

- Loops inside an agent, a worker, a Machine or a provider's client.
- One turn that never ends. Packs have a deadline, Rust turns have none.
- Free space on the disk. Growth is bounded, not the space left.

### Not verified

- At most 20 additions per agent turn. That the wave after an outage fits 600 points is
  a test above, not a fact.
- Normal numbers of new actors and of worker starts.
- The time per turn. The guard adds one small row write to a turn that adds something.
  Target: under 5% more.
- Whether every caller of the host can keep its input after a refusal. Slice 1 lists
  them.

## Delta

### ADDED req-st0rm1: What background work adds is bounded in every lane

Every entry added to the ledger without a person MUST be paid from the balance of its
lane, in the same commit. At zero, messages of another actor, and the own wakes and
effect reports of automations and swarms, MUST wait until the owner releases them. All
other lanes MUST be slowed to their refill. Inputs stay unchanged
and in order. A person can always send, and a finished prompt always frees its place. No
configuration can raise a limit.

- Verified-by: manual:The tests in `actor_ledger/tests/guard.rs`. Each protection was
  taken out in turn, and a test failed. With them `actor_ledger/tests/guard/storms.rs` and
  `claude_safety_tests/actor/storms.rs`. Open: attempts of effects.

### ADDED req-st0rm2: Balances and holds survive restart and rollback

A restart MUST NOT give credit or release a hold. Only the owner releases. A session
MUST NOT move before every release that a rollback can select has the guard.

- Verified-by: manual:`a_kill_after_each_turn_gives_a_loop_nothing` and
  `until_the_ledger_is_marked_the_guard_only_counts`,
  `a_release_without_the_guard_refuses_a_ledger_with_a_moved_session` and
  `sessions_move_only_when_the_host_refuses_older_releases`.

### ADDED req-st0rm3: Automatic prompts have limits of their own

Automatic prompts MUST be counted durably per session and account, apart from the lanes.
At the limit only automatic prompts wait. A person's prompt passes, and account holds
and manual pauses are never changed. An automation or swarm MUST NOT move before its prompts
are counted too, or before every lane that can cause them waits for the owner.

- Verified-by: manual:`held_prompts.rs`, `held_prompt_tests.rs` and
  `automatic_prompts_wait_for_the_owner_by_session_and_account`,
  `a_storm_of_prompts_ends_at_its_limit_whatever_restarts` and
  `a_worker_that_never_comes_is_not_started_without_end`. For the lanes of the others
  `automations_and_swarms_wait_for_the_owner_instead`. Slice 3 names the tests of the
  other paths.

### ADDED req-st0rm4: The owner hears of a hold

Hermes MUST have every hold in at most 90 s while the cloud is reachable, without
an actor, an effect or the notification domain. It MUST count as told only when the control plane has
stored it, that is, has committed it to its durable storage before it answers. The control
plane then owes it to Hermes until Hermes accepts it, and an alarm that is owed MUST never be
dropped, also not by a crash after it was stored. Hermes then has it once. While neither
can be reached, the hold MUST stay in force, and the alarm MUST be kept, tried again with
delays until it is accepted, and listed by the operator command. The end
of a hold MUST be told too, and only a release or a balance that recovered ends one. The alarm
contains no message text.

- Verified-by: manual:Slice 1 names the alarm test here, and the control plane has
  `a confirmed alarm of Matrix survives a crash before Hermes has it, and comes once`.

### ADDED req-st0rm5: Loops are searched for before production

Each test helper MUST bound its turns. The gate MUST run the search for livelocks with
the guard only reporting.

- Verified-by: manual:Slices 0 and 3 name the helper test and the search here.

## Verification

- Verified-by: manual:Run the three proofs named before the first move, and the
  condition before the mass move.
