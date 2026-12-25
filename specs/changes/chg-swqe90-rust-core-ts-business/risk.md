# One component, one directory; two risk levels

Part of [the plan](spec.md), sections 13 and 14. Nothing of it exists yet. Lines and
commits are measured at `764317c9b`.

### 13. One component, one directory

A **component** is an actor, a Pack or a critical part of the host. Everything of it is in
one directory with one manifest.

```text
components/server-runtime/src/actors/session/     actors/signal-views/
  actor.toml        manifest                        actor.toml
  README.md         at most one page                README.md
  contract.rs       the only public module          contract.tsp   the only public file
  state.rs          state                           contract.gen.ts, descriptor.json
  rules/            pure decisions                  rules.ts
  effects.rs        proposes effects                worker.ts      entry, no rules
  rows.rs           tables it owns                  tests/
  tests/
```

- **Outside, only `contract` is visible.** In Rust the other modules are private; in
  TypeScript the import check refuses them.
- **An actor imports** the actor SDK, contracts of others and data formats. No `AppState`,
  clock, file or socket, and SQL only in `rows.rs`. The check of the session rules
  (`tools/check-session-rules.ts`) becomes the check for all Rust actors.
- **What touches the world** is a capability with a handler in `capabilities/<name>/`, also
  with a manifest.
- Files move without a changed line. Import code of the migration is deleted, not moved.

```toml
# session: high, computed                   # signal-views: ordinary, computed
name = "session"                            name = "signal-views"
language = "rust"                           language = "typescript"
prefix = "session:"                         prefix = "signal-views:"
spec = "chg-n24pzc"                         spec = "chg-swqe90"
capabilities = ["session.prompt",           capabilities = ["view.signals"]
  "session.stop", "ledger.rows"]            receives = []
rows = ["session_*"]                        hot_update = true
receives = ["person.command",
  "notice.offer", "work.lease"]
proofs = ["claude_safety_tests::..."]
```

### 14. Two levels

**The level is computed** from the capabilities of a component, the messages it may send
and the data it owns. The author can raise it, never lower it.

- **high**: it can *by itself* cause a prompt or steer what agents do; start, stop or
  restart a session, worker or command; use or change an account, credential, limit or
  protected setting; give a right or an approval; delete or move data that cannot be made
  again; change a stored format or a deployment.
- **ordinary**: everything else.

**Not proved means high.** That is: no manifest, an import that cannot be resolved, a new
capability until it is approved, and a manifest inside another component's directory that
says less than the outer one. High by name: the ledger, actor host and contract code, the
contract generator, the Pack builder, the signer, the capability list, this tool, the gate,
lock files, `flake.nix`, migrations, `claude_safety_tests`, the approved Claude groups, and
texts that steer agents (`AGENTS.md`, skills, `docs/review-routing.md`).

**One list of capabilities**, `contracts/capabilities.toml`: name, level, reason, handler,
the test that proves its check, and its limits at run time (how often; replaced user data is
kept for 30 days).

#### Gates

Without a split nearly every actor is high, and the mark says nothing. A **gate** is the
only component that may do the risky thing. The rest prepares and **asks**.

**One rule: every number, right and identity that limits prompts lives in the Rust gate
and is stored there. The part beside it only ranks or words what the gate already allows.**

| Gate | Decides and stores itself |
| --- | --- |
| Session | Queue, sending, holds, work leases, restart, Clear |
| Notices | Cause, recipient, delivery identity, replay, joining for delivery, retry time, withdrawal |
| Calls and reviews | Permit, approval, start, stop, rounds, models and efforts that need the owner, service tier, tools of a coordinator, binding of agent, account, model and effort, policy ceiling |
| Swarms | 30 turns for each worker, two prompts reserved for each start and wake, membership, the pinned agent and account |
| Superagent | `max_followups`, the pinned agent and account |
| Workflows, automations, tasks | What was approved, by digest; one start for each step |
| Widgets, digests | The person's action or the approved schedule behind each prompt; once |
| Library | What a person ordered to delete; retention |

An asking part is ordinary only if (1) the gate decides from its own state and not from what
the message says; (2) the right comes from the gate or a person, for one target and one use;
(3) nothing else can act: the acting function needs a value that only the gate can make, as
the `Pass` of chg-n94nxc; (4) a test with an asker that asks for anything, twice or late
causes nothing more than the gate allows. If one is missing, the asker is high as well.

**A declaration cannot be false at run time.** The host refuses an undeclared effect or
message before the commit. An actor gets a transaction type for its own tables only, and
the ledger checks each message it queues, so wrong Rust does not compile. Registration is
data from signed manifests: a new ordinary component edits no Rust list. A handler without
a capability does not register.

#### What a level demands

| | high | ordinary |
| --- | --- | --- |
| Before the work | Design review if behaviour changes | None |
| Review | One model of a third party, Astra or Neon, never the author's family. Up to 3 rounds while concrete high findings remain | None |
| The same, once the actor has its own directory | Prompts, accounts, credentials, approvals, deletion, deployment: **both** families | None |
| Tests | Full gate; negative tests of the touched check; `claude_safety_tests` unchanged | Light lane |
| Hot update | No. From T4 a Pack, each version approved by the owner | Yes, by the signer |
| Who approves | The coordinator. **The owner** for a lower level, a removed check, a new high capability, a wider ceiling, the Claude groups, a break in a core API | The lane |

Whether the review happened is asked of **Matrix** when the change is integrated: call,
verdict, family, and the digest that the tool prints. No file in the repository counts as
proof. The digest covers all high files of the change and all normative documents it
touches, so a later edit needs a new look.

**What the reviewer gets**: the diff of the high files with the touched functions; manifest
and contract before and after; the used parts of other contracts; the touched handlers; the
negative tests with results; removed or changed test lines; the spec rules; the names and
levels of all other files. Target: under 1,500 lines [A]. Findings outside this scope do
not block. The scope grows by the users of a changed contract, by both sides of a stored
format or protocol, and by the call sites of a changed handler. Code that is not yet in one
directory gets the present way: one reviewer, whole repository.

#### The tool and the lanes

`just risk` says before the work and before the commit what a change touches, why it is
high, and what it needs. It compares the base with the candidate, both as complete trees.
Version 1 only reports, and does not follow authority through the code: what it cannot
place is high.

| Lane | What it checks | Allowed when |
| --- | --- | --- |
| **Docs** | Static group, spec and docs checks. About 2 min [M] | First. Change packages and other docs that steer no agent |
| **Pack** | Generator, compatibility, types, lint, tests, replay, preflight. Under 5 s for the Pack itself [M]; no static group | T2. The release is a Pack on a host that passed the full gate and is unchanged |
| **Web, Rust** | Static group and the tests of what changed | Only after the release tool refuses a host or Web release without a full-gate receipt **for that commit** |
| **Full** | Everything, 10 min [M] | High, unknown, and each release that is no Pack |

Until that refusal exists, a commit from a code lane reaches an integration branch only,
never `main`.

`check-claude-boundary` and the `failure-signals` approval stay as second locks. The path
lists under "Review risk" in `AGENTS.md` and the name lists of actors are later generated
from the manifests.

#### Is it worth it?

Production lines without tests and without the import code of the migration, sorted by
path and set by reading, so coarse:

| Domain | Lines [M] | High [M] | What may become ordinary |
| --- | --- | --- | --- |
| Session | 14,679 | 9,673 | Title, options, lists, context display |
| Notices | 13,638 | 13,638 | Later only the formatting of structured fields |
| Calls and approvals | 26,645 | 16,821 | Ranking, history, bookkeeping, export |
| Workflows, tasks | 9,023 | 2,610 | Script, progress, bookkeeping, HTTP |
| Automations, swarms | 12,480 | 2,779 | Schedule display, board, history, API |
| Library | 8,675 | 8,675 | Search and views; the rest when `records` can hold Objects |
| Agents, catalog, user settings | 12,814 | 12,646 | Views; settings that only change the screen |
| Supervisor, quota holds | 6,163 | 443 | The supervisor observes and tells the owner |
| **All actors** | **104,117** | **67,285 (65%)** | |

| Whole product, 992,000 lines | Today | With all gates |
| --- | --- | --- |
| High lines | 99% | **41%** |
| Last 500 commits, 271 with production code: high | 271 | **248**; 177 without those high only by migration code |
| Before the migration, 901 with production code: high | 900 | **602 (67%)**, 27% of all commits |
| Changed lines then that a reviewer must see | all | **34%** |

**During the migration it saves almost nothing.** Afterwards the gain is mostly a smaller
scope of each review: in 201 of the 602 high commits less than a quarter was high. The
count of high commits falls less, because one commit often touches a gate and its
surroundings. 24 files of the approved Claude groups lie outside these gates; with them it
is 646 instead of 602.

**A limit, not decided yet.** The idea was: three months after the last actor has moved, at
most 40% of the commits with production code are high. The estimate above is 67%. So the
risk tool measures first, and then the owner keeps, changes or drops the limit.

#### First table

Approved by the owner as the start. Until a domain is split and its asker test passes,
**all of it is high**. Each lower level is a separate decision of the owner.

| Component | Now | After the split |
| --- | --- | --- |
| Actors `session:`, `call:`, `approvals:`, `workflow:`, `task:`, `library`, `catalog:` | high | Gate high, rest ordinary |
| `notices:` | high | high |
| `principal:` | high | high, until Trash retention, execution, translation, superagent, skills, context rollover and supervisor settings are behind a gate |
| Packs `automation`, `swarm` | high | Handlers high; each Pack version approved by the owner |
| Pack `quota-hold` | high | high; stays pinned |
| Pack `session-supervisor` | ordinary: it tells the owner. High as soon as it moves a session by itself | the same |
| Views of Signals | ordinary | ordinary |
| Accounts, credentials, sign-in, prompt sending, storm guard | high | high; displays ordinary |
| Main store, migrations, transcript, deletion, backup | high | Views and statistics ordinary |
| Machine, deployment, configuration, wire types, plugin SDK | high | high |
| Web: sign-in, passkey, approval and account screens; building commands; retry and replay (`queueRecovery.ts`); targets of permanent deletion (`useSessionTrashController.ts`) | high | high |
| Web: the rest; docs; storybook | ordinary | ordinary |
