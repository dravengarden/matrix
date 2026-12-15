---
description: Read before changing native-first capability discovery, built-in skills, agent tool policy, MCP bindings or local Operator access.
---

# Skills, capabilities and bindings

### req-g10007: Native-first capability exposure

Capability policy combines Service Provider/run-mode defaults with session
overrides, then hard runtime fences. Colocated bindings count as native.
Background commands compensate only for split Antigravity execution;
neither broad selectors nor overrides widen this boundary. Disabled
capabilities remain unavailable; discovery and admission must agree.

Source: `components/server-runtime/src/server/capability_exposure.rs`,
`components/server-runtime/src/server/agent_tools.rs`.

- Verified-by: `test:components/server-runtime/src/server/capability_exposure/tests.rs::commands_cannot_widen_beyond_antigravity_remote`
- Verified-by: `test:components/server-runtime/src/server/capability_exposure.rs::capability_exposure_treats_colocated_binding_as_native`
- Verified-by: `test:components/server-runtime/src/server/agent_tools.rs::discovery_refuses_what_admission_refuses`

### req-g10008: Agent tools may narrow but not self-widen

Agent policy respects the parent lineage and admitted call targets. A
partial session override preserves unrelated settings; null restores
defaults. Agents cannot increase their per-turn limit or shed inherited
restrictions by defaults or continuation.

Keep optional legacy `CallsPolicy.review` and per-session partial review
fields round-trip compatible. Saving unrelated Tools fields must preserve
legacy review preferences (including for unmigrated users); do not use
absence of the retired review editor to erase stored policy.

Source: `components/server-runtime/src/server/agent_tools.rs`,
`components/server-agent-api/src/server/agent_api/control.rs`.

- Verified-by: `test:components/server-runtime/src/server/agent_tools.rs::sessions_override_only_what_they_name_and_policy_limits_hold`
- Verified-by: `test:components/server-agent-api/src/server/agent_api/control_tests.rs::an_agent_may_lower_but_never_raise_its_calls_per_turn_limit`
- Verified-by: `test:components/server-agent-api/src/server/agent_api/control_tests.rs::agents_cannot_shed_tools_through_defaults_or_continuations`
- Verified-by: `test:components/server-runtime/src/server/agent_tools.rs::a_stale_client_still_saves_through_the_legacy_field`
- Verified-by: `test:components/server-runtime/src/server/agent_tools.rs::continuation_keeps_memory_and_review_choices_without_widening_call_targets`

### req-g10009: Immutable built-in skills, live configuration

The built-in catalog embeds five skill bodies: review, prepare-delegation,
dispatch-plan, perf and upgrade. Resource identity is content-addressed;
descriptor and body digest derive from the exact embedded bytes.
`/matrix:` is canonical and `/cowboy:` remains compatible.

- Discovery returns private cache metadata (TTL five minutes).
- Load pairs the immutable body with a separate live config revision;
  unmigrated review configuration retains legacy-tools routing. Saving only
  delegation config must not migrate review; the explicit review group
  controls cutover. Read-only perf and upgrade workflow defaults are never
  persisted as writable skill preferences; storage/decode failure cannot
  silently select legacy policy.
- A prompt requests one skill load, retaining explicit user instructions
  over defaults. Encoded load and prompt budget is 14,336 bytes.
- Ordinary new sessions receive no automatic retired Sol workflow guidance;
  explicit owner skill invocation or repository instruction chooses the
  workflow while core MCP capabilities remain available. Historical recorded
  outcomes and receipt readers keep their bounded transition contract.

Source: `src/cowboy_skills_catalog.rs`, `src/cowboy_skills_catalog/`,
`components/server-agent-api/src/server/agent_api/skills_reads.rs`.

- Verified-by: `test:src/cowboy_skills_catalog.rs::static_digests_and_resource_identity_are_exact`
- Verified-by: `test:src/cowboy_skills_catalog.rs::analytical_skills_fit_their_raw_and_encoded_load_budgets`
- Verified-by: `test:src/cowboy_skills_catalog.rs::prompts_use_a_single_load_and_preserve_an_explicit_request`
- Verified-by: `test:components/store/src/store/preferences/skills.rs::upgrade_is_read_only_and_never_persisted`
- Verified-by: `test:components/store/src/store/preferences/skills.rs::sqlite_skills_preferences_contract`

### req-g1000a: User MCP binding is an explicit placement-bound grant

Relay admission requires an explicit current binding and matching runtime
placement. Policy updates compare the current epoch; revoke and restore
must not revive prior admissions. Revalidate at delivery, including owner,
workspace and launch identity. Launch must not silently discard configured
bindings.

Source: `components/server-runtime/src/server/mcp_bindings/authority.rs`,
`components/server-runtime/src/server/mcp_bindings/launch.rs`.

- Verified-by: `test:components/server-runtime/src/server/mcp_bindings/tests.rs::explicit_binding_and_runtime_placement_are_required`
- Verified-by: `test:components/server-runtime/src/server/mcp_bindings/tests.rs::revoke_and_restore_identical_policy_never_revives_old_admissions`
- Verified-by: `test:components/server-runtime/src/server/mcp_bindings/tests.rs::delivery_revalidation_rejects_changed_owner_workspace_and_managed_sessions`
- Verified-by: `test:components/server-runtime/src/server/mcp_bindings/tests.rs::configured_mcp_launch_never_silently_drops_bindings`

### req-g1000b: Local Operator authority is host-owned

A checkout or HTTP header does not grant local Operator authority.
The private Unix endpoint requires explicit, revocable host delegation
bound to the current policy identity. Reject unsafe file ownership,
permissions or malformed policy. Install operations require exact version,
digest and durable operation identity.

Source: `src/local_operator.rs`.

- Verified-by: `test:src/local_operator/tests.rs::host_grant_is_explicit_private_revocable_and_epoch_bound`
- Verified-by: `test:src/local_operator/tests.rs::host_policy_refuses_symlinks_hardlinks_wrong_schema_and_shared_directories`
- Verified-by: `test:src/local_operator/tests.rs::install_cli_requires_a_version_digest_and_durable_operation_identity`

### req-g1000c: Compact silent discovery and fixed native guidance

The resident catalog stays within its 8 KiB budget including instructions.
Session startup freezes the tool surface; stateless discovery and legacy
initialize share it. No tool is advertised outside a session.
Unavailable fallback capabilities return fixed native-family guidance
rather than injecting per-session capability instructions into prompts.
JSON-RPC notifications remain silent.

Source: `src/agent_mcp.rs`, `src/agent_mcp/discovery.rs`,
`components/server-runtime/src/server/capability_exposure.rs`.

- Verified-by: `test:src/agent_mcp/discovery.rs::resident_tools_and_compatibility_aliases_pass_static_audit_and_budget`
- Verified-by: `test:src/agent_mcp/tests.rs::stateless_discovery_and_historical_initialize_use_one_surface`
- Verified-by: `test:src/agent_mcp/tests.rs::malformed_requests_reply_and_notifications_stay_silent`
- Verified-by: `test:components/server-runtime/src/server/capability_exposure/tests.rs::fixed_refusals_use_native_family_and_mode`

### req-md6j3y: Native-first defaults are not new capability grants

Default compensation is minimal: commands and subagents enabled for the
exact Antigravity remote lane, disabled elsewhere; Swarm, workflows,
code reads/extras and post-edit checks default off. A supported explicit
Service/session configuration can narrow or opt into the available
capabilities, never widen a hard runtime fence. Disabled capabilities are
absent in normal discovery and refused consistently at dispatch.
Run-mode selectors preserve Provider variants; colocated binding is native.
Do not turn a proposed shadow diagnostics setting or host rollout
exception into a general new default.

Source: `components/server-runtime/src/server/capability_exposure.rs`,
`src/config/schema.rs`.

- Verified-by: `test:components/server-runtime/src/server/capability_exposure/tests.rs::default_matrix_matches_exact_provider_and_run_mode`
- Verified-by: `test:components/server-runtime/src/server/capability_exposure/tests.rs::commands_cannot_widen_beyond_antigravity_remote`
- Verified-by: `test:components/server-runtime/src/server/capability_exposure/tests.rs::hard_invariants_override_all_four_creation_switches_only`

### req-v2p701: Bind independent revisioned resources to Agents

Add skills, mcp_servers and policy_profiles with immutable rows keyed by
(owner_user_id, id, revision), versioned payload, digest and archival state
on the latest revision. Allocate IDs through model::short_id. Append through
expected-head comparison. Add agent_skills, agent_mcp_servers and
agent_policy_profiles with owner, agent_id, agent_revision, resource ID,
resource revision and optional narrowing constraints. Use same-owner foreign
keys to agent_revisions and the respective registry. Allow each resource ID
once per Agent revision and reuse across Agents. Adopt a complete binding
set in the transaction appending the Agent revision. Forbid destructive
deletion of referenced history. Archive blocks new selection. Ship additive
PostgreSQL and SQLite migrations and `components/store/src/store/copy.rs`
parity, including old snapshots with absent fields.

Skills declare compatible Runtimes, optional Agent allowlist and required
capabilities. Require all constraints. Expose metadata, summary/triggers and
explicit content loads separately under req-g10009. A Skill never grants
its requirements. MCP Servers declare supported transport, placement and
tool allowlist. Bind stdio only on an explicitly supported Runtime or
Workspace Machine and remote HTTP only at an authorized endpoint. Reject
unsupported pairs, missing grants and unreachable required bindings before
launch. Keep secret references and material out of Cards, logs and digests
visible to callers. Preserve explicit binding epoch and delivery validation
under req-g1000a. A registry row alone cannot start a server.

- Verified-by: manual:Copy PostgreSQL to SQLite with shared rows and pinned old revisions. Reject cross-owner links, incompatible Skills, placement mismatches and revoked grants.

### req-v2p702: Resolve authority by monotonic intersection

Define `EffectivePolicy::resolve` as a deterministic, side-effect-free operation
over typed, revisioned inputs returning a decision and bounded reason codes.
Intersect global gates, Vendor and Identity floors, Credential restrictions,
applicable grant, both Machine floors and capabilities, Runtime capabilities,
User ceiling, all Policy Profiles, Agent bindings, Route, Workspace, parent
lineage, trigger or caller grant and session or call overrides. Today's owner
has an unrestricted User ceiling only. Require all mandatory inputs and
reject unknown or contradictory policy. An absent optional overlay contributes
no restriction. An explicit empty allowlist denies all.

Intersect allowed actions, tools, MCP methods, MCP signed `Binding.sources`
allowlists, targets and placements, preserving empty-source-list denial. Union
denials and required approvals. Take the lowest compatible spend, concurrency
and delegation limits. Require a sandbox satisfying every restriction or deny.
A caller may narrow only. Reject attempted escalation under req-g10008.
Use the same resolver for preview and admission. Enforce again at dispatch,
relay delivery (including Machine MCP source forwarding), continuation and
resume against the frozen maximum and current mandatory restrictions. A later
relaxation cannot expand a session.

- Verified-by: manual:Run generated property tests replacing each input (including MCP source allowlists) by a subset and assert no added action, source, larger limit, weaker sandbox or lost approval. Check permutation, idempotence, empty sets, missing floors, conflicting constraints and rollback parity.

### req-v2p703: Pin the admitted policy in the session binding

Persist the required policy schema version with the authoritative session
creation intent before creating `session_agents`, and mark post-cutover rows
pending until binding, nullable `policy_digest` and `policy_snapshot` commit
together before dispatch. Hash versioned RFC 8785 canonical JSON
with SHA-256 over the resolved maximum (including MCP `sources`), sorted
resource IDs and revisions, binding epochs, placement, input revisions and
permitted secret-free constraints. Bind to owner, session incarnation,
agent_no and Agent revision. Use identical encoding on both stores. Keep
recovery independent of mutable heads. Refuse startup reconciliation,
reactivation or recovery of any post-cutover session whose required snapshot
is pending, missing, corrupt or mismatched without falling back to legacy
admission. Leave every pre-cutover row untouched on its existing enforcement
path. Preserve live configuration within the maximum and honor revocations
immediately. Never restart workers, regenerate MCP plans or replace queued
work on adoption.

- Verified-by: manual:Compare deterministic hashes across stores and orderings, crash between session creation intent and binding, run startup reconciliation after row loss, corrupt one snapshot, revoke and restore a binding, and resume old and new sessions after Controller restart.
