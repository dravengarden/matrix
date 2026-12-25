# Stable Rust core, business code in strict TypeScript

## Context

Status: **proposed**, revised after two design reviews and a follow-up. No product code
exists. Work starts after the legacy Hub is gone (chg-n24pzc, Stage 11). Points marked
**decided** come from the owner. All others are open until this change has been reviewed.

**Decided:**

1. Core logic, performance and security stay in Rust, as crates split by function, with
   general APIs that change rarely. Business code is strict TypeScript.
2. Order: legacy Hub removed, then the crate split, then the cloud control plane
   (chg-zzyvak).
3. Fast iteration and hot update are the purpose of the actor model. A business change
   compiles no Rust and restarts no Controller.
4. Matrix writes its own contract generator. It must be fast, support hot update, make
   code that passes the strictest type checks, and give messages that lead an AI to the
   right fix.
5. No hot-updated actor can reach or relax the Claude account rules, sign-in,
   credentials or the effect policy.

Evidence marks: **[M]** measured, **[C]** read in code at `adcadc4cf` (the integration
branch of the migration; the files are not all on `main` yet), **[A]** assumed or
estimated. Paths without a crate are in `components/server-runtime/src/`.

### What is true today

- Actors do not give hot update yet. Rust actors are compiled into the Controller
  (`actor_runtime/rust_actor.rs:105`) [C]. A Pack runs in workerd and can be switched,
  but the digests of first-party Packs are read from host configuration at startup
  (`server/home_admission_http/startup.rs:237`, `deploy_activator/pack_host.rs:250`)
  [C]. So each new Pack version needs a host change and a restart.
- A Pack cannot reply (`actor_runtime/turn.rs:160`), read other state, write indexed
  rows, or serve HTTP or MCP. Its rules are small and the Rust around them is not:
  Automations has 1,260 lines of TypeScript and 9,145 of Rust [M].
- Payloads are plain JSON. The host checks the envelope strictly
  (`actor_runtime/envelope.rs:21`), but not message, wake, effect or state bodies. The
  Packs cast the request: `(await request.json()) as TransitionRequest`
  (`contracts/actor-sdk-v1/swarm/swarm-worker.ts:18`; the same in the other three) [C].
- So a bad message is committed by the sender and fails at the receiver, which retries
  and parks it at the 10th failure (`actor_runtime/driver.rs:21`). An effect of an
  unknown kind is committed and never sent (`actor_runtime/scheduler.rs:469` asks only
  for registered handlers) [C].
- Reader and writer versions are numbers that the Pack declares
  (`deploy_activator/pack_host.rs:37`). Nothing compares them with stored states or
  queued messages. The preflight only asks `/healthz` [C].
- After a restart the holds in the state of `quota-hold` are taken over and can decide a
  dispatch (`server/quota_actor.rs:109`,
  `components/store/src/account_controls/quota_hold.rs:340`) [C]. So it is no pure observer.
- The Rust actor envelope and `contracts/actor-sdk-v1/types.ts` are written by hand
  twice [C].

### Is iteration really faster?

For each business change, yes. For the whole stream of commits, only a little at first.

| Commits | No production Rust | Core Rust only | Core and business | Business only |
| --- | --- | --- | --- | --- |
| Last 200 (10 hours of migration) | 92 | 86 | 15 | 7 |
| 200 before the migration | 81 | 74 | 37 | 8 |
| 2,860 before the migration | 1,623 | 757 | 405 | 75 |

[M], sorted by path, so coarse. A split alone would have spared Rust in 3 to 4% of commits.
With all API gaps closed the upper bound is 11 to 23%. Most commits built the platform
itself; the share should rise when it is done [A]. The crate split and smaller gates help
everybody.

Of the 37 mixed commits before the migration, 21 were pulled into Rust by a missing
general API: views, routes and MCP operations 7, permit checks at each caller 7, approvals
4, session succession 2, call context 1 [A, read by hand]. The host APIs of the later stages
close these gaps, one at a time. Until then only rules of an existing Pack gain.

## Options & Trade-offs

| Question | Decision | Rejected, and why |
| --- | --- | --- |
| Business language | TypeScript in workerd | **Rust everywhere**: each change compiles and restarts. **Rust in Wasm**: hot, but still compiles, and has its own ABI to keep. **An embedded JS engine**: loses the isolation that exists |
| Moving code | When it changes anyway, after a pilot | **One rewrite**: about 225,000 lines of working Rust [M] would be at risk for no new function |
| Wasm | Not in the plan. Allowed later for one pure function that both sides need | **Host crates in Wasm**: they need SQLite, sockets and processes, so they gain nothing |
| Business contracts | TypeSpec as text, own small IR behind it | **Protobuf**: see below. **JSON Schema by hand**: long and hard to read. **Types from Rust** (ts-rs, specta): each business change compiles Rust, and nothing is checked at runtime. **TypeScript first** (typia, zod): the type language is too open to compare two versions. **WIT, Cap'n Proto**: good for Wasm or RPC, no stored state, no limits |
| Descriptor in the Pack | The IR | **JSON Schema**: same speed [M], but needs a large validator crate and a regex engine in the core, and cannot say "64-bit integer". It stays possible as an extra output |
| Rust validator | Own interpreter of the IR | **`jsonschema` crate**: kept in tests as a second opinion |
| Decoders in TypeScript | Generated straight-line code | **zod, valibot**: slower and a dependency in each Pack. **typebox, ajv, arktype compiled at runtime**: workerd forbids `eval` [M] |
| Errors in business code | A returned `Refusal` | **Exceptions**: not in the type. **effect, neverthrow**: a second language for one union type |
| Unknown fields | Refused in state, messages and effects | **Kept or ignored**: hides errors of the sender. Only UI read events ignore them |
| Request and reply | Two durable messages, when two domains need it | **A call that is awaited**: it holds a turn open, and can deadlock |
| Change of stored shape | Read the new shape first, write it later | **Upgrade and downgrade functions**: the old version is gone when an idle actor needs them. **Dropping new fields on the way back**: changes what a queued order means |
| Prompts and sessions from a Pack | A Rust handler per component, as today | **One general prompt effect**: every Pack that has it could prompt any session |
| Order of messages | Not promised | **A queue per pair**: one parked message would stop all later ones |

**Protobuf** (buf 1.76, protobuf-es 2.17) [M]: `buf breaking` found a removed variant, a
rename, a changed type and a removed enum value, but let pass a new field that is needed
and a lower limit. Missing fields become defaults, which is wrong for state that must be
refused.

## Decision & Invariants

### 1. The dividing line

Code stays in Rust if one answer is yes:

- **R1.** Can a wrong answer *alone*, with no later check in Rust, send a prompt, start a
  worker, change an account, credential or permission, lose durable data, or break a
  Claude rule?
- **R2.** Is it on the path of every event or every prompt, or must it work while no Pack
  runs?
- **R3.** Does it hold secrets, sockets, files or processes?

Otherwise it belongs in TypeScript, and Rust checks what it proposes. Two tests hold the
line. **Kill test**: with all Packs stopped, sessions, sending, stopping and sign-in work.
**Hostile Pack test**: a Pack that proposes anything it likes breaks no invariant.

| Domain | Lines [M] | Side | Reason |
| --- | --- | --- | --- |
| Session rules, transcript, session API | 10,168 rules; 6,195 actor | Rust | R1, R2. Through workerd 16 parallel turns took 160 ms p99, the budget is 50 [M, chg-n24pzc] |
| Claude rules, accounts, credentials, quota decision | 30,820 | Rust | R1, R3. No part is configurable from a Pack |
| Sign-in, approvals | 13,861 | Rust | R1. A Pack may ask for an approval, never give one |
| Ledger, effects, actor host, Machine links, HTTP and WebSocket edge | about 109,000 | Rust | R2, R3 |
| Folders and Trash (library) | 1,581 + store 7,315 | Rust | R1: it decides on deletion. Titles, sorting and views can move |
| Managed calls: start, stop, permit, hold | part of 25,966 | Rust | R1 |
| Managed calls: routing, preset choice, review limits, texts | rest of it | TS | Rust checks the permit again |
| Workflows, automations, swarms | 5,357; 9,145; 1,795 | TS | Policy. What the user approved, and the rights of a worker, are kept and checked in Rust |
| Notifications, digests | 1,535; 1,971 | TS | Text and views. Taking in signals, acknowledging them and sending notices stay |
| Notices | 9,772 | Rust for now | Its text becomes a prompt of a session. Moves only when Rust issues the right to each notice |
| Preferences, widgets, pinned docs, experiments, eval views, spec review, translation policy, usage views, catalogs | about 22,000 | TS | Business code. Security settings are the exception: Rust |
| Operator commands and import code of the migration | with the Hub | gone | Stage 11 deletes `src/core.rs`, `src/core/` (48,300 lines with tests) and the main store |

Being wrong about this costs most in the first four rows. Being too careful costs little:
the code already works.

**Rust actors that exist** [C]:

| Actor | Goes to TS | When |
| --- | --- | --- |
| Principal: preferences, document settings | yes | First user of `records` (stage T6). Security settings stay |
| Catalog: signals, experiments, agents | yes | Views first. What a plugin may do stays |
| Workflows, Tasks | yes | When next changed in substance, after `ask` exists |
| Notices, Calls | policy only | Last. Permits, leases and the text of a prompt stay |
| Library, Session, Approvals | no | R1, R2 |

### 2. Two contract layers

| | Host ABI | Business contracts |
| --- | --- | --- |
| Holds | Envelope of a turn, effects and their outcomes, wakes, limits, the projection of a Pack's state | State, commands, messages, replies, records and views of a domain |
| Owner | Rust | The Pack that keeps the state or does the work |
| Source | One contract file in the Rust crate `contract` | `contract.tsp` beside the Pack |
| Generated | Rust types and TypeScript | TypeScript only. Rust reads the descriptor |
| Changes | Rarely. Two ABI versions are served together | Daily |

**Projection.** The few fields of a state that Rust reads have fixed names and types in the
Host ABI. For `session-supervisor`: session, last session revision, notice, pending
notifications and next check. Rust reads only these and ignores the rest; the descriptor
checks the whole. Today Rust parses the full state and refuses an unknown field
(`server/session_supervisor/mod.rs:135`) [C], so each new field would need a Rust change.

A Pack that uses another one's contract imports it and carries the part it uses in its
artifact, so the host can compare both without old files. Types are identified by
namespace and name, not by name alone.

### 3. Closed types and the IR

The generator lowers TypeSpec to a small versioned IR. All outputs are made from the IR,
so TypeSpec could be replaced. Everything not in this table is refused:

| Type | Wire | TypeScript | Rule |
| --- | --- | --- | --- |
| `text` | string | branded string | Largest length in code points, no lone surrogates |
| `token` | string | branded string | ASCII class for the first and for the other characters, largest length. No general regex: both languages would differ, and it can be slow |
| `int` | number | branded number | Least and largest, within ±(2^53 - 1) |
| `int64` | decimal string | `bigint` | One spelling only |
| `bool`, `enum`, `const` | | literal types | |
| `nullable` | value or `null` | `T \| null` | |
| `list`, `map` | array, object | readonly | Largest size. Key at most 200 characters, not `__proto__` |
| `object` | object | readonly type | Closed. `null` and absent are different |
| `union` | object with a tag | tagged union | The tag is the first field of each variant |
| `ref` | | the named type | No cycles, so depth has a bound |

No fractions, no `any`, no defaults, no inheritance. A free JSON value, such as the plan
of a swarm today, becomes an Object with its digest in the message. If a real case does
not fit, the IR gets a new version, and the validator reads both.

`Contract` in each file names the entry points: `state`, `command`, effects, and later
messages, records and views. A part marked `readOnly` can be read but not yet, or no
longer, be written (section 7). Names on `Object.prototype` are refused.

### 4. Generator

Strict TypeScript. It reads TypeSpec through the compiler's own API. Outputs:

1. TypeScript types, decoders, encoders, and constructors for branded values
2. The descriptor: canonical JSON of the IR. Its SHA-256 is its name
3. Compatibility report against the last released descriptor
4. Fixed accept and refuse samples, used by the tests of both languages
5. Random valid values and random damage, for tests

Output is the same for the same input, and only changed files are written. The gate
generates again and compares. Generated files are committed.

**How brands work without a cast.** A type guard is the only way to make a branded value.
There is one guard per scalar, and it is generated:

```ts
export const isSeq = (raw: unknown): raw is Seq =>
  typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;

// Business code
const next = makeSeq(state.next_seq + 1);
if (next instanceof Refusal) return next;
```

A decoder for an object builds a new object from checked fields, so the compiler proves
that each field was read. The guards of the scalars are the only code that has to be
trusted, and the samples and random tests cover them.

**Trial** (outside the product; the real swarm commands, state and one effect; 11
command variants) [M]:

| What | Result |
| --- | --- |
| Generation, two contracts, cold / one changed | 0.15 s / 0.14 s, with the TypeSpec compiler |
| Type check of generator and output, flags of section 13 except `noUnusedLocals`, `isolatedDeclarations` and library checks | 0.06 s, no error |
| Type-aware lint of the output | No finding. The generator itself still has 8 |
| Output | 49 KB TypeScript for 50 lines of TypeSpec; worker 23 KB minified; descriptor 9.5 KB |
| Decode in workerd, JSON parse included | 461 B: 0.4 µs. 14 KB: 17 µs. 231 KB: 168 µs. Parsing alone is about 70 to 75% of it |
| Rust interpreter, without parse | 0.10, 6.4 and 32 µs. `jsonschema`: 0.11, 6.7 and 31 µs |
| Compile a descriptor in Rust | 92 µs. `jsonschema`: 1.7 ms for the three entry points |
| 60,000 random samples, two thirds damaged | Rust and TypeScript agreed on all but one: `338051e3`, a whole number written with an exponent |
| Same samples, IR against `jsonschema` | 4 differences: that number, and 3 values too large for 64 bits |
| Hostile descriptors: cycle, 60 levels, unknown kind, unknown version | All refused |

The one difference is wanted: Rust takes only plain integers, so no exponent and no `-0`.
`JSON.stringify` never writes those. Section 14 has the defects of the trial as test cases.

**What this cannot prove**: that a value has the right meaning, that the sender may send
it, or that it fits the present state. These stay checks of the reducer and of Rust.

### 5. Checks at runtime

The code that wrote a state, a message or an effect can be older or newer than its reader.

| Point | Who | On failure |
| --- | --- | --- |
| Command from outside | Rust. Only declared operations reach a Pack | Refusal, no turn |
| Stored state before a turn | Rust, then the generated decoder | Actor parks. Never read as empty |
| **State, wakes, effects, messages, before the commit** | Rust, against the contract of the reader | Nothing is committed. The error is at the sender |
| Effect before it is sent | Rust: permit, account, approval, Claude rules, rate | Outcome `not_applied` with a reason |

The host has one place for the third check (`actor_runtime/turn.rs:138`) [C]. Cost: for 461
bytes under 1 µs, for a 231 KB state about 0.3 ms with parsing [M], in a turn of 4.8 ms p50
and 9.8 ms p99 [M, chg-zvd8v2].

A wrong shape cannot heal by waiting, so it parks at once. A parked entry blocks no other
actor. Whether it blocks a new contract depends on its kind (section 8, scan).

### 6. Limits of a descriptor

The host compiles a descriptor once for each digest and shares it. Compilation is bounded:
256 KB, 1,024 types, 8,192 nodes, 256 fields, 24 levels on the longest path through all
references, 64 descriptors in memory. Fields, tags and names are unique. A comparison visits
each pair of types once and reports at most 50 findings. A value has at most 1 MiB.

### 7. One rule for compatibility

**What any writer may write, every reader must be able to read.** It holds for state,
commands, messages, effects, replies, records and views, for the new version and for the
way back. A contract has two shapes: `read` is everything, `write` is everything without
the `readOnly` parts. The host refuses a commit that adds or changes a `readOnly` value. An
equal value that the stored state already has in this field may stay, or be removed. So a
version that went back can still write states which the newer one has touched.

| Check | Meaning |
| --- | --- |
| `write`(old) within `read`(new) | The new version can take over |
| `write`(new) within `read`(old), and the scan finds nothing stored that `read`(old) lacks | The way back is free |
| The same between a Pack and each Pack that uses its contract | The owner of a view or a reply is its writer, so its readers go first |

So a new stored field, variant or value takes two switches: version 1 adds it as `readOnly`,
version 2 removes the mark. Removing goes the other way: first `readOnly`, then a sweep in
which the host gives each actor that still has it one turn to remove it. Only when a scan
finds none left may it go from the contract. No step compiles Rust. A new kind of meaning
gets a new name. There is no version number, no upgrade or downgrade function and no field
dropped by the host. State is stored with the digest of the contract that wrote it. Older
releases ignore additional keys beside `state` (`actor_runtime/envelope.rs:217`) [C].

The generator reports this at build time. **The host decides again** with its own check.

### 8. Hot update in two steps

**First step: the rules change, the contract does not.** The host accepts a new version
only if its contract has the same digest as the active one. Then every state, queued entry
and effect fits both versions, turns of the old version may end after the switch, and the
way back is always free. No scan and no migration is needed. It opens for two Packs that only
observe, in this order:

1. `session-supervisor`: observation and notices. Rust checks the live facts again before
   it notifies (`server/session_supervisor/notify.rs:26`) [C].
2. `quota-hold`, only as a shadow. Rust stores the holds that count and restores them
   itself. What the Pack says goes to a comparison in the log and reaches no dispatch. The
   host release before the first signed version already works so, so an older host does not
   take holds from the Pack either.

Swarm and Automations stay pinned by digest until Rust holds their rights and approvals
(T4). The first step needs:

- the trust in a signed release (section 11),
- the checks before the commit (section 5),
- a preflight in which the Pack answers the fixed samples, besides `/healthz` as today,
- **a new look after a switch.** The supervisor caches its result by a digest of the facts,
  and the time limits are constants in Rust (`server/session_supervisor/mod.rs:435`,
  `snapshot.rs:757`) [C], so a new rule would not run for unchanged facts. The key gets the
  generation of the release, so each switch and way back makes it look again. The Pack
  returns when it wants the next check; Rust keeps that between 5 s and 10 min [A],
- **a baseline for the previous host.** Today only the last accepted version is recorded,
  older artifacts are pruned, and a failed restore is only logged
  (`deploy_activator/pack_host.rs:448`, `server/home_admission_http/startup.rs:1023`) [C].
  So after two switches an older host may find nothing it accepts. The host keeps the
  version that the previous host has pinned: artifact, configuration and record, apart
  from the normal ones and never pruned while that host can come back. A host that cannot
  accept the recorded version starts the baseline.

The artifact stays `actor-pack/v1`, and the signature travels beside it. Until the second
step exists, the contract digest is in the host configuration of the component; later the
host stores the contract with the accepted version.

**Second step: the contract changes.**

1. **Compare** by section 7, with the active version and with all Packs that share a
   contract.
2. **Announce.** From now on each commit of the component must also fit the new version. If
   one does not, it is committed and the switch is refused.
3. **Scan** all states, queued entries, open effects, reports not yet handled, and later
   records. An entry that fits the old contract but not the new one refuses the switch,
   also when it is parked: the old version stays its reader until the entry is handled or
   the owner drops it. A parked entry that fits no contract is broken; it is only reported.
4. **Switch.** The ledger writer raises a stored deployment epoch. Each commit names the
   epoch it was evaluated in. If it is an older one, the writer refuses it and the turn is
   evaluated again. Today a turn that ends after the switch still commits
   (`actor_runtime/turn.rs:285-292`) [C].

The way back takes the same steps. If turns fail more often in the first 10 minutes, the
host goes back by itself when that is free. Otherwise it stops the component and tells the
owner.

**Effects in flight** belong to the host. It keeps each open effect with its target until a
turn has said that it handled the report; a state that forgot the effect cannot lose it. A
switch never sends an effect again. A removed kind can no longer be sent, but its reports
are still delivered.

**Order of releases.** A host release that can read something new (signed version, contract
digest, global effect ID, next check, place of a domain) comes before the one that writes
it, as in `components/store/src/ledger_format.rs:5` [C]. The place of each moved domain is
stored, so a rollback never finds two writers.

### 9. General APIs, each starting small

| API | First version | Later, with a second user |
| --- | --- | --- |
| Effects | The handlers of today, one set per component | `notify`, then `fetch` from a listed address |
| Messages between Packs | None. The host refuses them | A fixed name prefix per Pack, as Rust actors have; receiver found by prefix |
| Operations | One route for all Packs: component and operation, from one registry that also serves discovery, rights and MCP. The reply is part of the turn and is stored with the operation | Own paths |
| Views | A pure function of one actor's state, for the user who asks | Over records |
| `records` | Rows that belong to one actor and are written only by it, with declared sort keys. No references to Objects | Shared rows with expected revision, unique keys, Objects held in the same commit |
| `ask` | None | As below |

**Whose data.** Rust makes the actor name and the scope of each operation, view and record
from the signed-in user. A Pack never names a user. The `owner_scope` of an actor is the
Home, not a user [C, `server/home_admission_http/local_actor.rs:102`], so it is no such
border.

**Data that cannot be made again** goes into records, not into free state. A delete needs
an order that Rust checks: a command of the user that names the rows, or a retention
rule. A replaced row is kept for 30 days. Before a new version first writes an actor, the
host keeps a copy of its state.

**`ask`, when it comes.** The message and one row "open" are one commit. The host alone
makes the end: reply, refusal, undeliverable, busy or its own deadline timer. Each closes
the row by compare-and-set and queues the one end in the same commit. Rust checks that the
reply comes from the actor that was asked. `deadline` means unknown; asking again is a new
ask, and an operation that must not happen twice carries an ID of its own in the contract.
No turn waits. One ask is three turns, about 15 ms p50 and 30 to 50 ms p99 [A]. Limits, and
asks to another Home, are designed when two domains need them.

### 10. Diagnostics

All tools and the host use one form, as text and as JSON: stable code, place (file, line
and column, or JSON path), expected, found, one concrete fix. From the trial:

```text
contracts/swarm.tsp command $<complete>.evidence: error COMPAT02
  expected: a new field that old data may lack
  found:    a new required field
  fix:      make the new field optional: `evidence?:`
```

Values, unknown field names and map keys never appear, because they can be private: only
type, length, position and the known fields. Errors that only follow from another one are
left out.

### 11. Trust limits

- **Trust in a new version.** The host configuration has a release key instead of a list of
  digests. Rust checks the signature over artifact, component, contract digest and release
  number. A new version needs a higher number. A restart takes exactly the recorded version.
  The way back goes only to the version before or the baseline, and not below a security
  floor. The rights of today are checked each time.
- **Who signs.** A signer apart from the worker that runs Pack tests. It checks the commit
  on `main`, the receipt of the gate and the digest. It signs by itself only for components
  that cannot cause a prompt, a session, a fetch or an approval. The others, from T4, need
  the owner for each version, at least at first.
- **A ceiling per component** in the host configuration, empty by default: name prefix of
  its actors, effect kinds with their targets, operations, views, resources, rate, memory.
  More than that needs the owner.
- **No Pack talks to a Rust actor.** Its message to one is refused before the commit.
- **Claude.** No effect may cause a Claude prompt that the Rust handler of today would not
  send. Session, provider, account, number and spacing are decided in Rust for each
  component: Swarm is bound to its coordinator and 30 turns
  (`server/swarms/effects.rs:32,107,157`), Automations start only launches that Rust
  prepared (`server/automations/effects.rs:64`) [C]. A new way to prompt is a change in
  Rust.
- **Approval and rights.** Rust stores what the user approved (revision, digest, context)
  and which workspace and tools a worker may have. It compares them when the effect is
  sent. The state of a Pack is never proof of an approval.
- **Isolation.** No network, environment or secrets. 10 s, 1 MiB and a memory limit per
  turn. A Pack uses local effect IDs; the ledger stores a global one with the component. The
  report carries the local ID again, because Swarm matches by it
  (`contracts/actor-sdk-v1/swarm/swarm.ts:344`) [C]. Open effects from before keep their ID.
  Packs have their own capacity in the delivery queue, so a slow one delays no session. A
  budget of turns and commits per minute stops loops. Text from a Pack is data for the UI,
  never HTML.

### 12. Rust crates

| Crate | Offers, in general terms | What would force a change |
| --- | --- | --- |
| `contract` | IR, validator, comparison, Host ABI types | A new type kind, a new ABI version |
| `ledger` | Actors, messages, wakes, effects, Objects in one commit; later records and asks | A new primitive |
| `actor-host` | Turn, delivery, retry, parking, limits | A new kind of intent |
| `pack-host` | Trust, compare, scan, switch, way back, pools | A new workerd protocol |
| `session` (with `session-rules`), `transcript` | Queue, turn, stop, history | Behaviour of agents |
| `accounts`, `auth` | Permits, credentials, sign-in, approvals | A provider or a security rule |
| `dispatch` | Effects, their handlers and policy | A new way to prompt or to start work |
| `machine-link` | Commands and output of Machines | The wire protocol |
| `edge` | HTTP, WebSocket, MCP, one registry of operations and views | A new transport |
| `server` | Start and wiring only | |

Dependencies point one way: `contract` < `ledger` < `actor-host` < `pack-host`, `session`,
`dispatch` < `edge` < `server`. `accounts` and `auth` never depend on `actor-host`.

*Order of the split.* First `contract`. Then the business modules lose `AppState`
(`server/state.rs:12`), each getting a small handle with what it uses. This frees about
45,000 lines; a cycle of 23 modules and 103,000 lines stays [M], and is cut next at managed
calls, session context and automations. Then `ledger` and the business tables out of the
store (212,552 lines [M]), then the others. `wire`, `plugin-sdk`, `provider-sdk`, the root
manifest and the lock file are pinned by the retained workers (`flake.nix:1324`) [C]. Moves
that touch them are collected into one accepted advance, and the Claude worker stays
as it is.

*Keeping it stable.* The gate compares the public API of each crate (cargo-public-api and
cargo-semver-checks) and wants a written reason for a change. It refuses upward and cyclic
dependencies, business words in public names, files over the limits of today, and a crate
over 40,000 lines without an exception. The check of the last 200 commits is repeated at
each stage. Goal once T6 is done: at most 1 in 10 changes of a moved domain touches Rust.

### 13. TypeScript rules

Newest stable compiler (7.1.2 today). `strict`, `noUncheckedIndexedAccess`,
`exactOptionalPropertyTypes`, `noPropertyAccessFromIndexSignature`, `noImplicitOverride`,
`noImplicitReturns`, `noFallthroughCasesInSwitch`, `noUnusedLocals`, `noUnusedParameters`,
`allowUnreachableCode: false`, `noUncheckedSideEffectImports`, `verbatimModuleSyntax`,
`isolatedModules`, `isolatedDeclarations`, `erasableSyntaxOnly`, no `skipLibCheck`. The
existing SDK, about 10,000 lines, has 107 errors under these, 75 outside tests [M].

oxlint with types, no warnings, only errors: no `any`, no `as` except `as const`, no `!`, no
unsafe operation on `any`, complete `switch`, no floating promise, strict conditions, no
throw in a reducer, readonly data, no `Date`, `Math.random` or timers in rules, import only
of the SDK and generated contracts. No runtime library in rules. There is no `ignore`
comment without an owner and an end date, and the gate fails after that date.

| Where TypeScript is weaker than Rust | What closes it |
| --- | --- |
| Unsound types (`as`, `any`, guards) | Forbidden. Guards only generated. Rust checks again |
| No ownership | Readonly everywhere, one synchronous reducer, new state in each turn. Frozen inputs in tests |
| Numbers over 2^53, NaN | `int` with limits, `int64` as `bigint` |
| Promises | None in rules. Effects are data |
| Exceptions not in types | `Refusal` is returned. What is thrown fails the turn and writes nothing |
| Weaker tests of the compiler | Properties, mutation tests, replay |

*Against decay.* 800 lines a file, 150 a function, 300 KB bundle, 5 s for the tests of a
Pack. Mutation score of rules at least 80%, checked each night.

### 14. Tests

- **Same samples** for both languages; both agree on verdict, code and path. **Random
  differential test**: 60,000 samples in the gate (seconds [M]), more at night, with raw
  text damage. `jsonschema` is a third opinion.
- **Real old data.** Before a check refuses anything, it runs over states, messages and
  effects taken from real old versions, with private text replaced, and over all rows of a
  copy of the Home. The trial contract missed fields that exist and had too short a limit
  for effect IDs.
- **Compatibility**: if the check says yes, random values that the one may write must pass
  the other. TypeScript and Rust must agree.
- **Defects of the trial as fixed cases**: optional field `constructor`; own keys only;
  `-0` and exponents; lone surrogates with one code; repeated field or tag in a descriptor;
  depth through shared types; a comparison that grows exponentially; a smaller map limit;
  two entry points that shared a type and one is narrowed; equal names in two namespaces.
- **Seeded mistakes**: ten contracts and reducers with one mistake each. An agent gets the
  file and the message, nothing else. Goal: 9 of 10 fixed at the first try.
- **Properties**: random inputs in random order, twice and late. No invariant breaks.
- **Replay in the gate** of turns recorded on a test Home, with their reads and time. Not
  in the live switch: the ledger keeps a full state only every 64 revisions
  (`components/store/src/actor_ledger/history.rs:11`) [C]. No private data leaves a Home.
- **Hostile Pack, hostile descriptor, kill test, switch under load, way back**: against a
  real workerd and ledger, with a fake Machine. Never a live Claude account.

### 15. Time to live

| Change | Today [M] | After [A, from measured parts] |
| --- | --- | --- |
| Rule of a Pack, same contract | Gate 5 to 12 min, build 6 to 25 min, restart about 20 to 35 s | Generate, types, tests, bundle: under 5 s. Sign and switch: under 60 s. No restart. At T2 for the two observers; Swarm and Automations from T4, with the owner's approval |
| New stored field or variant | As above, and Rust on both sides | Two switches of that kind |
| New query or operation of a Pack | As above | Same as a rule, from T5 |
| New domain | As above, a format number and two releases | From T6: as a rule, and once a ceiling. Earlier: as today |
| New way to prompt, new right | As above | As today. This is wanted |
| Core rule | As above | Full gate and restart as today. The rebuild after one edit, today 18 to 41 s for a chosen test and 42 to 63 s for all [M], gets shorter; by how much is not measured |
| UI | Own path, no Controller | Unchanged |

Today's parts: generating 0.15 s, types 0.06 to 0.23 s, tests of the Packs 0.2 s, bundle
0.6 s, start of workerd 0.1 s [M]. A Pack gate waits for no build slot.

**A TypeScript gate** has: generator without a diff, compatibility, types, lint, tests,
replay, bundle and budgets, public names, and preflight against a workerd and the
*installed* host version. Everything else needs the full gate, also the Host ABI, a ceiling,
the generator, the compiler and workerd.

### Open questions for the owner

| Question | Recommendation |
| --- | --- |
| Who signs? | As in section 11: by itself for harmless components, with your approval for the others |
| Does a bad version go back by itself? | Yes, if the way back is free. Otherwise the component stops and you are told |
| First Pack with hot update | `session-supervisor`, then `quota-hold` as a shadow. Swarm and Automations after T4 |
| First domain that moves | Views of Signals, then preferences for records. Not pinned documents: they hold Objects |
| Does the generator have to be finished before the crate split? | No. `contract` is the first new crate, and T1 and T2 run beside the split |
| Does the cloud control plane use the same contracts? | For messages and samples yes. Its settings schema stays in Rust (chg-zzyvak) |

## Migration / Compatibility

| Stage | Content | Done when |
| --- | --- | --- |
| T0 | Legacy Hub gone | Stage 11 of chg-n24pzc |
| T1 | Crate `contract` and the generator. Contracts for the existing Packs, tested with real old data. Checks before the commit, first only counting. Projection, next check, local effect IDs, holds kept by Rust, baseline: one host release reads them, the next one writes | All rows of a copy of the Home pass; no cast is left in a Pack; open effects from before are matched |
| T2 | **Hot update of rules** with an unchanged contract: signer, release key, preflight. `session-supervisor`, then `quota-hold` as a shadow | On a test Home under load each is changed 20 times and taken back 5 times, without restart or lost turn; a changed time limit works with unchanged facts; no hold of the shadow reaches a dispatch, also after a restart. Then the previous host starts and runs the baseline. Edit to live under 2 minutes |
| T3 | Crate split, in the order of section 12 | An edit in one crate builds none of the others; API checks in the gate |
| T4 | Contract changes: one rule, announce, scan, epoch, sweep. Approvals and worker rights in Rust | A field added, taken back and removed in `session-supervisor` with the same host binary; hostile Pack test passes. Then Swarm and Automations |
| T5 | Operations and views | Views of Signals are a Pack; a new query needs no Rust |
| T6 | `records`, small version, with preferences | Ten real changes: median edit to live under 2 minutes, at most one touched Rust. The old tables are deleted one release after no rollback can need them |
| T7 | Messages, `ask`, shared records: each only when two domains wait for it. More domains when they are changed anyway | Each removes its Rust code in the same change |

T1 and T2 can run beside T3. The cloud control plane starts after T3 and does not wait for
the rest. If T6 misses its goal, T7 does not start; T2 to T4 and the split keep their
value. T3 changes no data. T2 starts only when the previous host release has all of T1's
readers and the baseline.

**What T2 does not give yet.** No new field, message, query or operation, and nothing for
Swarm, Automations or any domain that is still Rust. Most of the gain comes with T4 to T6.

### What today's migration should change now

No language switch while the Hub is being removed. Before sessions are written as actors:

1. The delivery queue does not wait for the slowest entry of a batch, and Packs have their
   own share of it (`actor_runtime/driver.rs:132`).
2. A Pack cannot use an effect ID of a Rust actor, nor send a message to one. Both are
   refused before the commit.

And where a file is touched anyway: store the digest or number of the state's shape beside
it; refuse unknown effect kinds before the commit; stable tagged names; permit and Claude
check when the effect is sent; new actors as pure functions without `AppState`; no new
cast of `request.json()`.

### Biggest risks

- **The general APIs become a second framework.** So each starts small, and grows only for
  a second user.
- **Less changes gain than hoped.** T2 helps two small Packs. Most domains gain only at T6.
- **Code in TypeScript drifts around Rust limits.** The hostile Pack test and handlers per
  component hold it.
- **The generator is ours to maintain.** About 700 dense lines in the trial; the closed set
  keeps it small.
- **Bugs at a rewrite.** Each domain is replayed against its Rust version before the move.

### What the trial leaves open

Fixes by an agent from messages alone; the comparison in Rust; signing; the baseline after
several switches; scan, epoch and sweep on real data; equal reasons in both languages;
comments in output; limits for maps in TypeSpec; generation and type check time at 50
contracts.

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

### ADDED req-rt5w08: Rust APIs are general and change rarely

Dependencies between crates point one way. A public API has no business names. A change of
it is shown by the gate and needs a reason.

- Verified-by: manual:In a scratch branch add an upward dependency, a business name in a public API and a breaking change. Check that the gate refuses each.

## Verification

This text changes no behaviour. It needs a design review with risk `high`, because it
touches effects, access and stored state. Each stage replaces its `manual:` anchors with
tests before its switch is used.

- Verified-by: manual:Before each stage run the Claude check of chg-n24pzc and compare all commands sent to a fake Machine with the release before.
