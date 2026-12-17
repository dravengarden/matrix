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
- Execution units share one 24 GiB cap. Of 20 units, 5 reached it and several
  peaked below 0.5 GiB.
- In 14 days, 561 sessions used an execution keeper, including every Claude
  session, and 506 ran colocated without one.
- `admission.profile_plan` and `admission.profile_apply` are live for the kind
  `environment_profile`. Its tables hold zero rows, so its payload can change
  without a data migration.

## Decisions

1. **One owner per fact.** The project's `flake.nix` owns its tools. Matrix owns
   the project's profile, limits and variables. Host Nix configuration owns the
   ceiling and the Claude placement pin. `AGENTS.md` keeps only judgement rules.
2. **No configuration is needed in the common case.** A project with a root
   `flake.nix` resolves to profile `standard` and toolchain `nix`. Any other
   project resolves to `standard` and `host`.
3. **Overrides reuse the existing writer.** Replace the unused
   `environment_profile` payload instead of adding a second configuration path.
   The slug is the project's workspace ID:

   ```json
   {
     "version": 1,
     "kind": "environment-profiles",
     "id": "matrix",
     "fields": {
       "profile": "heavy-build",
       "toolchain": "nix",
       "resources": { "memory_mib": 32768 },
       "env": { "RUST_LOG": "info" }
     }
   }
   ```

   Every field is optional and the schema is closed. There are no templates,
   includes or inheritance beyond the named profile.
4. **Two profiles.** `standard` keeps today's 24 GiB. `heavy-build` allows
   40 GiB. Both use CPU weight rather than a fixed quota, so an idle host stays
   fully usable. A `host-admin` profile waits for the isolation phase, because
   before that it would not differ from `standard`.
5. **The structure excludes the model runtime.** The payload has no runtime
   role. Only the execution keeper reads it.

## Non-goals

- Filesystem isolation, network policy, secret injection, OCI images, VMs and
  Cloudflare. Phase 1 gives no security boundary and must not claim one.
- Colocated sessions. Their tools inherit the worker environment, so moving
  them onto the keeper is a separate change. Until then `AGENTS.md` files keep
  their `nix develop` instructions.
- Removing the build-command routing in `build_slice.rs`.
- Any change to the P10 admission evaluator or its enforcement mode.

## Rollout

1. Ship Controller and Machine readers with activation disabled. An older
   Machine ignores the absent capability and keeps today's behaviour.
2. Compare the Claude launch on OVH before and after (req-ev1a05).
3. Enable for new sessions on one project, then all projects on Hawk, then
   Falcon. Existing keepers keep the environment they started with.
4. Roll back by disabling activation. New keepers then start exactly as today.

Hawk's and Falcon's 24 GiB drop-in currently overrides limits passed at launch.
Columbus must rename it to sort before systemd's generated `50-*` files. It
remains the default when Matrix sends no limit.

## Delta

### ADDED req-ev1a01: Resolve one environment per execution keeper

The Controller resolves an environment from the named profile, the project's
override and the detected toolchain, then sends it with target preparation. The
execution Machine applies its own ceiling and returns the effective value. The
keeper records that value and its source revision for its whole lifetime. Later
edits affect new keepers only.

Offer the field only to a Machine that advertises the capability. A Machine
marked runtime-only refuses any environment. Missing configuration resolves to
defaults. An invalid or unsupported override refuses preparation with the
offending field and never falls back silently.

- Verified-by: test:components/machine/src/machine_cli/execution/environment.rs::effective_environment_is_clamped_and_frozen
- Verified-by: test:components/machine/src/machine_cli/execution/environment.rs::runtime_only_machines_refuse_an_environment

### ADDED req-ev1a02: Activate the project toolchain before the agent asks

For toolchain `nix`, the target resolves the worktree's default development
shell once per keeper, including its `shellHook`, and holds the result with a
garbage collection root. It never accepts Nix settings supplied by the flake.

- Resolution starts with the keeper and never delays its readiness. A process
  start that arrives first waits at most 20 s, then runs with host tools.
- PATH order is the Matrix CLI, the project shell, then the host. A variable
  set explicitly by the caller wins.
- Keep only names that the target environment policy allows. Drop build-phase
  internals and `HOME`, `SHELL`, `TERM`, `TZ` and every temporary-directory
  variable. Report dropped names that the shell hook set.
- Report state as `pending`, `active`, `failed` or `stale`. It is `stale` after
  `flake.nix` or `flake.lock` changes. A failure keeps host tools available and
  records a bounded reason. It never blocks the session.
- Read-only managed calls keep their current environment.

- Verified-by: test:components/machine/src/execution_host/toolchain.rs::project_tools_resolve_without_nix_develop
- Verified-by: test:components/machine/src/execution_host/toolchain.rs::slow_or_failed_resolution_never_blocks_a_session
- Verified-by: test:components/machine/src/execution_host/toolchain.rs::reserved_and_build_internal_names_are_dropped

### ADDED req-ev1a03: Enforce resource limits on the execution unit

Apply `memory_mib`, `cpu_weight` and `tasks_max` to the keeper's systemd unit
and clamp each to the Machine ceiling. Processes started by the agent, including
detached ones, stay inside the unit. An out-of-memory kill ends the offending
process and keeps the session.

When the kernel reports such a kill inside a process tree, its result carries
`{code, what, why, fix, needs_approval}` with the limit and observed peak. Add
this only from kernel evidence, never by guessing from exit code or output text.

Work done by the Nix daemon and by the shared build slice is outside this limit.
The Card states that.

- Verified-by: test:components/machine/src/machine_cli/execution/environment.rs::limits_reach_the_transient_unit
- Verified-by: test:components/machine/src/execution_host/limits.rs::only_kernel_evidence_reports_an_out_of_memory_kill

### ADDED req-ev1a04: Agents read the environment and may only lower limits

Expose an `environment` facet on the `workspace` and `session` Cards. It returns
the effective values, the profile, the overridden keys, toolchain state, memory
peak and kill count, and whether the session is covered. Colocated sessions
report `covered: false`. Keep it within the existing facet limit. Add no MCP
tool and no text to any session prompt.

Writes use the existing plan and apply actions. An agent may lower a resource
limit. Every other change, including variables and toolchain, needs the owner's
step-up, because it affects later sessions. Variable names follow the target
environment policy, which refuses credential-shaped and Provider names. Values
pass the existing secret check and are never logged.

- Verified-by: test:src/portolan/compiler/tests.rs::agents_may_only_lower_environment_limits
- Verified-by: test:components/server-agent-api/src/server/agent_api/query/tests.rs::environment_facet_is_bounded_and_reports_coverage

### ADDED req-ev1a05: Environments never reach the Claude runtime

An environment applies only to execution processes on the bound target. It must
not change the Claude runtime's executable, version, arguments, variables, unit
properties, egress, prompt or tool definitions. It never carries, stores or
proxies an Anthropic subscription credential.

Compare the complete Claude launch with and without an environment in the test
suite. Before enabling activation in production, compare executable digest,
arguments, variable names, unit properties and observed egress address on OVH.
Any difference blocks rollout. No environment may make Claude run on, or fall
back to, another Machine.

This lowers operational risk. It does not guarantee Anthropic's account
decisions.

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
