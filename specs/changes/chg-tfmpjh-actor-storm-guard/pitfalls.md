# Pitfalls of the actor model met so far

A report for the owner, who decides about each general option. No option here is
decided. The storm design is in [spec.md](spec.md). Sources were read for this
report; what could not be checked is marked. "Days" are estimates of agent work,
without reviews.

## Ranking

| When | Pitfall | Recommendation |
| --- | --- | --- |
| **Before the first live move** | [1 Storms](#1-storms-and-livelocks) | General: slices 0 to 2 of the design |
| | [4 A held entry blocks a person](#4-a-held-entry-blocks-a-person) | For the storm's own hold now; owner decides about the other holds |
| | [5 Effects with unknown outcome](#5-effects-whose-outcome-is-unknown) | Local rules are right; add one crash matrix |
| | [6 Retries without delay or end](#6-retries-without-delay-or-end) | Count attempts now (slice 1); one retry function later |
| | [7 Two owners during the move](#7-two-owners-during-the-migration) | General: one checked list of all reports |
| | [11 Two databases restored apart](#11-two-databases-restored-apart) | Local fix is enough |
| | [13 Parked work that nobody sees](#13-parked-work-that-nobody-sees) | General: the alarm of the design |
| **Before the mass move** | [3 Starvation](#3-new-messages-starve-wakes-and-retries) | General: order by the time an entry became ready |
| | [9 Clock jumps](#9-jumps-of-the-wall-clock) | Small general rule |
| | [10 Racing tests](#10-tests-that-race) | General: "wait until taken" helper, simulation |
| | [12 Messages before their cause](#12-messages-that-come-before-their-cause) | Local fix is enough; add to the simulation |
| | [14 Start cost of all actors](#14-every-start-reads-all-actors) | Load on demand, if the limit is missed again |
| **Later** | [8 Authority of messages](#8-who-may-send-what) | General: declared connections, before the first business actor |
| | [2 Slow recipient](#2-a-slow-recipient-holds-the-others) | Local fix is enough |

## 1. Storms and livelocks

**What happened.** Two actors answered each other for ever, each turn a success.
**Now.** Nothing stops it. **Others, option, cost.** See [spec.md](spec.md): a
durable balance for each pair of actor and source, a hold of only that pair before its
next turn, limits on automatic prompts, and an alarm of its own.
**Recommendation.** Accept slices 0 to 2 before the first live move, slice 3 before
the mass move.

## 2. A slow recipient holds the others

**What happened.** The driver took a batch of due entries for all actors and
waited for the whole batch. One Pack at its deadline delayed everybody.
**Now.** Sessions, other Rust actors and Packs have 16 places each. A place is free
as soon as its own turn ends (`driver.rs`).

**Others.** This is the bulkhead: Pekko advises
[separate dispatchers](https://pekko.apache.org/docs/pekko/current/typed/dispatchers.html)
for work that blocks. Its `throughput` limits how long one actor keeps a thread.
**Option.** Places per component, so that one Pack cannot take the places of
another; half a day. **Recommendation.** Local fix is enough while few Packs run.
Look again before the first business actor with slow turns.

## 3. New messages starve wakes and retries

**What happened.** A message has no due time, so it sorted before every wake and
retry of all actors. Enough busy actors took all places. **Now.** Between actors
the oldest queued entry goes first. **Still open:** inside one actor the order is
`due_at_ms, id`, and a message has due time 0. So an actor with a steady flow of
messages never gets to its own wakes, effect results with a retry, or retries.

**Others.** Erlang keeps
[the order of one sender to one receiver](https://www.erlang.org/doc/system/ref_man_processes.html)
only, and a receiver can pick. Pekko has
[priority and control-aware mailboxes](https://pekko.apache.org/docs/pekko/current/mailboxes.html),
which can starve the low priority in turn. Both are choices for the receiver, not
a fairness rule. **Option.** Keep `due_at_ms` as the only test of whether an
entry **may** run, with 0 for a message, so that a jump of the clock never delays one.
Choose the **order** apart from it: in turn, one due wake or retry, then one message,
each by entry number. That is a change of one query, without a new column or
trigger. Writing the commit time into `due_at_ms` instead was considered and
rejected: after a jump back of the clock new messages would wait, also in an older
release after a rollback. **Cost.** Half a day with tests. **Recommendation.** Do it
before the mass move. The bound to test: at most one message of the same actor goes
before a wake that is due.

## 4. A held entry blocks a person

**What happened.** A session's queue sends its head only. If the head is an
automatic wakeup that is held (account, Machine, second automatic start), a prompt
that a person wrote later waits behind it for as long. The Hub behaves the same, and
the comparison tests demand that. **Now.** The person can use "Send now" or delete
the head. The queue shows the reason.

**Others.** SQS keeps strict order in
[one group](https://docs.aws.amazon.com/AWSSimpleQueueService/latest/SQSDeveloperGuide/using-messagegroupid-property.html)
and advises a
[dead letter queue](https://docs.aws.amazon.com/AWSSimpleQueueService/latest/SQSDeveloperGuide/avoid-backlog-with-the-same-message-group-id.html)
so that one bad message does not block the group. Pekko lets an actor
[put aside](https://pekko.apache.org/docs/pekko/current/typed/stash.html) what it
cannot handle yet, with a fixed bound. **Option A.** A held automatic entry steps
aside: the next entry of a person may pass, automatic entries never pass a
person's, and a person's entries keep their order. **Option B.** Two queues, person
and automatic. It changes what the client shows. **Cost.** A: one day in the pure
rules, with the Hub changed the same way or a named difference in the comparison.
B: three days. **Recommendation.** A. The storm design needs it at once for its own
hold: a person's prompt passes automatic ones that wait for that reason. For all
other holds, before the mass move. It is a change of behaviour that people see, so
the owner decides. It sends nothing more: the held
entry stays held, and the person's prompt still passes every gate.

## 5. Effects whose outcome is unknown

**What happened.** Three forms. A prompt could be offered again although the first
offer might have arrived. A crash between doing and recording leaves no record. An
older copy of the ledger can call a prompt "never sent" that did leave.
**Now.** "May have been sent" is committed before the send. A prompt is Class 3: it
is never repeated, ends as unknown, and only evidence or a person settles it. The
lane's word "not sent" counts only if the actor still agrees.

**Others.** No system removes the window. Temporal
[repeats an activity](https://docs.temporal.io/activity-definition) whose worker
died before it reported, and asks for idempotent activities. Orleans is
[at most once by default](https://learn.microsoft.com/en-us/dotnet/orleans/implementation/messaging-delivery-guarantees)
and at least once with retries. Stripe moves the answer to the receiver: the same
[idempotency key](https://docs.stripe.com/api/idempotent_requests) returns the first
result. A provider's prompt has no such key here, so "at most once, then ask" is
the only safe choice. **Option.** One test table for all kinds of effects: kill at each
of the six crash points that exist, times first try, restart and restored copy;
expected is at most one frame at a fake Machine. **Cost.** Half a day.
**Recommendation.** Keep the rules, add the table before the first live move.

## 6. Retries without delay or end

**What happened.** Refused prompts were offered every 2 s for ever; a program could
start a failed session again and again; refused notices ask every 2 s without an end,
which is the loop of pitfall 1. Two retries have no end and add no entry, so a limit on
entries does not see them: effects that are "not ready" or fail, and deliveries that
fail as "unavailable". **Now.** The others are fixed or being fixed by themselves: only
a refusal that can pass is offered again, one automatic start after a failure, a
delivery parks after ten failures. A **refusal** is no failure, so that last limit
does not see it.

**Others.** Temporal's default doubles from 1 s to 100 s and is
[unlimited in number](https://docs.temporal.io/encyclopedia/retry-policies), with a
list of errors that are not retried. Amazon's guidance is backoff with
[jitter, a limit, and a token bucket](https://builder.aws.com/content/3EumjoZascWd1oZiEgL8ORlv3qE/timeouts-retries-and-backoff-with-jitter)
for retries. Erlang supervisors
[give up](https://www.erlang.org/doc/system/sup_princ.html). **Option.** The one
function `retry(key, attempt, policy)` of the storm design, and a check that no other
code makes a wake from its own refusal. Better still, no polling: who refuses "not
yet" remembers the asker and tells it once. That adds state and a new way to lose a
message, so the slow retry stays as a net. **Cost.** One day, in slice 4.
**Recommendation.** General. Fix the known loop now; slice 1 counts all attempts and
holds a row after 300, with its outcome still unknown.

## 7. Two owners during the migration

**What happened.** While the Hub and actors both exist, some events reached only the
Hub: the end of a notice, an answer, the release of an edited row, a restore from the
Trash. The actor waited for ever, or decided on old facts. **Now.** Marks and a fence
decide who owns a session. Reports go to the actor in order and are repeated. After a
start the actor is compared with the real state. Several cases were found one by one
by random comparison.

**Others.** The migration pattern asks for one
[facade that routes, and an adapter between old and new](https://learn.microsoft.com/en-us/azure/architecture/patterns/strangler-fig);
it warns about shared stores. **Option.** One closed list of events that end or
answer something. Each names who tells the actor, what repairs it when the report is
lost, and its test. A check compares the list with the places in the Hub that change
such state; those are already fingerprinted. **Cost.** One day, mostly reading.
**Recommendation.** General, before the first live move. It ends with the Hub, so do
not build a framework for it.

## 8. Who may send what

**What happened.** A session took control messages about a lease from any actor. A
Pack could have addressed Rust actors or used an effect ID of Core. After the row of a
lease's holder is gone, it is unclear who may end the lease. **Now.** Packs may only
write to Packs. Effect IDs of Core have listed prefixes. A lease message counts only
from the actor of that work. The session keeps the row of every lease until its own
purge, so an ended lease stays ended.

**Others.** Chubby gives the lock's holder a
[sequencer](https://www.usenix.org/legacy/event/osdi06/tech/full_papers/burrows/burrows_html/index.html)
that servers check, and a delay before a lost lock is given again. A
[rising fencing number](https://martin.kleppmann.com/2016/02/08/how-to-do-distributed-locking.html)
lets the resource refuse an old holder. Erlang and Pekko treat an address as the
permission: who has it may send. **Option.** The declared connections of the storm
design also name the message types; the ledger refuses the rest in the sender's
commit. The sender's name is set by the host, never by the payload. Each lease carries
a generation that every later message must repeat; the holder's deletion is an "end"
by the host. **Cost.** One day beyond the declaration itself. **Recommendation.**
General, before the first business actor in TypeScript; until then the local checks hold.
Whether today's leases already have what the generation
gives was not checked in code.

## 9. Jumps of the wall clock

**What happened.** The order of entries, due times, deadlines of leases and the age
of operations use the wall clock. No incident is known. A jump forward fires all wakes
and ends leases early; a jump back delays them. Tests with two clocks did disagree.
**Now.** Revisions and entry numbers decide order between messages. A Rust actor sees
one time per turn.

**Others.** Erlang separates
[monotonic time for intervals, system time for display and unique integers for order](https://www.erlang.org/doc/apps/erts/time_correction.html).
Kleppmann shows a lock that two hold
[after a jump](https://martin.kleppmann.com/2016/02/08/how-to-do-distributed-locking.html).
**Option.** One host clock for actors: it follows the wall clock and never goes back
within a process. A jump of more than a minute raises a signal, and overdue wakes are
spread. Order uses entry numbers, never time. After a restart with a clock that went
back, wakes and leases wait longer; messages do not (3). **Cost.** Half a day.
**Recommendation.** Small general rule before the mass move, together with 3. Prompts
are protected by their spacing in any case.

## 10. Tests that race

**What happened.** Tests looked for a committed state after a fixed wait, or before the
copy for the Hub was updated. 1 of 40 runs failed on a busy host. A helper that made
wakes due at once also hid the real speed of a loop and turned it into a hang.
**Now.** Such tests ask a question that is answered behind the reports.

**Others.** FoundationDB runs a whole cluster
[in one thread, repeatable from a seed](https://apple.github.io/foundationdb/testing.html).
Pekko's tests use
[probes and a clock moved by hand](https://pekko.apache.org/docs/pekko/current/typed/testing-async.html).
**Option.** (a) One helper "wait until entry N is taken and shown", and a check
against new fixed waits in actor tests. (b) The seeded search with a virtual clock of
slice 3. **Cost.** (a) half a day, (b) in slice 3, with the storm guard only reporting, so that it cannot hide a loop.
**Recommendation.** Both. A complete
simulation of the process is not worth it: SQLite and Tokio stay real.

## Found in the migration's specification

### 11. Two databases restored apart

**What happened.** The main Store and the ledger can come from different backups. Then
both sides, or neither, may claim a session. **Now.** Marks on both sides, a floor
file on the host, and "hold everything when nobody knows". Nothing is sent until a
person decides. **Others.** The usual cure is one database, or an
[agreed epoch that old holders fail](https://martin.kleppmann.com/2016/02/08/how-to-do-distributed-locking.html);
the ledger's epoch does the latter for its own part. **Recommendation.** Local fix is
enough. It ends when all is in one ledger. Rehearse one restore of each kind before the
first live move.

### 12. Messages that come before their cause

**What happened.** "End" of a lease can come before the lease, "withdraw" before the
notice, "over" before "arrived". **Now.** The rules remember the early message and
answer the late one with "ended". **Others.** Pekko promises order only
[for one pair and direct sends](https://pekko.apache.org/docs/pekko/current/general/message-delivery-reliability.html);
a third actor breaks it. That holds here too, and a retry breaks order even for one
pair. **Recommendation.** Local fix is enough. The search of slice 3 must
shuffle every pair of messages that belong to one item; an hour or two.

### 13. Parked work that nobody sees

**What happened.** After ten failures an entry is parked. That writes a log line and
waits for an operator command. The owner hears nothing, and the partner may wait for
ever. **Others.** Cloudflare
[deletes after the last retry](https://developers.cloudflare.com/queues/configuration/dead-letter-queues/)
without a dead letter queue, and deletes from that queue after four days if nobody
reads it. Lambda
[tells the owner](https://docs.aws.amazon.com/lambda/latest/dg/invocation-recursion.html)
of a stopped loop. **Recommendation.** General and cheap: the signal, incident and
push of the storm design with the reason `failed_turns`, in slice 1. That push goes out
directly. The present notifications are themselves an actor with effects, so they
cannot report their own failure.

### 14. Every start reads all actors

**What happened.** One rehearsal of the start with all sessions as actors took
3,826 ms; 3,000 ms are allowed. Later work made it faster, and the specification still
asks for a measurement on live data. **Others.** Orleans
[creates an activation on demand](https://learn.microsoft.com/en-us/dotnet/orleans/host/configuration-guide/activation-collection)
and removes idle ones after 15 minutes. Pekko does the
[same after 2 minutes](https://pekko.apache.org/docs/pekko/current/typed/cluster-sharding.html).
**Option.** Read a small list at the start and each actor at its first use; about two
days, because the session list needs some fields of all. **Recommendation.** Only if
the measured start is over its limit again.

## Common causes

1. **Success was taken for progress** (1, 6). Limits counted failures only.
2. **"Not yet" had no owner** (4, 6, 7, 13). Someone waits, and nobody has the duty to
   tell or to give up. Each wait should name who ends it and what happens if they do not.
3. **Rules lived in the code of each pair** (7, 8, 12). The declared connections put
   them in one checked place. This is the one general mechanism with the widest use.

Order of work, if the owner agrees: storm slices 0 to 2 with 13 and the first part of 4;
the tables of 5 and 7; the first live move; then 3 with 9, the rest of 4, slice 3 with
10; the mass move; then slice 4 with 6 and 8.

## Question for the owner

Only one: may a person's prompt pass an automatic one that is held for **any** reason
(pitfall 4)? The rest follows the recommendations unless the owner objects.
