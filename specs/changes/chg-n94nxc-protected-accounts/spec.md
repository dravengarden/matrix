# One protection for accounts that need special care

Status: approved by the owner on 26 December, with steps 1 to 3 before Stage 8.

## Context

Some accounts need more care than others: their provider may close them when traffic
looks automatic, comes in bursts or comes from a changing place. Matrix has careful
rules for this. They grew one by one, and each finds its accounts by the name of a
provider.

The [inventory](inventory.md) lists 57 places that protect an account. Seven of them
have a list of their own that says which accounts have account rules. Each new part of
Matrix, such as the supervisor or an agent that watches the system, must learn them
again.

The owner's idea: one general capability, configured on the actor that holds such an
account. General strategies leave that actor alone and may act freely elsewhere.

**The hard condition.** The accounts protected today stay protected exactly as now,
during the work and after it. This change adds no prompt, probe, retry, restart or
parallel work and shortens no spacing. Workers, launch, plugins, credentials, egress and
usage collection do not change. "Official client only" is a rule for prompts and
sessions; usage collection keeps its own rules.

## Options & Trade-offs

| | A. An actor for each account is the gate | B. One table in Rust Core, read by the present checks |
| --- | --- | --- |
| One place to configure, and strategies can skip it | Yes | Yes |
| Actor stopped, slow or missing | **Every prompt waits, the owner's too** | No such case |
| Answer at the last step | Not possible: that step holds transport locks and cannot wait for a turn | Yes, from memory |
| Hot update can loosen it | Yes, if it is a Pack | No |
| New logic for holds and spacing | All of it | None |

**Decision: B, and it stays B.** The owner's idea is right in what matters: one owner of
the protection, one place to configure it, and general strategies that leave it alone.
One point must change: an actor must not be the lock. When account rows move to actors
later, an actor may store them, but Core judges, and a refusal is stored before the
event of the worker is acknowledged, as now.

An earlier form of this design had a second gate beside the present one, twelve
properties, a setting at run time and a comparison of two running gates. All of that is
cut. The present rules are already good and almost free of provider names. Only their
question "is this one of my accounts?" is not.

What other systems teach:

| Source | Lesson taken |
| --- | --- |
| [NIST SP 800-162](https://nvlpubs.nist.gov/nistpubs/Legacy/SP/nistspecialpublication800-162.pdf) | Deciding and enforcing are two roles. Many places may enforce |
| [Kubernetes disruption budgets](https://kubernetes.io/docs/concepts/workloads/pods/disruptions/) | Deleting a pod goes past the budget. A mark that polite tools respect is not enough |
| [AWS scale-in protection](https://docs.aws.amazon.com/autoscaling/ec2/userguide/ec2-auto-scaling-instance-protection.html) | It does not cover replacement after a failed health check. So each action is listed |
| [Kubernetes admission policy](https://kubernetes.io/docs/reference/access-authn-authz/validating-admission-policy/) | An error rejects by default |
| [Pekko singleton](https://pekko.apache.org/docs/pekko/current/typed/cluster-singleton.html) | One actor for all is a bottleneck and is away for seconds at a handover |

## Decision & Invariants

### The table

One file in Core has a row for each known provider, and for its default account and its
named accounts apart. A row gives a value for five properties. No property names a
provider, and every row can have every value.

| Property | Question | Values, from strict to loose |
| --- | --- | --- |
| `holds` | What stops its use? | Refusals, block and limit; block and limit; nothing |
| `start_spacing` | Do its sessions start one after another while it recovers, and runs always? | 15 s for both; 15 s for runs; none |
| `automatic_starts` | May a session start again with nobody asking? | Once after a failure, never in a crash loop; once after a failure; free |
| `prompts` | How do the prompts of its sessions leave, once actors have the sessions? | One queue with the Hub, one at a time, at most as many turns as the recorded peak of 11; side by side |
| `side_questions` | Are they counted? | One at a time, spaced and limited; free |
| `programs` | May watching agents, the supervisor and repairs act on it by themselves? | Only look and propose; yes, within their limits |

The first version of each row copies what the code does now for that provider and kind
of account. A stricter value later is a release of its own.

**Everything else is enforced elsewhere and is not in the table:** the fixed Machine and
its address, custody of sign-ins, usage reads and resets, the limits on automatic
prompts (chg-tfmpjh), and which account a call or an automation may use. That last one
stays exactly what the owner allowed there.

### Who may change it

The table is part of a release. There is no setting at run time and none from a cloud
control plane, so no actor, agent or hot update can loosen it, and a restart or rollback
cannot lose a setting. An account of another provider becomes protected by its row, in a
release.

The table is a group of its own in the present boundary check. A change fails the gate
until it is reviewed and recorded, and such a release goes alone (chg-zvd8v2). Loosening
a row needs the owner's word. That is a rule for the review; the check records the reason.

### Not known

These are two different cases:

| Case | Automatic work | A person's prompt |
| --- | --- | --- |
| The account, its owner, binding, client and Machine are verified, but its provider has **no row** | Strictest values | Goes, if no hold is known |
| The account, its owner, binding, client or Machine is **not resolved** | Refused | Refused, as now |
| Holds are not loaded or cannot be read | Waits | Waits, as now |

A hold always wins over "goes". So does a hold that is still being stored. A provider in
the repository without a row fails the gate, so the first case can only be a plugin from
outside.

### Where it is enforced

Commands reach a provider's client by several ways. Each keeps its own last look.

| Way | Last look | Change |
| --- | --- | --- |
| Queue of commands | `reserve_for_write` | The write accepts only a private value made there for exactly this command, version and binding. The look is no longer optional: a runtime cannot be made without it |
| Side questions | `btw::admit` | The same private value |
| Hint to finish a turn | At the Hub, for one other provider | It asks the table first. If refused it is dropped, never repeated |
| Commands to a Machine: usage, resets, renewal, sign-in, updates | Rules of their own | Only a full list: each command names its account or says that it uses none, without a default case |
| Collector beside the Controller | Rules of its own | None |

Rules for these looks:

1. **Memory only.** Under transport locks a look reads the stored copy of the account
   and nothing else: no Hub, no runtime, no I/O. What it needs from the Hub is read
   before the locks, as today. A test covers both orders of a hold and a write.
2. **By kind of command.** Prompt, steer, side question, start and replacement are uses:
   a hold stops them. Cancel, stop, drain and fences always pass, because they enforce a
   hold. Sign-in, clear and unblock keep their own way, with the owner's rights and the
   exact revision.
3. **Repeats.** Each command keeps its present recovery rule. A prompt that may have left
   is repeated only to the same live worker, which knows its ID; otherwise it ends as
   unknown and waits for a person. The same ID alone never makes a repeat safe.
4. **Both clocks stay**, the one of the dispatch and the one at the Machine, and so does
   the turn that a run of an automation holds until its handover. They need the session,
   its creation and the release of the account, and get them as today.
5. **Who asked** stays four separate facts: the caller, the origin of the text, the
   trigger, and the stored state of restarts. A person may send a waiting automatic
   notice, and that counts as a person's act, as now. This is decided at dispatch, before
   a worker is prepared, not at the last step.

### Crash, restart, rollback

| Event | Result |
| --- | --- |
| Controller starts | The table is there at once. Holds are closed until loaded. Spacing begins again, as now |
| An actor, a Pack or the watching agent is down or wrong | No effect on the rules or on the owner's prompts |
| Rollback | The older release has the same rules with its own lists. Nothing stored has to be understood by it |
| Restore of an older database | Holds after a restore as configured. The barrier for scheduled resets stays as it is, and its test must pass in every step |

### What programs may do

The program names an action and a target. The host looks up the target and checks when
it runs the action. Whatever is shared with a protected account counts as protected:
Controller, Machine, worker release, ledger, network.

| Action | `programs`: yes | `programs`: propose |
| --- | --- | --- |
| Read Matrix's own records, send an alarm | Yes | Yes |
| Pause automatic prompts for an hour; deliver a parked message again that is no prompt; restart the worker of an idle session | Yes, limited | Propose to the owner |
| Switch a session to this account without being asked | Yes | No |
| Extra reads of its limits | No | No |
| Repeat a prompt with an unknown result | No | No |
| End a hold, raise a limit, sign in | A person | A person |
| Send a prompt of its own; restart the Controller or a Machine; roll back | The owner approves | The owner approves |

An approved action still meets every other rule. A Pack sees `protected: true` on a
session and never needs a provider name. If it ignores the mark, the host refuses.
Calls and automations that the owner set up go on as now.

### The check that keeps it so

A small check finds provider names and the old helper functions in the Rust code that
sets policy and in Packs. New ones fail, unless they are in the table or listed with a
reason. Web, plugins and tests are not searched.

### What does not come together

43 of the 57 places stay as they are. A second lock is worth its price when it runs
elsewhere or fails in another way: the Machine's own floor and lease, the fixed Machine
of the Controller, custody, the refusal of a second start on the Machine, the missing
automation profile, the two locks for the move to actors, the counters of chg-tfmpjh,
the boundary check and `claude_safety_tests`. Reads of usage, scheduled resets and
resets by a person have three different rules on purpose. The lists of the vendor's names
stay too; one test compares them and names each difference with its reason.

## Migration / Compatibility

| Step | Content | Hours | Release |
| --- | --- | --- | --- |
| 1 | The table, with its group in the boundary check, the name check and the test of the vendor lists. Each place in Rust marked `table` asks its old list **and** the table; the stricter answer counts, and a difference is counted and reported | 4 | 1, alone |
| 2 | The private value at the queue and at side questions; the look is no longer optional; the hint asks the table; full lists of commands | 4 | 2 |
| 3 | The two conditions below, for the lane and for timers | 4 | 2 or 3 |
| 4 | `programs` for the supervisor, its Pack and the watching agent | 3 | With the first of them that acts |
| 5 | The old lists are removed, after Stage 8 | 2 | One later release, alone if it touches the boundary |

Together about 17 agent hours, half more or less. Three changes of this kind, each with
1,600 to 1,850 changed lines, took about three to five and a half hours with their
review fixes. These steps are smaller, but tests over all rows are most of the work.
Waiting for a release is not included.

**Before Stage 8, steps 1 to 3 must be live**: 12 hours and two or three releases. No
release moves sessions and changes the boundary at once. **The first Codex sessions wait
for none of this.**

**Holds in two releases.** A hold of a provider that only the table names is first read
and enforced, and stored only by a later release. So the release before the one that
stores it knows it, and going back loses no hold.

### Conditions of Stage 8

They are also in chg-n24pzc. Each needs its test before the two refusals for those
sessions are taken out.

1. **One account, one queue.** The lane of the actors keeps the rule of chg-n24pzc for
   the whole account and not only for each session: prompts of one protected account
   leave one at a time, in queue order, together with those of the Hub, and never more
   turns run side by side than the recorded peak. This counts all turns, whoever has
   them, from when a prompt of an actor waits until its turn ends. An account that only
   has sessions of the Hub keeps its present rule, without a peak. The test uses the real lane, several
   sessions of one account with workers that already run, and sessions of the Hub beside
   them.
2. **One reservation for overdue timers.** The scheduler of the Hub and the actors take
   the turn of an account in one step: look, decide and record under one lock. The test
   lets both ask at the same moment, also while a session changes its owner.

### What proves that nothing changed

- **All rows.** For each provider in the repository, default and named, and for an
  invented one, a test compares the old lists with the table.
- **Existing tests unchanged:** `claude_safety_tests`, and the tests of usage and resets
  over a restart and a restore. New cases cover other providers, default accounts and
  commands to a Machine.
- **Timed runs** against a fake Machine compare every command, retry and collector start
  of the old and the new release, with holds, refusals, a crash loop and a lost
  connection. Each place must have allowed and refused at least once.
- **Live**, the counter of differences stays at zero until step 5. It is an addition, not
  the proof. Nobody makes traffic for it.

| Take out | Test that must fail |
| --- | --- |
| The look at the queue, or the one of side questions | A hold that comes after the first check still stops the write |
| The binding of the private value | Using it for another command, twice, or later does not compile |
| "Not loaded is closed" | With a slow store, a new Controller sends nothing |
| A row of the table | The gate names the provider |
| "The stricter counts" | A wrong looser row changes nothing before step 5 |
| Always letting a stop pass | A blocked account can still be stopped |
| The host's check of an action | A Pack that ignores `protected` restarts no protected worker |

### Not verified

- That every place was found. The scan looked for names and helper functions. The full
  lists of commands in step 2 find a sender that it missed.
- How plugins from outside the repository behave without a row.

### Decisions for the owner

| Decision | Recommended | Otherwise |
| --- | --- | --- |
| 1. One table in Core, read by the present checks, instead of an actor as the gate | Yes | The present lists stay, and each new part of Matrix learns them again |
| 2. A provider without a row counts as protected | Yes | A new plugin gets automatic starts and repairs until somebody thinks of it |
| 3. Steps 1 to 3 before Stage 8 | Yes | The two conditions are needed anyway; the rules would then move by name and be changed again later |

## Delta

### ADDED req-acg201: One table says which accounts have which protection

The rules for holds, spacing, automatic starts, prompts, side questions and programs MUST read
their accounts from one table in Core. Its properties MUST NOT name a provider. Only a
reviewed release changes it, and loosening MUST have the owner's word.

- Verified-by: `test:components/store/src/account_protection.rs::every_row_says_what_the_lists_of_accounts_say`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/protected_accounts.rs::each_row_has_the_protection_it_had`

### ADDED req-acg202: Not knowing is strict

A provider without a row MUST get the strictest values for automatic work. An unresolved
account, owner, binding, client or Machine MUST be refused for everybody. A hold, and
holds that are not loaded, MUST win over every permission.

- Verified-by: `test:components/store/src/account_protection.rs::a_provider_without_a_row_gets_the_strictest_values`
- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/protected_accounts.rs::each_row_has_the_protection_it_had`

### ADDED req-acg203: No write to a client without its last look

Queued commands and side questions MUST be written only with a value made at the last
look for exactly that command. Every command to a worker or a Machine MUST be listed as a
use, a stop or neither. Repeats MUST follow the recovery rule of their command.

- Verified-by: `test:src/remote_runtime/account_gate.rs::a_look_is_used_once_and_at_once`
- Verified-by: `test:src/remote_runtime/account_gate.rs::no_command_is_written_without_a_look`

### ADDED req-acg204: Programs leave protected accounts alone

The host MUST check the target when it runs an action of a program. What is shared with a
protected account counts as protected.

- Verified-by: manual:Step 4 names one test for each row of "What programs may do" here.

### ADDED req-acg205: Two owners of sessions share one account's limits

Before protected sessions move, the lane of the actors and the Hub MUST share the order
and the peak of an account, and MUST take the turn of its overdue timers in one step.

- Verified-by: `test:components/server-runtime/src/server/claude_safety_tests/actor/one_queue.rs::prompts_of_actors_wait_for_room_and_keep_their_order`
- Verified-by: `test:src/core/account_queue_tests.rs::prompts_of_both_leave_one_at_a_time_in_order`
- Verified-by: `test:src/core/account_queue_tests.rs::with_actors_no_more_turns_run_than_before`
- Verified-by: `test:src/core/hub_wakeup_tests.rs::a_timer_of_the_hub_and_one_of_an_actor_never_fire_together`

## Verification

- Verified-by: manual:Before Stage 8, record steps 1 to 3 as live and their tests here.
