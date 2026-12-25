# Small stable Rust core, business code in strict TypeScript

## Context

Status: **approved by the owner on 2026-12-25.** The version accepted before is this file at
`3a2b409fd`. No product code exists.

**What changed against the accepted version**

| Topic | Accepted | Now |
| --- | --- | --- |
| New Rust crates | 12, by function | **One: `ledger`**, and only when its API is stable. Actor host and contract code are directories |
| Stable API | A goal | **A hard condition** for a crate, checked by the gate |
| Security and critical code | Crates | **Directories and actors** with a manifest (section 13) |
| Risk | Judged at each review | **Derived** from what a component may do: `high` or `ordinary`. Unknown is high (section 14) |
| Prompts | Rust handlers | The same, and as a rule: each number, right and identity that limits them is stored in a Rust gate |
| Line to TypeScript | About 92,000 lines of Rust [M] | About **80,000** [M]: notices, agents, protected settings, Trash, drafts and pinned documents stay in Rust; bookkeeping of calls, workflows and tasks moves |
| Hot update | `session-supervisor`, then `quota-hold` as a shadow | `session-supervisor`, then views of Signals. No shadow |
| Limit of lines for a crate, order of 12 splits | Planned | **Dropped**: almost no gain in speed (section 12) |

The text is now in four files: this one; [contracts.md](contracts.md), sections 2 to 11;
[risk.md](risk.md), sections 13 and 14; [steps-now.md](steps-now.md), briefs.

**Decisions of the owner**

1. Only core infrastructure and performance become crates, and only when the API can stay
   stable. All else is TypeScript as far as possible.
2. Security and critical code is kept apart by directory and actor. A standard mechanism
   says what is high risk.
3. Order: old server removed, then the crate, then the cloud control plane (chg-zzyvak).
   Build speed comes first.
4. Hot update is the purpose of the actor model. A business change compiles no Rust and
   restarts no Controller.
5. Matrix writes its own contract generator.
6. No hot-updated actor can reach or relax the Claude account rules, sign-in, credentials
   or the effect policy.
7. A signer apart from the test worker signs new versions of harmless components by itself.
   The owner approves each version of one that can cause a prompt, a session, a fetch or an
   approval.
8. A bad version goes back by itself only if the way back is free. Otherwise the component
   stops and the owner is told.
9. The first domain that moves is the views of Signals, then the preferences that only
   change the screen.
10. The cloud control plane shares the contracts for messages and samples. Its settings
    schema stays in Rust.
11. The coordinator approves ordinary high-risk changes, with a review by a model of a third
    party. **Loosening a protection or lowering a level stays with the owner.**
12. Two families review prompts, accounts, credentials, approvals, deletion and deployment
    as soon as the actor has its own directory.
13. What is not high gets light checks only. Every host and Web release has the full gate; a
    Pack release has its own gate, on a host that passed.
14. `ledger` is the only crate for now. Others may follow, one at a time, only with a stable
    API and a measured gain.
15. The first table of levels in [risk.md](risk.md) is the start. What is not proved stays
    high, and each lower level is a separate decision of the owner.
16. The limit of 40% high commits is no target yet. The risk tool measures first; then the
    owner keeps, changes or drops it.
17. The split goes in small, steady steps. Each can be released alone, and the work goes on
    after the migration.

Evidence marks: **[M]** measured, **[C]** read in code, **[A]** assumed or estimated. New
figures are from `764317c9b`. Paths without a crate are in
`components/server-runtime/src/`.

### What is true today

- Actors do not give hot update yet. Rust actors are compiled into the Controller. A Pack
  runs in workerd and can be switched, but the digests of first-party Packs are read from
  host configuration at startup (`server/home_admission_http/startup.rs`) [C]. So each new
  Pack version needs a host change and a restart.
- A Pack cannot reply, read other state, write indexed rows, or serve HTTP or MCP. The Rust
  around it is larger than its rules: Automations has 1,260 lines of TypeScript and 9,145
  of Rust [M].
- The host checks the envelope of a turn strictly, but not the bodies of messages, wakes,
  effects or state. The Packs cast the request. A bad message is committed by the sender
  and fails at the receiver. An effect of an unknown kind is committed and never sent [C].
- Reader and writer versions are numbers that the Pack declares. Nothing compares them
  with stored data [C].
- The code of one actor is spread. The session actor alone has files in the runtime
  crate, in `components/session-rules`, in the store and in `src/core` [C].

### Where the time goes

| Measured: edits on a quiet host, gate and checks on a shared one | Time [M] |
| --- | --- |
| Edit in `matrix-store`, then build all tests / only those of the runtime | 63 s / 41 s |
| Edit in the runtime crate, all / only its tests | 42 s / 18 s |
| Gate of a whole batch: builds before it, then the gate | 2 min 10 s, then 7 min 12 s |
| of that, 8,403 main tests; 244 tests that wait on a clock, beside them | 292 s; 229 s |
| The group of static checks alone | 2 min |

On busy hosts the large compiles take two to three times as long. The test program of the
runtime crate needs up to 16 GB, so few large compiles run at once.

Two facts decide the plan. **The gate mostly runs tests, it does not compile.** And of the
last 500 commits (1.1 days of migration), 193 touched the store and 160 more the runtime
as their lowest crate; only **7** touched production code of the ledger or the actor
host [M]. So a crate split alone speeds up very little. What helps is less Rust that
changes often, and tests that can be built without the rest.

## Options & Trade-offs

| Question | Decision | Rejected, and why |
| --- | --- | --- |
| Business language | TypeScript in workerd | **Rust everywhere**: each change compiles and restarts. **Rust in Wasm**: still compiles, and has an ABI of its own. **An embedded JS engine**: loses the isolation that exists |
| Crates | One, when stable | **One for each function**: they would depend on each other, and Cargo compiles all dependents again, also when only a function body changes [M] |
| How critical code is marked | A manifest in its directory, level derived from capabilities | **A list of paths in one file**: forgets moved and new files. **The author chooses the level**: can be wrong without notice |
| Moving code | When it changes anyway, after a pilot | **One rewrite**: working code at risk for no new function |
| Business contracts | TypeSpec as text, own small IR behind it | **Protobuf**: `buf breaking` let a new needed field and a lower limit pass [M]; missing fields become defaults. **JSON Schema by hand**: hard to read, and needs a large validator in the core. **Types from Rust**: each change compiles Rust. **typia, zod**: types too open to compare two versions |
| Decoders in TypeScript | Generated straight-line code | **zod, valibot**: slower, and a dependency in each Pack. **ajv, typebox**: need `eval`, which workerd forbids [M] |
| Errors in business code | A returned `Refusal` | **Exceptions**: not in the type |
| Unknown fields | Refused in state, messages and effects | **Kept or ignored**: hides errors of the sender. Only UI read events ignore them |
| Request and reply | Two durable messages, when two domains need it | **A call that is awaited**: holds a turn open, and can deadlock |
| Change of stored shape | Read the new shape first, write it later | **Upgrade and downgrade functions**: the old version is gone when an idle actor needs them |
| Prompts and sessions from a Pack | A Rust handler per component, as today | **One general prompt effect**: every Pack that has it could prompt any session |
| Order of messages | Not promised | **A queue per pair**: one parked message would stop all later ones |

## Decision & Invariants

### 1. The dividing line

Code stays in Rust if one answer is yes:

- **R1.** Can a wrong answer *alone*, with no later check in Rust, send a prompt, start a
  worker, change an account, credential or permission, lose durable data, or break a
  Claude rule?
- **R2.** Is it on the path of every event or every prompt, or must it work while no Pack
  runs?
- **R3.** Does it hold secrets, sockets, files or processes?

Otherwise it belongs in TypeScript, and Rust checks what it proposes. "It works in Rust
today" is no longer a reason to plan it there. Two tests hold the line. **Kill test**: with
all Packs stopped, sessions, sending, stopping and sign-in work. **Hostile Pack test**: a
Pack that proposes anything it likes breaks no invariant.

| Domain | Side | Order, and what the host must offer first |
| --- | --- | --- |
| Session, transcript, accounts, credentials, quota decision, storm guard, sign-in, approvals, ledger, actor host, Machine links, HTTP | Rust | |
| Start, stop, permit and hold of calls, commands and workers | Rust | |
| Limits that stop a prompt: rounds, models that need the owner, tiers, tools, bindings, policy ceiling, follow-ups | Rust | |
| Notices and watches: delivery, joining, retry time, withdrawal | Rust | Only formatting from structured fields may move later |
| Agent instructions, tools and rights; protected settings | Rust | They steer sessions |
| Deletion, Trash, purge, folders with Trash, drafts, pinned documents | Rust | Until `records` can hold Objects and do the step in one commit |
| Argument checks of operations that run in Rust | Rust | |
| Rules of `session-supervisor` | TS | 1. Signed versions (T2) |
| Views of Signals; then evals, usage, experiments, catalog, folders and search | TS | 1. and 2. Views (T2, T5) |
| Bookkeeping of workflows, tasks and calls; export formatting | TS | 2. Operations (T5). Permits stay |
| Preferences that only change the screen | TS | 3. `records` (T6) |
| Automations, swarms, workflows: schedule, board, script | TS | 4. Rights, limits and approvals in Rust (T4) |
| Ranking of models and reviewers among those that Rust allows | TS | 4. Operations (T5) |
| Operator commands and import code of the migration | gone | Stage 11 of chg-n24pzc |

Not planned: the command line client, the log reader, plugin adapters, the Machine.

**What this gives.** Sorted by path, so coarse: of 916 commits before the migration that
touched Rust, 15 touched only code behind the line and 171 more a part of it [M]. So
about 20% of them get free of Rust, and only when the host APIs of section 9 exist.

### 2 to 11. Contracts, hot update, trust

These are in [contracts.md](contracts.md). In short:

- A small, closed contract language. TypeScript types, decoders and a descriptor are made
  from it; Rust checks every body before a commit.
- One rule: what any writer may write, every reader must be able to read. The host checks
  it before a switch, over contracts and stored data.
- Hot update in two steps: first rules with an unchanged contract, then changed contracts.
- Operations, views, `records` and `ask` each start small. A Pack owns only data that can be
  made again, until lost records can be restored.
- Signed versions, a ceiling for each component, and no Pack that talks to a Rust actor.

### 12. Rust crates

**A part becomes a crate only if all of this holds:**

1. It is core infrastructure, or it decides performance.
2. Its public surface is small: at most 300 lines in the recorded form.
3. Names and types are general. No business word, no provider, no vendor.
4. It depends on no other crate of Matrix.
5. For 30 days **and** 500 commits its API had no break and at most three additions, counted
   after its facade is in place.
6. Its gain is measured. `ledger` is accepted for its border, although it saves little time.

| Candidate | Measured [M] | Verdict |
| --- | --- | --- |
| `ledger`: actors, messages, wakes, effects, holds and Objects in one commit | API 294 lines. In 500 commits 5 touched it: two additions and one break | **The only first crate** |
| Actor host: turn, delivery, retry, dispatch, switch of Packs | 4 commits, 1 changed the API; 86 in its first five days. Uses netmap, admission and the deploy pool | Directory. Asked again when the gain is measured |
| Contract code: descriptor, validator, comparison | Does not exist | Directory. The same |
| Transcript, format numbers, session rows, session rules | 5 of 15, 12 of 22, 8 of 8 and 25 of 39 commits changed or broke the API | Directories |

**What the ledger crate saves:** after an edit in it, its own 51 tests need about 0.5 s of
compiling and 0.8 s of running, instead of 16 s for the test program of the store [M, trial
with the real code]. That helps 5 of 500 commits, but the delicate ones. Nothing else gets
faster. So the reason for it is a clear border, not speed.

**First the facade, then the measurement.** The raw database connection disappears behind a
typed API: an actor gets a transaction for its own tables only, and each queued message is
checked. Calls that cross the border inside the store today, such as `CoreTx::of` and
`LocalCas::reader`, get a public form or go. Only then the 30 days begin.
This work waits until the storm guard has merged, because both change the same files.

#### Stable, and enforced

The same check runs on the directories of the actor host and the contract code.

- **Recorded API**: `api.txt` by `cargo public-api -s`, with the stored schema beside it. The
  gate writes both again and compares. 0.8 s after an edit, 19 s the first time [M].
- **An addition passes** if a frozen client, a small program written against the last
  recorded API, still compiles. So public structs and enums are `#[non_exhaustive]` and have
  constructors, and a new trait method has a default.
- **A removal or change fails** without an approved change package. It needs the owner,
  `#[deprecated]` first, and at least 30 days and one release until it goes.
- **Words**: no provider and no business word in `api.txt`.
- **Meaning**: contract tests that use only the public API. Changing one counts as a break.

**New needs without touching it:** a field is a contract of the actor; an action is a new
effect kind with a registered handler; rows are a table set given as data; a message is a
versioned contract; a limit is a value of the registration.

**Test on five real changes:** four would have left the ledger alone: stored translations
first (`7a6c9f251`), spacing of runs (`65371df18`), moves of the supervisor
(`a45a6aced`), another reviewer model (`c62a93b87`). One would not: pinned documents that
belong to the user's actor (`565173c00`) needed "keep an Object that was staged before", a
missing general function. It exists now.

#### What Cargo really does

Tried with the pinned toolchain on three crates in a chain [M]: after a comment, a changed
private function or only a new file time in the lowest one, **all dependents are compiled
again**, for `check` and for tests. `-Zchecksum-freshness` did not change that, and this
toolchain has no option to skip dependents when the public part is unchanged. So a stable
API does **not** save the rebuild. The incremental cache makes it cheaper, nothing more.

**What does help**, in this order: business code that is not Rust; the end of the old server
(55,000 lines in `src/core` and the tables of the main store); building only the tests of
named packages (`just test-rust-focus`, in batch 49); a shorter main test run, now 292 s.
156 of 427 commits with Rust changed only tests, but only 22 of them stayed inside the
library tests, so a crate for those alone is not worth it [M].

The root manifest and lock file are pinned by the retained workers. So the crate enters in
one accepted advance, and the Claude worker stays as it is.

### 13 and 14. One component, one directory; risk levels

These are in [risk.md](risk.md). In short:

- Everything of an actor or critical part is in one directory with one manifest. Others see
  only its contract.
- A small gate alone may send, start, delete or approve, and stores the limits itself. The
  rest asks it.
- Two levels, computed. What is not proved is high. The host refuses what is not declared.
- `just risk` says what a change touches and needs. Whether a review happened is asked of
  Matrix, not of a file.
- By estimate 41% of the lines are high instead of 99%. During the migration that saves
  almost nothing.

### 15. TypeScript rules

Newest stable compiler (7.1.2 today). `strict`, `noUncheckedIndexedAccess`,
`exactOptionalPropertyTypes`, `noPropertyAccessFromIndexSignature`, `noImplicitOverride`,
`noImplicitReturns`, `noFallthroughCasesInSwitch`, `noUnusedLocals`, `noUnusedParameters`,
`allowUnreachableCode: false`, `noUncheckedSideEffectImports`, `verbatimModuleSyntax`,
`isolatedModules`, `isolatedDeclarations`, `erasableSyntaxOnly`, no `skipLibCheck`. The
existing SDK, about 10,000 lines, has 107 errors under these, 75 outside tests [M].

oxlint with types, only errors: no `any`, no `as` except `as const`, no `!`, no unsafe
operation, complete `switch`, no floating promise, strict conditions, no throw in a reducer,
readonly data, no `Date`, `Math.random` or timers in rules. No runtime library in rules. An
`ignore` comment needs an owner and an end date, and the gate fails after that date.
Exceptions, promises and time are therefore data: `Refusal`, effects and `now`.

**Code outside these rules is refused** at four places. There is one compiler and one lint
configuration for `actors/`; a second one, or a TypeScript file outside a component, fails
the layout check. Contract code is generated again and compared. The builder makes a
bundle only for a directory with a manifest. The signer signs only what it built itself
from a commit that passed. At run time there is no `eval`, network or environment, and a
turn has 10 s, 1 MiB and a memory limit.

*Against decay.* 800 lines a file, 150 a function, 300 KB bundle, 5 s for the tests of a
Pack. Mutation score of rules at least 80%, checked each night.

### 16. Tests

- **Same samples** for both languages, and a **random differential test**: 60,000 in the
  gate (seconds [M]), more at night. `jsonschema` is a third opinion.
- **Real old data.** Before a check refuses anything, it runs over states, messages and
  effects from real old versions, with private text replaced, and over a copy of the Home.
- **Compatibility**: if the check says yes, random values that the one may write must pass
  the other.
- **Defects of the trial as fixed cases**: field `constructor`; own keys only; `-0` and
  exponents; lone surrogates; repeated field or tag; depth through shared types; a
  comparison that grows exponentially; a smaller map limit; two entry points that shared a
  type; equal names in two namespaces.
- **Seeded mistakes**: ten contracts and reducers with one mistake each. An agent gets the
  file and the message. Goal: 9 of 10 fixed at the first try.
- **Risk tool**: the cases in its [brief](steps-now.md). Each gives the stricter answer.
- **Replay** of turns recorded on a test Home. No private data leaves a Home.
- **Several versions**: two switches and then the baseline; two switches of a shared contract
  at the same time; a second Pack while the first is full; two users with a marker each.
- **Hostile Pack, hostile descriptor, kill test, switch under load, way back**: against a
  real workerd and ledger, with a fake Machine. Never a live Claude account.

### 17. Time to live

| Change | Today [M] | After |
| --- | --- | --- |
| Rule of a Pack, same contract | Gate 5 to 12 min, build 6 to 25 min, restart 20 to 35 s | Under 5 s of checks, sign and switch under 60 s, no restart [A]. At T2 for `session-supervisor`; Swarm and Automations from T4, with the owner's approval |
| New stored field or variant | As above, and Rust on both sides | Two switches of that kind |
| New query or operation of a Pack | As above | Same as a rule, from T5 |
| New domain | As above, a format number and two releases | From T6 as a rule, and once a ceiling |
| New way to prompt, new right, core rule | As above | As today. This is wanted |
| Ledger, own tests | 16 to 63 s | About 1 to 2 s [M] |
| UI | Own path, no Controller | Unchanged |

## Migration / Compatibility

### Now, beside the migration

None of these touches a file of the batches 48p and 49 or of the storm guard, or changes
what a running Controller, Machine or worker does. Briefs: [steps-now.md](steps-now.md).

| Step | Gain | Risk |
| --- | --- | --- |
| **N1.** Everybody uses `just test-rust-focus` (in batch 49) | Edit in the store 63 → 41 s, in the runtime 42 → 18 s [M] | None: the gate builds everything as before |
| **N2.** `just risk`, two levels, only reports | Agents know before they start | None; new files only |
| **N3.** Lane for documents only | 10 → 2 min for 42 of the last 500 commits, if they come alone | Unknown is high; no release from it |

The largest gain now is in the gate itself: its main tests and its static group. The agent
for build speed owns those files and reports its own results.

**A request to the storm guard:** its new files use the format numbers and one provider name
from the store. If both come in as values, the ledger stays free of other crates. The
coordinator decides.

### Stages

| Stage | Content | Done when |
| --- | --- | --- |
| T0 | Old server gone. This alone removes more Rust than any split | Stage 11 of chg-n24pzc |
| T1 | Directory `contract` and the generator. Contracts for the existing Packs. Checks before the commit, first only counting. Projection, next check, local effect IDs, baseline: one host release reads them, the next one writes | All rows of a copy of the Home pass; no cast is left in a Pack; open effects from before are matched |
| T2 | **Hot update of rules** with an unchanged contract: signer, release key, preflight, the Pack's own gate. `session-supervisor`; then views of Signals, with the first version of views | On a test Home under load a Pack is changed 20 times and taken back 5 times, without restart or lost turn. Then the previous host starts and runs the baseline. Edit to live under 2 minutes |
| Z | Layout of section 13 for one actor after the other, `session` last. Undeclared effects and messages are refused. The release tool refuses a host or Web release without a full-gate receipt; then the lanes for code. Reviews are asked of Matrix | The path lists are empty; each asker test passes |
| C | Facade of the ledger, 30 days, then the crate in one accepted advance | API and schema recorded; its tests run without the Controller |
| T4 | Contract changes: all fallbacks, announce, scan, epoch, sweep. Gates of Swarm and Automations hold limits, rights and what was approved. All against directories | A field added, taken back and removed with the same host binary; hostile Pack test passes. Then the two open |
| T5 | Operations, and views for more domains | A new query needs no Rust |
| T6 | `records`, small version, and restoring lost ones. Then preferences of the screen | Ten real changes: median edit to live under 2 minutes, at most one touched Rust |
| T7 | Objects in `records`; then drafts, pinned documents, folders. `ask` when two domains need it | Each removes its Rust code in the same change |

T1, T2 and Z can run side by side. The cloud control plane starts after C and does not wait
for the rest. If T6 misses its goal, T7 does not start; the rest keeps its value. Z and C
change no data and no behaviour. T2 starts only when the previous host release has all of
T1's readers and the baseline.

**Claude.** No step changes when, how often or with what a Claude account is used. Moving
files of the approved Claude groups changes their recorded paths, so this happens once, in
Z, as a move without a changed line, with the owner's approval. `claude_safety_tests` stays
unchanged through every step.

### Who does what

| Task | Executor |
| --- | --- |
| Risk tool, docs lane, API check, generator and TypeScript rules, validator, moves of ordinary actors, views | Astra, reviewed by Neon |
| Facade and crate of the ledger, checks before the commit, signer, switch, gates, moves of high actors | Opus, reviewed by Astra or Neon |

Each task has its own paths and one proof. A move changes no line.

### What today's migration should do where it touches a file anyway

Store the digest or number of the state's shape beside it; refuse unknown effect kinds
before the commit; stable tagged names; permit and Claude check when the effect is sent; new
actors as pure functions without `AppState`, in one directory; no new cast of
`request.json()`. That Packs have their own share of the delivery queue, and cannot use a
Rust actor's effect ID or send it a message, is done [C].

### Biggest risks

- **The levels become noise.** If too much is high, nobody looks. So the count is
  measured with the risk tool, and then the owner decides about a limit.
- **Less gain than hoped.** T2 helps one small Pack and one set of views. Most
  domains gain only at T5 and T6, and prompts stay in Rust.
- **The general APIs become a second framework.** So each starts small and grows only for a
  second user.
- **The generator is ours to maintain.** About 700 dense lines in the trial.
- **Bugs at a rewrite.** Each domain is replayed against its Rust version before the move.

### Not verified

The build gain of the actor host as a crate; the times of the lanes as a whole; the levels
and line counts, which were set by path and reading and not by a tool; how the ledger's API
looks after its facade; isolation of users in workerd and its cost. From the trial of the
generator: fixes by an agent from messages alone, the comparison in Rust, signing, scan and
sweep on real data, check time at 50 contracts.

## Delta

### ADDED req-rt5w01: A change of a Pack's rules needs no Rust build and no restart

A new version of a Pack with the same contract is tested and live without compiling Rust,
changing host configuration or restarting the Controller. Its rules apply at once, also to
unchanged facts. After any number of switches the previous host release still starts, with
the version it has pinned.

- Verified-by: manual:On a test Home change a rule 20 times. Check the process start time, the build log, the time from edit to live, and that an unchanged session is looked at again. Then start the previous host and check which version runs.

### ADDED req-rt5w02: The host checks every body before the commit

State, wakes, effects and messages of a turn are checked in Rust against the contract of
their reader. If one fails, nothing of the turn is committed. A refusal has a code, a path,
what was expected and one fix, and no value.

- Verified-by: manual:Let a Pack propose each kind of wrong body. Check that the ledger is unchanged, that the refusal names the place, and that a marker text in the body is in no log.

### ADDED req-rt5w03: Types and checks have one source

TypeScript types, decoders and the descriptor are generated from one contract. Rust and
TypeScript give the same verdict on the same input, except that Rust also refuses numbers
that are not written as plain integers.

- Verified-by: manual:Run the shared samples, the fixed cases and the random differential test. Change a generated file by hand and check that the gate fails.

### ADDED req-rt5w04: Every reader can read what any writer may write

The host checks this rule itself before a switch, over contracts and over stored data, and
while a switch is prepared. After a switch no turn of the version before commits, if the
contracts differ. The host says before a switch whether the way back is free. A switch or a
way back sends no effect again and loses no report of one.

- Verified-by: manual:Seed a state, a queued entry, a parked entry and an open effect that fit only the old contract, and check that each refuses the switch. Switch and go back under load, and count turns, effects and reports.

### ADDED req-rt5w05: A Pack cannot widen its own authority

Account rules, sign-in, credentials, approvals, worker rights and the effect policy are in
Rust, and so is every number, right and identity that limits prompts. The state of a Pack is
no proof of a right. A Pack acts only inside the ceiling of its component, sends no message
to a Rust actor, and can cause no Claude prompt that the Rust handler would not have sent.

- Verified-by: manual:Run the hostile Pack against each effect, operation and message, with a fake Claude Machine. Check that a forged approval, wider worker rights, a foreign session, one start or wake over the limit, a replayed notice, a wrong signature and an old release number are refused.

### ADDED req-rt5w06: Rust decides whose data a Pack sees and what it may delete

Rust derives actor, records and view from the signed-in user. Data that cannot be made
again is deleted only by an order of the user or a retention rule that Rust checks. A
Pack owns none of it before lost records can be restored.

- Verified-by: manual:With two users on one Home, let a Pack ask for the rows of the other, and return an empty set for its own. Check that it gets nothing and that nothing is deleted.

### ADDED req-rt5w07: A bad descriptor or Pack stops only itself

Size, depth and count of a descriptor and the bytes of each body are limited before they
are read. A Pack that fails, loops or is slow delays only its own component. With all Packs
stopped, sessions, sending, stopping and sign-in go on.

- Verified-by: manual:Load descriptors over each limit and Packs that crash, loop and take 10 seconds. Watch memory and the wakes of a session. Then stop all Packs and use Matrix.

### ADDED req-rt5w08: Core crates have a stable API

A part becomes a crate only when it passes the six points of section 12. Its API and
stored schema are recorded, general and small. The gate refuses a dependency on another
crate of Matrix, a business or provider name, and every removed or changed item without an
approved change package. An addition passes only if a client of the last API still compiles.

- Verified-by: manual:In a scratch branch add an upward dependency, a business name in a public API, a removal without approval, a field in a struct that clients can build, and a new function. Check that only the last one passes.

### ADDED req-rt5w09: A component is one directory

Code, contract, state, effects, tests and manifest of an actor or critical part are in one
directory. Other components use only its contract.

- Verified-by: manual:Import a private file of another actor in Rust and in TypeScript, and put a TypeScript file outside every component. Check that each is refused.

### ADDED req-rt5w10: The level follows from what a component may do

There are two levels, high and ordinary, computed from declared capabilities and messages.
An author can only raise one. What has no manifest, cannot be resolved or is a new
capability is high. The host refuses an undeclared effect or message before the commit.

- Verified-by: manual:Run the cases of the risk tool, and let an actor propose an undeclared effect. Check that nothing is committed.

### ADDED req-rt5w11: A high change needs its evidence

A high change is integrated only when Matrix confirms its review for the digest of the high
files and normative documents as they are now. A lower level, a removed check and a new
high capability need the owner.

- Verified-by: manual:Edit a high file, and then a spec, after the review; claim a review that Matrix does not know; lower a level. Check that each is refused.

### ADDED req-rt5w12: Every release passes its full gate

The release tool refuses a host or Web release without a full-gate receipt for that commit.
A Pack release needs the Pack's own gate and an unchanged host that passed the full one.

- Verified-by: manual:Try to release a host from a commit that passed only a light lane, and a Pack on a host without a receipt. Check that both are refused.

## Verification

This text changes no behaviour. It had design reviews with risk `high`, because it touches
effects, access and stored state. Each stage replaces its `manual:` anchors with tests
before its switch is used.

- Verified-by: manual:Before each stage run the Claude check of chg-n24pzc and compare all commands sent to a fake Machine with the release before.
