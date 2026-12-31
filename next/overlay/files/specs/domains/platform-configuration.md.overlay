---
description: Read before adding a Service or Device setting, changing config discovery, reload behavior or typed configuration writes.
---

# Platform configuration

### req-4p2k7d: One schema per enforcing process

Service and Device each own one independent TOML document (schema 1).
Identity, wiring and secrets remain CLI/environment inputs; user-edited
runtime state belongs to its durable application owner, not a parallel
behavioral environment variable.

- Under the Service data directory or Machine state directory, prefer
  `config/matrix-service.toml` or `config/matrix-device.toml`, with legacy
  Cowboy filenames retained for compatibility.
- Each schema declaration supplies the kind, bounds, default, reload class
  and description. Typed keys, CLI schema/explain output and checked-in
  examples derive from the same declarations.
- Missing files yield defaults. Invalid schema, syntax, names, bounds or
  units produce diagnostics instead of silently accepting the candidate.

Source: `components/config/src/lib.rs`, `components/config/src/schema.rs`, `src/config/compat.rs`.

- Verified-by: `test:components/config/src/tests.rs::every_typed_key_matches_a_declared_field_of_its_kind`
- Verified-by: `test:components/config/src/tests.rs::checked_in_examples_match_the_schema`
- Verified-by: `test:components/config/src/tests.rs::missing_file_yields_defaults_and_valid_values_override_them`
- Verified-by: `test:components/config/src/tests.rs::ranges_units_schema_and_syntax_are_enforced`

### req-4p2k7e: Validated reload and serialized writes

A running process applies only valid live-class changes; restart-class
values stay effective at their startup values until restart.

- Poll interval is five seconds. Validate a candidate with
  `cowboy config check` before installation; preserve the previous valid
  document and bounded history.
- Typed agent patches compare the observed persisted revision, serialize
  competing writers and recheck original authority after waiting.
- New settings expose scoped discovery/control through the existing typed
  API, or document a concrete exception; a writable policy is not implied
  by its discoverability.

Source: `components/config/src/handle.rs`, `components/config/src/cli.rs`.

- Verified-by: `test:components/config/src/tests.rs::reload_applies_live_fields_and_holds_restart_fields`
- Verified-by: `test:components/config/src/tests.rs::install_validates_keeps_history_and_rejects_unsafe_files`
- Verified-by: `test:components/config/src/tests.rs::agent_patch_compares_persisted_revision_and_serializes_competing_writers`
- Verified-by: `test:components/config/src/tests.rs::patch_rechecks_original_authority_after_waiting_for_the_shared_writer`

### req-cf3w93: Service admission and browser settings require a person

Reject an agent patch containing
`accounts.antigravity_admitted`, `accounts.antigravity_orchestrator_grants`,
`accounts.machine_browser`, any `accounts.native_claude_*` or
`browsers.standalone` with `owner_only_preference` as a unit, including
null resets and apparent reductions. Preserve typed narrowing Account
actions, other keys' independent restrictions, discovery, host edits and
authorized human writes. At both MCP admission and direct Service dispatch
refuse all agent writes to `accounts.native_claude_*`, any Service projection
of `RuntimeRestrictions` and every setting able to move an Anthropic
subscription identity off the host-pinned Machine. The host restriction
itself remains outside the Service schema. Protected HTTP handlers
independently refuse non-person writes. A missing pin authorizes no use.

| Decision 0 test row | Assertion |
| --- | --- |
| Owner-principal Agent, direct dispatch and HTTP bypass attempts | Both Service gates reject placement changes independently. HTTP refuses corresponding Account writes. With the pin present only its Machine remains eligible, and with it absent none becomes eligible. |

- Verified-by: `test:components/server-agent-api/src/server/agent_api/control_tests.rs::claude_placement_writes_refused_at_both_layers`
- Verified-by: `test:components/server-accounts/src/server/routes.rs::claude_pin_survives_direct_http_writes`
- Verified-by: `test:components/config/src/tests.rs::patch_rechecks_original_authority_after_waiting_for_the_shared_writer`
- Verified-by: `test:components/server-agent-api/src/server/agent_api/control_tests.rs::service_person_key_matrix`

### req-v2c010: Classify every configuration and resource surface

One Rust `ConfigSurface` registry must cover every domain resource and field,
table, setting and prefix. Each entry records stable key, type, owner and sole
writer, bucket (B Blueprint+Card, C Card-only, H Host Infrastructure Floor,
S Secret/Custody, X Excluded/Analytical-only), authority, visibility scope
(public to authorized callers, owner, operator or secret), activation (live,
restart, next_execution or staged_machine), and Card kind/facet/path or explicit
unavailable reason. S and X have no general mapping. Deny unknowns at runtime
including discovery, export and mutation. Never infer write permission from B.

For portable fields classify neutral only if access, spend and placement
cannot expand. Allow authorized Agent proposal and apply. Bounded B selects
within Host Floor intersected with Account Grant and user ceiling. Permit
authorized narrowing. Compare resolved before/after sets and limits including
defaults and dependencies. Require a Human with fresh Cardea step-up bound to
owner, plan digest and expiry for widening or incomparable changes within
those bounds. Refuse unknown effects or exceeding any bound. Sovereign creates
or widens positive security, billing or host trust authority and belongs only
to C or H under its security/operator writer. Classify secret bytes separately.
Neither step-up nor Git can promote a sovereign field to B. Preserve stricter
owner restrictions in all classes.

Require four independent checks in `just check`, failing on omissions,
duplicates, stale entries or unmapped additions.

1. Compare Rust registry sets in both directions against SERVICE_FIELDS and
   DEVICE_FIELDS in `components/config/src/schema.rs`, enumerable scopes behind
   `preferences::defaults()` in `components/store/src/store/preferences.rs`
   including nested and empty-default schemas, constants and prefixes in
   `components/store/src/model/settings_keys.rs` and generated Card fields.
2. Parse PostgreSQL and SQLite migrations including quoted identifiers and
   IF NOT EXISTS. Require explicit classification for each CREATE TABLE and
   reconcile migrated schemas including renamed tables. Preserve applied SQL.
3. Generate and byte-check canonical and legacy example TOML from each schema
   including commented defaults, key coverage and units. Validate examples
   and enforce G1 parity.
4. Inventory Web localStorage access including persisted helpers and prefixes.
   Require durable ownership or disposable device-cache classification and
   reject unregistered dynamic access. Cache loss must leave authority intact.

- Verified-by: manual:Seed one omission per check and exercise mixed patches, reset widening, cross-owner restores and denied custody promotion

### req-v2c011: Mirror accepted Blueprints durably in portolan

The Controller Service must own hidden `--config-dir` under an independent
identity and filesystem boundary. Deny Agent and worker mounts, descriptors,
Git credentials and raw path access even under matching UID. Mode 0700 alone
is insufficient. Disable hooks, external filters and untrusted Git config.
Issue only isolated caller-filtered worktrees without upstream objects,
alternates, remotes or service metadata.

Serialize accepted changes per mirror. In one DB transaction compare expected
owner revisions, reauthorize, invoke owner writers and persist immutable audit
per mutation, monotonic revision, reproducible projection and durable outbox.
Use authenticated principal + Human/Agent caller + session and operation
provenance. Preserve each operation ID even when grouping the same actor.
Replay identical operation IDs from receipts and reject changed payloads.

Derive `flush_at = min(last_edit + 5m, first_pending_edit + 15m)` from durable
pending timestamps. Flush the prior range immediately on principal, caller or
Agent session change. Isolate privileged/step-up mutations with flushes before
and after. Never coalesce across these boundaries even during recovery.
Before `config.checkout`, `config.plan` or `config.apply` creates a worktree,
flush through the captured accepted revision under the same barrier and pin
that commit. Fail closed on lag. Recheck base at apply and return stale_base
on intervening edits. Never silently rebase.

Emit contiguous `Matrix-Revisions: <start>..<end>` and `Matrix-Actors: ...`
trailers with sanitized opaque attribution, including net-zero edit ranges.
On graceful SIGTERM close config admission, drain in-flight DB transactions,
capture final watermark, export through it and commit locally with core.fsync
covering objects and references and explicit file, ref and containing directory
fsync. Only then transactionally mark exported and enqueue remote delivery.
Stop within a 10s internal deadline inside systemd TimeoutStopSec including
drain. On expiry abort unfinished work without acknowledging uncertain ranges.
Remote git push is asynchronous, ordered and replayable, never blocks stop.
Advance push watermark only on confirmed delivery. Refuse divergent remote
history without force.

On startup take exclusive config-dir flock shared by all exporters. Remove
only proven exporter-owned stale *.lock files after verifying writer exit.
Match HEAD Matrix-Revisions against pending range, parent, expected tree and
audit attribution. Re-sync and acknowledge an exact committed range once,
then replay the suffix. On ENOSPC or timeout retain pending rows and report
lag. Quarantine mismatched history, ambiguous locks or unknown files without
overwriting them. Resume only after verified repair.

- Verified-by: manual:Inject crashes around ref publication, fsync and DB acknowledgement, actor switches, full disk, remote outage and SIGTERM during drain

### req-v2c012: Compile closed Blueprints before mutation

Require ten ordered gates for every candidate including imports and restores.
Return bounded location, code and repair hint on refusal. Never echo secrets.

1. Enumerate only registered kind layouts below a pinned root without following
   links. Reject symlinks, hard links, special files, traversal, aliases,
   missing siblings, orphans and unknown files. Slugs are lowercase ASCII
   alphanumeric segments joined by single hyphens, 1–64 bytes.
2. Bound the entire uncompressed candidate to 2 MiB, SKILL.md to 64 KiB,
   intent.md and instructions.md to 16 KiB each. Stop reading at overflow.
3. Require strict UTF-8, LF and NFC. Reject BOM, NUL, C0 except tab/LF,
   DEL and C1 controls. Never silently normalize approved bytes.
4. Parse structured metadata, policies and bindings as strict JSON only.
   Reject duplicate names, trailing input and nonfinite numbers.
5. Validate closed versioned JSON Schema 2020-12 with local schemas only,
   no unknown properties, path fields or authored content hashes. Match
   kind and identity to the directory. Use `<kind>/<slug>/<singular>.json`
   with registry-fixed names.
6. Allow native prose only in `skills/<slug>/{skill.json,SKILL.md}`,
   `automations/<slug>/{automation.json,intent.md}` and
   `overlays/<slug>/{overlay.json,instructions.md}`. Reject leading `---`
   after whitespace with a hint to move metadata to sibling JSON. Synthesize
   standard Agent Skills YAML frontmatter from validated metadata only when
   projecting SKILL.md to runtimes.
7. Lint all values and prose for secrets and unresolved placeholders. Reject
   findings before logging or mirroring.
8. Resolve owner-visible typed references and dependencies uniquely. Reject
   cycles, dangling links, session targets and closed batch writers.
9. Validate owner invariants and effective authority including indirect effects.
   Produce semantic impact for additions, edits and explicit deletions.
   Missing resources alone never imply deletion.
10. Compiler computes SHA-256 over each sibling's exact bytes and binds sorted
    identities, canonical JSON (RFC 8785), sibling digests, owner, base,
    dependencies, policy revisions and impact into a canonical plan digest.
    Markdown-only edits advance resource revision and require impact review.
    Recompile immutable inputs at apply, compare digest, revisions and current
    authorization, consume required step-up and commit atomically or refuse.

- Verified-by: manual:Run one negative fixture per gate plus prose-only replay, swapped siblings and concurrent policy change between plan and apply

### req-kymd01: Cardea protocol selection

In platform configuration, default to legacy. Only explicit Service startup
wiring selects v4. Validate the app X ID, kid, private Ed25519 key reference,
expected generations and epoch, exact registered HTTPS callback, subject,
account, identity and action audiences, the exact Cardea origin built into
the Controller, issuer under `/oauth2/v4` and disjoint ID, access and receipt JWKS pins.
Reject partial, ambiguous or mixed profiles and endpoint substitutions.
Keep key material and registration binding under host control. Expose no
remote writer for this trust configuration. Never contact v4 in legacy mode
or accept either profile's identities, assertions, tokens, grants, sessions
or approvals on the other profile's audiences.

- Verified-by: manual: Start with absent, legacy, valid v4, partial v4 and mixed settings and inspect route admission and captured destinations.
- Verified-by: `test:src/oidc/cardea_v4/tests.rs::cardea_v4_closed_startup_and_legacy_isolation`
