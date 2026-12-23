# Migrate the Cowboy namespace to Matrix without interrupting sessions

## Context

One name spans build inputs, running processes, stored identities and external consumers.
An old worker can outlive several releases. A new spelling must resolve to the same
resource throughout its lifetime. This change authorizes work in stages. Wave 1 is
branch-only. Later stages require separate integrations and host maintenance decisions.

### Inventory at proposal time

[File and line index](files.tsv) assigns each affected file to the plan below.
[Counts and checkout revisions](totals.tsv) includes zero-hit projects and separate
stable and historical worktrees. The SHA-256 values binding these attachments are
`a5e5c22783a022953a63ef3ed7d5fd182d3173075b8c23982fb1ad3d6eca8eb7` and
`668d64e672dde153fb6688d839214bc6a308d18989d26deec6669d4e5316481c`, respectively.

Enumerate the union of cached and nonignored untracked files with
`git ls-files -z --cached --others --exclude-standard -- .` per checkout.
Read working bytes or symlink target text. Count ASCII case-insensitive
`cowboy` substrings including embedded and repeated occurrences, separately
in relative paths and bodies. Lines are one-based, deduplicated, with binary
marking NUL-containing files. Uppercase hits matching `[A-Z0-9_]*COWBOY_[A-Z0-9_]+`
are a subset and include constants. No values are collected. Exclude Git metadata,
ignored build state and this proposal. Split Columbus at projects/, including
parent-tracked projects under their own names. Count projects/cowboy → matrix
once via the Matrix tree and lasso/lattice via vasco. Omit duplicate stable
Matrix and projects/worktrees snapshots from the file index and migration totals.
Preserve historical worktree names and their Git metadata.

| Tree | Files | Path hits | Body hits | Uppercase hits |
| --- | ---: | ---: | ---: | ---: |
| matrix | 3626 | 186 | 67418 | 1682 |
| columbus | 265 | 37 | 17948 | 98 |
| argus | 3 | 0 | 9 | 0 |
| blackpearl | 1 | 0 | 1 | 0 |
| books | 155 | 9 | 994 | 0 |
| claude-deepseek | 7 | 0 | 40 | 4 |
| codex-deepseek | 7 | 0 | 33 | 2 |
| construct | 25 | 0 | 85 | 2 |
| fleet | 2 | 0 | 6 | 0 |
| garden | 2 | 0 | 11 | 0 |
| liveview | 14 | 0 | 44 | 0 |
| matrix-pi | 23 | 0 | 121 | 56 |
| raphael | 1 | 0 | 2 | 0 |
| overlay network | 171 | 3 | 1672 | 0 |
| storybook-addon-apple-device | 2 | 0 | 5 | 0 |
| storybook-review | 12 | 0 | 58 | 0 |
| ux-design | 3 | 0 | 8 | 0 |
| vasco | 1 | 0 | 1 | 0 |

Categories use the first matching path class. Documentation includes text and
specs, tests include fixtures, stories and snapshots, frozen includes SQL and
upstream patches, ops includes host trees and build tools, clients includes
Web, apps and plugins, code covers remaining source languages, config covers
other data and assets. A category describes the file, not permission to edit it.
Preserve signed inputs, receipts, historical records, upstream content, unrelated
uses of the word and applied migration bytes in every class. Regenerate derived
files through their owners. Matrix component registries alone contribute 28,936
hits. Columbus machines/flake.lock contributes 15,128.

## Options & Trade-offs

A single substitution would invalidate signatures, split locks, and strand
clients on old workers. Permanent dual writes leave two sources of authority.
Choose staged readers first, one authoritative value per resource, and temporary
aliases with explicit consumers and removal evidence. This costs mixed-version
testing and keeps some physical paths indefinitely.

## Decision & Invariants

- Preserve service identity, per-account roots, auth ownership, isolated provider
  homes, SSH routing, browser profiles, egress rules, sandbox policy and existing
  worker lifetimes. No login, credential transfer, duplicate process, identity
  re-enrollment or worker rotation as part of a spelling change.
- Keep one database, broker, gate lock namespace, resource budget, workspace and
  operation receipt per existing identity. Reject conflicting wire identities.
  Record fallback use by key and version only. Never log values or export an
  entire translated environment. Zion remains independent.
- Keep the exact retained source, executor digest, native runtime, writer capability
  and reader floor. Require `just retained-worker-interface-check` to report
  `compatible` at each Matrix step. Defer any incompatible edit until separately
  accepted worker maintenance. Never relax the check or refresh its pin to pass.
- Before each stage capture revisions, active generations, rollback pointers,
  workspace fingerprints and service health. Stop on divergence. Roll back the
  affected component to its recorded generation with dual readers intact.
  Leave all durable data and live workers in place.

## Migration / Compatibility

### Wave 1 — tooling, config and guidance

1. In W1+2 files change only environment plumbing, flake interfaces and user
   guidance. Leave concurrent agents, store policy, Web and worker code alone.
   Root ops/ and scripts/ are absent at this revision. Add the checker under ops/.
   Include actual producer/consumer pairs in tools/ when retiring private test keys.
2. Use the uppercase index for justfile and flake.nix. Replace each prefix with
   MATRIX_ including GATE_SLOTS, ADMISSION_WAIT_SECS, version checks, dev DB,
   plugin pack, deduplication, graph artifacts, relay, sandbox, native shell,
   build flags and test inputs/receipts. Keep gate defaults, zero-disable semantics
   and the existing shared flock path across worktrees. For a frozen consumer
   project only its explicitly required old key at its process boundary.
3. Extend src/config/compat.rs env_name and env_os for explicit pairs used by
   Clap and runtime readers. Maintain a central list with owner, consumer, direction
   and expiry for each temporary fallback. A present canonical value wins even
   when empty or invalid. Validate as before. Permit fallback only on absence.
   Test neither, either, both, invalid and empty values in isolated processes.
   Never broaden child inheritance or enable writer builds through runtime settings.
4. In flake.nix retain the seven existing Matrix release names, including
   matrix-controller-release and matrix-web-release. Mirror every cowboy and
   cowboy-* package and check under matrix and matrix-* with identical derivation
   paths. Include source slices, sandbox, adapters, relay, browsers, tests and
   host variants. Expose matrix-cli from the controller CLI and matrix-machine-worker
   from the ACP worker output with runnable canonical commands. Keep old attributes
   and the cowboy-workers input for pinned releases. Compare attribute lists,
   drvPaths and executable targets. Never substitute a full pool release for a host.
5. In src/agent_mcp.rs, src/agent_mcp/{problems,skills,discovery}.rs and CLI
   help use matrix_status, matrix_read, matrix_execute, matrix_receipt and matrix.
   Preserve req-g10001 alias validation, scoped discovery and receipt recovery.
   Test diagnostics and aliases independently.
6. Wire ops/check-cowboy-remnants into the static check lane. Compare sorted
   per-path, case-preserving identifier counts and filenames with a reviewed,
   categorized manifest of W2, W3 bridges, W4 consumers and immutable evidence.
   Include nonignored new files and symlinks. Pin inventory attachments by hash.
   Never allow directory-wide exceptions or automatic baseline growth. Fail on
   added names, swaps at equal total, duplicate occurrences and mixed case.
   Test clean, deletion and injected COWBOY_FAKE_TEST cases in isolated fixtures.

### Wave 2 — Matrix core after concurrent branches land

- Refresh W2 and residual W1+2 rows after integration. Rename Cargo.toml package,
  dependency, feature and binary references together across the workspace,
  cowboy → matrix and cowboy-* → matrix-*. Update Rust cowboy_* imports, modules,
  types and macro paths, build scripts, Cargo.lock, release selectors, generated
  registries and layering checks. Preserve historical registry identities.
- Introduce read aliases at components/wire, server routes, CLI, Machine, SDK,
  plugins and gateways before emitting new names. Map X-Cowboy-Session-Id and
  X-Cowboy-Cache-Protection to X-Matrix-Session-Id and X-Matrix-Cache-Protection,
  /cowboy-session/ to /matrix-session/ and cowboy-agent:// to matrix-agent://.
  Validate once after normalization. Reject ambiguous duplicates. Keep old
  output for unnegotiated peers through Wave 4. Preserve serialized schemas,
  signed package bytes, SDK resources and stored signal codes until all readers
  support aliases. Exercise old/new peers in both directions.
- Create matrix/sess-* branches for new work. Discover, resume, reclaim and
  protect both prefixes without moving existing refs or session roots.
- In web/src, components, plugins, apps/native-shell and apps/macos-installer
  rename symbols, package imports, resources and displayed commands together.
  Read old browser keys first when canonical keys are absent. Keep prior data
  through rollback, test offline reload and reconnect. Preserve signing IDs,
  keychain groups, deep links and update channels. Regenerate bindings and SDKs
  from source. Verify native upgrades with existing installations and old plugins.

### Wave 3 — Columbus file plan

Use each W3 row of files.tsv with the matching rule below. Update assertions,
examples and operational docs alongside their producers. Stage host changes in
an isolated Columbus checkout. Rehearse cold recovery without rebooting production.

| Plan suffix | Ordered change and acceptance |
| --- | --- |
| base | Update machines/flake.nix inputs and selectors, regenerate lock with unchanged worker revision, migrate both justfiles and machines/scripts/cowboy-candidate-activate.sh with a forwarding entry. Check cold bootstrap and existing profiles. |
| common | Update matrix-component module, workspace-health.jq and its tests for both owner spellings, matrix-worker-env, CI, DeepSeek services, Fleet, model gateway, TCP and shell tests. Switch scoped env writers only after readers ship. |
| activation | In machines/internal/activate, matrixrelease and modelgatewayrelease read both receipt schemas, paths and binary names first. Keep one transaction lock and owner. Exercise interrupted activation, rollback, startup admission and web recovery before changing writers. |
| workshop | In services/matrix/default.nix reconcile the installed workspaces.json and active revision with project-defs/matrix. Source already derives IDs from directory names. Replace advertised cowboy with matrix once, preserve old inbound lookup and compare sorted ID hash, discovery and resume. Keep projects/cowboy → matrix until mapped consumers drain. Switch adapter env, wrappers, runtime mounts, frontend probes, SQLite and service dependencies together. Keep one broker socket, one slice tree and one web asset target. Update routes, OIDC callbacks, backup policies and resource tests before retiring any alias. |
| scratch | Teach reclaim, dedupe, native Cargo and target discovery both prefixes. Protect all active roots, test dry-run exclusions and retain the same gate locks. |
| design | Update open-design/default.nix, agent and GC scripts, sync skill and tests. Map OD_COWBOY_SLOTS to OD_MATRIX_SLOTS and similarly LOCK_DIR, PROJECTS_ROOT, RUNTIME and TARGET. Share lock directory and capacity across wrappers. |
| rollback | services/matrix/postgres.nix describes retired PostgreSQL. Keep it disabled. If rollback support is retained, alias postgresql-cowboy and cowboy-postgres-backup service/timer to canonical names with one scheduler. Preserve user, role, socket, data and backups. Test restoration offline and columbus-agent isolation probes. Never start a second database. |
| attic | Update nixos configuration, flake, critical-resources, mirror and health observer. Keep existing socket alias and state identity. Verify Machine presence, workspace mapping and shared limits before changing another host. |
| studio | Update matrix/{matrix-workspaces,workspaces}.json for both workshop and attic mapped IDs and sources, keep old lookup. Stage admission drop-ins, maintenance and retention readers before writers. Rehearse AppArmor profiles, browser and Claude policy in guests. Leave active Claude and Antigravity workers, profiles, network and auth untouched. Defer any change requiring replacement to separate maintenance after drain. |
| scripts | Update check-machines-nix and check-machines-outputs with dual checks, then docs-preview and storybook-preview with their tests. |
| routes | Migrate matrix-web resource.ts and service/DNS docs with both origins valid. Check routing, callback, TLS and cache behavior before withdrawing old DNS. |

Keep `$HOME/.local/state/cowboy-machine` and provider-auth physically in
place. Verify any existing matrix-machine alias resolves to the same device,
inode, owner, permissions and mount in every namespace. If absent, stage only
a canonical alias to that existing root after sandbox testing. If distinct
roots exist stop and reconcile ownership separately. Never move, copy, unlink
or merge live roots. Keep /tmp/codex-daemon-<uid> a real private directory.
Verify one active unit per role, component receipts, /healthz, /version, SPA
headers, Machine presence, old session continuity and new workspace selection.
Restore prior wrappers and mappings on mismatch.

### Wave 4 — downstream readers and removal

Use W4 paths in the index. Run each project's own tests before switching its
writers. Keep old protocol emission for each unupgraded destination.

- matrix-pi ACP adapter and fixtures migrate execution descriptors, managed
  settings, MCP command, session metadata, target context and env together.
- claude-deepseek and codex-deepseek gateway cache protection, server, session
  path or lineage and usage tests accept both header families and paths.
  Verify unchanged cache lineage and per-provider isolation before switching senders.
- Fleet control and Argus telemetry normalize old component IDs and units without
  double counting. Update Raphael's repo plan. In the overlay network update control apps,
  config, profile and operational scripts, retaining old routing during rollout.
- Construct and storybook-review update CLI, Tauri, reviewConfig, packaging,
  fixtures and acceptance tools. Include addon options, UX schema, Liveview HTTP,
  Web and OTA references, Garden translations and Vasco conventions tests.
  Classify Books and Blackpearl prose manually. Preserve quotations and evidence.
- Require receipts from every host, retained and rollback generation, gateway,
  provider and active session cohort proving canonical operation and no legacy
  dependency through a full rollback window. Drop legacy env projections,
  flake aliases, forwarding commands and project symlink only after this proof.
  Retain durable identity readers and required MCP aliases until their contracts
  explicitly change. Reduce the manifest after each removal.

## Delta

### ADDED req-j7x8w2: Matrix namespace compatibility during component upgrades

Matrix tooling and releases must select canonical names first and enumerate
temporary legacy consumers. Mixed generations must resolve a single identity
for every worker, account, workspace, operation and storage root. A namespace
change must preserve the retained-worker interface and prohibit new untracked
legacy identifiers. Retire each bridge only with evidence covering rollback.

- Verified-by: `check:retained-worker-interface-check`
- Verified-by: `manual:Compare flake aliases and run the namespace ratchet with a synthetic legacy variable`

## Verification

From the pinned shell run cargo fmt --all -- --check, focused just test-rust-filter
cases for config, CLI and MCP, ops/check-cowboy-remnants and its negative smoke,
just retained-worker-interface-check, vasco spec check-diff origin/main..HEAD
and just check-compact. Repeat on the integrated default branch revision.
Record each stage's source and target revisions, mixed-version results and
rollback exercise before advancing. A source scan alone cannot attest live state.
