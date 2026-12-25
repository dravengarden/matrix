# Limits, alarms and tests against actor storms

Status: draft for review. It changes no code. Code references are to the driver
that serves sessions, other Rust actors and Packs with 16 places each.

## Context

The other pitfalls of the actor model met so far are in [pitfalls.md](pitfalls.md).

In a test, two actors kept each other busy for ever. Every turn succeeded, so
the limit of ten failed attempts and the daily budget for effects never applied.
The log grew and nobody was told.

One round was: `notices:X` tells `session:X`; the session answers "refused, not
mine yet"; `notices:X` sets a wake and tells it again. That is three turns, two
messages and one wake.

| Measured in the two copies of that ledger | Value |
| --- | --- |
| Turns in 956 s | 129,554; mean 136/s, highest second 151 |
| By actor, highest minute | `notices:X` 5,573; `session:X` 2,787 |
| Failed attempts, parked entries | 0, 0 |
| Entries waiting at any time | 1 |
| Growth of the file | 93 MB, about 720 bytes a turn with almost empty state |

**The same loop is slow in production.** The wake waits 2 s. The test helper sets
it due at once, which made the loop fast. Outside the test, one notice makes
90 turns a minute for as long as the condition holds: 130,000 turns and 93 MB a
day. A limit of 600 turns a minute would never see it.

| Measured on one live installation | Value | What it cannot show |
| --- | --- | --- |
| Actor ledger, 3.6 days | 362 turns; at most 4 in a second, 5 a minute and 39 an hour for one actor; no message, wake or effect at all | Sessions are not actors yet, so this says nothing about normal message rates |
| Agent turns, 30 days (15,211), clock windows | Per session at most 12 in 10 min, 33 an hour, 120 a day. Whole Home 9 a minute | How many actor turns one agent turn makes. This design assumes at most 20 |
| Prompts sent, 28 days (7,548 rows), highest sliding window of 10 min / 1 h / 24 h | Per session 13 / 38 / 146. Per account 21 / 72 / 577. Per Claude account 18 / 55 / 446 | Rows of deleted sessions are missing |
| Worker starts | Not measured | No table was found that counts them |

## Options & Trade-offs

### Why the starting idea is not enough

| Idea | Verdict |
| --- | --- |
| Depth limit of 64 on each message, wakes included | **Not a limit here.** It would stop each honest timer after 64 rounds. If a timer resets it, it misses the loop above. It does not see fan-out (depth 6 with ten recipients each is a million turns), and it is lost through effects and the outside world. It also needs a new column. The budget below stops the same loops without it |
| 600 turns a minute per actor | Misses the production form of the very loop that started this work |
| Rate per pair | Kept, but only to choose **what** to cut, not as a second limit |
| First slow down, then pause | No slow stage. A slowed loop can stay just under the limit for ever. A budget of 600 is used up in 7 s, which is cheap enough |
| Pause the actor | **Rejected.** A person who waits for that session would wait too. Cut the looping connection instead |
| 500 a second for the Home | Too high: the whole storm made 151 |
| Separate ceilings for prompts and starts | Kept. They do not trust anything above them |
| No automatic restart loop | Kept |

### What mature systems do

| System | What it does | Here |
| --- | --- | --- |
| AWS Lambda | Counts invocations of one chain in a trace header; stops the next after [about 16](https://docs.aws.amazon.com/lambda/latest/dg/invocation-recursion.html); on by default; drops that event, not the function; tells the owner, mail at most once a day and up to 3.5 h late. Loops through services that do not pass the header are not seen | Take: on by default, stop the event and not the function, one message per problem. Reject the counter: it has the same blind spots. Reject the late alarm |
| Erlang/OTP | A supervisor that sees more than [1 restart in 5 s](https://www.erlang.org/doc/system/sup_princ.html) by default stops its children and itself. [`max_heap_size`](https://www.erlang.org/doc/apps/erts/erlang.html#process_flag/2) kills a process, checked only at garbage collection; the docs advise to log first. [`long_message_queue`](https://www.erlang.org/doc/apps/kernel/trace.html) reports once at a high mark and again below a low mark. `message_queue_data` only says where messages are stored. Reductions share time fairly and stop no loop | Take: measure first, report once, and give up instead of restarting for ever. The queue length is no signal here: it was 1 |
| Akka/Pekko | Mailboxes are [unbounded by default](https://pekko.apache.org/docs/pekko/current/typed/mailboxes.html); full bounded ones drop to dead letters or block the sender. `throughput` is [only fairness](https://pekko.apache.org/docs/pekko/current/typed/dispatchers.html). Restarts can be [limited in a time](https://pekko.apache.org/docs/pekko/current/typed/fault-tolerance.html). Sharding [passivates](https://pekko.apache.org/docs/pekko/current/typed/cluster-sharding.html) idle actors after 2 min | Take: dead letters as a place to look. Reject dropping and blocking; two actors that block each other never go on |
| Orleans | [Call cycles](https://learn.microsoft.com/en-us/dotnet/orleans/grains/request-scheduling) dead-lock until a timeout unless the chain is allowed back in. The per-grain [queue limits](https://github.com/dotnet/orleans/blob/main/src/Orleans.Runtime/Configuration/Options/SiloMessagingOptions.cs) are 0, which means off, and a message is forwarded at most twice. [Load shedding](https://learn.microsoft.com/en-us/dotnet/api/orleans.configuration.loadsheddingoptions) is off by default | A lesson: limits that are off by default protect nobody |
| Cloudflare | One request may cause [32 Worker invocations](https://developers.cloudflare.com/workers/runtime-apis/bindings/service-bindings/). A Durable Object has [one alarm](https://developers.cloudflare.com/durable-objects/api/alarms/), a new one replaces it, with 6 retries from 2 s doubling. A single object has a soft limit of [1,000 requests a second](https://developers.cloudflare.com/durable-objects/platform/limits/). Queues retry [3 times](https://developers.cloudflare.com/queues/configuration/dead-letter-queues/), then delete the message unless there is a dead letter queue | Take: a named wake replaces the earlier one. Reject deleting |
| Temporal | A history warns at 10,240 events or 10 MB and [ends at 51,200 or 50 MB](https://docs.temporal.io/cloud/limits); [continue-as-new](https://docs.temporal.io/workflow-execution/continue-as-new) starts a fresh one | Take: a limit on the total, which is what catches slow storms. A budget that refills replaces continue-as-new |
| Dapr | Re-entrant calls into one actor stop at depth [32](https://docs.dapr.io/developing-applications/building-blocks/actors/actor-reentrancy/); off unless enabled | Synchronous calls only. Actors here have none |
| Ray | Advises the caller to [bound its open tasks](https://docs.ray.io/en/latest/ray-core/patterns/limit-pending-tasks.html) | Advice is not a limit |
| IPv6, mail | A packet is [discarded at hop limit 0](https://www.rfc-editor.org/rfc/rfc8200.html#section-3). Mail servers should refuse only at [100 or more `Received` lines](https://www.rfc-editor.org/rfc/rfc5321.html#section-6.3) | Fits copies of one message. A turn makes new messages, so the count is only as good as the code that passes it on |

Nobody offers the whole: a limit for turns that succeed, durable across a
restart, that spares the rest of the actor.

## Decision & Invariants

### Why a budget on new work is complete

A turn takes one entry from the queue. If it adds none, the queue gets shorter,
so a backlog of any size ends by itself. An endless storm must add entries, from
turns or from outside. So the budget counts **what is added**, not what is
taken: a session that works off 5,000 messages after an outage pays nothing.

Finitely many actors with bounded additions make finitely many turns in any time.
If a storm creates new actors without end, the Home's pace bounds it.

### Four layers

| Layer | Limit | At the limit |
| --- | --- | --- |
| 1. Actor budget | Ordinary actor: 600 points, +20 a minute. Actors that serve many (`principal:`, `library`, `catalog:`, `quota:`) and each Core domain as a sender: 3,000, +60 a minute | Cut the busiest connections of this actor |
| 2. Home pace | 6,000 points, +10 a second | Background turns run at 10 a second, oldest first. Nothing is cut |
| 3. Prompts and worker starts | Table below | Hold the automatic prompts of that session or account |
| 4. One turn | At most 1,000 new entries | The turn fails like any other bad turn |

**Price.** Each message, wake and effect that a turn adds costs 1 point, plus 1
for each full 16 KiB of its payload. A turn started by the host or an agent, and
not from the queue, costs 1 more, since such turns can form a storm from outside
without adding anything. The report of an effect is free; the effect was paid.

**The owner.** A turn that a signed-in person asked for is not charged to the
background budget and never cut. It has its own budget of 3,000, +60 a minute,
so that a broken client is bounded too; beyond it the client gets the existing
"busy, retry". Today `Foreground` means "someone waits". Slice 1 lists each call
site; requests of agents and of the host's own loops count as background.

**Reach.** Any time W holds at most 600 + W/3 s additions of an ordinary actor.
The loop above would have ended after 7 s and about 900 turns. In production
form it ends after 15 minutes instead of never; with ten notices, after one
minute. An endless storm below 20 a minute stays possible: at most 28,800 turns
and about 20 MB a day per actor. The daily list below finds it.
The Home adds at most 864,000 entries a day, about 0.6 GB at the measured size.

The number 600 rests on an assumption: 12 agent turns in 10 minutes with 20
additions each make 240. Slice 1 records the lowest balance of each kind of actor
before the mass move. A legitimate minimum under 200 stops the move until the
cause is known.

### The cut

The ledger's writer thread decides inside the commit, so there is no race and no
half state.

1. A background turn whose cost exceeds the balance still commits its state. The
   actor's additions since the budget was last full are counted per connection: recipient,
   own wake, or kind of effect. Each connection with a quarter or more of them is
   cut. If none has that much, all background connections of this actor are cut.
2. A message or wake on a cut connection is stored as **parked**, with the error
   `storm:1:<build>`. That is the state that already exists after ten failed
   attempts. An effect is stored unsent, with a due time that never comes and the
   same error in `effect_schedule`.
3. All else goes on: owner commands, other connections, results of effects, and
   everything that others send to this actor. It has a floor of 20 points after
   a cut, so that a cut does not starve its other work.
4. A cut connection keeps at most 100 parked entries. A turn that would add
   more is not committed. Its input waits 5 minutes, without counting as a failure.

In the loop above, the message and the wake each make half of the additions of
`notices:X`, so both are cut. The session actor is not touched.

Nothing is dropped. A cut can leave the other side waiting, just as a parked entry
does today; the alarm says so. A person can still send, stop and read, because
those turns are never cut. A prompt that such a turn asks for passes layer 3 only.

**Release.** Time or a restart never releases a cut. Two things do:

- The owner chooses "Try again" or "Discard" in the notice.
- A Controller or Pack of another build starts. It releases **one** entry per
  cut connection, once per build, because the usual cure is a fix. If the
  connection adds fewer than 60 entries in the next 10 minutes, the rest follows
  at 20 a minute. Otherwise it is cut again and the same incident is updated,
  without a new push.

An effect that can prompt or start a worker never leaves through a release. It
settles as certainly not sent, and the session decides anew, as after any refusal.

### Prompts, worker starts and provider requests

These counters sit at the last common gate, where the command for a Machine is
written. They serve the Hub and the actors alike and read nothing from layers 1
and 2. All prompts count; only automatic ones (from notices, calls, agents,
timers) are held.

| Automatic, sliding window | 10 min | 1 h | 24 h |
| --- | --- | --- | --- |
| Prompts per session | 25 | 75 | 300 |
| Prompts per account | 40 | 140 | 1,100 |
| Prompts per Claude account | 36 | 110 | 900 |
| Worker starts per session, provisional | 6 | 24 | 60 |
| Worker starts per account, provisional | 20 | 60 | 240 |

- The prompt numbers are about twice the highest sliding window measured, owner
  included. All present gates,
  spacing and account holds stay and are asked first. So a Claude account can
  only ever get less than today.
- An owner's message passes the table, once per client message ID, up to twice
  the numbers. An actor cannot set that mark; only the signed-in request does.
- At a ceiling the session's queue is paused with a reason, through the existing
  pause. For an account the existing account hold is used. Neither ends by
  time. The owner's next message or "Continue" ends it.
- A refused prompt makes no retry timer.
- After a restart the counts come from the stored dispatches. Where none are
  stored (starts), each window begins half used.
- Requests that a native agent makes inside one prompt are not visible to Matrix
  in advance. This design bounds prompts and starts, and says so. Requests that
  Matrix itself makes (usage, catalogue) keep their own rate limits; slice 2 adds
  a test that no actor can start one outside them.

### Storage, restart and rollback

- No new table, column or format number. The parked flag, the error text and
  the due time exist, and the present release already obeys them. So a rolled
  back release leaves every cut entry alone, but it does not count.
- Therefore **the first live session moves only when the rollback target
  contains slice 1 as well**, enforced like the present floors.
- Balances use the monotonic clock, so a jump of the wall clock neither refills
  nor empties them. Only the rebuild below reads stored times; a time in the
  future counts as now.
- Balances live in the writer's memory. They change only when a commit
  succeeds. On an actor's first background turn after a start, the balance is
  rebuilt from its last turns (`log` by actor and revision, `seen_ops` for time
  and origin), at most 600 rows. This counts turns, not additions, so it is an
  estimate; it gives at least 100 and at most the full budget. The Home begins
  with 1,000.
- Cuts are read from the parked rows before the driver starts. A crash in a
  storm therefore keeps every cut, and each restart adds at most 100 turns per
  actor. The host's limit on failed starts bounds the restarts.
- Discarding a storm's entries lets the usual pruning remove its rows. Receipts
  stay for their 30 days.

### Cost

Normal case per turn: one lookup in a map and some integer arithmetic on the
writer thread, no extra SQL. Memory: about 200 bytes and at most 16 counted
connections per actor; actors with a full budget are forgotten. Target, to be
measured: under 2% more time per turn and under 5 microseconds.

### Limits cannot be weakened by configuration

The numbers are constants in Rust Core. A setting or a Pack may lower them, never
raise them or switch them off. Raising one needs a commit that changes the
constant and the test that pins it, with the measurement in its message. There is
no exception per actor. An actor that needs more has the wrong design, or belongs
in the short list of shared kinds in the same file.

### Reporting

The writer hands each cut to a small task outside the actor runtime. That task
uses no actor, place or background queue. It

1. logs the signal at once, which works even if the ledger is stuck;
2. writes one runtime incident, with the ledger's urgent class;
3. creates one `failure` occurrence for the push that exists today. That loop
   looks every second and collects for 3 s.

Target: push handed over within 10 s of the cut, limit 30 s. A cut happens at
most 7 s into a storm like the one above.

One problem is one incident: key = the two actors in sorted order. More cuts of
the same pair update it. At most five storm pushes go out per hour, then one that
gives the number. The incident ends when no parked entry of it is left.

Text of the push: "Matrix stopped a loop between `notices:X` and `session:X`.
The session still works. Automatic notices to it wait." The incident shows:
actor, partner, connection, additions and rate, start, build, how many entries
are held, whether prompts are held, and the buttons Try again and Discard. It
shows no payload and no message text.

An occurrence needs a session. It is the session that owns or is named by the
actor; else the configured triage session; else only the incident and the signal.

**New signal code, needs the owner's approval.** It also covers entries parked after
ten failures, which today only reach the log:

```toml
[codes."actor.work_held"]
level = "error"
channel = "tracing"
owner = "components/server-runtime/src/actor_runtime/guard.rs"
disposition = "fix"
description = "work of an actor was stopped and waits"
fingerprint = ["reason", "actor_kind", "partner_kind"]
fields = { "reason" = "scalar", "actor" = "scalar", "actor_kind" = "scalar", "partner" = "scalar", "partner_kind" = "scalar", "connection" = "scalar", "additions" = "scalar", "window_ms" = "scalar", "since_ms" = "scalar", "held" = "scalar" }
```

`reason` is `actor_budget`, `home_pace`, `prompt_ceiling`, `start_ceiling` or
`failed_turns`. `actor` can contain a session ID, as other codes do.

The existing daily digest gets one list: actors with more than 3,000 additions
in a day. It finds slow storms and needs no new code.

### Prevention

1. **Wakes have a floor.** A wake made by a background turn is due at least 1 s
   after the commit. The requested time stays as it is; only the due time moves.
2. **Trying again is one function.** `retry(key, attempt, policy)` replaces a hand
   made "wake me again". It doubles from the first delay to 5 minutes, and
   the next wake with the same key replaces the last. The attempt number travels in
   the wake. A policy names its end: a count, a deadline, or "until this event",
   and an event policy keeps the 5 minute pace.
3. **An answer needs no answer.** Messages are `tell` or `answer`. The handler of an
   `answer` gets an outbox that cannot address the sender. TypeScript and Rust use
   the same two types.
4. **Declared connections.** Each kind of actor lists what it sends to which kind.
   A check builds the graph. Each cycle must name its stop condition on one
   edge, from a closed list (`once_per_command`, `counted`, `deadline`,
   `backoff_until_event`), and a test that proves it. An undeclared connection
   fails tests and, for a Pack, the deployment. In production it is a signal,
   not a refusal, so that a gap in the list stops no session.
5. **Every test harness is bounded.** Helpers that run "until nothing is left" stop
   after 2,000 turns and print the busiest connections. No test may use its own
   endless loop; a check looks for calls of `deliver_due` outside the helpers.
6. **Search for livelocks.** A seeded test runs real actors with a virtual clock,
   random order, crashes and refusals. Then it stops all input, leaves each outside
   condition as it is (for example, a session that never becomes free), and lets
   24 hours pass. Each open item (a notice, a lease, a task) may then add at most 300
   entries, about one in 5 minutes. The loop above makes 130,000. The seed is printed, and seeds
   that failed are kept.
7. **The gate** runs 5 and 200 seeds of 6. A nightly run takes more seeds.

## Migration / Compatibility

| Slice | Content | Must be live before | Size, estimate |
| --- | --- | --- | --- |
| 0 | Fix of the loop found; bounded test helpers | Merge of the current batch | 100 lines |
| 1 | Budget, cut, Home pace, turn limit, wake floor, incident, push, signal, operator commands to release | **First live session**, in the running release and in its rollback target | 900 lines with tests |
| 2 | Ceilings for prompts and starts at the common gate | **First live session** | 500 lines with tests |
| 3 | Livelock search; declared connections; `retry` and `answer`; buttons; daily list | **Mass move** | 1,200 lines with tests |
| 4 | The same types in the TypeScript SDK | First business actor as a Pack | 300 lines |

Work, estimate and not a fact: about half a day of agent work each for slices 1,
2 and 3 including their gates, one hour each for 0 and 4. Reviews, and at
least one week of balances from live sessions between slice 1 and the mass move,
come on top.

Slices 1 and 2 are on from their first release. Only a few low-rate actors are
live now, so an early mistake costs little. Before they ship, both run against a
copy of the present ledger and the stored prompts; no cut and no hold may result.

**Rollback** is the previous release. Cut entries stay parked there and can be
released with the existing operator command. No data has to be converted.

**Order with other work.** The loop with a fixed 2 s wake must be fixed first.
Otherwise slice 1 cuts the notices of each session that the Hub holds for more
than 15 minutes.

### Proof by removal

Each protection has a test that fails when only that protection is taken out:

| Remove | Test that must fail |
| --- | --- |
| Actor budget | Two actors that answer each other for ever stop within 1,000 turns |
| Counting additions, not turns | 5,000 waiting messages that add nothing are all served without a cut |
| Cut of a connection only | A person sends to a session whose notices are cut, and its turn ends |
| Reading the cuts at the start | A storm, a kill, a restart: the loop does not go on |
| Home pace | A chain that creates a new actor each turn stays at 10 a second, and an owner command commits as fast as without it |
| Ceiling | The budgets switched off in the test, a storm that asks for prompts: the fake Machine gets 25 and no more |
| Restore of the counts | The same with a restart after each prompt |
| Alarm outside the runtime | All 48 places busy and the storm running: the push is handed over within 30 s, once |
| Release per build | Same build started ten times: nothing is released |

### Not covered

- Loops inside an agent, a worker or a provider's own client.
- A single turn that never ends. The Pack deadline covers Packs; a Rust turn has none.
- The free space of the disk as such. Growth is bounded, not the space left.

### Open questions for the owner

1. Approve the signal code `actor.work_held` and its fields?
2. Approve the ceilings for prompts and starts, and that a hold ends only by the
   owner's action, not by time?
3. May a new build try one entry of each cut connection by itself, or should
   that need the owner too?
4. Which session gets the push for actors that belong to no session?

### Not verified

- The assumption of at most 20 additions per agent turn, and the shared kinds.
- Worker starts: the numbers are a guess until they are counted from the logs.
- The time per turn. No benchmark was run.
- Cloudflare's depth limit for calls between Durable Objects: reports name 16,
  but no official page was found that says so.

## Delta

### ADDED req-st0rm1: Background additions of an actor are bounded and the loop alone is cut

Each background addition of an actor MUST be charged to a budget that no
configuration can raise. When it is spent, the busiest connections of that actor
are parked in the same commit. Owner commands, other connections and other
actors go on. No entry is dropped. The Home paces background turns as a whole.

- Verified-by: manual:Slice 1 names the tests of "Proof by removal" for budget, cut and pace here.

### ADDED req-st0rm2: A cut survives restarts and is never released by time

A cut MUST hold across a crash, a restart and a rollback. Only the owner or, once
per build and with one entry, another build releases it. An effect that can prompt
or start a worker is never sent by a release.

- Verified-by: manual:Slice 1 names the restart, rollback and release tests here.

### ADDED req-st0rm3: Prompts and worker starts have ceilings of their own

The last common gate before a Machine MUST count prompts and worker starts per
session and per account, for the Hub and for actors, and hold automatic ones at
the ceiling until the owner acts. It MUST NOT depend on the actor budgets.

- Verified-by: manual:Slice 2 names the ceiling and restart tests here.

### ADDED req-st0rm4: The owner hears of a storm within 30 seconds, once

A cut or a ceiling MUST be recorded as a signal and an incident and be handed to
push within 30 s, once per problem, without use of an actor and without message text.

- Verified-by: manual:Slice 1 names the alarm test here.

### ADDED req-st0rm5: Loops are searched for before production

Each harness MUST bound its turns. The gate MUST run the livelock search, and each
cycle in the declared connections MUST name its stop condition and its test.

- Verified-by: manual:Slice 3 names the search, the graph check and the harness test here.

## Verification

- Verified-by: manual:Replay the live ledger copy and the stored prompts against slices 1 and 2; no cut and no hold may result.
- Verified-by: manual:Run the loop of this document in its fast and its 2 s form against the release candidate and check cut, incident and push.
