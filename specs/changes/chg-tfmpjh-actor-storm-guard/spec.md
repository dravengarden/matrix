# Limits, alarms and tests against actor storms

Status: approved by the owner on 2026-12-25, in the form with format 14 before the first
move. A second review round is running; slice 1 is being built.

| Decided by the owner | |
| --- | --- |
| Scope | Slices 0 to 2 before the first move, slice 3 before the mass move |
| Signal code | `actor.work_held`, exactly as below |
| Release | Only by the owner. No time, restart or build releases a hold |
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
| Lane of an actor, own wakes, Core or an agent | 600 | 5 a minute | **Held** until the owner releases it |
| Lane of effect reports or the host | 3,000 | 10 a minute | Held |
| Lane of a person | 3,000 | 60 a minute | "Busy, retry". Never held |
| New actors made without a person, whole Home | 500 | 10 a minute | Inputs for actors that do not exist yet are held |
| Whole Home, without persons | 10,000 | 5 a second | Lanes wait for points; those with the most left go first. The last 2,000 are for effect reports and the host |

Rules:

1. **Before a turn**, the lane must have a balance above zero and no hold. The driver
   looks before it starts the turn, and the writer looks again in the commit. If it says
   no, the commit is undone, and the input stays in the queue as it was.
2. **In the same savepoint** the writer counts all entries added since it began, also
   those that Core sends, and takes the points. No path can add an entry without being
   counted. A replay of a known operation adds nothing and is free.
3. The last turn may bring the balance below zero. One turn may add at most 1,000
   points; more is an error of that turn. So any lane adds at most its size + 1,000 +
   refill.
4. At zero the same commit stores the hold. A held lane is not served. Its entries stay
   unchanged and in order. Other lanes of the same actor go on.
5. A direct call on a held lane is refused before anything is written, with a stable
   error. Its caller still has its input. Each caller of the host is listed with what it
   does then.
6. Core's own rows never fail because of a hold. Their message is stored and waits in
   its lane.
7. Only the owner releases, by an operator command first and a button later. "Release"
   fills the balance. "Discard" gives waiting messages back to their senders as
   undelivered, as for a deleted actor, so a lease or a call gets an end. Wakes and
   effect reports cannot be discarded, because nobody else would end what waits for
   them. No time, restart or new build releases anything.

Today `Foreground` means "someone waits" and is also used by agents and the host. The
source is therefore a new, explicit value that defaults to the host. Only a signed-in
request can say "person".

**The loop above** adds one entry in each of its three lanes per round, so the first of
them is held after about 600 rounds: some 15 s in the test's form, about 25 minutes with
the 2 s wake, sooner with several notices. The slow form costs some 1,900 turns until
then instead of 130,000 a day. The session, its owner and the notices of other sessions
go on. The worst endless loop that is never held stays under 5 additions a minute: 7,200
a day in one lane, about 5 MB. The report by age below finds it.

**A named weakness.** A lease request that waits in a held lane can pass its 60 s
deadline. When it is served, it is answered "ended", so the work does not start and its
owner is told. That is what happens today after a long delay.

### Exact balances, restart and rollback

Balances and holds are one small table in the ledger: lane, points, time, hold, reason,
told. A row is removed when its balance is full again and nothing is held. A crash or
restart gives no credit, because points and turns are one commit. Refill uses the wall
clock but never exceeds the size, so a jump forward gives at most one full balance.
After a jump back the stored time is set to now, without credit.

`user_version` stays at 1, because the table only adds. That alone is **not** safe for a
rollback: an older release would ignore the holds and go on with the loop. So the guard
is a kind of ledger data with a **format number**. `READER` is 13 today, so the next
free released number is **14**. The provisional numbers (1001 to 1003 in main, others on
branches) do not take it. The planned kind `WORK` then gets 15, unless it is released
first; numbers follow the release order.

| Step | Release | Rollback then |
| --- | --- | --- |
| 1 | R1 reads 14 and does not write it. The guard already works in it, with its table | To a release without the guard. No session has moved, so nothing depends on it |
| 2 | After R1 is accepted, activation of R2, which may write 14. Running release and rollback target both read 14, so the host sets its floor to 14 | To R1, with the same guard and the same holds |
| 3 | The first session move marks 14 in the ledger, together with 13. It answers `rollback_release_unverified` before step 2 | Releases without the guard are refused by the host and by the ledger |

That is two activations. R1 can travel with the next planned batch, so it costs **one
extra activation**, two if it travels alone. Without the number it costs none beyond R1,
but only a rule for people then prevents a rollback to a release without the guard.

### Attempts that add nothing

- An effect that may have been sent and cannot be verified is never repeated. That
  stays.
- Other effects, reconciliations and deliveries that fail use the counter that their row
  already has. Delays double up to 5 minutes. After 300 attempts, about a day, the row
  is held and the owner is told. Its outcome stays "unknown". It never becomes "not
  sent" by a limit.
- Failures that are not counted today (`unavailable` in `driver.rs`: 1 s or 30 s for
  ever) count too, with the same delays.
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

- The point is taken in the commit that marks the prompt as leaving, keyed by its stored
  command. Sending the same command again is free. If the ledger cannot store it, the
  automatic prompt waits.
- At zero only **automatic** prompts of that session or account wait, with a reason that
  people see, until the owner releases them. This hold is its own. It never touches an
  account hold or a manual pause, and it ends neither.
- A person's prompt passes the automatic ones that wait, and pays nothing. All present
  gates and account holds still apply to it. They are asked first and are not loosened.
- A prompt that waits here sets no timer.

Every path that can carry a prompt, and when the limit covers it:

| Path | Before the first move | Before the mass move |
| --- | --- | --- |
| Queue of a session actor, with its notices, wakeups and calls | **Yes** | Yes |
| Prompts of Packs (own lane, one at a time with a pause) | **Yes** | Yes |
| Queue of a Hub session (`dispatch_one`): notices, wakeups, scheduled drafts, call rounds | No, as today | Yes |
| Direct prompts: automations, workflows, external intake, local session API, start of a call | No, as today | Yes |
| Superagent follow-ups | No, as today | Yes |
| Steers (`send_delivery.rs`), also those of agents | No, as today | Yes, an automatic one pays |
| Side questions (`BtwAsk`) | No, as today; only a signed-in client can ask | Yes: needs the mark of a person, else it pays |
| Recovery or restart that sends a stored prompt again | Same command: free | Same |
| Requests that a native agent or its subagents make inside a prompt | **Never**. Matrix does not see them in advance | Never |

For the last column, sending needs a permit value that only the balance or a signed-in
request can make. `RemoteRuntime::reserve_for_write`, the last common step before a
Machine, refuses a prompt, steer or side question without one. It cannot take the point
itself, because it runs under transport locks, and the command does not say who asked.
The permit is therefore taken before the command enters the transport.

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

So the promise is only: start commands are counted durably per session and account from
the first release, and an alarm is raised at 20 in 10 minutes for one account. **Nothing
is held**, because no normal value was ever measured, and a deploy or a Machine that
comes back legitimately starts many workers. A limit is decided on the measured numbers
before the mass move. The brake for a Controller that crashes in a loop is separate work
and stays separate.

### The alarm

The hold row is the alarm's own outbox: a hold without the mark "told" is owed. A task
outside the actor runtime reads it each 5 s. It

1. logs the signal;
2. sends the push **directly** with `src/web_push.rs`, to the owner's subscriptions,
   which it keeps in memory. It uses no actor, no effect, no notification place, and
   does not care whether a client is open;
3. writes the incident as a best effort with a 2 s limit, so it cannot delay the push.

It marks "told" when a push service has accepted one push, else it tries again with
delays up to 5 minutes. Target 30 s from the hold. Without a subscription there is no
push; the client shows the hold, and the signal says that nobody was told. At most five
pushes an hour, then one with the number.

The same task sends a push without the ledger if the writer has had waiting work and no
commit for 30 s. If the whole process is dead, only a monitor outside it can tell; that
is the host's task, not this design's.

Text: "Matrix stopped a loop between `notices:X` and `session:X`. The session still
works. Its automatic notices wait." No message text.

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
| 1 | Lanes, Home and new actors; attempts; automatic prompts of actors, with a person's prompt passing them; alarm; operator command; tests below | The first move |
| 2 | Format 14: R1, R2 and the floor | The first move |
| 3 | Permits on every prompt path; count of start commands with its alarm; hourly report; search for livelocks of the four kinds | The mass move |
| 4 | Declared connections, retry function, button, limit on start commands | Later, or before the first business actor in TypeScript |

**Before the first move of one idle Codex session** these must be shown, not waited for:

- the present ledger copy and the recorded busiest hours of prompts, at double load,
  cause no hold;
- the loop of this document, in its fast and slow form, is held, with one push;
- a Machine away for an hour with 40 overdue timers, and 100 waiting notices for one
  session, cause no hold.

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
| Counting in the savepoint | Core sends in a loop: held. A replay: free. A failed commit: no points lost |
| Free turns without additions | 5,000 waiting messages that add nothing are all served |
| Lanes instead of actors | A person sends to `session:X` while its lane for `notices:X` is held, and the turn ends |
| Stored balances | A kill after each commit of the storm: the total stays the same as without kills |
| Limit on new actors | A chain that makes a new actor in each turn is held; an existing session is served as before |
| Attempts | An effect whose answer is always "try again" is held after 300, outcome unknown |
| Limit on prompts | Lanes switched off, a storm that asks for prompts: the fake Machine gets 41 in the first 5 minutes at most, also with a restart after each. A person's prompt still leaves |
| Direct push | All places busy, `principal:` held: one push within 30 s |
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
lane, in the same commit. A lane at zero MUST be held before its next turn. Its inputs
stay unchanged and in order, and other lanes, persons and other actors go on. No
configuration can raise a limit.

- Verified-by: manual:Slice 1 names the tests of "Proof by removal" here.

### ADDED req-st0rm2: Balances and holds survive restart and rollback

A restart MUST NOT give credit or release a hold. Only the owner releases. A session
MUST NOT move before every release that a rollback can select has the guard.

- Verified-by: manual:Slices 1 and 2 name the restart and format tests here.

### ADDED req-st0rm3: Automatic prompts have limits of their own

Automatic prompts MUST be counted durably per session and account, apart from the lanes.
At the limit only automatic prompts wait. A person's prompt passes, and account holds
and manual pauses are never changed.

- Verified-by: manual:Slices 1 and 3 name the tests for each path of the table here.

### ADDED req-st0rm4: The owner hears of a hold

Every hold MUST be handed to a push service within 30 s, once, without an actor, an
effect or the notification domain, if the owner has a subscription. It contains no
message text.

- Verified-by: manual:Slice 1 names the alarm test here.

### ADDED req-st0rm5: Loops are searched for before production

Each test helper MUST bound its turns. The gate MUST run the search for livelocks with
the guard only reporting.

- Verified-by: manual:Slices 0 and 3 name the helper test and the search here.

## Verification

- Verified-by: manual:Run the three proofs named before the first move, and the
  condition before the mass move.
