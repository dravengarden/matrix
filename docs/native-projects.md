# Native projects and AI placement

Matrix owns Projects, their Machines, installed AI Plugins, and session
placement. The overlay network supplies connectivity. Matrix directories, SSH aliases,
`mx`, and copied routing instructions are not part of this workflow.

New Session selects **Project**, then **AI installation**. A choice such as
`Workshop / columbus / cowboy` has the stable identity `(workshop, cowboy)`; its label
only controls presentation. `Claude · Studio` selects the installed, ready Claude
Plugin on Studio. Matrix derives Remote when the two Machines differ, and Local
when they match. Remote candidates additionally require the exact Provider
generation to accept the target executor. Missing connectivity, installation,
authentication or executor compatibility never falls back to local execution.

Clicking a registered parent such as Workshop / columbus expands its children,
selects the parent by default, and keeps the picker open. The current directory
has a distinct outlined row, open-folder icon and caption above its children.
Selecting a leaf closes the picker. Groups without a registered project only
browse. Keyboard Right/Left browses levels; Enter on a parent expands it. The
closed AI field shows one icon and name on a single row, while its menu retains
mode and vendor details.

Machine `schedulable` reports connected AI runtime capacity, independent of
whether that Machine hosts projects. Both Controller snapshots and browser
session-occupancy projection preserve this distinction. An AI-only Machine with
an empty registry remains available; offline, draining and full runtimes do not.

The existing signed Codex and Claude Plugins keep their native runtime and
authentication on the AI Machine. The target Machine owns the worktree and
execution keeper. No separate remote Plugin is installed. Matrix creates its
private runtime entry automatically; the operator need not create a matching
directory on Studio. Provider installation and login retain their existing owners.

## Project owner

Settings → Machines → Details → AI and projects manages the selected Machine.
Registration, rename, removal and bounded discovery go through a closed core
Machine command, protocol 24. The target validates and canonicalizes a directory
before registering it. Changing the path under an existing ID is refused;
register a new identity for a moved project. Labels may contain `/` for grouping.
Discovery examines at most 1,024 nearby directories, three levels deep, returns
at most 200 candidates, skips symlinks and common build/cache directories, and
does not register candidates automatically.

`<Machine state-dir>/projects.json` is the authoritative registry after the
first successful edit. Until then, the existing host workspace file and CLI
roots supply bootstrap inventory. The first edit imports that entire inventory,
then Matrix alone owns it. Later host configuration changes cannot resurrect a
removed alias. A malformed managed registry fails closed. Updates use the
observed revision, private atomic replacement, file and directory fsync, and the
existing workspace-identity retirement lock. A stale or interrupted response
requires reading the registry before another edit; clients do not retry effects.

Machines advertise `workspace_owner` together with the revision. Host deployment
health verifies Matrix's registry observation after adoption, and the exact Nix
bootstrap roots before it. Updating host configuration does not replace a
Matrix-owned registry. An explicit `project-adopt` operation can transfer the
unchanged bootstrap inventory, including an empty registry, to Matrix.

Removing a project removes admission for new sessions. It does not delete source
files, worktrees, branches, history or a running session's execution binding.
Git projects retain fetched-default-branch worktrees; unavailable configured
remotes fail closed. Non-Git directories retain the existing shared-in-place
behavior, explicitly described in the picker and registration UI.

### Projects in pickers

Use the Service's [project picker visibility setting](configuration.md#project-picker-visibility)
to hide matching project IDs from the default Web picker lists. Search for the
project or choose **Show N hidden projects** at the bottom of the picker.
Revealed projects carry a **Hidden** label. A selected hidden project stays
visible, and explicit device defaults and folder settings can still use it.

Settings → Machines still lists hidden projects and marks them **Hidden from
pickers**. Existing sessions keep their project and worktree bindings.
Registration, programmatic session creation, admission, and execution all
use the full inventory. Mobile Code context lists hidden projects when they
have sessions or are the current project.

## Runtime policy

Matrix Service persists `<data-dir>/project-placement.json`. An operator can move
this record into the Home ledger; `matrix operator home-domains` shows where it is,
and the file left behind is then no longer read. Each enrolled
Machine can offer projects, run AI locally, remotely, in either mode, or disable
new AI placement. Remote policy may restrict target Machines. One Machine can
be preferred for AI; this is a preference among compatible installations, never
a fallback around a denied policy. An explicitly selected installation in the
picker does not fall back if unavailable. `MATRIX_EXECUTION_RUNTIME_MACHINE` is only a
bootstrap preference until a policy is saved, no longer the feature switch.

Both enrolled-Machine creation endpoints enforce policy independently from the
picker. Existing sessions retain their original bindings when policy changes.
The legacy caller-owned local API workspace contract remains unchanged.

The Controller host can additionally restrict exact Provider IDs with repeated
`matrix serve --provider-runtime-machine PROVIDER=MACHINE` arguments. For
example, `--provider-runtime-machine codex=studio --provider-runtime-machine
claude-code=studio` permits those Providers only on Studio, including after other
Machines enroll. Provider variants retain independent identities and policies.
Multiple entries for one Provider form an allowlist. This host restriction
intersects project placement; an editable preference cannot override it.

For automatic placement the Controller host can also supply ordered,
Provider-specific hints with repeated
`--provider-preferred-runtime-machine PROVIDER=MACHINE` arguments (for example
`codex=studio` then `codex=workshop`), or the comma-separated environment variable
`MATRIX_PROVIDER_PREFERRED_RUNTIME_MACHINES=codex=studio,antigravity=workshop`.
The first occurrence of each Provider/Machine pair determines its order.
These are preferences, not an allowlist: both `--provider-runtime-machine`
and `project-placement.json` still govern admission. Managed calls and
delegations try the parent's eligible runtime first, for both same-Provider
and cross-Provider work, then the ordered Provider preferences, then the
execution Machine and remaining candidates. Antigravity managed calls must
still use split execution.

For ordinary non-system session creation on an enrolled Machine, an explicit
`runtime_machine_id` or directory `runtime_machine` selection wins. If the
request omits the runtime and the resolved directory defaults have no
`runtime_machine` field, Matrix tries the authenticated parent's runtime (if
any), then the Provider's preferred runtimes. Candidates must be enrolled,
connected, not draining, permitted for this project and have the Provider
installed. If none qualify and host restrictions allow exactly one
runtime for the Provider, that Machine is the default when project policy
allows it, even if unavailable. Otherwise the existing Service default for
directory requests, or local placement, applies.
An eligible parent or preferred runtime matching the project Machine can override a
different Service default. Usual account, generation and executor admission
still applies to the selected placement. Internally reserved creation requests
(such as native forks and continuations) retain their preselected placement.

A Provider's preference list may also name two placement tokens:
`@execution`, the request's execution (project) Machine, which means native
placement on whichever Machine owns the project, and `@parent`, the
authenticated parent session's runtime Machine (skipped when there is none).
When a Provider's list contains either token, that list alone defines the
leading order: the parent is no longer implicitly first, and each token is
resolved in place. The caller's later fallbacks are unchanged (the execution
Machine and other registered Machines for managed calls, the target, Service
default and enrolled Machines for delegation, and the sole allowed runtime or
Service default for session creation). A list without tokens keeps the
established parent-first order. For example,
`MATRIX_PROVIDER_PREFERRED_RUNTIME_MACHINES=codex=@execution,codex=studio,antigravity=@execution,antigravity=studio`
keeps a Claude parent on Studio from pulling its Codex and Antigravity children
onto Studio. Tokens are candidates like any Machine: host restrictions (such as
`claude-code=studio`), project placement, connection, an Active Provider
installation and draining still apply, and an Antigravity managed call never
resolves `@execution` to its own execution Machine because it must run split.
Startup rejects any other `@` token, and `--provider-runtime-machine` accepts
only Machine IDs.

The Provider `*` applies a list to every Provider without entries of its own;
a Provider's own entries replace the `*` list entirely. The single rule
`MATRIX_PROVIDER_PREFERRED_RUNTIME_MACHINES=*=@execution,*=studio` therefore
means: run natively on the project Machine when the Provider can run there,
otherwise use a Studio runtime against the project Machine. Host restrictions
still filter each candidate, so `claude-code` restricted to Studio skips
`@execution` and lands on Studio. `*` is not accepted by
`--provider-runtime-machine`.

Every automatic candidate passed over is logged at info level with the
Provider, execution Machine, candidate and a reason: `restricted`,
`placement_policy`, `not_enrolled`, `not_installed`, `draining`,
`provider_changing` (the Provider is being installed, upgraded or removed
there), `not_connected`, `full`, `split_only`, or, for managed calls and
delegation, the readiness or admission reason (for example
`runtime_policy`, `machine_unavailable`, `authentication_required`,
`preset_not_installed`). The messages are `automatic session runtime candidate
skipped`, `managed call runtime candidate skipped` and `delegation runtime
candidate skipped`.

Automatic selection also skips a candidate whose live sessions (plus pending
creates) have reached its reported `capacity.max_sessions` while a later
eligible candidate has room. If every eligible candidate is full, the first
one is still chosen and ordinary creation admission reclaims an idle slot or
refuses. An explicit runtime (the request field or a directory
`runtime_machine` default) never falls back.

Both host lists are Controller startup configuration, not new persisted or
agent-editable fields. Use the preference environment variable in host
configuration for rollback compatibility: an older Controller ignores the
unknown variable (but would reject the new CLI flag). This does not relax the
separate hard restrictions, and neither list relocates an existing session.

Hard restrictions apply to the picker, both creation APIs, legacy local creation,
restored worker launches and new prompts, temporary login executors, and exact
Plugin usage commands. An unavailable permitted Machine produces an error;
the Controller does not choose a disallowed Machine. Existing turns are not
interrupted or relocated. Native Cancel and explicit deletion remain available.
For a denied historical placement, forced restart returns an error after sending
Cancel and leaves the session state intact. The retained Machine protocol has no
non-destructive hard-stop-only command; a wedged worker requires process
maintenance on its original Machine. Never substitute Session deletion for that
operation. Native processes that were already running can continue background
work, so inspect existing sessions before activating a new restriction.

The hard restriction arguments are startup configuration, not a new persistent schema or Machine
wire field. Keep them in the machine-owned service definition. An older
Controller refuses the unknown argument; a recovery binary must support the
same restriction before it can replace an enforcing Controller. Removing the
arguments is an explicit host-policy change. This does not fence manually
launched CLIs, shell tools, credential replicas, or a user's browser network.

Native Codex owns its processes and remote execution protocol; it cannot select
Matrix's enrolled Machines for another Provider's login or usage command.
Matrix's existing Controller admission is the narrow extension for that
cross-machine gap. Claude uses the shared admission with its native Mods
adapter. Delete this guard when the underlying runtime transport can enforce
the same per-Provider restriction for sessions, login and account operations.

All mutations require a Product Operator or the existing explicitly delegated
local host Operator. Project requests are bound to the Service, Machine and
original authenticated connection. An older Machine rejects registry requests
before dispatch; its advertised roots remain usable until it is upgraded.

Examples on a Controller with host delegation already enabled (set
`COLUMBUS_ROOT` to the absolute Columbus checkout path on Workshop):

```sh
matrix operator machines
matrix operator projects --machine workshop
matrix operator project-discover --machine workshop --root "$COLUMBUS_ROOT"
matrix operator project-register --machine workshop --revision <observed-revision> \
  --id cowboy --name columbus/cowboy --path "$COLUMBUS_ROOT/projects/cowboy"
matrix operator project-policies
matrix operator set-project-policy --machine studio --file studio-policy.json
```

The policy update file includes `expected_revision`, `preferred: true`, and
`policy: {agent_mode: "remote", hosts_projects: false,
remote_targets: ["workshop", "attic"]}`. Read the resulting receipt. No browser
credential, live database edit, or installation-pointer write is needed.

## Matrix migration and release boundary

Upgrade Controller, Web and the participating Machines through their component
owners. Preserve workers through the separate Machine maintenance boundary.
Verify real target registrations before removing Studio aliases; rename only
presentation labels and retain existing target IDs. Set Studio to prefer Remote
with Workshop/Attic targets and disable Studio's project offering. Remove the retired
Studio registrations through the registry API. Keep old Matrix source directories
and task worktrees until their owners finish or explicitly migrate their work.
An already-running legacy conversation is not silently rebound or replayed.

Managed registries require protocol-24 readers. Any later rollback must be a
descendant release retaining this reader; an old Machine binary would read its
obsolete bootstrap inventory. The active execution binding reader/recovery
floor remains unchanged. Provider packages and subscription authentication are
not upgraded by this core feature.

Verification includes registry CAS/restart/retirement, policy enforcement,
identity-independent grouping, and the real enrolled-session fixture with
`native_projects: true`. The fixture uses a signed scripted Agent and no model
requests; it tests transport and lifecycle, not subscription inference or WAN
latency.

## Production activation, 2026-10-02

Matrix `89bf4b72` is active on the Controller, Web, and Workshop/Attic/Studio
Machines. Columbus `6a145781` supplies the accepted Workshop/Attic cold readers
and Studio's versioned host override and shared guidance. The
release receipt records
the component transactions, actual recovery artifacts, tests and final policy.

Matrix owns 30 available Workshop projects and 25 Attic projects, grouped under
`columbus/...` and `acme/...`. Target validation found four absent Workshop
bootstrap directories and nine absent Attic directories, including Matrix;
their new-session entries were retired without deleting files. Studio advertises
zero projects and is the preferred Remote-only AI Machine, permitted to target
Workshop and Attic. Both targets report ready `Codex · Studio` and `Claude · Studio`
installations. Existing Provider packages and subscription authentication were
retained. No new model request was made for release acceptance.

The Studio maintenance retained all three original worker processes at acceptance.
Historical Matrix directories and sessions keep their original ownership;
start a new session to use native Project placement. Hard-reload the PWA for
the new picker; a WebSocket reconnect alone retains the previous JavaScript.
Project registration and Machine mode settings now live under Settings →
Machines → Details → AI and projects.

All 13 native-session checks passed for the standalone release, actual Workshop
cold outputs and actual Attic cold Machine. The Firefox picker fixture passed
seven checks; the Rust, Web, PostgreSQL, populated reader and startup gates
also passed. Deployment observation caught a Studio heartbeat timeout followed
by automatic reconnection of the unchanged Machine process. Its cause was not
established in this change. The final readiness checks passed, but this receipt
does not establish long-duration connection stability, production model
inference, physical iPhone behavior or WAN/token/turn parity.

The same-day picker follow-up, Matrix `09338043`, fixes the Controller and
browser occupancy projections that still required an AI Machine to host local
projects. The earlier picker fixture bypassed that occupancy projection and
missed the production failure. Its replacement exercises both Codex and Claude
through the real projection; the enrolled-session fixture now checks the actual
browser Machine inventory after removing every runtime project. Controller and
Web (`cowboy-v1792`) activation succeeded, with Studio online, schedulable and still
hosting zero projects. The existing Machine generation and project registries
were retained. The follow-up receipt (in Git history)
records the failing old behavior, passing regressions, and live Provider joins.

Web `612aaf14` (`cowboy-v1793`) adds the compact AI selection and direct parent
project selection described above. Its activation receipt (in Git history)
records 17 browser checks, 1,980 Web tests and the unchanged Controller process.
