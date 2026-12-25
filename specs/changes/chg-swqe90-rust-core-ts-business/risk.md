# One component, one directory; risk levels

Part of [the plan](spec.md), sections 13 and 14. New in this revision; nothing of it
exists yet. Lines and commits are measured at `764317c9b`.

### 13. One component, one directory

A **component** is an actor, a Pack or a critical part of the host. Everything of it is in
one directory, with one manifest. Nothing of it is elsewhere.

```text
components/server-runtime/src/actors/session/     actors/quota-hold/
  actor.toml        manifest                        actor.toml
  README.md         at most one page                README.md
  contract.rs       the only public module          contract.tsp   the only public file
  state.rs          state and its rows              contract.gen.ts, descriptor.json
  rules/            pure decisions                  state.ts
  effects.rs        proposes effects                rules.ts
  rows.rs           tables it owns                  worker.ts      entry, no rules
  tests/                                            tests/
```

Left Rust, right TypeScript (at the root of the repository). Rules for both:

- **Outside, only `contract` is visible.** In Rust all other modules are private, so the
  compiler refuses it. In TypeScript the import check does. Tests may use their own actor.
- **An actor imports** the actor SDK, contracts of others, and data formats. No
  `AppState`, clock, file, socket or SQL outside `rows.rs`. The check of the session rules
  (`tools/check-session-rules.ts`) becomes the check for every Rust actor.
- **What touches the world** is a capability with a handler in
  `components/server-runtime/src/capabilities/<name>/`, also with a manifest. A handler
  that only one TypeScript actor needs is there too.
- An actor that nobody else needs in Rust has no Rust. Host code that exists for one Pack
  today shrinks to its capability handlers.
- Directories keep the size limits of today. A Rust directory whose tests should run alone
  gets a small **test shell**: a manifest and a `lib.rs` that includes the sources by path,
  outside the workspace. The session rules already do this [C]. It needs no stable API and
  no change of the pinned lock file.

**Example 1: `session`, high.**

```toml
name = "session"
language = "rust"
prefix = "session:"
spec = "chg-n24pzc"
capabilities = ["session.prompt", "session.stop", "ledger.rows"]
rows = ["session_*"]
receives = ["person.command", "notice.offer", "work.lease"]
sends = ["notice.answer", "transfer.draft"]
hot_update = false
proofs = [
  { protects = "a prompt that may have left is not sent again", test = "claude_safety_tests::..." },
]
```

Today: `server/session_actor.rs` and its directory (7,900 lines with tests), the lane in
`actor_runtime/session_lane.rs`, `components/session-rules` (18,700),
`components/store/src/session_rows` and `session_import`, commands in
`server/client_commands`. Steps, after the old server is gone: (1) write the manifest for
the present places, with a list of paths; (2) move files without changing a line, first the
rules, then rows, then the actor; (3) make everything except `contract` private and fix what
the compiler shows; (4) the import code is deleted, not moved; (5) the list of paths ends,
the directory remains.

**Example 2: `quota-hold`, low once it is a shadow.**

```toml
name = "quota-hold"
language = "typescript"
prefix = "quota:"
spec = "chg-swqe90"
capabilities = []
receives = ["quota.observation"]
hot_update = true
```

Today: `contracts/actor-sdk-v1/provider-packs/`, `server/quota_actor.rs` (141 lines) and
`tools/build-quota-hold-pack.ts`. **Now it is high**, because the host takes its holds over.
It becomes low with the release in which Rust stores the holds that count (section 8): then
`account.hold` leaves the manifest, which is a lowering and needs the owner. Steps: contract
and generated decoder, move the three files, one general builder instead of its own, and
the Rust file shrinks to the comparison in the log.

### 14. Risk levels

**The level is computed.** A component has the highest level of its capabilities, of the
messages it may send, and of its data. The author can raise it with `level = "high"` and a
reason, never lower it.

| Level | A component that can **by itself** |
| --- | --- |
| **high** | cause a prompt; start or restart a session, worker or command; use, choose or change an account, credential or usage limit; give a right or an approval; delete or move data that cannot be made again; change the configuration, a stored format or a deployment; remove a hold or a limit |
| **medium** | ask a gate for one of these; send something to a fixed receiver outside, such as a notification to the owner; stop or pause work; write data of the user that can be brought back; change a setting that is no security setting |
| **low** | read what it is given; compute; write its own state that can be made again; show text as data |

#### Gates: a small high part, the rest beside it

Without this, nearly every actor is high, and the mark says nothing. So a domain is split.
A **gate** is the only component that may do the risky thing. The rest prepares texts,
choices, views and times, and **asks** the gate.

A message to a gate counts as medium, and not as high, only if all of this is true:

1. **The gate decides alone.** It checks right, account, limits, holds and "already done"
   from its own state, never from what the message says about them.
2. **The right comes from the gate** or from a person, for one target and one use. The
   asking part holds only its ID.
3. **Nothing else can do it.** The function that acts needs a value that only the gate can
   make, as the `Pass` of chg-n94nxc. In Rust, code without it does not compile. For a Pack
   the host refuses the effect.
4. **The hostile asker test** passes: a part that asks for anything, at any time, twice or
   late, causes nothing that the gate would not have allowed, and no more often.

If one point is missing, the asking part is high as well. So a split on paper lowers
nothing.

What a wrong part beside the gate can still do: say something wrong in a permitted text,
choose a worse model, or ask too late. That is what "medium" means here.

**One list of capabilities**, `contracts/capabilities.toml`: name, level, reason, handler,
and the test that proves the check in its handler. A message kind is a capability of its
receiver: high, unless the receiver is a gate for it.

**Why a declaration cannot be false.**

| Point | Check |
| --- | --- |
| Effect of an actor, Rust or Pack | The host knows only the declared pairs of component and effect. It refuses any other **before the commit**. Today such an effect is stored and never sent [C] |
| Message | Refused before the commit, if the pair is not declared |
| Rows | The table set given to the ledger comes from the manifest. SQLite's authorizer refuses other tables in tests [A] |
| Rust code around the actor | Import check: no access to the world without a capability handler |
| Handler | It exists only under its capability. A handler without one does not register, and the start test fails |

**Critical code that is no actor**, such as sign-in or deployment, has a `zone.toml` with
the same fields. The host cannot check it at run time. So it is high until the owner agrees
to a lower level. Every file in the approved Claude groups is high, whatever a manifest says.

**How a changed file finds its level:** nearest manifest upwards; both the old and the new
place of a moved file; shared code takes the highest level of all who import it, from the
import graph; tests take the level of what they test. **No manifest means high.** The three
crates, the capability list, the tools of this section, `flake.nix`, the lock files and the
gate itself are high by name.

#### What a level demands

| | high | medium and low |
| --- | --- | --- |
| Before the work | Design review if behaviour changes | None |
| Review of the code | One model of a third party, Astra or Neon, and never the family of the author. `risk: high` with the reason from the tool, up to 3 rounds while concrete high findings remain | None |
| The same, once the actor has its own directory | For prompts, accounts, credentials, approvals, deletion and deployment: **both** families | None |
| Removal proofs | All that the touched gate lists | None |
| Tests | Full gate; `claude_safety_tests` unchanged | Light lane |
| Hot update | No. Exception from T4: a Pack, each version approved by the owner | Yes, signed by the signer |
| Who approves | The coordinator, with the review. **The owner** for what loosens (below) | The lane |
| Author | Opus. Astra where the task has a proof of its own | Any |

Medium and low differ only at run time. For a medium part the host limits how often it may
ask or tell, and keeps replaced user data for 30 days. A low part has nothing to limit.

Reviewers and efforts are chosen by `docs/review-routing.md`. Efforts above its normal ones
still need the owner's word.

**The owner decides**, always: a lower level; a removed capability check or proof; a new
capability of level high for a component; a wider ceiling; a change of the approved Claude
groups; a break in a core API. Ordinary high changes are approved by the
coordinator.

**Removal proof.** A check that protects something is written as `protects!("name", ...)`. In
a release this is only the expression. In the test program the tool can switch one name
off, runs the listed test, and expects it to **fail**. No second compile is needed. Checks
inside the approved Claude groups get this only when they are changed anyway.

#### What the reviewer gets

The API of an actor isolates it. So the scope of a review is a small packet, not the
repository. The tool builds it:

1. the diff of the high files, and the full text of the functions it touches;
2. `actor.toml` and the contract of the actor, before and after;
3. the contracts it uses, only the parts that it names;
4. the handlers of the capabilities that the diff touches, or whose arguments it changes;
5. the listed proofs with their result, and removed or changed lines of tests;
6. the rules from the spec named in the manifest;
7. the names, not the text, of all other files of the commit, with their level.

Target: under 1,500 lines [A]. Above 4,000 the tool asks to split the change. The reviewer
may read more in the repository, but findings outside the scope do not block.

**When this is not enough**, the tool makes the scope larger and says why:

| Case | Also in scope |
| --- | --- |
| The contract changed | Its direct users: the places that build or read the changed part |
| The contract of a gate now promises less | Every asking part, and points 1 to 4 above again |
| A capability handler or other shared code changed | The call sites in every high part that uses it |
| Stored format, order of writes, locks | The other side: reader and writer of the last release, import and way back |
| API of a core crate changed | Its contract tests and all call sites |
| Two actors changed one protocol | Both directories |
| An import that cannot be resolved, or code not yet in one directory | **The present long way**: one reviewer with the whole repository. This is why the second family comes only after the split |

#### The tool

`just risk` before the work, and with the base commit in the gate:

```text
touches: session (high)
  because session.prompt can cause a prompt
  files   actors/session/rules/sending.rs, 1 moved from components/session-rules
packet  612 lines: 2 files, contract, handler session.prompt, 1 proof
needs   review by Astra or Neon ....................... missing
        proof "a prompt that may have left ..." ........ ok
        claude_safety_tests unchanged .................. ok
touches: signal-views (low), needs nothing more
new capability: none    lower level: none
lane: full gate
```

It has the same content as JSON for the agent and for the text of the review. It counts
files that are not committed yet. **The gate fails** if something is missing. Evidence of a
review is a small record in the repository: call, base, verdict, model family, and a digest
of the high files. A later edit changes the digest, so the evidence is gone. The gate has no
network. The deploy step asks Matrix whether the call exists and says the same.

#### How it joins what exists

| Today | Then |
| --- | --- |
| `check-claude-boundary` with its approved groups | **Stays**, and stays a second lock. Its files are high by name. Its list of places that prompt is compared with the capabilities |
| `failure-signals` approval | Stays. Its commit trailer and approved package are the model for "the owner decides" |
| Path lists under "Review risk" in `AGENTS.md` | Generated from the manifests. The sentence "do not declare high for path matches alone" ends: the tool names a capability as the reason |
| Names of Rust actors and effects in `actor_runtime/names.rs`; registration of handlers | Generated from the manifests |
| `capabilities: ["read"]` and versions in `*.pack.json` | Generated |
| Module layers, purity of the session rules, session mutation inventory | The first two become the import check for all components. The inventory goes with the old server |
| Tables of the gate by package name | Stay |

#### Light lane

A change without a high part gets only the light checks and may enter the integration
branch. **Every release still passes the full gate.** So the lane shortens the way of a
change to its colleagues, not the last check.

| Lane | Checks | Time |
| --- | --- | --- |
| Pack | Generator, compatibility, types, lint, tests, replay, bundle, preflight, `just risk`, names, static group | About 3 min; of that the static group 2 min [M], the Pack itself under 5 s [M] |
| Web and docs | Types, lint, Web tests (24 s [M]), Web build (14 s [M]), static group | About 3 min [A] |
| Rust | Static group, build of the named packages (42 to 70 s [M]), clippy (39 s [M]), tests of the component and all tests that read sources | About 5 min [A], against 10 for the full gate [M] |
| high or unknown | Full gate, proofs, evidence | 10 min [M] and the review |

#### The present actors, split

Production lines without tests and without the import code of the migration. "High today"
sorts whole files by their main task, so files that mix count as high. The target after
such files are cut is not measured.

| Domain | Lines [M] | Gate: what stays high | Its contract | High [M] | Beside it, medium or low |
| --- | --- | --- | --- | --- | --- |
| Session | 14,679 | Queue, sending, stop, work leases, holds, restart, Clear | offer a text with a right; stop; lease; settle | 9,673 | Title, options, lists, drafts, times of wakeups, sidebar, context display |
| Notices | 13,638 | Offer once, who takes over a session | right for one notice; offer; taken or refused | 1,870 | Text, joining, order, watches, reminders |
| Calls and approvals | 26,645 | Permit, approval, start, stop, limits set by the owner | ask for a start; approve; stop | 11,245 | Choice of model and reviewer, texts, history, limits of rounds |
| Workflows | 5,850 | Start of an agent, once | start with the right of the workflow | 1,333 | Script, schema, HTTP, progress |
| Tasks | 3,173 | Start of a command | start once; end | 1,277 | Progress, rules of display |
| Automations | 10,104 | Start of a run, what the user approved | start run of an approved definition | 2,381 | Schedule, history, API, notifications |
| Swarms | 2,376 | Start, wake, stop of a worker | the same three | 398 | Board, tasks, texts |
| Library | 8,675 | Trash and purge | delete these, by order of a person | 620 | Folders, order, views |
| Agents and catalog | 12,397 | What a tool may do | grant; ask for a right | 2,393 | Definitions, defaults, texts, views |
| User settings, supervisor, quota shadow | 6,580 | None | | 0 | All |
| **All** | **104,117** | | | **31,190 (30%)** | 72,927 |

The rest of the host gets the same treatment. The gates outside the actors are: account
rules, credentials and sign-in (85,600 lines); rights (14,500); deletion and stored data
(39,200); ledger, actor host and storm guard (18,400); on the Machine, start, custody,
address and the files of a session (75,200).

**Is it worth it?** Measured on the whole product, 992,000 lines without tests:

| | Whole actors, all else high | Only actors split | **Gates everywhere** |
| --- | --- | --- | --- |
| High lines | 99% | 74% | **35%**; without migration code 29% |
| Last 500 commits with production code: 271. High | 271 | 250 | **230**; 152 without those that are high only by migration code |
| Before the migration, 901 of 2,264. High | 900 | 824 | **569 (63%)** |
| Of all commits then, high | 40% | 36% | **25%** |
| Changed lines then that a reviewer must see | all | not measured | **28%** |

What this says:

- **During the migration it saves almost nothing.** Moving sessions and data is high work,
  and 85% of the commits touch it. The levels are for the time after it.
- **Splitting only the actors is not enough** (250 of 271). The store, the Machine and the
  account code have to be divided as well.
- **After it, it is worth it, for two reasons.** Three of four commits need no review, and
  in the others the reviewer sees about a quarter of the lines. In 230 of the 569 high
  commits less than a quarter of the change was high.
- **The count of high commits falls less than that of high lines**, because one commit often
  touches a gate and its surroundings. Separate commits help more than finer levels.

These figures assume that points 1 to 4 for gates hold, which is not so today. In
particular 29 files of the approved Claude groups lie outside these gates. Counted as high,
as they must be for now, 626 instead of 569 commits are high. The figures sort by path and
main task and were set by reading. A line of a high test that is changed or removed is also
high; a new test is not. Counting that, it is 308 instead of 230 in the last 500 commits,
and 571 instead of 569 before.

**A limit for the mechanism:** three months after the last actor has moved, at most 40% of
the commits with production code should be high. If it is more than half, the levels are
simplified or given up.

#### First table

Until a domain is split and its test passes, **all of it is high**. The owner approves this
table once; each later lowering is a decision of its own.

| Component | Level now | After the split | By |
| --- | --- | --- | --- |
| Actors `session:`, `notices:`, `call:`, `approvals:`, `workflow:`, `task:`, `library`, `catalog:` | high | Gate high, rest medium | chg-n24pzc |
| Actor `principal:` | medium: settings and a push to the owner | the same | chg-n24pzc |
| Packs `automation`, `swarm` | high | The Pack becomes medium, its handlers stay high | this one |
| Pack `session-supervisor` | medium: tells the owner. High as soon as it moves a session by itself | the same | chg-nq8npc |
| Pack `quota-hold` | high | low as a shadow, see example 2 | this one |
| Views of Signals | low | low | this one |
| Agent that watches the system (planned) | high: reads almost everything and speaks to the outside | reads high, reports medium | its own design |
| Accounts, credentials, sign-in: `components/server-accounts`, `components/server-auth`, `store/src/account_controls` and the like | high | high; displays of usage medium | chg-n94nxc |
| Prompt sending: `src/remote_runtime`, `server/send_delivery`, `server/client_commands` | high | The gate high, rest medium | chg-n94nxc |
| Ledger, actor host, handlers, storm guard, format numbers | high | high | chg-tfmpjh, this one |
| Main store, migrations, transcript, deletion, backup | high | Views, facts and statistics medium | chg-n24pzc |
| Machine | high | Browser, code tools, workflows medium | the Claude groups |
| Deployment, configuration schema, wire types, plugin and provider SDK | high | high | release docs |
| `claude_safety_tests`, all proofs, the gate, this tool | high | high | |
| Web: sign-in, passkey, approval, account screens | high: a person decides there | high | |
| Web: the rest; docs; storybook | low: Rust checks every action again | low | |
