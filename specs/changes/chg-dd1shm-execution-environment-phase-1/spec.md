# Project execution environments: toolchain, variables, limits and Card

## Goal

Owner request (2026-12-17): one environment model for every execution target,
used mainly by AI agents, simple enough to ship now and able to add sandboxes
and VMs later. An agent should open a project and find its tools, caches and
limits already correct, without repeating `nix develop` or prose rules.

**Protecting the Claude accounts outranks every feature in this change.** When
the two conflict, drop the feature.

This is phase 1 of four. Later phases add filesystem isolation, network and
secret mediation, then Cloudflare or microVM backends. Each needs its own spec.

## Evidence (2026-12-17)

- 21 or more registered projects have `flake.nix`. `nix develop` costs 0.2 to
  1.9 s warm, while five projects took more than 45 s cold, so activation must
  not block a session indefinitely.
- A project shell exports 73 to 107 variables, most of them build internals.
  The launch contract allows 32. About half the shells also run a `shellHook`.
- Every execution unit has the same cap: 24 GiB on Hawk and 20 GiB on Falcon.
  Of 20 Hawk units, 5 reached it and several peaked below 0.5 GiB.
- In 14 days, 561 sessions used an execution keeper, including every Claude
  session, and 506 ran colocated without one.
- `admission.profile_plan` and `admission.profile_apply` are live for P10
  kinds, with zero rows. `EnvironmentProfile` is consumed by the admission
  evaluator, so its type must stay as it is.
- Claude's startup survey runs `git`, `find` and `uname` on the target through
  PATH, and its Git output enters the first message. An environment applied to
  every target process would therefore change Claude's prompt.

## Decisions

1. **One owner per fact.** The project's `flake.nix` owns its tools. Matrix owns
   the project's profile, limits and variables. Host Nix configuration owns the
   ceiling and the Claude placement pin. `AGENTS.md` keeps only judgement rules.
2. **No configuration is needed in the common case.** The default is profile
   `standard` and toolchain `auto`. The target resolves `auto` to `nix` when the
   prepared worktree has a root `flake.nix`, otherwise to `host`.
3. **Agent commands opt in.** Every target process keeps today's environment.
   The target publishes one activation script, and only a Provider's tool layer
   sources it, inside a command the agent asked for. Provider startup,
   discovery, hooks, file helpers and user MCP servers never do.
4. **Overrides use a new kind behind the existing writer.** Add
   `project-environments` beside the P10 kinds. The document is complete, not a
   patch, so leaving a field out means its default:

   ```json
   {
     "version": 1,
     "kind": "project-environments",
     "id": "matrix",
     "fields": {
       "project": "matrix",
       "profile": "heavy-build",
       "toolchain": "auto",
       "resources": { "memory_mib": 32768 },
       "env": { "RUST_LOG": "info" }
     }
   }
   ```

   The schema is closed. There are no templates or includes, and no inheritance
   beyond the named profile. `project` holds the exact project identity, because
   a slug cannot represent every valid ID. One project has at most one document.
5. **Two profiles.** `standard` requests 24 GiB, today's Hawk cap. `heavy-build`
   requests 40 GiB. Both use CPU weight rather than a fixed quota, so an idle host stays
   fully usable. A `host-admin` profile waits for the isolation phase, because
   before that it would not differ from `standard`.
6. **Existing wire records stay unchanged.** They reject unknown fields, and
   Machines reread them for live sessions. Environment data travels in its own
   message and is stored in its own file beside the launch contract.

## Non-goals

- Filesystem isolation, network policy, secret injection, OCI images, VMs and
  Cloudflare. Phase 1 gives no security boundary and must not claim one.
- Colocated sessions. Their tools inherit the worker environment, so moving
  them onto the keeper is a separate change. Until then `AGENTS.md` files keep
  their `nix develop` instructions.
- Removing the build-command routing in `build_slice.rs`.
- Any change to the P10 admission evaluator or its enforcement mode.

## Rollout

Ship in two steps, each useful alone.

1. **Defaults only:** automatic toolchain, limits and Card. No stored
   configuration.
2. **Overrides:** the `project-environments` kind, with an additive migration
   that widens the two `kind` checks on PostgreSQL and SQLite.

For each step, release readers with activation disabled, run the Claude
comparison in req-ev1a05, then enable new sessions on one project, all of Hawk
and finally Falcon. Existing keepers keep the environment they started with.

To roll back, disable activation. An older Machine ignores the separate file,
so its sessions continue with host tools and the host limit.

An older Controller refuses to start when it finds a stored kind it does not
know. Step 2 therefore ships its reader first. The Controller refuses to write
the new kind until the recorded rollback release can read it, and deployment
refuses a rollback to a release that cannot.

The existing unit limits become the host ceilings. Raise Hawk's to 41 GiB only
after the workload limit in req-ev1a03 is active. Keep Falcon's at 20 GiB.

## Delta

### ADDED req-ev1a01: Resolve one environment per execution keeper

The Controller sends the selected profile, toolchain choice and overrides in a
message separate from target preparation. It sends this only when the Machine
advertises support. The Machine resolves `auto` on the prepared worktree,
applies its own ceiling and stores the effective value beside the launch
contract. That value stays fixed for the keeper's lifetime, so later edits
affect new keepers only.

Without support, default sessions start exactly as today, while a project with
an explicit override refuses preparation and names the missing capability. A
Machine marked runtime-only refuses any environment. An invalid override refuses
with the offending field. Neither case falls back silently.

- Verified-by: test:components/machine/src/machine_cli/execution/environment.rs::a_stored_environment_is_frozen
- Verified-by: test:components/machine/src/machine_cli/execution/environment.rs::activation_is_off_unless_named
- Verified-by: test:components/machine/src/machine_cli/execution/environment.rs::auto_detects_the_flake_on_the_prepared_worktree
- Verified-by: test:components/machine/src/machine_cli/execution/environment.rs::runtime_only_machines_refuse_an_environment
- Verified-by: manual:Downgrade a Machine with an activated live session and confirm the session continues

### ADDED req-ev1a02: Activate the project toolchain for agent commands only

For toolchain `nix`, the target resolves the worktree's default development
shell once per keeper, including its `shellHook`, and holds the result with a
garbage collection root. It never accepts Nix settings supplied by the flake.

- The target never changes a process start. It announces an activation script,
  and the Provider's tool layer sources it inside an agent command. A Provider
  that does not source it keeps host tools, and the Card still says so.
- Resolution has two parts. Evaluating the shell starts with the keeper, never
  delays its readiness and writes nothing to the worktree, including the lock
  file. The `shellHook` is project code that may write files, so it runs only
  when the first agent command arrives, after Provider startup has read the
  project.
- That first command waits at most 20 s for both parts, then runs with host
  tools. A later command uses the project tools once they are ready.
- The project PATH is in effect when the agent's command runs, even when a
  Provider first sources a saved shell snapshot. PATH order is the Matrix CLI,
  the project shell, then the host. A variable that already exists wins.
- Keep only names that the target environment policy allows. Drop build-phase
  internals, `GIT_*`, `HOME`, `SHELL`, `TERM`, `TZ` and every temporary-directory
  variable. Report dropped names that the shell hook set.
- Report state as `pending`, `ready` (evaluated, not yet asked for), `active`,
  `failed` or `stale`. It is `stale` after `flake.nix` or `flake.lock` changes. A
  failure keeps host tools available and reports a fixed reason. Output of project
  code may hold a secret, so it stays on the target. It never blocks the session.
- Read-only managed calls keep their current environment.

- Verified-by: test:components/machine/src/execution_host/toolchain/tests.rs::project_tools_resolve_without_nix_develop
- Verified-by: test:components/machine/src/execution_host/toolchain/tests.rs::unmarked_starts_keep_the_original_environment
- Verified-by: test:components/machine/src/execution_host/toolchain/tests.rs::nothing_touches_the_worktree_before_an_agent_command
- Verified-by: test:components/machine/src/execution_host/toolchain/tests.rs::slow_or_failed_resolution_never_blocks_a_session
- Verified-by: test:components/machine/src/execution_host/toolchain/tests.rs::reserved_and_build_internal_names_are_dropped
- Verified-by: manual:Run a Claude Bash command after a resolution slower than 20 s and confirm it finds project tools

### ADDED req-ev1a03: Limit the workload without endangering its keeper

Apply `memory_mib`, `cpu_weight` and `tasks_max` to one descendant cgroup that
holds every process the agent starts, including detached ones. The keeper and
native executor stay outside it. Phase 1 protects a session from its own
workload by accident, not from a hostile one: the workload runs as the keeper's
user, so it can rewrite the limit or start work through another service. A start
that sets `LD_*` itself also stays outside. The isolation phase closes this.

Always keep the workload limit plus 1024 MiB at or below the unit's own memory
limit, so the workload reaches its limit first. Read the unit limit from the
kernel at start and lower the workload limit when needed. With
today's unit limits both profiles resolve to 23 GiB on Hawk and 19 GiB on
Falcon. The Card shows the effective value.

Clamp each value to the Machine ceiling and to a minimum that still runs basic
commands: 1024 MiB, weight 10 and 128 tasks. Refuse lower values. An
out-of-memory kill may end workload processes but never the keeper, executor or
session.

When the kernel reports such a kill inside a process tree, the target answers a
question about that process with `{code, what, why, fix, needs_approval}`, the
limit and the observed peak. The Claude tool layer asks after a failed foreground
command and adds the answer to its result. Answer only from kernel evidence,
never by guessing from exit code or output text.

Work done by the Nix daemon and by the shared build slice is outside this limit.
The Card states that.

- Verified-by: test:components/machine/src/execution_host/limits.rs::exhausting_the_workload_never_stops_the_keeper
- Verified-by: test:components/machine/src/execution_host/limits.rs::workload_limit_always_leaves_the_reserve
- Verified-by: test:components/machine/src/execution_host/limits.rs::hostile_minimums_are_refused
- Verified-by: test:components/machine/src/execution_host/limits.rs::only_kernel_evidence_reports_an_out_of_memory_kill

### ADDED req-ev1a04: Agents read the environment and may only lower limits

Expose an `environment` facet on the `session` Card, and with step 2 on the
`workspace` Card. It returns the effective values, the profile, the overridden keys, toolchain state, memory
peak and kill count, and whether the session is covered. Colocated sessions
report `covered: false`. Keep it within the existing facet limit. Add no MCP
tool and no text to any session prompt.

Writes use the existing plan and apply actions. Classify a change by comparing
the complete resolved documents before and after, with defaults filled in. An
agent may apply it only when every resource limit stays equal or goes down and
everything else, including dependencies, is identical. Any other change needs
the owner's step-up, because it affects later sessions. MCP, HTTP and mirror
writes share this one rule.

Variable names follow the target environment policy, which refuses
credential-shaped and Provider names. Values pass the existing secret check and
are never logged.

The first write is refused until the recorded rollback release reads this kind.

- Verified-by: test:components/store/src/store/p10_management/tests.rs::new_kind_waits_for_a_compatible_rollback_release
- Verified-by: test:src/portolan/compiler/tests.rs::agents_may_only_lower_environment_limits
- Verified-by: test:src/portolan/compiler/tests.rs::omitting_an_environment_field_is_compared_as_its_default
- Verified-by: test:components/server-agent-api/src/server/agent_api/query/tests.rs::environment_facet_is_bounded_and_reports_coverage

### ADDED req-ev1a05: Environments never change what Claude or its runtime sees

An environment must not change the Claude runtime's executable, version,
arguments, variables, unit properties or egress. It must not change the first
message, discovered instructions, hooks, skills or tool definitions that
Provider startup builds from the target. It never carries, stores or proxies an
Anthropic subscription credential. No environment may make Claude run on, or
fall back to, another Machine.

The test suite compares the assembled startup context with and without an
environment, using a project whose shell supplies a
different `git`, sets `GIT_DIR` and whose hook writes `CLAUDE.local.md`. Before each production step, compare
executable digest, arguments, variable names, unit properties and observed
egress address on OVH. Any difference blocks rollout.

This lowers operational risk. It does not guarantee Anthropic's account
decisions.

The launch code takes no environment input. A launch comparison test holds this
now that the Controller carries an environment.

- Verified-by: test:plugins/claude-code/runtime/startup.test.mjs::startup context ignores the project environment
- Verified-by: test:components/machine/src/machine_broker/worker_launch.rs::claude_launch_is_identical_with_an_environment
- Verified-by: manual:Compare the OVH Claude launch and egress address before and after each rollout step

### ADDED req-ev1a06: Keep the execution boundary replaceable

Keep the steps that depend on where an executor runs behind one internal
interface: prepare, start and connect, observe, and destroy. Profile, toolchain,
limits and Card stay independent of it. Ship only the current host
implementation. Do not add names, drivers or settings for unbuilt backends.

- Verified-by: manual:Review that resolution and Card code name no host-specific mechanism

## Verification

- Verified-by: check:check-compact
- Verified-by: manual:In three flake projects run the project's own check without typing nix develop
- Verified-by: manual:Exceed the limit in one session and confirm other sessions and the keeper continue
