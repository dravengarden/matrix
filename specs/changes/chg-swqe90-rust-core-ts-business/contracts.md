# Contracts, hot update and trust

Part of [the plan](spec.md), sections 2 to 11. Accepted on 2026-12-25; changed since then:
the fallbacks and shared switches (7, 8), no shadow of `quota-hold` (8), what a Pack may own
(9), isolation, capacity and release (11). References to code are from `adcadc4cf`.

### 2. Two contract layers

| | Host ABI | Business contracts |
| --- | --- | --- |
| Holds | Envelope of a turn, effects and their outcomes, wakes, limits, the projection of a Pack's state | State, commands, messages, replies, records and views of a domain |
| Owner | Rust | The Pack that keeps the state or does the work |
| Source | One contract file in the Rust directory `contract` | `contract.tsp` beside the Pack |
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

**Trial** (outside the product, with the real swarm contract) [M]: generation 0.15 s, type
check 0.06 s. Decoding in workerd takes 0.4 µs for 461 bytes and 168 µs for 231 KB, most of
it JSON parsing; the Rust interpreter 0.1 and 32 µs. A descriptor compiles in 92 µs, against
1.7 ms with `jsonschema`. On 60,000 random samples Rust and TypeScript differed once, on a
whole number written with an exponent. This is wanted: Rust takes only plain integers, and
`JSON.stringify` never writes those. All hostile descriptors were refused. Full figures are
in the accepted text (`3a2b409fd`).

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

**Every version that can come back counts as "old":** the one before, the baseline, and the
one that the previous host has pinned, also after two or more switches. If the new version
writes something that one of them cannot read, the switch is refused, or the rollback
floor is raised first, and that needs the owner.

The generator reports this at build time. **The host decides again** with its own check.

### 8. Hot update in two steps

**First step: the rules change, the contract does not.** The host accepts a new version
only if its contract has the same digest as the active one. Then every state, queued entry
and effect fits both versions, turns of the old version may end after the switch, and the
way back is always free. No scan and no migration is needed. It opens with
`session-supervisor`: observation and notices. Rust checks the live facts again before it
notifies (`server/session_supervisor/notify.rs:26`) [C]. Then come the views of Signals.

`quota-hold`, Swarm and Automations stay pinned by digest. The last two open when Rust holds
their rights, limits and approvals (T4). The first step needs:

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

1. **Compare** by section 7, with every version that can come back and with all Packs that
   share a contract. Switches that touch a shared contract run one after the other.
2. **Announce.** From now on each commit of the component must also fit the new version. If
   one does not, it is committed and the switch is refused.
3. **Scan** all states, queued entries, open effects, reports not yet handled, and later
   records. An entry that fits the old contract but not the new one refuses the switch,
   also when it is parked: the old version stays its reader until the entry is handled or
   the owner drops it. A parked entry that fits no contract is broken; it is only reported.
4. **Switch.** The ledger writer raises a stored deployment epoch. Each commit names the
   epoch it was evaluated in. If it is an older one, the writer refuses it and the turn is
   evaluated again. In the same commit the host checks that the set of descriptors compared
   in 1 is still the active one. Today a turn that ends after the switch still commits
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
| Views | A pure function of the facts that Rust read for the user who asks, already without private fields | Over records |
| `records` | Rows that belong to one actor and are written only by it, with declared sort keys | Before drafts, pinned documents or Trash move: Objects held in the same commit, a revision for each clock, receipts, marks of purged rows, and a size limit for each kind (drafts have 2 MiB and pins 4 MiB today, a message 1 MiB). Then shared rows and unique keys |
| `ask` | None | As below |

**Whose data.** Rust makes the actor name and the scope of each operation, view and record
from the signed-in user. A Pack never names a user. The `owner_scope` of an actor is the
Home, not a user [C, `server/home_admission_http/local_actor.rs:102`], so it is no such
border.

**Data that cannot be made again** stays in Rust until a lost or damaged record can be
restored from durable storage, and a test has shown it. Until then a Pack owns only what can
be made again. After that such data goes into records, never into free state; a delete
needs a command of the user that names the rows, or a retention rule, and Rust checks it. A
replaced row is kept for 30 days. Before a new version first writes an actor, the host keeps
a copy of its state.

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
  on `main`, the receipt of the Pack's own gate and the digest. That gate is enough, because
  the host stays the one that passed the full gate. It signs by itself only for components
  that cannot cause a prompt, a session, a fetch or an approval. The others, from T4, need
  the owner for each version.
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
- **Between users.** A worker keeps memory between requests. So each visibility scope has its
  own isolate, or a fresh one for each request, and Rust removes what the user may not see
  before it calls. Test: two users with a marker each; no marker reaches the other.
- **Isolation.** No network, environment or secrets. 10 s, 1 MiB and a memory limit per
  turn. A Pack uses local effect IDs; the ledger stores a global one with the component. The
  report carries the local ID again, because Swarm matches by it
  (`contracts/actor-sdk-v1/swarm/swarm.ts:344`) [C]. Open effects from before keep their ID.
  Packs have their own capacity in the delivery queue, so a slow one delays no session.
  Today all Packs share 16 places [C]; each component gets a fair part, tested with a second
  Pack while the first fills its own. A budget of turns and commits per minute stops loops.
  Text from a Pack is data for the UI, never HTML.
