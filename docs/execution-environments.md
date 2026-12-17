# Native execution environments

Status: Codex native remote execution activated, 2026-10-02. Its runtime and
existing authentication remain on OVH; Hawk and Falcon provide execution. See
the [production receipt](releases/native-execution-rollout-2026-10-02.json).
Claude Code Plugin 3.2.1 (native CLI 2.1.287) is also installed and active on
OVH, with target context and file/process tools. Its verification and limits are
recorded in the
[Claude rollout](releases/claude-native-execution-2026-10-02.md) and
[read-only concurrency rollout](releases/claude-tool-concurrency-2026-10-02.md). Core binding
readers were deployed on 2026-10-01. The implementation adds explicit creation
admission, a target-owned keeper, authenticated routing and a native Provider
bridge. Eighteen native-turn checks pass, including a lost actual start receipt,
35-second transport interruption, image reads and cold resume. These checks do
not establish cross-host latency or production subscription inference. The
separate public-session gate passes nine checks through actual product login, a
temporary signed Plugin and two enrolled Machines, including target edits,
Controller and target Machine restarts, and confirmed deletion while preserving
work. Its fixture Agent performs no model inference. Both gates use disposable
state and do not accept production activation. The native gate also drives the
built Codex ACP artifact through a real new session and cold load; both retain
target guidance and the original filesystem without effect replay. Receipts:
[native worker](experiments/execution-worker-2026-10-02.json) and
[authenticated sessions](experiments/execution-session-2026-10-02.json). The
public-session gate also passes with the built
[cold recovery Controller](experiments/execution-session-cold-floor-2026-10-02.json).
The [Catalog gate](experiments/execution-catalog-readers-2026-10-02.json)
accepts all six exact staged releases against the active reader bridge,
next-transaction recovery reader and built cold reader. These candidate
cold-reader results do not establish that a host has activated that recovery
configuration. See the
[rollout record](releases/native-execution-rollout-2026-10-02.md) for the
current production boundary. The existing Matrix adapter remains available for
retained sessions and unsupported Providers; existing conversations do not move
automatically. The
[Controller release receipt](releases/execution-binding-readers-2026-10-01.md)
records the activated reader revision and connected Code acceptance.

## Reserved sandbox directories during storage moves

Codex 0.159.3 reserves `/tmp/codex-daemon-<uid>` for privileged app-server
sockets. Its native sandbox requires a real directory owned by that user with
mode `0700`; a symlink is rejected even when its destination has correct
permissions. This path deliberately does not follow `TMPDIR` or `CODEX_HOME`.
Storage migrations must leave this directory in place, not replace it with a
symlink. Do not relax the sandbox check or fall back to unsandboxed execution.

On 2026-10-18, Hawk's temporary-storage migration replaced this directory with
a symlink into `tmp-legacy`. Both retained failed Claude Review probes returned
`error building bubblewrap command: app-server socket directory must be a
user-owned directory with mode 0700`; the adapter hid that behind `Target Bash
is unavailable`. Restoring the real private directory repaired execution.
Before repairing a similar incident, inspect the link, owner, mode, and live
socket users; preserve its target and coordinate any active listeners. A
successful executor handshake alone is insufficient: verify an actual
sandboxed process start/read. Claude startup now identifies this native refusal
with a fixed diagnostic and exit status, without echoing arbitrary startup
output or private environment details.

## Product outcome

The Agent runtime stays on OVH. Its model connection, native conversation,
subscription authentication and private runtime state stay with that runtime.
Hawk or Falcon supplies the task's files, shell, tools and processes. A normal
file edit and verification should require the same model-visible operations as
running the Agent beside the files. Network round trips still cost time.

The remote environment represents a real computer, including its native paths,
operating system, users, installed toolchain and services. It is not necessarily
a container or a security sandbox. A container's service manager and filesystem
must not be presented as the host's when the task concerns the actual host.
Repository tasks use target-owned isolated worktrees. Host administration uses
an explicit host-access scope; a repository binding alone does not grant it.

## OVH public egress

All Claude and Anthropic browsing, including sign-in, verification and
ordinary use in standalone browsers, must run on OVH through its approved
native public egress. Never open those pages on Hawk, Falcon or the viewer
device. Use a separate standalone browser for each Claude account.
See [Standalone browsers](machine-browser.md#standalone-browsers).

## OVH Remote audit, 2026-10-11

The [deployment invariants](../specs/domains/execution/worker-and-machine-lifecycle.md#req-q4fgdy-remote-runtime-and-target-maintain-truthful-independent-authority)
are normative. This is a point-in-time audit, not a claim about future sessions
or every possible tool result. No network policy or live session was changed.

- Live OVH Codex, Claude, ACP workers and Machine processes had no HTTP, HTTPS
  or ALL proxy variables, in either case. The host timezone was UTC; those
  processes had no `TZ` override.
- Established Codex and Claude public TCP/443 sockets used OVH public source
  addresses. Their destinations matched contemporaneous public DNS for
  `chatgpt.com` and `api.anthropic.com`. IPv4 and IPv6 policy routing used the
  normal uplink. The sole nftables table redirected only the three execution
  peers' private addresses on ports 22/443, not public API destinations. This
  supports direct API egress for the observed connections, not an eternal
  guarantee from environment variables alone.
- The Machine's Controller socket used the private interface. The installed
  stream redirection rules already separated peer traffic from public APIs.
  Underlay selection, proxy-failure acceptance and latency measurement belong to
  the separate infrastructure task; this audit does not accept a particular
  transport or claim the best latency.
- Pinned executor 0.159.3 initialization was probed on the development host with
  `TZ=Asia/Shanghai`. Its `environmentInfo` contained paths, shell, platform,
  version, provider identity and capabilities, but no timezone or geographic
  field. This is a protocol probe without an Agent or API request.
- Native Codex also generates a model-visible `<timezone>` element. Setting
  runtime `TZ=UTC` on Hawk was insufficient: native discovery still used the
  host's `/etc/localtime`. Isolated mount namespaces then gave the runtime
  `Etc/UTC` and the executor `Asia/Shanghai`. Both 0.159.3 and 0.160.1 passed:
  initial and cold-resumed API requests retained the runtime timezone, while
  a target command returned its real `+0800` offset. Both executable digests
  were observed on OVH, whose system timezone resolves to `Etc/UTC`. The
  [0.159.3](experiments/ovh-timezone-0.159.3-2026-10-11.json) and
  [0.160.1](experiments/ovh-timezone-0.160.1-2026-10-11.json) receipts cover
  scripted loopback APIs only, without credentials or real model inference.
- Claude's `WorkspaceTools.context()` constructs the native environment block
  from cwd, repository membership, OS and shell. It does not spread executor
  metadata into the prompt. The connection layer keeps raw executor errors
  private; the tool/Mods boundaries retain generic failure and uncertain-result
  messages. New regression cases inject regional metadata and error details.

Inherited proxy variables are not globally removed by Matrix's generic Provider
launcher: other placements can legitimately use them. OVH's service environment
and network policy therefore remain part of deployment acceptance. This audit
does not prove the contents of arbitrary file reads, shell commands, project
hooks, MCP results or already-existing conversation history. Ordinary target
commands still use the target's actual environment, including its local time
conventions. No country-word filtering or falsified tool output is used.

## Ownership decision

Matrix must understand the environment. A Provider-only SSH wrapper would leave
Code, Review, uploads, process cancellation, reconnect and cleanup pointed at
the OVH entry repository. It would also let a resumed session silently execute
against a different target.

| Concern                                                                         | Owner                                               | Delivery                                     |
| ------------------------------------------------------------------------------- | --------------------------------------------------- | -------------------------------------------- |
| Environment identity, selection, authorization and durable session binding      | Matrix core                                         | Controller and Machine components            |
| Authenticated routing, streams, cancellation, operation identities and recovery | Matrix core                                         | Existing Machine transport and lifecycle     |
| Target worktree, file identity and process ownership                            | Target Machine                                      | Machine-owned execution implementation       |
| Codex environment protocol and Claude tool translation                          | Respective Agent Provider                           | Existing signed Agent Plugins                |
| Code, Review, resource views and target health                                  | Matrix core and their existing capability consumers | Existing Web, Controller and Code boundaries |
| Physical placement and provisioned logical interfaces                           | Columbus / Stormbird                                | Machine-owned infrastructure configuration   |
| Project identities, display groups and runtime policy                           | Matrix core                                         | Native Machine registry and Service policy    |

Do not add a separately installed SSH Plugin for these native Machines. Do not
put arbitrary process execution into `workspace_extension`: that contract is
data-only and provides bounded resource access. A future external environment
backend may become a Plugin when it has an independently useful implementation,
but it must consume the same core binding and authorization contracts and use
the existing signed lifecycle. It cannot own a second installer or supervisor.

```mermaid
flowchart LR
    Runtime["OVH: native Agent runtime and subscription"] --> Provider["OVH: existing Provider Plugin"]
    Provider --> Channel["Matrix: bound Machine channel"]
    Binding["Matrix: durable session/environment binding"] --> Channel
    Binding --> Code["Code / Review / uploads / cancellation"]
    Code --> Channel
    Channel --> Executor["Hawk or Falcon: Machine executor"]
    Executor --> Workspace["Target worktree, files and processes"]
```

Keep upstream protocol codecs outside core routing decisions. A reusable
executor implementation can be an owned, pinned component. Reusing Codex's
executor code does not make the target depend on an installed, authenticated
Codex Agent Plugin, and must not borrow another Plugin's private generation.

The first implementation uses a Provider-neutral Machine execution contract and
a pinned Codex execution protocol inside the Codex Provider. The target's
`components/execution-runtime/lock.json` owns the exact native executor bytes;
the Machine release owns its configuration and retention. It starts only the
native `exec-server`, in a private home without Provider authentication. An
execution-capable Provider explicitly accepts the executor digest. Neither side
reaches into an installed target Agent's private generation.

The executor's environment is closed: the Machine copies only a fixed base set
(`HOME`, `PATH`, locale, `TMPDIR`, `SHELL` and the XDG directories) plus the
names its operator lists in `--execution-env` / `MATRIX_MACHINE_EXECUTION_ENV`,
typically host tool locations such as a worktree or cache root. Matrix, Codex
and Provider namespaces, credential-shaped names (`*_KEY`, `*_TOKEN`, ...) and
loader or shell startup hooks are refused on both the Machine and the keeper.

Session worktrees live under `--worktree-root` /
`MATRIX_MACHINE_WORKTREE_ROOT`, by default `<state-dir>/worktrees`. Moving the
root affects new sessions only: a session whose checkout already exists under
the default stays there and remains trusted until it is deleted. Deleted-session
Cargo cleanup covers the configured root, so such a session keeps its build
artifacts for the host to reclaim.

### Alternatives considered

| Approach                                          | Fit for this requirement                                                                                                                                                           |
| ------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Model-authored SSH or `mx` wrappers               | Useful compatibility path; leaves routing, quoting and tool choice in each model turn. Native tools and Code can still disagree.                                                   |
| SSHFS or a synchronized local checkout            | Can help browsing, but does not move command execution, hooks, processes or services. Chatty filesystem operations and a second writable view require their own consistency model. |
| Run the whole Agent in the remote VM              | Naturally aligns its tools, but violates the requirement that the Agent runtime and model connection stay on OVH.                                                                  |
| Redirect only the shell through a sandbox hook    | Insufficient coverage: filesystem tools, image reads, guidance, checkpoints and background-task control need the same target.                                                      |
| Native session binding and Provider tool adapters | Chosen direction. Keeps one target filesystem and target-owned processes while retaining the native Agent and subscription on OVH. Requires integration and connected acceptance.  |

## Session identity and routing

The current `SessionMeta.machine_id` describes runtime placement; preserve that
meaning for existing rows and clients. Add a separately versioned execution
binding rather than relabeling that field or guessing placement from a path. The
conceptual binding contains:

```text
session / binding id / binding revision
runtime Machine / exact Provider generation / auth generation / runtime cwd
execution Machine / environment incarnation / executor contract and generation
workspace identity / target worktree identity / target cwd / access scope
```

The metadata codec is now defined in
[`components/wire/src/execution_environment.rs`](../components/wire/src/execution_environment.rs): schema 1
records the binding ID/revision, runtime location, target environment identity,
executor digest/protocol, workspace/worktree identity and access scope. The
session retains its existing exact Provider and authentication generations. This
is an identity record, not a Machine execution grant or worker launch contract.
Durable migrations and reader compatibility precede the first writer. Legacy
sessions resolve to their original Machine and cwd. A missing remote target or
unsupported binding must never resolve to OVH by default.

PostgreSQL migration 0053 and SQLite migration 0027 retain this independent
record. Absent fields/SQL NULL mean legacy placement; a present JSON null is an
invalid binding and stays present across metadata serialization and database
restore. Unknown versions and fields are retained without interpretation. The
PostgreSQL-to-SQLite copier carries JSON columns as documents so JSON null
cannot collapse into SQL NULL. Code read/cache scopes include the entire
recognized binding; changes to its revision, environment incarnation, executor
or worktree invalidate previous scopes even when paths match. Missing target
connections never select the runtime connection instead.

Unknown or malformed bindings refuse runtime start, adoption, configuration
replay and native event projection. Recognized bindings additionally require the
session's exact signed Provider generation to accept the executor digest and
protocol. A bound worker requires runtime wire 2; old worker fallback is
refused. New-session placement follows Matrix’s native Machine policy.
`MATRIX_EXECUTION_RUNTIME_MACHINE` supplies only the bootstrap preference; the
saved policy becomes authoritative. Active/recovery/cold execution readers
remain a prerequisite for compatible deployment.

`POST /api/execution-sessions` persists a non-runnable preparation before
allocating the target worktree. Target preparation is session-owned and reuses
the original identity. A storage compare-and-set commits the exact binding
before launching the Agent. Controller recovery resumes that preparation; it
never switches a missing environment to local execution. Deletion confirms a
target stop before removing the session. Abandoning a pending preparation also
persists a target tombstone so a late request cannot recreate it. Worktrees and
uncommitted files are retained.

The runtime cwd is private OVH state. The execution cwd is a target-native path.
Do not make paths appear equivalent by rewriting arbitrary tool output or
mounting a second writable copy. File URLs, absolute paths, symlinks, temporary
directories and process handles retain their original environment identity.

Consumers use the same core resolver:

- Agent file and shell tools execute against the bound target.
- Code, Review, Git diff and workspace resources select its worktree and
  Machine.
- Uploaded files needed by a command are materialized in that environment;
  model-only attachments remain ordinary Service attachments.
- Artifact reads and image viewing consume original target handles.
- Runtime stop, remote command stop and environment unavailability are distinct
  states. Killing an OVH process alone is not evidence of remote cancellation.
- Restart and resume validate the existing binding and native session together.
  They do not create a fresh worktree or silently switch executors.
- Deleting a session never treats a target source root as disposable runtime
  state. Uncommitted task files survive disconnects and component upgrades.

The New Session surface selects Project, then an installed AI such as
`Claude · OVH`. Matrix derives Local/Remote from their Machines and checks the
exact installation against the target executor. The compact summary states
where AI runs and where files/commands execute. Both creation APIs enforce the
Service policy. See [native projects](native-projects.md) for registration,
discovery, host-policy persistence, Operator commands and Matrix migration.

Projects are registered on their actual Machine; presentation labels do not
encode routes or depend on an OVH directory layout. Stormbird/Columbus own
network reachability. The Agent receives target cwd, shell, OS and guidance,
and ordinary tools need no SSH host, transfer command or routing argument.
Recommended/configuration refresh changes preferences, not existing placement.
Loading a newer Provider still validates the existing execution contract.

Bind once per session initially. A later environment-switch operation must fence
in-flight tools, retain the origin of existing jobs, replace project guidance
and advance the binding revision atomically. Each admitted tool call captures
its binding. Never implement switching with a process-global variable or assume
`cd` in one shell changes other tools.

## Provider integration

Codex `0.159.3` includes environment selection, remote filesystem and process
interfaces, target instruction loading, and `codex exec-server`. Its upstream
tests include `environments.toml` invoking `ssh ... exec-server --listen stdio`.
The candidate Matrix Codex adapter forwards the core binding through a private
worker endpoint when starting a thread and on every turn after native resume.
This belongs to its owned source patch and signed release; core routing does not
branch on a Provider ID.

The native turn fixture establishes a more specific requirement: in `0.159.3`,
`thread.environments` is live selection, not durable conversation placement.
After a cold `thread/resume`, it is selected from process defaults. Adding an
`environments` field to that resume request does not restore it. Disable
implicit local execution for a bound worker (`CODEX_EXEC_SERVER_URL=none` in the
accepted fixture), register its one exact target, and supply the core-owned
selection on **every `turn/start`**, including the first turn after resume.
Validate this in the Provider before admitting prompts. Never infer placement
from native thread identity alone, accept user/model overrides of the binding,
or resume into the server's default local environment. This selection is
protocol metadata and requires no extra model turn.

Claude Agent SDK `0.3.284` exposes custom tools, `tools`, `disallowedTools` and
`toolAliases`; the pinned ACP adapter accepts these through session options. Use
a small file/process tool facade with familiar schemas and concise results. An
alias alone does not block harness-internal direct calls. Remove conflicting
local project tools and verify actual dispatch, including background-task tools,
search, images, notebooks and any enabled nested-agent tool path.

For Claude, audit implicit local access separately: project instructions,
settings, hooks, skills, Git context, file checkpoints and language services.
Transport aliases do not redirect these automatically. Explicitly project the
target project guidance into the session and execute project-owned hooks beside
the project. Keep Provider settings, authentication and native session history
owned by OVH. Unsupported project capabilities must be visible; they must not
read or modify the entry repository as a fallback.

The historical `2.1.286` native fixture confirmed a context problem (also
observed in retained `2.1.285`): after disabling local project tools and
settings, and appending target guidance, Claude still injects its **runtime
cwd** into a model-visible user-message environment reminder. Target tool
dispatch and target `CLAUDE.md` content do not remove this contradictory
directory. The receipt explicitly records this blocker and keeps
`remote_execution_ready: false`. A production adapter must establish a
supported, tested projection of target cwd/OS/shell/Git context before this lane
is enabled. Do not accept merely appending another routing instruction,
rewriting arbitrary model output, or disabling the failed assertion as proof of
transparent remote execution. A custom system prompt alone is not evidence that
native user-message context has been replaced. The native task can remain on
OVH; this is a Provider context integration requirement, not a reason to move it
to Hawk. The reproducible fixture separately tests a custom system prompt,
documented attachment/Git/CLAUDE.md suppression, client-composed prompts, and
client-composed prompts with that suppression. Each executes a real native tool
round trip against a scripted API; each still sends the runtime directory. The
official reminder controls do not constitute a target-environment override.

Native `2.1.287` exposes supported Mods hooks at that construction boundary. The
Claude 3.2.0 Plugin uses them for target cwd, platform, Bash, OS, Git status and
ancestor project guidance, independently of authentication/history paths. It
refuses initialization until a zero-inference probe verifies the Mod loaded.
Actual native resume and compaction are part of the worker gate. Reserved `Read`
aliases still trigger native runtime file rereads after compaction, so the
facade uses `ReadFile`, `EditFile`, `WriteFile`, `GlobFiles`, `GrepFiles` and
`EditNotebook`; ordinary operations remain one tool call. Native project hooks,
skills, plan files and implicit file attachments are disabled. Since Plugin
3.5.0, native background subagents run with the same target-routed tools; worktree
and remote isolation, custom agents, foreground agents and teammates stay refused
(see the [agent admission follow-up](remote-tools-coverage-audit-2026-10-05.md#native-agent-admission-plugin-350)).
Guidance is a literal bounded snapshot of ancestor `AGENTS.md`, `CLAUDE.md` and
`.claude/CLAUDE.md`, with identical content deduplicated; automatic `@` imports,
`.claude/rules` and nested-directory instruction discovery are not implemented.
The agent can explicitly read further target guidance with `ReadFile`.

Readiness is per exact Provider generation and execution contract. A blocked
Claude lane must leave existing local sessions usable and must not prevent a
fully accepted Codex lane from being offered. Conversely, successful Codex tests
cannot authorize Claude or DeepSeek. Keep unavailable combinations disabled in
the picker with the missing capability identified before creating a session.

Subscription authentication remains with the unmodified native CLI and its
supported login flow. The executor makes no model requests and needs no model
API key. Do not replace either native runtime with a vendor Managed Agents API
or copy its credentials into the execution environment. The existing
Service-scoped authentication contract remains independently authoritative; this
design does not authorize changing its replication policy.

DeepSeek variants inherit only capabilities accepted for their exact runtime
generation and retain their separate private state. They do not borrow standard
Codex or Claude homes. Capability negotiation must fail before starting a remote
session if its Provider cannot cover the required tool surface.

## Execution contract and efficiency

Core provides an execution capability bound to one session and target; it does
not give the Provider an arbitrary destination URL, SSH command or credential.
Production traffic reuses enrolled Machine connections, with bounded streams and
independent remote process ownership. A direct SSH experiment is protocol
evidence only, not production enrollment or product authorization evidence.

The minimum contract covers reads, atomic conditional edits, search, process
start/input/output/wait/cancel and bounded artifact access. Match native output
conventions. Keep file lookup, edit validation and replacement on the target so
one model edit does not become a read/download/upload conversation. Commands are
transmitted as structured argv or an uninterpreted script body and parsed once
by the selected target shell. Preserve exit status, output order, Unicode,
binary data, stdin and bounded backpressure.

Keep a persistent execution connection. Background jobs have target-owned
handles and bounded output retention. Reconnect may query an original operation
but must not replay an uncertain write or process start. Recovering a transport
is not proof that a job or executor incarnation survived. Caller retries cannot
turn an unknown effect into a second invocation.

The exact upstream executor has a **30-second detached-session lifetime**. The
native lifetime fixture observes the original process survive a short reconnect
and a 35-second attached interval, but observes the session expire and its
process stop after 35 seconds detached. A persistent upstream WebSocket listener
alone therefore does not provide the required job lifetime. The Machine needs a
session-owned target keeper that remains attached while OVH or the Controller is
disconnected. It must outlive ordinary Controller and Machine reconnects, retain
bounded output and effect outcomes, and validate the original binding and
executor incarnation before reconnecting a Provider. Its lifecycle belongs
beside detached workers, independently of the current control connection.

The keeper retains at most 4 MiB or 8192 unacknowledged events and returns
batches of at most 2 MiB. The bound worker acknowledges a delivered batch with
its next `Events.after` cursor. Repeating that cursor is idempotent; only
acknowledged entries may be removed. When the buffer fills, the keeper pauses
its bounded native reader. The pinned native executor's bounded notification
channel propagates backpressure to process output. Output may wait for the
consumer, but a fast command or slow network must not evict unseen output,
exit status or closure notifications. Native input and output are polled
independently so a large request cannot prevent draining the output pipe.
Explicit shutdown and native process death still terminate ownership.

A stop ends the whole tree a process started. The pinned executor's
`process/terminate` kills only the process group, and only while it has not
seen the process exit: once the started shell is gone, the stop answers
`running: false` and kills nothing. Descendants that outlived the shell (a
`just` waiting on a hung test, a `server &`) still hold the output pipes, so
the executor never reports the process closed, every turn's stop stays
unconfirmed and parks the session with an uncertain effect, and the tree runs
indefinitely. Descendants in their own process group or session escape the
group kill as well. Every newly admitted native start, user MCP servers
included, therefore runs in a cgroup of its own: under the ledger lock the
keeper creates a child of its own cgroup, which it proved at startup it can
create, freeze, kill and remove, and the executor starts
`<keeper> __enter-cgroup <cgroup.procs> <arg0> <argv...>`, which joins that
cgroup and execs the command with the same PID, process group, session,
environment and exit status (a missing program still exits 127). A start whose
`env` or `envPolicy.set` sets a dynamic-loader variable (`LD_*`) is not
wrapped, so those settings apply only to the requested program. A newly
admitted `process/terminate` captures, under the same lock, the trees of the
starts admitted before it, so a later start of the same id is never part of an
earlier stop. When the executor answers that stop (its own group kill has then
run), the keeper freezes those trees and writes `cgroup.kill` before
publishing the reply: the kernel kills every member atomically, including forks
in progress and detached (`setsid`) descendants, and a launch that joins later
is frozen before it runs anything and killed again. If a kill cannot be
written, a `running: false` reply is published as `running: true`, so the stop
is never confirmed while its tree may live. A stopped tree is removed as soon
as it empties; a launch arriving after that exits 137 without running. A user
MCP server's tree is killed when it exits (or, for an exit before its start's
reply, once the start is accepted), before the Manager learns of the exit. The
unattended reaper kills a gone worker's trees directly, from a snapshot taken
under the ledger lock, and the loss of the backend kills every tree; a
shutdown reports `Closed` only once every tree is gone. A normal close kills
nothing: what a command left that no longer holds its output keeps running in
its tree, which is removed once empty, and the reaper removes nested empty
cgroups first. Trees hold no descriptor: each is reopened beneath the keeper's
cgroup descriptor and checked by inode. Read-only managed environments,
keepers without such a cgroup scope, other platforms and more than 4096
tracked trees run starts unwrapped, as does a launch whose executor sandbox
denies the cgroup write; their stop is the executor's own. Unlike a native
local stop, a detached descendant of a stopped command ends too; a command
whose result must outlive its stop belongs in its own unit (for example through
`systemd-run`, which leaves the tree). Only keepers started by a release with
this change wrap their starts: a live keeper retained across a Machine
activation keeps its old stop, and processes started before cannot be found,
so an affected binding needs execution recovery (or its leftover tree a manual
stop).

Known limits of the per-start trees (tracked as the Columbus work item
`cowboy-execution-tree-generations`): keeper events name a native process id,
not a start generation, so a stopped start's late `process/closed` or
`process/exited` can still be matched to a replacement start that reuses the
same id (facade command ids are fresh UUIDs; reused ids are rare), and a
caller can confirm a stop through a `closed` read or an unknown process id even
when the tree kill could not be written. Starts whose arguments exceed 1 MiB
run unwrapped, and nested cgroups deeper than 256 levels are not removed. The
keeper unit is launched with `Delegate=yes`; the startup probe still decides
whether trees are used.

Older keepers can already have discarded history. A `CursorExpired` response
must clear the worker's saved cursor and close its local WebSocket with a
restart code. The next connection resumes the same native executor session
from the current event cursor; native Codex owns per-process `process/read`
recovery. If its bounded history is also exhausted, that process can report
lost output. Repeatedly reconnecting with the expired cursor must never poison
all subsequent commands, and recovery must never restart an uncertain effect.
The worker also rejects a seventeenth concurrent request individually, before
admission, while retaining the other sixteen requests and their connection.
Bulk inputs cannot consume the bounded capacity reserved for event polling and
result observation. Exhausting a request budget must not cut the control path
needed to deliver and release those same requests.

This layer fills the cross-host transport gap beyond native Codex session and
process recovery. It can be deleted when the native transport covers the
enrolled Machine route, detached ownership and bounded acknowledged delivery.
Claude shares the keeper and worker transport through its Provider adapter;
its polling process facade remains adapter-backed. The native worker gate
checks both Provider lanes, slow delivery of 9 MiB of stdout/stderr, concurrent
large input, exact output order and exit status, cancellation after the flood,
and recovery of a lost start receipt without reexecution. Transport tests also
cover legacy cursor expiry and request-capacity isolation.
The [2026-10-04 native acceptance receipt](experiments/execution-transport-recovery-2026-10-04.json)
records both current Provider lanes and a real legacy keeper. The Codex lane
also emits 8 MiB while its control transport is unavailable for 35 seconds.

The enrolled-session gate, `just execution-session-conformance INPUT RECEIPT`,
accepts `browser_device: true` for current Controllers. Its disposable P-256 key
signs authenticated HTTP and WebSocket requests, including after Controller
restart; a cookie without its device proof must be refused. The fixture acts at
the trusted loopback TLS proxy boundary and does not test external TLS
termination. It uses no production credentials or model requests. Retained
Controllers predating device binding can use the original fixture mode.

The [production receipt](experiments/execution-transport-deployment-2026-10-04.json)
records the October 4 activation of `c4f29d40` on Falcon, Hawk and OVH, selecting
`worker-9fce17441fdd1e8ca642`. All 13 original Hawk workers and seven OVH workers
retained their PID, start time and executable at acceptance. Busy workers adopt
the new generation at their native safe boundary. Existing keepers retain their
original environment; the new worker's legacy recovery path covers event gaps.
New environments use the backpressure keeper. Previously discarded output cannot
be reconstructed, and recovery never replays uncertain effects.

Do not merely increase a timeout or open a replacement upstream session and call
that recovery. If the target keeper or executor is lost, expose that loss and
retain the worktree; surviving processes require independent ownership evidence.
The tested upstream process ID rejects duplicate and changed starts, but that
does not prove file-write idempotency, persistent execution grants, or recovery
after an executor restart. Those remain requirements of the Machine contract.

Expose one project tool surface to the model. Add environment identity outside
model-generated arguments where possible. Load guidance once and on relevant
changes; do not prepend routing instructions, connection logs or inventories to
every result. Preserve native batching and parallel reads, with every request
capturing its target. Shell syntax mistakes remain possible as they are locally.

## Project environment

A Machine started with `MATRIX_MACHINE_PROJECT_ENVIRONMENTS` (`off` by default,
`all`, or workspace IDs separated by commas) gives each new keeper of those
workspaces an `environment.json` beside its launch contract: profile, toolchain
and limits. The value never changes for that keeper. Keepers without the file
behave as before, and older keepers ignore it.

- **Toolchain.** With a root `flake.nix`, the keeper evaluates the default shell
  (`nix print-dev-env`, no lock file written, no flake-supplied Nix settings) and
  publishes `project-environment/activate.sh`. It never changes a process it
  starts. A Provider's tool layer sources that script inside a command the agent
  asked for, after its own shell setup. Never source it from startup, discovery,
  hooks, file helpers or MCP servers: what they read can enter a prompt.
- **Hook.** The `shellHook` runs once, when the first agent command arrives. That
  command waits at most 20 s; afterwards commands use the tools once ready. State
  `ready` means evaluated but not asked for, which is where it stays under a tool
  layer without support. Output of a failure stays in `failure.log` on the target.
- **Names.** `execution_target_environment` decides which variables pass. Build
  internals, `GIT_*`, loader, credential-shaped and Provider names do not. A
  variable that already exists wins over the project's.
- **Limits.** The keeper moves itself and its executor into a `keeper` cgroup and
  starts everything else beneath `work`, limited to at most the unit's own memory
  minus 1 GiB. This protects the session from its workload; it is no security
  boundary, because the workload runs as the keeper's user. An isolated session
  places every start, and its builds do not use the shared slice. Work of the Nix
  daemon and the shared build slice is outside it, and so is a start that sets
  `LD_*` itself.
- **Reading it.** `{"ref":"session:<id>","facet":"environment"}` reports state,
  limits, peak and kills. `matrix/outOfMemory` answers for one process from the
  kernel's counters.

A project may ask for something else in one `project-environments` document:

```json
{
  "project": "matrix",
  "profile": "heavy-build",
  "toolchain": "host",
  "resources": { "memory_mib": 32768, "cpu_weight": 100, "tasks_max": 16384 },
  "env": { "RUST_LOG": "info" },
  "access": ["cloudflare"],
  "write": ["<storage>/matrix"]
}
```

- **Fields.** Only `project`, the exact workspace ID, is required. The document is
  complete: a field left out means its default (`standard`, `auto`, the profile's
  limits, no variables). There is no inheritance or template, and one project has
  at most one document. The request is lowered to what the Machine's unit allows.
  `access`, `write` and the profile `host-admin` matter only where the Machine
  isolates the project; see [File isolation](#file-isolation). `host-admin` turns
  it off. They need Machine protocol 81 and always the owner's step-up.
- **Writing.** Use `admission.profile_plan` and `admission.profile_apply` with kind
  `project_environment`. An agent may keep or lower limits and change nothing
  else; the owner's step-up covers the rest, including removing a document. A
  refusal names the `field`. When the owner must approve, the reply's
  `ask_owner.review_url` opens the change for them; give them that link. Settings
  › Machines lists stored environments and removes them. Read one back from
  `{"ref":"workspace:<machine>:<id>","facet":"environment"}`.
- **Delivery.** The Controller sends the selection (`SelectEnvironment`, Machine
  protocol 80) before it prepares or replaces a keeper. An older Machine, one
  where the workspace is not enabled, and one set to `runtime-only` refuse an
  override by name instead of ignoring it. A live keeper keeps what it has.
- **Rollback gate.** An older Controller cannot start with this kind stored. Writes
  answer `rollback_release_unverified` until the deployment records, in the file
  named by `MATRIX_PROJECT_ENVIRONMENT_READER_FLOOR`, that the release a rollback
  would select reads it. From then on the deployment refuses older releases.

The Claude and Antigravity tool layers activate it (Antigravity not under
`fish`). Colocated sessions and other Providers do not yet.

## File isolation

A Machine started with `--isolation <file>` (`MATRIX_MACHINE_ISOLATION`) gives
new sessions of the projects that the file names their own view of its files.
The keeper starts the native executor inside that view with `bwrap`, as the
plain user: own mount, process and IPC namespaces and no new privileges. File
tools, commands, background commands, workflows, user MCP servers and the
project's `shellHook` all run in it. The keeper stays outside and runs no
project code there. This stops accidents. It is no security boundary: SSH keys
and the network stay open.

The file belongs to the Machine's operator:

```json
{
  "schema": 1,
  "projects": ["vela"],
  "writable": ["<home>/.cache"],
  "hidden": ["<home>/.aws", "/run/user/1000/bus"],
  "private": ["/run/user/1000"],
  "replace": { "/etc/ssh/ssh_config": "/nix/store/…-ssh_config" },
  "devices": ["/dev/kvm"],
  "access": { "cloudflare": { "readable": ["<home>/.config/cloudflare"] } },
  "write_roots": ["<storage>"],
  "task_worktrees": "<storage>/worktrees"
}
```

- **Rules.** Everything is read-only unless listed, and the deepest entry above a
  path decides. Links are resolved first. A path that does not exist is skipped.
  `"*"` in `projects` means every project. `access` defines the names a project
  document may use, and `write_roots` limits its `write` entries.
- **Added by the Machine.** Writable: the session's worktree, its project's Git
  store without hooks and task-worktree directory, and the cache directories from
  its environment. Hidden: the Machine's state. Private: `/tmp`, `/var/tmp`,
  `TMPDIR` and the paths under `private`, kept in `$TMPDIR/matrix-sessions/<id>`
  (below `/var/tmp` when `TMPDIR` is in `/tmp`) and removed with the session. A sweeper of `TMPDIR` must leave that directory.
- **Hide directories, not files.** A hidden file is covered by its name. A program
  on the host that replaces it with a rename makes it visible in running views.
- **Decided once.** The result is stored as `isolation.json` beside the launch
  contract and kept for the session. A keeper created by recovery uses it whatever
  the file says by then, and sessions from before isolation stay as they were.
- **Never less than asked.** Isolation needs the project environment, a keeper
  cgroup and a working sandbox program. Without one of them, or with an `access`
  name or `write` path that the Machine does not allow, the session is refused
  with the failed step.
- **What stays outside.** A colocated session, whose Provider runs on the target
  itself, has no keeper and no view. Neither has a managed call whose Provider
  runs on the target. Managed calls from another runtime Machine get their
  caller's view, read-only.
- **Enable it last.** A Machine release from before isolation ignores the stored
  view when it replaces a keeper. Name a project only when the release that a
  rollback would select also knows isolation.
- **`sudo`.** It cannot work inside. Map `/run/wrappers` under `replace` to a
  directory whose `bin/sudo` names `host-admin` and the owner's approval.
- **Placing starts.** A view has no writable cgroup. Each start waits in
  `__enter-view` until the keeper has put it into its process tree, or fails.
  Builds therefore use the session's own limit and not the shared build slice.
- **Matrix from inside.** The keeper serves `/tmp/.matrix/calls` and forwards to
  the gateway that is current for this session, so a Machine restart changes
  nothing inside.
- **Reading it.** The session's `environment` facet reports `isolated`, the
  granted names and directories. `matrix/closedPaths` tells a tool layer whether
  the view is why a path was refused.

`just execution-isolation-conformance` runs real sessions against these rules.

## Delivery and acceptance

1. Verify pinned native interfaces in disposable fixtures, without production
   credentials, model inference, provider upgrades or daemon restarts. Capture
   executable identities and actual results. Separate protocol proof from
   subscription, token-cost and live-session acceptance.
2. Add the core binding readers and typed Machine execution contract, retaining
   existing local behavior. Accept restart, incarnation loss, unknown outcomes,
   bounded resources and active/recovery/cold readers before writer activation.
3. Prepare target worktrees and connect both Provider adapters through the same
   binding. Bind Code/Review, attachments, artifacts and task cancellation. Core
   must not infer successful routing from a Provider's displayed label.
4. Publish immutable Provider releases after their existing gates and install
   them on OVH through the normal lifecycle. Upgrade native Machine components
   only through their scoped maintenance path, preserving active workers.
5. Enable new remote sessions after connected acceptance. Existing Matrix/mx
   sessions retain their current behavior; their native conversations are not
   silently rebound. Offer migration only after native resume is proven.

Required comparisons use the same model, preferences, project revision and task
against local execution and the candidate environment. Include ordinary edits,
quoted/multiline contents, pinned builds, failures, background processes, target
switch races, uploads, Code/Review consistency and disconnects after effects.
Record model-visible tool calls, model round trips, input/output and cached
tokens, retries, bytes, tool latency and end-to-end time. A no-model protocol
probe cannot establish token savings or subscription billing.

Completion requires both native Providers to retain subscription authentication,
execute all project operations on the intended target, preserve native resume,
and avoid extra model turns for connection setup and transfer. Core routing and
UI must agree after restart. Missing evidence keeps remote session creation
unavailable, not partially redirected.

## Reproducible protocol probe

The following native gates use exact executable digests, fresh private homes and
a network namespace containing only loopback. The two turn fixtures serve fixed
API responses, not model inference; they neither access subscription credentials
nor spend model tokens. Their observed request counts test dispatch overhead in
the scripted sequence, not real model quality, billing or token savings.

| Gate                                                                        | Result                                    | Established behavior                                                                                                                                                                                                                                                                   |
| --------------------------------------------------------------------------- | ----------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [Codex turn receipt](experiments/execution-codex-turn-2026-10-01.json)      | 8 checks                                  | Native patch and ordinary command affect the target, target instructions load, native conversation resumes with target selection reasserted, missing target rejects before the API, and the command is not replayed.                                                                   |
| [Claude turn receipt](experiments/execution-claude-turn-2026-10-01.json)    | 13 observations; remote readiness blocked | Native model-emitted file/shell names dispatch through MCP aliases, runtime files stay unchanged, target project guidance is explicit, disabled local calls fail, and the conversation resumes. Four alternative public context controls still leave the runtime cwd in model context. |
| [Executor lifetime receipt](experiments/execution-lifetime-2026-10-01.json) | 5 checks                                  | Duplicate starts refuse, short reconnect retains the original process, attached ownership survives 35 seconds, and a 35-second detach expires the session and stops its process.                                                                                                       |

Run these from the pinned shell using repository-owned entrypoints, supplying
the complete native binary/resource layout and a new absolute receipt path:

```text
just execution-codex-turn-conformance CLI VERSION SHA256 RECEIPT
just execution-claude-turn-conformance CLI VERSION SHA256 RECEIPT
just execution-lifetime-conformance CLI VERSION SHA256 RECEIPT
```

The fixture model identifiers select native tool metadata; they are not model
availability or entitlement checks. In particular, an unknown Codex model falls
back to metadata that may omit the native patch tool. The accepted Codex fixture
uses `gpt-6-astra` with its bundled metadata. The Claude MCP implementation here
is a deliberately small fixture, not a production file/process facade. These
gates do not establish enrolled execution transport, target keeper behavior,
complete implicit Claude project access, nested agents, images, uploads, native
background-task recovery, signed Provider releases or writer admission.

The Claude fixture used the Linux x64 `2.1.286` artifact from
`components/provider-runtime/lock.json`, verified against its locked SHA-512
archive integrity before extraction; the receipt records its executable SHA-256.
It was extracted into an isolated temporary directory, not installed as a Plugin
or substituted into an existing generation.

The
[native binding receipt](experiments/execution-native-binding-2026-10-01.json)
adds six checks against the exact same native executable. In a disposable
network namespace, with separate closed homes and runtime/target directories,
`environment/add` and `thread/start` retain both locations, load only the
target's `AGENTS.md`, refuse an unknown environment, and do not create global
`environments.toml`. There is no model turn or production authentication. The
native response's top-level `cwd` still describes the runtime; consumers must
use `thread.environments` for execution placement. These checks do not prove
native resume: a thread without a materialized conversation cannot establish
warm or cold conversation recovery.

Run
[`tools/execution_environment_native_probe.py`](../tools/execution_environment_native_probe.py)
inside `unshare --user --map-current-user --keep-caps --net`, enabling only
loopback. Supply the complete native executable/resource layout with
`--native-cli`, its exact `--version` and `--sha256`, and a new absolute
`--receipt` path. It refuses ordinary host networking and inherits no runtime
credentials. This complements the cross-host executor probe below; it does not
exercise an enrolled Matrix Machine channel or a Provider release.

The [2026-10-01 receipt](experiments/execution-environments-2026-10-01.json)
records two successful runs with the probe process on OVH and native Codex
`0.159.3` execution on each target. Both passed all eight checks, including the
observed target hostname and fixture cleanup. These are small metadata RPCs on
one persistent connection, not Agent task timings or a general network SLA:

| Route                      | Median of 10 sequential metadata requests | Wall time of 10 pipelined metadata requests |
| -------------------------- | ----------------------------------------- | ------------------------------------------- |
| OVH to Hawk                | 402 ms per request                        | 711 ms for the batch                        |
| OVH through Hawk to Falcon | 405 ms per request                        | 722 ms for the batch                        |

The earlier Matrix/SSH command measurements used a different operation and are
not a controlled speedup comparison. Model-visible turns and token usage have
not been measured for this candidate. Claude tool dispatch and subscriptions are
not exercised by these executor probes.

Two packaging/identity observations affect the production contract. Copying the
Falcon executable alone reported `executorVersion: 0.0.0`, despite `--version`
printing `0.159.3`; retaining the original `codex-package.json` and `bin` layout
fixed the handshake. The version check was not weakened. Also, both hosts
reported the same upstream `providerId`, which describes a build rather than
Matrix Machine identity. Neither that field nor a displayed version is target
authorization or an exact executable digest. The Falcon binary/metadata fixture
was temporary and has been removed; it was not a complete Plugin installation or
a sandbox-runtime acceptance test.

[`tools/execution_environment_probe.py`](../tools/execution_environment_probe.py)
accepts an explicit executor command after `--`. It creates only a uniquely
named temporary fixture, verifies file bytes, structured argv, stdout/stderr, a
nonzero exit, shared file/process cwd, stdin, background cancellation, error
isolation and pipelined reads, and removes its fixture. The current fixture uses
NixOS Linux tool paths. Invoke it from the pinned project shell:

```sh
nix develop -c python3 tools/execution_environment_probe.py \
  --receipt /tmp/execution-probe.json --expected-host hawk \
  -- /absolute/path/to/pinned/codex exec-server --listen stdio
```

The command can instead be an already authorized SSH stdio invocation. This
probe does not enroll a Machine, create a Matrix session, install or upgrade a
Plugin, modify authentication, or ask a model to perform work. Its receipt
explicitly excludes subscription, token-cost, reconnect and Matrix integration
acceptance. The executable digest must be checked separately when transporting
the executable for a disposable target probe.

## Sources

- [Core Living Specs](../specs/README.md) and
  [core/Plugin ownership](plugin-spatiotemporal-design.md)
- [Existing ACP transport](architecture/01-acp-transport.md)
- [Workspace extension boundary](workspace-extensions.md)
- [Matrix compatibility release](releases/matrix-workspaces-2026-10-01.md)
- [Codex App Server environment interface](https://learn.chatgpt.com/docs/app-server)
- [Pinned Codex executor source](https://github.com/openai/codex/tree/rust-v0.159.3/codex-rs/exec-server)
- [Pinned executor detached-session lifetime](https://github.com/openai/codex/blob/rust-v0.159.3/codex-rs/exec-server/src/server/session_registry.rs)
- [Pinned Claude SDK types](https://unpkg.com/@anthropic-ai/claude-agent-sdk@0.3.284/sdk.d.ts)
- [Claude prompt and reminder controls](https://code.claude.com/docs/en/agent-sdk/modifying-system-prompts)
- [Claude Code subscription hosting conditions](https://code.claude.com/docs/en/legal-and-compliance)

## Colocated workspace preparation

Colocated session records have a pending intent and a finalized binding.
For ordinary Antigravity sessions the owner's 2026-12-05 decision
([login-once plan, D3](antigravity-login-once-plan.md)) enables
`direct-native` when the selected runtime Machine is also the development
Machine. A split session continues to use the existing remote binding and
keeper. Claude Code's placement and both remote Antigravity profiles are
unchanged.

Creation resolves the configured workspace's source alias on the owning
Machine, then durably registers a `ColocatedPendingV1` against the canonical
source. A pending (or invalid or mismatched) binding is non-runnable. The
Controller schedules the t1 driver, which also resumes pending intents on
startup or Machine reconnect. The Machine must support protocol 66 and the
selected Provider must declare the signed alternate direct-native argument.
The Machine holds the normal per-session worktree lock and records the
preparation ID and worktree incarnation in `cowboy-colocated.json` in the
worktree's private Git directory. A replay can reuse that attestation.
Worktrees with conflicting preparation IDs are retained.

Finalization compares the durable intent and Provider and account generations
before committing the working directory and binding together. The Controller
publishes the committed directory, binding and a fresh Code incarnation
together; the session is dormant until a prompt or explicit open/reload needs
a worker. Trash pauses preparation until Restore. Known failures persist until
Retry, Reload or Send. Explicit retries durably record a fresh request ID so
recovery can replay an unconfirmed request after reconnect or restart.
Prompts remain queued during pending preparation.

Only a finalized, matching Antigravity binding is admitted. Before a worker
spawn (including replacement), the Machine verifies the exact worktree's
Git registration and attestation without creating or repairing it. The
worker selects the signed alternate argument from the exact installed
Provider package; an old or unsupported release does not fall back to the
split profile. The worker and `agy` both run in the attested cwd under the
Machine user and authenticated account HOME; there is no remote execution
descriptor, empty runtime mirror, facade or keeper. The Code scope is the
ordinary Machine-local worktree. The existing account and runtime placement
admission still apply.

The direct-native proxy uses the t3 hook validation, fail-closed live mode
file, owner permission flow and native activity notification. The t4 worker
pin has unknown task count and lasts until worker stop/reap, not ACP prompt
completion. A writable-to-plan switch and separately confined read-only
children remain unavailable; native orchestration and task mutations remain
denied. This is native Codex/Claude trust parity (one account, no additional
OS isolation); serialized account admission is not activated. Continuations
and linked copies that inherit a source worktree snapshot record optional
`base_session_id` and `include_uncommitted` fields on `ColocatedPendingV1`
(gated by Machine protocol 69); absent fields are omitted for fresh sessions
on earlier Machines. A same-project continuation requiring a copy refuses
with an upgrade message on older Machines. Linked copies keep the existing
conversation-only fallback when a worktree copy was not explicitly requested.
The base can be an ordinary or finalized colocated worktree, including one
retained at a previous managed root; it must be a private Git registration
of the same repository. The attestation records the exact fork intent so
replaying a completed request never captures a newer source snapshot.
Pre-existing branches, interrupted copies or unmarked destination worktrees
fail closed with `worktree_conflict`; a proven clean rollback can be retried.
Antigravity uses linked copies, not native ACP conversation forks. Remote-mode
preparation, executor pins and concurrency are unchanged.

Deploy the matching Controller, Machine/worker generation and signed
Antigravity Provider on Hawk before enabling its runtime placement. The
local/synthetic gates do not prove a signed-in native Google turn or its
refresh; acceptance of the vault migration and a real Hawk/OVH session pair
belongs to the dispatcher.
