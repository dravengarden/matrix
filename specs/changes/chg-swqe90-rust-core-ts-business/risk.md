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

| Level | A component that can, directly or by a message to another one |
| --- | --- |
| **high** | cause a prompt; start or restart a session, worker or command; use, choose or change an account, credential or usage limit; give a right or an approval; delete or move data that cannot be made again; change the configuration, a stored format or a deployment; remove a hold or a limit |
| **medium** | send something to a fixed receiver outside, such as a notification to the owner; stop or pause work; write data of the user that can be brought back; change a setting that is no security setting |
| **low** | read what it is given; compute; write its own state that can be made again; show text as data |

**One list of capabilities**, `contracts/capabilities.toml`: name, level, reason, handler,
and the test that proves the check in its handler. A message kind is a capability of its
receiver: whoever may send `notice.offer` can cause a prompt, so it is high.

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
to a lower level.

**How a changed file finds its level:** nearest manifest upwards; both the old and the new
place of a moved file; shared code takes the highest level of all who import it, from the
import graph; tests take the level of what they test. **No manifest means high.** The three
crates, the capability list, the tools of this section, `flake.nix`, the lock files and the
gate itself are high by name.

#### What a level demands

| | high | medium | low |
| --- | --- | --- | --- |
| Before the work | Design review if behaviour changes | None | None |
| Review of the code | `risk: high` with the reason from the tool. Reviewer of another model family than the author, up to 3 rounds while concrete high findings remain. **Prompts, accounts, credentials, approvals, deletion, deployment: two families** | One routine round | None |
| Removal proofs | All that the touched zone lists | Those of touched checks | None |
| Tests | Full gate. For prompts and accounts `claude_safety_tests`, unchanged | Tests of the component, static checks | The same |
| Hot update | No. Exception from T4: a Pack, each version approved by the owner | Yes, signed by the signer | Yes, signed by the signer |
| Who approves | The coordinator, on the evidence. **The owner** for what loosens (below) | The coordinator | The gate |
| Way back | Checked against the release before, before it is used | Free by construction, or the component stops | The same |
| Author | Opus. Astra where the task has a proof of its own and Opus reviews | Opus or Astra | Any |

Reviewers and efforts are not written here: `docs/review-routing.md` chooses them. Efforts
above its normal ones still need the owner's word.

**The owner decides**, always: a lower level; a removed capability check or proof; a new
capability of level high for a component; a wider ceiling; a change of the approved Claude
groups; a break in a core API. Not every high change: 76 of the last 500 commits touched the
session actor alone, and the owner would only click.

**Removal proof.** A check that protects something is written as `protects!("name", ...)`. In
a release this is only the expression. In the test program the tool can switch one name
off, runs the listed test, and expects it to **fail**. No second compile is needed. Checks
inside the approved Claude groups get this only when they are changed anyway.

#### The tool

`just risk` before the work, and with the base commit in the gate:

```text
touches: session (high)
  because session.prompt can cause a prompt
  files   actors/session/rules/sending.rs, 1 moved from components/session-rules
needs   review risk=high, two model families .......... missing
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

#### Light path

A change that touches no high component may enter the integration branch by a light lane.
**Every release still passes the full gate**, so the light lane shortens the way of a
change to its colleagues, not the last check.

| Lane | Checks | Time |
| --- | --- | --- |
| Pack, medium or low | Generator, compatibility, types, lint, tests, replay, bundle, preflight, `just risk`, names, static group | About 3 min; of that the static group 2 min [M], the Pack itself under 5 s [M] |
| Web and docs, no sign-in or approval screen | Types, lint, Web tests (24 s [M]), Web build (14 s [M]), static group | About 3 min [A] |
| Rust, medium or low | Static group, build of the named packages (42 to 70 s [M]), clippy (39 s [M]), tests of the component and all tests that read sources | About 5 min [A], against 10 for the full gate [M] |
| high or unknown | Full gate, proofs, evidence | 10 min [M] and the review |

#### First table

Levels follow the rules above. "By" is the document that rules it.

| Component | Level | Because | By |
| --- | --- | --- | --- |
| Actor `session:` | high | Prompts, starts, stops | chg-n24pzc |
| Actor `notices:` | high | Its message becomes a prompt | chg-n24pzc |
| Actors `call:`, `workflow:` | high | No effect of their own, but they allow a start once, and their end reaches a session as a notice | chg-n24pzc |
| Actor `approvals:` | high | Gives rights | chg-n24pzc |
| Actor `task:` | high | Starts commands | chg-n24pzc |
| Actor `library` | high | Trash and purge. Views and order can become a low component | chg-n24pzc |
| Actor `catalog:` | high | Says what agents may use. Views can become low | chg-n24pzc |
| Actor `principal:` | medium | Settings, and a push to the owner. Security settings are not in it | chg-n24pzc |
| Pack `automation`, `swarm` | high | Start and wake workers | this one |
| Pack `session-supervisor` | medium | Tells the owner. High as soon as it moves a session | chg-nq8npc |
| Pack `quota-hold` | high, low as a shadow | See example 2 | this one |
| Views of Signals | low | Reads. Acknowledging stays apart, medium | this one |
| Agent that watches the system (planned) | high | Can read almost everything and speaks to the outside | its own design |
| Accounts, their protection, credentials, usage reads: `components/server-accounts`, `store/src/account_controls`, `store/src/provider_service` | high | Accounts | chg-n94nxc |
| Sign-in and passkeys: `components/server-auth`, `store/src/core_passkeys`, `src/oidc` | high | Access | core security docs |
| Prompt sending: `src/remote_runtime`, `server/send_delivery`, `server/client_commands`, session lane | high | Prompts | chg-n94nxc |
| Permit and start of calls: `server/managed_calls` without the choice of a reviewer | high | Starts | chg-n24pzc |
| Effects and handlers, actor host, ledger, storm guard, format numbers | high | Every action passes here | chg-tfmpjh, this one |
| Main store, migrations, transcript, session deletion, backup | high | Data that cannot be made again | chg-n24pzc |
| Machine: broker, worker start, custody, network floor, plugin start | high | Workers, credentials, address | the Claude groups |
| Deployment: `deploy_activator`, `policy_floor`, `flake.nix`, `nix`, `packaging` | high | Deployment | release docs |
| Configuration schema, wire types, plugin and provider SDK | high | Read by all | |
| `components/session-rules` | high | Shared by the session | chg-n24pzc |
| `claude_safety_tests` and all proofs | high | They protect the protection | |
| Web: sign-in, passkey, approval, account screens | high | A person decides there | |
| Web: the rest; docs; storybook | low | Rust checks every action again | |
