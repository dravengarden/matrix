---
description: Read before changing project toolchains, variables, workload limits or the environment Card.
---

# Project execution environments

### req-ev1a01: Resolve one environment per execution keeper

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

### req-ev1a02: Activate the project toolchain for agent commands only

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

### req-ev1a03: Limit the workload without endangering its keeper

Apply `memory_mib`, `cpu_weight` and `tasks_max` to one descendant cgroup that
holds every process the agent starts, including detached ones. The keeper and
native executor stay outside it. Phase 1 protects a session from its own
workload by accident, not from a hostile one: the workload runs as the keeper's
user, so it can rewrite the limit or start work through another service. A start
that sets `LD_*` itself also stays outside. The isolation phase closes this.

Always keep the workload limit plus 1024 MiB at or below the unit's own memory
limit, so the workload reaches its limit first. Read the unit limit from the
kernel at start and lower the workload limit when needed. With
today's unit limits both profiles resolve to 23 GiB on Workshop and 19 GiB on
Attic. The Card shows the effective value.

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

### req-ev1a04: Agents read the environment and may only lower limits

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

### req-ev1a05: Environments never change what Claude or its runtime sees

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
egress address on Studio. Any difference blocks rollout.

This lowers operational risk. It does not guarantee Anthropic's account
decisions.

The launch code takes no environment input. A launch comparison test holds this
now that the Controller carries an environment.

- Verified-by: test:plugins/claude-code/runtime/startup.test.mjs::startup context ignores the project environment
- Verified-by: test:components/machine/src/machine_broker/worker_launch.rs::claude_launch_is_identical_with_an_environment
- Verified-by: manual:Compare the Studio Claude launch and egress address before and after each rollout step

### req-ev1a06: Keep the execution boundary replaceable

Keep the steps that depend on where an executor runs behind one internal
interface: prepare, start and connect, observe, and destroy. Profile, toolchain,
limits and Card stay independent of it. Ship only the current host
implementation. Do not add names, drivers or settings for unbuilt backends.

- Verified-by: manual:Review that resolution and Card code name no host-specific mechanism
