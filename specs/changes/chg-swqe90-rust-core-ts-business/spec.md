# Small stable Rust core, business code in strict TypeScript

## Context

Status: **revision of the accepted plan, waiting for reviews and the owner.** The accepted
text is this file at `3a2b409fd`. No product code exists.

**What changed against the accepted version**

| Topic | Accepted | Now | Why |
| --- | --- | --- | --- |
| New Rust crates | 12, by function | **3**: `ledger`, `actor-host`, `contract`. Each only when its API has settled (section 12) | Owner: a crate only for core infrastructure or performance, and **with a stable API** |
| Stable API | A goal | **A hard condition**: a recorded API that the gate compares; a break needs a review and the owner | Owner |
| Security and critical code | Crates `accounts`, `auth`, `session`, `dispatch` ... | **Directories and actors**, each with one manifest (sections 13, 14) | Owner |
| Risk | Decided for each review by hand | **Derived** from what a component may do: high, medium, low. Unknown is high | Owner |
| Line to TypeScript | About 92,000 lines of Rust [M] | About **142,000** [M]: also notices, agents, superagent, review choice, folder views | Owner: Rust only where it is worth it |
| Limit of 40,000 lines a crate, order of 12 splits | Planned | **Dropped** | They bring almost no speed (section 12) |
| This text | One file | Four: this one, [contracts.md](contracts.md) (sections 2 to 11, decisions unchanged, figures of the trial shortened) and [risk.md](risk.md) (sections 13 and 14, new); briefs for the first steps in [steps-now.md](steps-now.md) | Shorter to read |
| Work before the old server is gone | None | Four small steps that touch no file of the running batches | Speed first |

The three crates replace `pack-host`, `session`, `transcript`, `accounts`, `auth`,
`dispatch`, `machine-link`, `edge` and the new `server`, which are no longer planned.
Crates that exist today stay as they are: merging them back would cost work and gain nothing.

**Decided by the owner:**

1. A part becomes a crate only if it is core infrastructure or decides performance, **and**
   its API can stay stable. Until then it is a directory. All else is TypeScript as far as
   possible.
2. Security and critical code is kept apart by directory and by actor. A standard mechanism
   says what is high risk. Whoever changes it has to be careful.
3. Order: old server removed, then the crates, then the cloud control plane (chg-zzyvak).
   Build speed comes first, so steps that help now may come now.
4. Hot update is the purpose of the actor model. A business change compiles no Rust and
   restarts no Controller. It opens with `session-supervisor`, then `quota-hold` as a
   shadow; Swarm and Automations after T4.
5. Matrix writes its own contract generator.
6. No hot-updated actor can reach or relax the Claude account rules, sign-in, credentials
   or the effect policy.
7. A signer apart from the test worker signs new versions of harmless components by itself.
   The owner approves each version of a component that can cause a prompt, a session, a
   fetch or an approval (section 11).
8. A bad version goes back by itself only if the way back is free. Otherwise the component
   stops and the owner is told (section 8).
9. The first domain that moves is the views of Signals, then preferences.
10. The cloud control plane shares the contracts for messages and samples. Its settings
    schema stays in Rust.

11. The coordinator approves ordinary high-risk changes, with a review by a model of a third
    party, Astra or Neon. **Loosening a protection or lowering a level stays with the
    owner.**
12. Two families review prompts, accounts, credentials, approvals, deletion and deployment
    as soon as the actor in question has its own directory. The scope is that directory, its
    contract and the contracts it uses.
13. What is not high risk gets the light checks only. Every release has the full gate.

**Open for the owner** are the questions at the end of "Migration".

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
| Crates | Three, when stable | **One for each function**: they would all depend on each other, and Cargo compiles all dependents again, also when only a function body changes [M] |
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

| Domain | Side | Against before | Order, and what the host must offer first |
| --- | --- | --- | --- |
| Session rules and actor, transcript | Rust, R1, R2 | same. Through workerd 16 parallel turns took 160 ms p99, the budget is 50 [M] | |
| Accounts and their protection, credentials, quota decision, storm guard | Rust, R1, R3 | same. No part can be set from a Pack | |
| Sign-in, approvals | Rust, R1 | same. A Pack may ask for an approval, never give one | |
| Ledger, effects, actor host, Machine links, HTTP and WebSocket | Rust, R2, R3 | same | |
| Start, stop, permit and hold of calls, commands and workers | Rust, R1 | same | |
| Deletion, Trash, purge, export | Rust, R1 | same | |
| Rules of `session-supervisor`, `quota-hold` | TS | same | 1. Signed versions (T2) |
| Views of Signals, evals, usage, experiments, catalog | TS | same | 2. Views (T5) |
| Preferences, widgets, pinned documents, drafts of documents | TS | drafts are new | 3. `records` (T6). Security settings stay |
| Folders: order, titles, search, views | TS | **moves** | 3. `records`. What goes to the Trash stays in Rust |
| Automations, swarms, workflows | TS | same | 4. Rights and approvals kept by Rust (T4) |
| Choice of model, reviewer and limits of rounds; superagent and delegation policy | TS | **moves** as a whole | 4. Operations (T5). Rust checks permit and account again |
| Agents: instructions, tools shown, defaults | TS | **moves**. What a tool may do stays | 4. `records` |
| Descriptions, help and argument checks of MCP and HTTP operations | TS, generated | **moves** | 5. The registry of operations (T5) |
| Notices and watches: text, order, joining, when to ask again | TS | **moves**, was "Rust for now" | 6. Rust issues a right for each notice: one session, one delivery. Its text is still a prompt, so it stays high |
| Notifications, digests, spec review, translation policy | TS | same | with the next change |
| Operator commands and import code of the migration | gone | same | Stage 11 of chg-n24pzc |

Not planned, because it changes rarely or gains nothing: the command line client, the
diagnostic log reader, plugin adapters and everything on a Machine.

**What this gives.** Sorted by path, so coarse: of 917 commits before the migration that
touched production Rust, 14 touched only code behind the old line and 187 more a part of
it. With the new line it is 28 and 258 [M]. So the upper bound rises from 22 to 31%, and it
is only reached when the host APIs of section 9 exist, because most of these commits also
touched other Rust. Rust actors that exist stay Rust until their domain moves.

### 2 to 11. Contracts, hot update, trust

These are in [contracts.md](contracts.md), and no decision in them changed. In short:

- A small, closed contract language. TypeScript types, decoders and a descriptor are made
  from it; Rust checks every body before a commit.
- One rule: what any writer may write, every reader must be able to read. The host checks
  it before a switch, over contracts and stored data.
- Hot update in two steps: first rules with an unchanged contract, then changed contracts.
- Operations, views, `records` and `ask` each start small.
- Signed versions, a ceiling for each component, and no Pack that talks to a Rust actor.

### 12. Rust crates

**A part becomes a crate only if all of this holds:**

1. It is core infrastructure, or it decides performance.
2. Its public surface is small: at most 300 lines in the recorded form.
3. Names and types are general. No business word, no provider, no vendor.
4. It depends on no other crate of Matrix, except a lower one of the three.
5. For 30 days **and** 500 commits its API had no break and at most three additions.

| Candidate | What it is | API today [M] | Changes in the last 500 commits [M] | Verdict |
| --- | --- | --- | --- | --- |
| `ledger` | Actors, messages, wakes, effects, holds, Objects in one commit; one writer; backup | 294 lines. Uses only the hash helper and the origin of a database file from the store | 5 commits; API changed in 3: `hold_staged` (keep an Object that was staged before), `open_before_start` (move a domain at a start), and one break, `next_delivery_at` became `next_delivery_after` (Packs must not delay sessions) | **Crate, first.** Not now: the storm guard is adding to it |
| `actor-host` | Turn, delivery, retry, lanes, dispatch of effects, trust and switch of Packs | Not measured alone | 4 commits, 1 of them changed the API. In its first five days 86 | **Crate, second.** First its uses of the netmap, Home admission and the deploy pool become traits, and the words about accounts leave it |
| `contract` | IR, validator, comparison, Host ABI types | Does not exist | | **Starts as a directory.** Crate when T4 has used it for two rounds of contract changes |
| Transcript | Order, projection, storage of events | | 15 commits, 5 with a break; uses the store in ten places | Directory. Asked again after the old server is gone |
| Ledger format numbers | | | 22 commits, 12 with a break | Directory. The ledger crate gets the allowed range as data |
| Session rows, session rules | | rules: 1,998 lines | Rows 8 of 8 changed the API. Rules: 25 of the last 39 steps removed or changed something | Directories of the session actor |

No other candidate passes points 1 to 4.
"With a break" was counted from public lines in diffs, for `ledger` and the session rules
with `cargo public-api`. Work on parallel branches inflates the second count.

**General API, in one sentence each.** `ledger`: read an actor; commit one turn with state,
messages, wakes, effects and rows of a table set that the caller gives; claim and settle a
delivery; hold and release an Object. `actor-host`: register a component with its declared
effects and limits; take a turn; deliver; switch and go back. `contract`: read a
descriptor; check a value; compare two.

Dependencies: `contract` and `ledger` know nobody; `actor-host` knows both; the rest of the
Controller knows all three.

#### Stable, and enforced

- **Recorded API.** `components/<crate>/api.txt`, written by `cargo public-api -s`. The gate
  writes it again and compares. It works with the pinned toolchain: 0.8 s for a small crate
  after an edit, 19 s for the ledger with all dependencies for the first time [M].
  `cargo-semver-checks` 0.47 does not: it refuses the rustdoc format of this toolchain [M].
  It can be added when it reads it.
- **Additions** are allowed with a new `api.txt` in the same commit.
- **Anything removed or changed fails** unless the commit names an approved change package,
  in the way `Signal-Approval` works today. This is a high-risk change: strictest review and
  the owner. A changed lifetime name also shows up; that is a false alarm we accept.
- **Removal** takes two steps: `#[deprecated]` with the replacement, and at the earliest 30
  days and one release later the removal, when nobody uses it.
- **Words.** The check of provider names (chg-n94nxc) runs over `api.txt` with a count of
  zero, and a list of business words is refused there too.
- **Meaning** is not in a signature. Each crate has a set of contract tests that use only
  its public API. Changing one of them counts as a break.

#### New needs without touching the crate

| Need | Way |
| --- | --- |
| New state or a new field | TypeSpec contract of the actor (sections 2, 7) |
| New action outside | A new effect kind with a handler that is registered; the crate only sees name and class |
| New rows | A table set given to the ledger as data |
| New message | A versioned contract between two actors |
| New limit or time | A value in the registration of the component |

**Test on five real changes** (chosen by hand from the last days):

| Change | Would the three crates stay untouched? |
| --- | --- |
| Translation shows stored text first and reads ahead (`7a6c9f251`) | Yes. TypeScript and `records` |
| Runs of one Claude account are spaced (`65371df18`) | Yes. But it is Rust in a high zone, before and after |
| Supervisor carries accepted moves across switches (`a45a6aced`) | Yes. Was TypeScript only; live without a release from T2 |
| Superagent uses another reviewer model (`c62a93b87`) | Yes. Today eight files in three crates, then one value |
| Pinned documents belong to the user's actor (`565173c00`) | **No.** It needed "keep an Object that was staged before". This was a missing general function, an addition and no break. It exists now |

Over all 500 commits, 493 left the production code of `ledger` and `actor-host`
alone [M].

#### What Cargo really does

Tried with the pinned toolchain on three crates in a chain [M]: after a comment, a changed
private function or only a new file time in the lowest one, **all dependents are compiled
again**, for `check` and for tests. `-Zchecksum-freshness` did not change that, and this
toolchain has no option to skip dependents when the public part is unchanged. So a stable
API does **not** save the rebuild. The incremental cache makes it cheaper, nothing more.

| Change | Today [M] | After the split |
| --- | --- | --- |
| Inside the ledger, its own 51 tests | Test program of the store, about 16 s of compiling | **About 0.5 s of compiling and 0.8 s of tests** [M, trial with the real code as a crate of its own] |
| Inside the ledger, all tests | 63 s | The same |
| Elsewhere in the store | 63 s | Almost the same: the ledger is 2% of its lines |
| In the runtime crate | 42 s | Almost the same |
| Rule of a Pack | No Rust | No Rust |

**What does help**, in this order: business code that is not Rust; the end of the old server
(55,000 lines in `src/core` and the tables of the main store); tests in crates of their own,
because 156 of 427 commits with Rust changed only tests [M]; building only the tests of
named packages (`just test-rust-focus`, in batch 49).

**What the split never speeds up:** a change of the store or the session, the run time of
the gate, a release build, and anything that touches the root manifest. The root manifest
and lock file are pinned by the retained workers. So all three crates enter in **one**
accepted advance, and the Claude worker stays as it is.

### 13 and 14. One component, one directory; risk levels

These are in [risk.md](risk.md). In short:

- Everything of an actor or critical part is in one directory with one manifest. Others see
  only its contract.
- A small gate alone may send, start, delete or approve; the rest asks it. With gates
  everywhere 35% of the lines are high instead of 99%, and before the migration 63% of the
  commits with production code would have been. During the migration it is 85%.
- The level (high, medium, low) follows from what the component may do. The host refuses
  what is not declared. No manifest means high.
- `just risk` says what a change touches, why, and what it needs. The gate fails if that is
  missing. Loosening anything needs the owner.
- Changes without a high part get a light lane; every release has the full gate.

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
- **Risk tool**: a moved file, a new directory, a renamed actor, a new effect, a removed
  capability, a shared helper used by a high actor, and a file edited after its review.
  Each must give the stricter answer.
- **Replay** of turns recorded on a test Home. No private data leaves a Home.
- **Hostile Pack, hostile descriptor, kill test, switch under load, way back**: against a
  real workerd and ledger, with a fake Machine. Never a live Claude account.

### 17. Time to live

| Change | Today [M] | After |
| --- | --- | --- |
| Rule of a Pack, same contract | Gate 5 to 12 min, build 6 to 25 min, restart 20 to 35 s | Under 5 s of checks, sign and switch under 60 s, no restart [A]. At T2 for the two observers; Swarm and Automations from T4, with the owner's approval |
| New stored field or variant | As above, and Rust on both sides | Two switches of that kind |
| New query or operation of a Pack | As above | Same as a rule, from T5 |
| New domain | As above, a format number and two releases | From T6 as a rule, and once a ceiling |
| New way to prompt, new right, core rule | As above | As today. This is wanted |
| Ledger and actor host, own tests | 16 to 63 s | About 1 to 2 s for the ledger [M]; the host is not measured |
| UI | Own path, no Controller | Unchanged |

## Migration / Compatibility

### Now, beside the migration

None of these touches a file of the batches 48p and 49 or of the storm guard, or changes
what a running Controller, Machine or worker does. Hours are of agents [A].

| Step | Gain | Risk | Hours, releases |
| --- | --- | --- | --- |
| **N1.** Everybody uses `just test-rust-focus` (in batch 49) | Edit in the store 63 → 41 s, in the runtime 42 → 18 s [M] | None: the gate builds everything as before | 0, 0 |
| **N2.** `just risk`, the capability list and manifests with lists of present paths. It only reports | Agents know before they start. Needed for the light lane | None; new files only | 6, 0 |
| **N3.** Light lane for changes without Rust | 10 → 3 min for 73 of the last 500 commits, **if they come alone**. In a batch with Rust: nothing | A wrong level. Unknown is high, and a release has the full gate | 3, 0 |
| **N4.** Test shell for the ledger, new directory only. After the storm guard is merged | Edit and test in 1 to 2 s instead of 16 or more. Only 5 of 500 commits, but these are the delicate ones | None; the sources stay in place | 2, 0 |
| **N5.** Trial after batch 49: the library tests (9,900 lines) as a crate of their own that uses only a test interface | 156 of 427 commits with Rust changed only tests. The saving is **not measured**; the trial goes on only if the loop is at least twice as fast | Private things become visible to tests. New lock file entries are not allowed before the accepted advance, so it is a shell like N4 or waits | 4, 0 |

**A request to the storm guard:** its new files use the format numbers and one provider name
from the store. If both come in as values, the ledger stays free of other crates. This is
cheaper now than later. The coordinator decides; this plan changes nothing there.

**Not now:** the crates themselves, wire types, moving `claude_safety_tests`. The wire types
are a crate already, had no commit in the last 500 and are pinned by the workers.

### Stages

| Stage | Content | Done when | Hours, releases [A] |
| --- | --- | --- | --- |
| T0 | Old server gone. This alone removes more Rust than any split | Stage 11 of chg-n24pzc | |
| T1 | Directory `contract` and the generator. Contracts for the existing Packs, tested with real old data. Checks before the commit, first only counting. Projection, next check, local effect IDs, holds kept by Rust, baseline: one host release reads them, the next one writes | All rows of a copy of the Home pass; no cast is left in a Pack; open effects from before are matched | 25, 2 |
| T2 | **Hot update of rules** with an unchanged contract: signer, release key, preflight. `session-supervisor`, then `quota-hold` as a shadow | On a test Home under load each is changed 20 times and taken back 5 times, without restart or lost turn; no hold of the shadow reaches a dispatch. Then the previous host starts and runs the baseline. Edit to live under 2 minutes | 20, 2 |
| Z | Layout of section 13 for one actor after the other, `session` last. Undeclared effects and messages are refused. The gate demands evidence | The path lists are empty; each test of the risk tool passes | 25, with others |
| C | Crates `ledger`, `actor-host`, later `contract`, each when it passes section 12, in one accepted advance | API recorded; the tests of each run without the Controller | 14, 1 |
| T4 | Contract changes: one rule, announce, scan, epoch, sweep. Approvals and worker rights in Rust | A field added, taken back and removed with the same host binary; hostile Pack test passes. Then Swarm and Automations | 30, 2 |
| T5 | Operations and views | Views of Signals are a Pack; a new query needs no Rust | 20, 1 |
| T6 | `records`, small version, with preferences | Ten real changes: median edit to live under 2 minutes, at most one touched Rust | 25, 2 |
| T7 | Notices with a right for each, `ask`, shared records: each only when two domains wait for it. More domains when they are changed anyway | Each removes its Rust code in the same change | each its own plan |

T1, T2 and Z can run side by side. The cloud control plane starts after C and does not wait
for the rest. If T6 misses its goal, T7 does not start; the rest keeps its value. Z and C
change no data and no behaviour. T2 starts only when the previous host release has all of
T1's readers and the baseline.

**Claude.** No step changes when, how often or with what a Claude account is used. Moving
files of the approved Claude groups changes their recorded paths, so this happens once, in
Z, as a move without a changed line, with the owner's approval. `claude_safety_tests` stays
unchanged through every step.

### Who does what

Tasks have separate paths and one proof each, so they can run at the same time.

| Task | Owned paths | Proof | Executor |
| --- | --- | --- | --- |
| Risk tool, manifests, capability list | `tools/risk*`, `contracts/capabilities.toml`, new `*.toml` | Its seven tests | **Opus**: it decides what is strict |
| Test shell for the ledger | `components/ledger-check/` | 51 tests run; edit to result under 3 s | Astra |
| Trial with the library tests | New directory only | Loop at least twice as fast, same number of tests | Astra |
| Recorded API check | `tools/check-core-api*` | A break, an addition and a business word give the right answers | Astra |
| Generator and TypeScript rules | `tools/contracts/`, `actors/*.json` | Samples, mutation tests | Astra |
| Validator and comparison in Rust | `contract` directory | Differential test, hostile descriptors | Astra; Opus reviews |
| Checks before the commit, effect policy, signer, switch, rights | `actor_runtime`, `deploy_activator` | Hostile Pack, kill test, removal proofs | **Opus** |
| Moves of low and medium actors | One actor directory each | No changed line, tests as before | Astra |
| Moves of high actors | One actor directory each | The same, and `claude_safety_tests` | **Opus** |
| `ledger` and `actor-host` as crates | Their directories, manifests | Contract tests, full gate | **Opus** |
| Views, preferences, texts in TypeScript | One actor directory each | Replay against the Rust version | Astra |

### What today's migration should do where it touches a file anyway

Store the digest or number of the state's shape beside it; refuse unknown effect kinds
before the commit; stable tagged names; permit and Claude check when the effect is sent; new
actors as pure functions without `AppState`, in one directory; no new cast of
`request.json()`. That Packs have their own share of the delivery queue, and cannot use a
Rust actor's effect ID or send it a message, is done [C].

### Questions for the owner

1. A crate only after 30 quiet days: the ledger then becomes one at the end of January at
   the earliest. Its test shell gives the speed before that. Agreed?
2. The first table of levels in [risk.md](risk.md) needs one approval.
3. The limit for the mechanism: at most 40% of the commits with production code are high
   three months after the split, else it is simplified. Agreed?

### Biggest risks

- **The levels become noise.** If too much is high, nobody looks. So the count of high
  changes is reported each month, and domains are split into a high and a low part.
- **Less gain than hoped.** T2 helps two small Packs. Most domains gain only at T6.
- **The general APIs become a second framework.** So each starts small and grows only for a
  second user.
- **The generator is ours to maintain.** About 700 dense lines in the trial.
- **Bugs at a rewrite.** Each domain is replayed against its Rust version before the move.

### Not verified

The saving of tests in crates of their own; edit times of `actor-host` as a crate; the
SQLite authorizer for rows; `protects!`; the times of the light lanes as a whole; the first
levels, which were set by reading and not by a tool; hours. From the trial of the generator:
fixes by an agent from messages alone, the comparison in Rust, signing, scan and sweep on
real data, check time at 50 contracts.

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
Rust. The state of a Pack is no proof of a right, and what a shadow says reaches no
dispatch. A Pack acts only inside the ceiling of its component, sends no message to a Rust
actor, and can cause no Claude prompt that the Rust handler would not have sent.

- Verified-by: manual:Run the hostile Pack against each effect, operation and message, with a fake Claude Machine. Check that a forged approval, wider worker rights, a foreign session, a hold from the shadow after a restart, a wrong signature and an old release number are refused.

### ADDED req-rt5w06: Rust decides whose data a Pack sees and what it may delete

Rust derives actor, records and view from the signed-in user. Data that cannot be made
again is deleted only by an order of the user or a retention rule that Rust checks.

- Verified-by: manual:With two users on one Home, let a Pack ask for the rows of the other, and return an empty set for its own. Check that it gets nothing and that nothing is deleted.

### ADDED req-rt5w07: A bad descriptor or Pack stops only itself

Size, depth and count of a descriptor and the bytes of each body are limited before they
are read. A Pack that fails, loops or is slow delays only its own component. With all Packs
stopped, sessions, sending, stopping and sign-in go on.

- Verified-by: manual:Load descriptors over each limit and Packs that crash, loop and take 10 seconds. Watch memory and the wakes of a session. Then stop all Packs and use Matrix.

### ADDED req-rt5w08: Core crates have a stable API

A part becomes a crate only when it passes the five points of section 12. The API of each
is recorded, general and small. The gate refuses an upward dependency, a business or
provider name, and every removed or changed item without an approved change package.
Additions are allowed.

- Verified-by: manual:In a scratch branch add an upward dependency, a business name in a public API, a removal without approval and an addition. Check that only the addition passes.

### ADDED req-rt5w09: A component is one directory

Code, contract, state, effects, tests and manifest of an actor or critical part are in one
directory. Other components use only its contract.

- Verified-by: manual:Import a private file of another actor in Rust and in TypeScript, and put a TypeScript file outside every component. Check that each is refused.

### ADDED req-rt5w10: The level follows from what a component may do

The level is computed from declared capabilities and messages. An author can only raise
it. The host refuses an effect or message that is not declared, before the commit. A path
without a manifest is high, and shared code has the highest level of its users.

- Verified-by: manual:Run the seven cases of the risk tool in section 16, and let an actor propose an undeclared effect. Check that nothing is committed.

### ADDED req-rt5w11: A high change needs its evidence

The gate fails when the review, the proofs or the tests that the level demands are missing
or are older than the last edit. A lower level, a removed check and a new high capability
need the owner.

- Verified-by: manual:Edit a high file after its review, remove a proof, and lower a level. Check that the gate refuses each.

### ADDED req-rt5w12: Every release passes the full gate

The light lane only decides what may enter the integration branch.

- Verified-by: manual:Try to build a release from a commit that passed only the light lane.

## Verification

This text changes no behaviour. The accepted version had design reviews with risk `high`,
because it touches effects, access and stored state. This revision needs them again. Each stage replaces its `manual:` anchors with
tests before its switch is used.

- Verified-by: manual:Before each stage run the Claude check of chg-n24pzc and compare all commands sent to a fake Machine with the release before.
