# Stable Rust core, business code in strict TypeScript

## Context

Status: **proposed**. No product code exists. Work starts after the legacy Hub is gone
(chg-n24pzc, Stage 11). Points marked **decided** come from the owner. All others are
open until this change has been reviewed.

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
- The Rust actor envelope and `contracts/actor-sdk-v1/types.ts` are written by hand
  twice [C].

### Is iteration really faster?

For each business change, yes. For the whole stream of commits, only a little at first.

| Commits | No production Rust | Core Rust only | Core and business | Business only |
| --- | --- | --- | --- | --- |
| Last 200 (10 hours of migration) | 92 | 86 | 15 | 7 |
| 200 before the migration | 81 | 74 | 37 | 8 |
| 2,860 before the migration | 1,623 | 757 | 405 | 75 |

[M], sorted by path, so coarse. A split alone would have spared Rust in 3 to 4% of
commits. With all API gaps closed the upper bound is 11 to 23%. The platform itself was
being built, and that is what most commits did. The share should rise when it is done
[A]. The crate split and smaller gates help everybody; TypeScript helps only business
code.

I read the 37 mixed commits before the migration [A, by hand]: 6 were mechanical, 10
had a real core purpose, and 21 were pulled into Rust by a missing general API: views,
routes and MCP operations 7, permit checks at each caller 7, approvals 4, session
succession and hold 2, call context 1. In the last 200, 5 of 15 came from ledger
numbers and operator commands per domain. The host APIs below close exactly these gaps.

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
| Unknown fields | Refused in state, messages and effects | **Kept or ignored**: hides errors of the sender, and a way back would lose data silently. Only UI read events ignore them |
| Request and reply | Two durable messages | **A call that is awaited**: it holds a turn open, and can deadlock |
| Order of messages | Not promised | **A queue per pair**: one parked message would stop all later ones |

**The short check of Protobuf** (buf 1.76, protobuf-es 2.17) [M]. `buf breaking` found a
removed variant, a rename, a changed type and a removed enum value. It let pass a new
field that is needed and a lower limit, because the format cannot say either. Missing
fields become defaults. For state that must be refused when wrong this is the wrong
default. Nothing decisive is missing on our side; field numbers would make renames free,
which we do not need.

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
| Workflows, automations, swarms | 5,357; 9,145; 1,795 | TS | Policy over general effects |
| Notices, notifications, digests | 9,772; 1,535; 1,971 | TS | Text and timing. The prompt itself is an effect |
| Preferences, widgets, pinned docs, experiments, eval views, spec review, translation policy, usage views, catalogs | about 22,000 | TS | Business code. Security settings are the exception: Rust |
| Operator commands and import code of the migration | with the Hub | gone | Stage 11 deletes `src/core.rs`, `src/core/` (48,300 lines with tests) and the main store |

Being wrong about this costs most in the first four rows. A TypeScript rewrite there
would be slower, and a mistake can cost an account. Being too careful costs little: the
code already works.

**Rust actors that exist** [C], in the order in which they may move:

| Actor | Goes to TS | When |
| --- | --- | --- |
| Catalog: signals | yes | Pilot |
| Catalog: experiments, agents, plugin list | yes | After the pilot. What a plugin may do stays in Rust |
| Principal: preferences, document settings | yes | Needs `records`. Security settings stay |
| Notices, Workflows, Tasks | yes | When each is next changed in substance. Needs `ask` and general effects |
| Calls | policy only | Last. The state that holds a permit stays |
| Library | no | R1. Views only |
| Session, Approvals | never | R1, R2 |

### 2. Two contract layers

| | Host ABI | Business contracts |
| --- | --- | --- |
| Holds | Envelope of a turn, effect kinds, wakes, resources, replies, limits | State, messages, replies, records and views of a domain |
| Owner | Rust | The Pack that receives the message or keeps the state |
| Source | One contract file in the Rust crate `contract` | `contract.tsp` beside the Pack |
| Generated | Rust types and TypeScript | TypeScript only. Rust reads the descriptor |
| Changes | Rarely. Two ABI versions are served together | Daily |

A sender imports the released contract of the receiver. There is no copy to maintain.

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

`Contract` in each file names the entry points: `state` with its `stateVersion`,
`command`, further messages, records and views.

### 4. Generator

Strict TypeScript. It reads TypeSpec through the compiler's own API. Outputs:

1. TypeScript types, decoders, encoders, and constructors for branded values
2. The descriptor: canonical JSON of the IR. Its SHA-256 is its name
3. Compatibility report against the last released descriptor
4. Fixed accept and refuse samples, used by the tests of both languages
5. Random valid values and random damage, for tests

Output is the same for the same input, and only changed files are written. The gate
generates again and compares. Generated files are committed so that a reader and a
reviewer see them.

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

The one difference is wanted: Rust takes only plain integers. `JSON.stringify` never
writes another form for a safe integer. In 814 samples both refused, but for another
first reason. The product fixes the order of checks so that code and path are equal too.

**What this cannot prove**: that a value has the right meaning, that the sender may send
it, or that it fits the present state. These stay checks of the reducer and of Rust.

### 5. Checks at runtime

Static types are not enough. Sender and receiver are deployed at different times, and
state outlives the code that wrote it.

| Point | Who | On failure |
| --- | --- | --- |
| Request from HTTP or MCP | Rust | Refusal to the caller, no turn |
| Stored state before a turn | Rust, against the version it was stored with | Actor parks. Never read as empty |
| Input and state in the Pack | Generated decoder; only `unknown` enters | Turn fails |
| **New state, messages, replies, wakes, effects, records, before the commit** | Rust: messages against the *receiver's* active descriptor | Nothing is committed. The error is at the sender |
| Effect before it is sent | Rust: permit, account, Claude rules, rate | Outcome `not_sent` with a reason |

The host has one place for the fourth check (`actor_runtime/turn.rs:138`) [C]. Cost: for
461 bytes under 1 µs, for a 231 KB state about 0.3 ms with parsing [M], in a turn of 4.8
ms p50 and 9.8 ms p99 [M, chg-zvd8v2]. At 20 turns a second that is nothing.

A message that still fails is retried as today, then parked with its refusal. Refusals
that cannot heal by waiting (wrong shape, unknown variant) park at once. A parked message
blocks no other. A new Pack version releases what was parked for its shape.

### 6. Descriptor in the host

The Pack artifact (`actor-pack/v2`) carries the descriptor, a list of messages it sends
with the receiver's descriptor digest, the effect kinds and ABI version it uses, and the
state versions it can upgrade from. The host compiles a descriptor once for each digest
and shares it read-only. Old and new live side by side; one is dropped when its last
turn, queued item and stored state are gone. Compilation is bounded: 256 KB, 1,024 types,
8,192 nodes, depth 24, 256 fields, 64 descriptors in the cache. The work for a value is
bounded by its bytes, because there are no backtracking patterns and no cycles. Input is
limited to 1 MiB before parsing.

### 7. Compatibility

`new reads old` means: every value the released contract allows is allowed now.

| Change | Messages, effects, records | State |
| --- | --- | --- |
| New optional field, new variant, new enum value, higher limit | Allowed. Receiver first | Allowed |
| New required field, lower limit, other pattern | Refused | Refused, or new state version |
| Removed or renamed field, variant, value or entry point | Refused while anything can still hold it | Refused, or new state version |
| Other type | Refused. Use a new name beside the old one | New state version |

Messages have no version numbers. A breaking message gets a new name, and the old name
stays until no sender and no queue has it. State has one version number, stored beside it.
Older releases ignore additional keys beside `state`, so this can be added early
(`actor_runtime/envelope.rs:217`) [C].

A new state version needs `upgradeFromN`, a pure function from the decoded old state to
the new one. It also needs `downgradeToN`, or the contract says `oneWay`, which the owner
must accept at deployment. Actors are upgraded at their next turn. One commit writes state
and version.

The generator reports this at build time. **The host decides again**, with its own check in
Rust over the two descriptors. It does not trust the build.

### 8. Switch, drain and way back

1. **Admit.** Signature, permissions under the ceiling, descriptor, ABI version.
2. **Compare** the descriptor with the active one, and with the active senders and
   receivers in both directions.
3. **Scan** committed data on a read snapshot: each stored state of the component, each
   queued, delayed or parked message, wake and open ask, and the kind of every unresolved
   effect. Old states go through the upgrade without a commit, and the result is checked.
   Actors that change meanwhile are safe by step 2.
4. **Preflight.** The Pack returns its descriptor digest and answers the fixed samples,
   and it replays the last 100 turns of the component without effects. A different result
   is shown, not refused.
5. **Switch** one pointer. New turns use the new version. The old one drains for up to 15
   seconds, as today. A turn that lost the race is evaluated again (at most 3 times today,
   `actor_runtime/turn.rs:245`) [C]. The actor version in the ledger prevents two writers.
6. **Watch** for 10 minutes. If turns fail more often than before, the host goes back.

Steps 1 to 4 refuse with nothing changed. Business code never migrates data in bulk.

**Way back.** After an addition the host gives the old version a state or a message
without the new optional fields. It keeps the full state as an Object for 7 days and shows
how much was dropped. If new variants or values are stored or queued, the way back waits
for them or parks them, and says so before it starts. After a new state version it uses
`downgradeToN`. With `oneWay` there is only a fix forward. The host answers "can I go
back?" before the switch and at any time later.

**Effects in flight** belong to the host, not to the Pack version. Their outcome comes
back in the form of the Host ABI with the effect ID, and the new version finds the ID in
its state. An effect is never encoded again, and never sent again because of a switch. A
version that drops an effect kind is refused while one of that kind is unresolved.

**Permissions** are part of the switch. Fewer are always allowed. More need the ceiling of
the component, which is host configuration.

### 9. Messages, requests and replies

- **`tell`**: a message in the outbox, in the same commit as the state. It arrives at least
  once and is applied once, by its operation ID. This exists.
- **`ask`**: a message with an ask ID, a reply type and a deadline. The host writes the
  message, the open ask and the wake for the deadline in one commit.
- **`reply`**: the receiver answers in its own turn or in a later one. The sender gets
  exactly one end, as a later input: `ok`, `refused`, `undeliverable`, `busy` or
  `deadline`. What comes after it is dropped and counted. `deadline` means unknown, not
  "not done". A repeated ask uses the same operation ID.

The types of the answer come from the receiver's contract, and the switch over the five
ends must be complete. There is no `await` between actors. Each reducer is one synchronous
function from state and input to state and intents.

| Topic | Rule |
| --- | --- |
| Reads | From committed state through a declared view, without a turn. A turn names the reads it needs, and the host puts them in the input with their revision. They can be out of date; a decision that needs truth asks the owner |
| Order | Not promised. The envelope has a number for each pair of actors, so a receiver can see a gap |
| Cycles | An ask holds nothing, so there is no deadlock. The chain counts its hops, and more than 16 are refused |
| Load | At most 32 open asks for each actor and 1,000 waiting messages for each receiver. A `tell` beyond that is refused before the commit; an `ask` ends with `busy` |
| Streams | Not in the ledger. A message has a reference to a live channel or an Object |
| Time | One ask is three turns: about 15 ms p50 and 30 to 50 ms p99 [A, from single turns]. The pilot measures it. A screen that needs an answer sooner reads a view |
| Another Home | Same envelope, with the pair (Home, actor). The receiving Home checks the node, its own list of allowed senders and messages, and the body. It trusts no check of the sender. Number per receiver as in chg-n24pzc |

### 10. Diagnostics

All tools and the host use one form, as text and as JSON: stable code, place (file, line
and column, or JSON path), expected, found, one concrete fix. From the trial:

```text
contracts/swarm.tsp command $<complete>.evidence: error COMPAT02
  expected: a new field that old data may lack
  found:    a new required field
  fix:      make the new field optional: `evidence?:`
```

Values never appear, because they can be private: only type and length. The same goes for
unknown field names and map keys; the message lists the known fields and gives the
position. Rules of the type checker and linter get such a fix text as well. The first
error comes first, and errors that follow from it are left out.

### 11. Trust limits

- **Trust in a new Pack.** Instead of a list of digests, the host configuration has a key
  for first-party releases and a ceiling for each component: effect kinds, receivers,
  records, rate, memory. Rust checks the signature over the whole artifact and a rising
  release number. So a new version needs no host change, and a stolen key gives no more
  than the ceiling. Third-party Packs need an approval as today.
- **Effects are general and checked at one place.** The kinds are: submit a prompt, start,
  stop or create a session or worker, notify, ask for an approval, fetch from a listed
  address. Permit, account choice limits, Claude rules, spacing and uncertain-send rules
  are inside the Rust handler. A Pack cannot turn them off or see that they exist. Account
  IDs reach a Pack only as opaque handles.
- **For Claude the ceiling is what is sent today.** A Pack can lower rates, not raise them.
  A new way to cause a Claude prompt is a change in Rust with review.
- **Isolation.** No network, no environment, no secrets. Limits on time (10 s), response
  (1 MiB) and memory. Text from a Pack is data for the UI, never HTML.
- **Loops.** A component has a budget of turns and commits for each minute. When it is used
  up, only this component waits.

### 12. Rust crates

| Crate | Offers, in general terms | What would force a change |
| --- | --- | --- |
| `contract` | IR, validator, comparison, Host ABI types | A new type kind, a new ABI version |
| `ledger` | Actors, messages, wakes, effects, asks, records, Objects in one commit | A new primitive |
| `actor-host` | Turn, delivery, retry, parking, limits | A new kind of intent |
| `pack-host` | Admit, compare, scan, switch, way back, pools | A new workerd protocol |
| `session` (with `session-rules`), `transcript` | Queue, turn, stop, history | Behaviour of agents |
| `accounts`, `auth` | Permits, credentials, sign-in, approvals | A provider or a security rule |
| `dispatch` | General effects and their policy | A new general effect |
| `machine-link` | Commands and output of Machines | The wire protocol |
| `edge` | HTTP, WebSocket, MCP, registered routes and views | A new transport |
| `server` | Start and wiring only | |

Dependencies point one way: `contract` < `ledger` < `actor-host` < `pack-host`, `session`,
`dispatch` < `edge` < `server`. `accounts` and `auth` never depend on `actor-host`.

Two APIs replace most code per domain. **Records**: collections with declared indexes and
limits, written in the commit of the turn. They replace a table and a ledger format
number for each domain (`components/store/src/ledger_format.rs:55`) [C]. **Routes and
operations**: a Pack declares them with their types; Rust does sign-in, checks and limits,
and passes the principal.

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
each stage. Goal: at most 1 in 20 business changes touches Rust.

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

*Against decay.* Budgets per Pack: 800 lines a file, 150 a function, 300 KB bundle, 100 ms
start, 5 s for all tests of one Pack. Mutation score at least 80% in rules, checked each
night. Compiler and linter are upgraded within a month, in a commit of their own.

### 14. Tests

- **Same samples** for both languages; both must agree on verdict, code and path.
- **Random differential test** of Rust and TypeScript: 60,000 samples in the gate (seconds
  [M]), more at night, with raw text damage. `jsonschema` as a third opinion.
- **Compatibility**: if the check says "allowed", random values of the old contract must
  pass the new one. The TypeScript report and the Rust check must agree.
- **Seeded mistakes**: ten contracts and reducers, each with one mistake. An agent gets the
  file and the message, nothing else. Goal: 9 of 10 fixed at the first try. Repeated when
  messages change. *Not done yet.*
- **Properties and models**: random inputs in random order, twice and late. No invariant
  breaks, and the state always passes its own contract.
- **Replay** of recorded turns, with private text replaced.
- **Hostile Pack, hostile descriptor, kill test, switch under load, way back**: against a
  real workerd and ledger, with a fake Machine. Never a live Claude account.

### 15. Time to live

| Change | Today [M] | After [A, from measured parts] |
| --- | --- | --- |
| Business rule | Gate 5 to 12 min, build 6 to 25 min, restart about 20 to 35 s | Generate, types, tests, bundle: under 5 s. Sign, scan, switch: under 60 s. No restart |
| New message or optional state field | As above, and Rust on both sides | Same. Receiver first: two switches if sender and receiver are different Packs |
| New domain | As above, a format number and two releases | Same as a rule, and once a ceiling in host configuration |
| New view or query | As above | Same as a rule. A new index is built before the switch |
| New state version | Two releases | Same as a rule, and an upgrade function |
| Core rule | As above | Full gate and restart as today. The rebuild after one edit, today 18 to 41 s for a chosen test and 42 to 63 s for all [M], gets shorter; by how much is not measured |
| UI | Own path, no Controller | Unchanged |

Today's parts: generating 0.15 s, types 0.06 to 0.23 s, tests of the Packs 0.2 s, bundle
0.6 s, start of workerd 0.1 s [M]. Waiting for a build slot (median 8 min on the busy host
[M]) falls away because a Pack gate needs none.

**A TypeScript gate** has: generator without a diff, compatibility, types, lint, tests with
samples and properties, bundle and budgets, public names, and preflight against a workerd
and the *installed* host version. The full gate is needed for: Rust, the Host ABI, a
ceiling, the generator, the compiler or workerd version, and `contracts/` of the host.

### Open questions for the owner

| Question | Recommendation |
| --- | --- |
| Who may sign a first-party Pack? | A key in the gate worker that signs only commits on `main` which passed the gate. No approval for each version inside the ceiling. Raising a ceiling needs the owner |
| Does a bad Pack go back by itself? | Yes, if the way back is free. Otherwise it stops the component and tells the owner |
| Pilot | Signals. They send nothing and use no account |
| `oneWay` state versions | Allowed, but the owner confirms each |
| Must the generator be finished before the crate split? | Host ABI and descriptor first, with `contract` as the first new crate. The rest beside the split |
| Does the cloud control plane use the same contracts? | Yes for its messages, records and samples. Its settings schema stays in Rust (chg-zzyvak) |

## Migration / Compatibility

| Stage | Content | Done when |
| --- | --- | --- |
| T0 | Legacy Hub gone | Stage 11 of chg-n24pzc |
| T1 | Crate `contract`: IR, validator, comparison, Host ABI. Generator with diagnostics | Differential and seeded-mistake tests pass; ABI types are generated on both sides |
| T2 | Existing Packs (quota, swarm, automation) use generated decoders. Host checks before the commit, first only counting, then refusing | A week without a wrong refusal; no cast is left |
| T3 | Crate split, in the order of section 12 | Edge in one crate builds none of the others; API checks in the gate |
| T4 | Signed Packs with ceilings, scan, switch, way back | A Pack is changed on a test Home 20 times under load, 5 times back, with no restart and no lost message |
| T5 | `records`, routes and operations, views, general effects, `ask` | Hostile Pack and kill test pass |
| T6 | Pilot: signals in TypeScript | Edit to live in under 2 minutes, measured on 10 real changes; no Rust in 9 of them; ask times measured |
| T7 | Next domains, one by one, when they are changed anyway | Each removes its Rust code and tables in the same change |

T1 and T2 can run beside T3. The cloud control plane starts after T3; it does not wait for
T4 to T7. If T6 misses its goal, T7 does not start, and the crate split keeps its value.

Rollback: T1 and T3 change no data. T2 and T4 add keys that older releases ignore. T5 adds
one ledger format for asks and records, by the usual two releases, and it is the last one
for business data. For each domain the old rows stay until the release after the move.

### What today's migration should change now

No language switch while the Hub is being removed. Only this, where a file is touched
anyway:

1. Store a state version number beside each new actor's state.
2. Refuse a message or effect of an unknown kind before the commit, not after it.
3. Give messages and effects stable tagged names. Name new effects by what they do, not by
   domain.
4. Do the permit and Claude check in the dispatch of the effect, not only at the caller.
5. Write new actors as pure functions without `AppState`.
6. No new cast of `request.json()`, and no new table or format number for Notices,
   Workflows, Tasks, preferences or signals beyond those already planned.

### Biggest risks

- **The general APIs become a second framework.** Each needs two users before it is built,
  and T5 is built with the pilot.
- **Code in TypeScript drifts around Rust limits.** The hostile Pack test and one effect
  policy hold it.
- **The generator is ours to maintain.** The trial has about 700 dense lines. The closed set keeps
  it small. TypeSpec is replaceable.
- **Bugs at rewrite.** Each domain is replayed against its Rust version before the switch.

### What the trial leaves open

Fixes by an agent from messages alone; comparison in Rust; upgrade functions; scan and
switch with real data; asks; equal reasons in both languages; text comments in output;
limits for maps in TypeSpec; build and type check time at 50 contracts; one JSON parse
less in the host by checking while reading.

## Delta

### ADDED req-rt5w01: A business change needs no Rust build and no restart

A change of a rule, message, view or state inside the ceiling of its component is tested
and live without compiling Rust, changing host configuration or restarting the Controller.

- Verified-by: manual:On a test Home change a rule, a message, a view and a state version. Check the process start time, the build log and the time from edit to live.

### ADDED req-rt5w02: The host checks every body before the commit

State, messages, replies, wakes, effects and records of a turn are checked in Rust against
the descriptor of the one who will read them. If one fails, nothing of the turn is
committed. A refusal has a code, a path, what was expected and one fix, and no value.

- Verified-by: manual:Let a Pack propose each kind of wrong body. Check that the ledger is unchanged, that the sender gets the refusal, and that a marker text in the body is in no log.

### ADDED req-rt5w03: Types and checks have one source

TypeScript types, decoders and the descriptor are generated from one contract. Rust and
TypeScript give the same verdict on the same input, except that Rust also refuses numbers
that are not written as plain integers.

- Verified-by: manual:Run the shared samples and the random differential test. Change a generated file by hand and check that the gate fails.

### ADDED req-rt5w04: A switch is refused before it can break committed work

Before a switch the host compares descriptors itself and reads the stored states and the
waiting messages, wakes, asks and effects of the component. If the new version cannot take
one of them, nothing changes. Old and new turns never both commit for one actor version.

- Verified-by: manual:Seed a state, a queued message and an unresolved effect that the new version cannot read. Check that each refuses the switch. Switch under load and check that no turn is lost or applied twice.

### ADDED req-rt5w05: The way back is known before the switch

The host says before a switch whether the way back is free, drops named fields, or does not
exist. A version without a way back needs the owner. A switch or a way back sends no effect
again.

- Verified-by: manual:Go back after a new optional field, a new variant and a new state version. Compare the answer given before with what happens, and count the effects at a fake Machine.

### ADDED req-rt5w06: A Pack cannot widen its own authority

Account rules, sign-in, credentials and the effect policy are in Rust. A Pack can act only
through general effects inside a ceiling of the host configuration. No Pack version can
raise a Claude rate, choose around a permit or see a credential.

- Verified-by: manual:Run the hostile Pack against each effect kind, with a fake Claude Machine. Check that nothing is sent beyond the limits of today, and that a wrong signature, an old release number and a wider permission are refused.

### ADDED req-rt5w07: A bad descriptor or Pack stops only itself

Size, depth and count of a descriptor and the bytes of each body are limited before they
are read. A Pack that fails, loops or floods stops its own component. Sessions, sending,
stopping and sign-in go on.

- Verified-by: manual:Load descriptors over each limit and Packs that crash, loop and flood. Watch memory and turn time of a session. Then stop all Packs and use Matrix.

### ADDED req-rt5w08: An ask ends exactly once and holds no turn

The message, the open ask and its deadline are one commit. The sender gets exactly one end.
No turn waits for another actor. The receiving Home checks the authority of a sender from
another Home.

- Verified-by: manual:Stop the Controller after each step of an ask, answer late, answer twice, let two actors ask each other, and send from a Home that is not allowed.

### ADDED req-rt5w09: Rust APIs are general and change rarely

Dependencies between crates point one way. A public API has no business names. A change of
it is shown by the gate and needs a reason.

- Verified-by: manual:In a scratch branch add an upward dependency, a business name in a public API and a breaking change. Check that the gate refuses each.

## Verification

This text changes no behaviour. It needs a design review with risk `high`, because it
touches effects, access and stored state. Each stage replaces its `manual:` anchors with
tests before its switch is used.

- Verified-by: manual:Before each stage run the Claude check of chg-n24pzc and compare all commands sent to a fake Machine with the release before.
