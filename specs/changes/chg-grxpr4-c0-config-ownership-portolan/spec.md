# C0 Config ownership and portolan Blueprints

## Context

P0 (chg-x6anpd) separates stable definitions, grants and effective execution.
C0 gives P4 one inventory for discovery and gives portable desired state a
reviewable history. It preserves req-4p2k7d, req-4p2k7e and req-cf3w93.
The identifiers ConfigSurface, portolan and config operations below are proposed.
Source observations refer to 7f2e42509.

## Options & Trade-offs

A writable fleet.git would compete with two enforcing processes and make
restores capable of altering placement. Keep their independent writers. A
synchronous push would make availability depend on the remote. Accept bounded
local mirror lag under healthy operation and expose watermarks under failure.
Markdown siblings keep normal prose diffs while a closed JSON document carries
all machine-readable decisions.

## Decision & Invariants

Treat this as high risk. A misclassified default can grant access or spend,
and acknowledging a lost commit can discard recoverable history. Check effective
authority on every path including resets, imports and restores. Git is never
an admission source. C0 adds no fleet.git, execution route or host rollout.

### Ownership and batch decisions

Use the following dispositions at field granularity. A resource containing
mixed fields exports only its explicitly portable projection. Import rejects
forbidden fields even if unchanged. Omission preserves nonportable state.

| Surface | Bucket and rule |
| --- | --- |
| Service `matrix-service.toml` (76 keys) and Device `matrix-device.toml` (44 keys) | C typed section facets for both documents. Service and Machine retain their respective validated revision writers, live/restart split and previous valid values. H controls appear only as safe C observations. |
| `cowboy.permissions`, `cowboy.admin.identities`, `cowboy.registration`, AccountGrant, User_ceiling and `agent_initiated_use` | C sovereign, access or Account writer only. Even apparent reductions must use the existing authorized action. |
| `accounts.native_claude_*`, `accounts.antigravity_admitted`, `accounts.antigravity_orchestrator_grants`, `accounts.machine_browser`, `browsers.standalone` | C sovereign, person-only Service gates at admission and dispatch, including resets. Treat equivalent admission controls identically. |
| `project-placement.json` including `remote_targets` and `agent_mode` | C sovereign, placement operator only. |
| Trusted Machine tags, credential custody policy and Device `auth.pinned_custody_allowed` | H sovereign under P3 (chg-qrmhf1). A permissive declaration cannot override host enforcement. Credential material itself is S. |
| Telemetry and analytical evidence | X, retain the dedicated scoped analytical reader. No Blueprint or general Card field by default. |

Batch 1 is the exhaustive B allowlist below, always intersected with existing
writer permissions. Use owner scope and live activation unless specified.

- Bounded `agents` definitions append `agent_revisions`. Bounded `routes` pin
  authorized revisions. Apply at next_execution without rebinding existing
  sessions or bypassing P0's P5 compatibility barrier. Preserve chg-79p4s4
  Credential isolation. No grant, credential bytes or mutable identity binding.
- Agent defaults `agent_tools`, `review_effort` and `turn_budget` are bounded,
  next_execution. Map to `agent_tools:`, `agent_review_effort:` and
  `agent_turn_budget:` respectively. Exclude session overrides.
- Register `skills.*` review, delegation, perf and upgrade at next_execution.
  Treat execution choices as bounded. Preserve person-only writes and immutable
  built-ins. At this baseline `components/store/src/store/preferences/skills.rs`
  exposes defaults beyond persisted groups. Reject edits to computed groups
  until their owner supplies a persistent revisioned writer.
- Neutral `about.*` display preferences and notification flags, bounded
  `context_rollover` and portable `doc_translation` defaults for next_execution,
  and bounded `trash.retention_days` through the retention writer. Require person
  confirmation for earlier deletion. Exclude Service Machine ordering.
- For `automation_notification_prefs` export only completed, needs_attention
  and failed for an owner-local opaque binding. Require an existing unique
  authorized endpoint association on apply. Never export endpoint hashes or
  subscription capabilities. `migrations/0107_automations.sql` has updated_at_ms,
  which alone cannot prevent lost updates. Require transactional revision CAS
  at the owning writer before enablement, including for settings and routes
  lacking an independent monotonic revision. No direct table patches.

Register Batch 2 folder defaults, skill bodies, automation definitions and
overlays and Batch 3 appearance and staged Machine project management now.
Keep their write gates closed pending separate changes. Host controls stay H
or C in every batch. Format validation does not open a writer.

## Migration / Compatibility

| Gap | Disposition and evidence |
| --- | --- |
| G1 | C0 regenerates both `config/matrix-{service,device}.example.toml` and `config/cowboy-{service,device}.example.toml` pairs. Canonical examples lack `browsers.default_machine`, `doc_translation.machine_order` and `browser.ipv4_per_unit` found in legacy examples. |
| G2 | Classify theme (`web/src/ui/themes/runtime.ts`), vim (`web/src/vimSetting.ts`) and reading-pad (`web/src/readingSettings.ts`) as durable local pending P4 follow-up/P8. Migrate to owner-scoped `appearance` only with authenticated owner choice and absent destination revision. Never copy across owners. |
| G3 | P5 translates legacy `provider` and `preset` from `components/store/src/session_folders/defaults.rs` to one visible `agent_id`. Refuse export on zero or ambiguous matches. |
| G4 | C0 keeps `diagnostics.signal_digest_triage_session` and `superagent.sessions` live-only C. The latter is inside the configuration preference (`components/store/src/superagent.rs`). Never restore ephemeral session_id references. |
| G5 | P3 owns the H custody floor above. Device declaration remains observable with effective restrictions differentiated. |
| G6 | P4 reads through `src/project_placement.rs` and `components/machine/src/machine_cli/projects.rs` for `project-placement.json` and Machine `projects.json`. Preserve both expected revisions. Later Machine apply uses staged_machine with durable operation ID, target revision, per-target receipt and reconciliation on reconnect. Report partial and unknown separately, inspect before retry, never promise cross-Machine ACID. |

Bootstrap from an authorized DB snapshot at one revision under the writer
barrier. Start capture before releasing it. Validate an existing mirror against
its recorded lineage or quarantine it. Roll back by closing Blueprint writes,
draining and retaining journal, audit and mirror. Keep owner APIs available
with capture intact. Require a fresh reconciled baseline after any downgrade
without capture. Never replay Git into a downgraded writer.

## Delta

### ADDED req-v2c010: Classify every configuration and resource surface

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
   DEVICE_FIELDS in `src/config/schema.rs`, enumerable scopes behind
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

### ADDED req-v2c011: Mirror accepted Blueprints durably in portolan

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

### ADDED req-v2c012: Compile closed Blueprints before mutation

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

## Verification

Before enabling C0 run the complete pinned check-compact and test-postgres
gates. Exercise SQLite and PostgreSQL rollback, deterministic reconstruction,
same-UID sandbox denial, five-minute idle and fifteen-minute continuous edits,
and repeated shutdown with a blocked remote. Require one audit row per
mutation, no lost or duplicated revisions and no raw repository access.
