# P7 Standalone Skills, MCP Servers and Policy Profiles

## Context

At dfa9616ce, AgentRevision in `components/store/src/store/reader_floor.rs`
contains tools, mcp_bindings, skills, budgets and concurrency. Runtime policy
also depends on `components/server-runtime/src/server/agent_tools.rs` and
`components/store/src/store/preferences/skills.rs`. P5 (chg-9p9rhz) supplies
stable Agent references and narrowing Routes. Make configuration reusable
without transferring authority or changing a running worker.

## Options & Trade-offs

Inline copies preserve old reads but drift when reused. A mutable shared
profile makes every edit retroactive and obscures admission history. Choose
independent revisioned registries with explicit adoption. Owners pay one
preview and revision update to roll changes out to selected Agents.

## Decision & Invariants

Keep definition storage in Store, pure resolution in a shared Rust contract,
admission and enforcement in Controller and existing Machine boundaries.
Expose typed Card reads and scoped operations through existing Matrix
discovery, execution and receipts. Only a person can grant authority, bind
secrets or expand placement. Never give Agents an indirect path to widen
through registry edits. Multi-user grant issuance and new transports are
outside this change.

## Migration / Compatibility

Add readers and shadow resolution first. Index existing settings by owner,
source revision and canonical content digest. Generate private auto-profiles
for inline permissions and constraints, standalone Skill references for
catalog entries and MCP definitions for explicit bindings. Retain the
separate live Skill Config revision. Preserve absent versus empty, legacy
CallsPolicy.review, null resets, partial session overrides and unmigrated
review routing. Leave immutable perf and upgrade defaults read-only.
Compare effective decisions before enabling each owner. Skip stale source
revisions and retry idempotently. Quarantine unresolved references for repair
without enabling new admissions under a guessed policy.

Adapt AgentToolsEditor in `web/src/AgentToolsPanel.tsx` and the ReviewSkillConfigEditor
and DelegationSkillConfigEditor under web/src/integration/ to show source,
effective restrictions and affected Agents. Editing a private auto-profile
forks a revision. Editing a shared profile requires explicit adoption per
Agent. Dual-write the exact compatible legacy projection under the same CAS.
Reject incompatible legacy saves. Classify registries and bindings under req-v2c010. Keep secrets in S,
sovereign grants in C, and bounded selections in B with fresh Cardea
step-up for widening or incomparable changes. Class B rollback requires an old enforcer
that honors every restriction or refuses affected admissions. Block downgrade
when parity cannot be demonstrated. Never clear the restrictions to roll back.

## Delta

### ADDED req-v2p701: Bind independent revisioned resources to Agents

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

### ADDED req-v2p702: Resolve authority by monotonic intersection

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

### ADDED req-v2p703: Pin the admitted policy in the session binding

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

## Verification

Compare legacy and new decisions for owner, managed child, review and
Automation fixtures. Exercise stale editor and concurrent adoption conflicts.
Test rollback refusal with a restriction the prior reader cannot represent.
Confirm no authority change for active workers, keepers or credential generations.
