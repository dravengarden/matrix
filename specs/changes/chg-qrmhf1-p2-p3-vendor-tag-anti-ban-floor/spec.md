# P2–P3 Vendor and Tag Anti-Ban Floor

## Context

High risk. This changes account admission, credential residency, browser access
and the authority of Machine processes. Require explicit approval before any
implementation, separate Columbus integration and a P3 maintenance window.
Follow P1 and the chg-x6anpd audit at 710dc3faf. G1 is optional manifest
network policy, G2 is editable Device custody for one ID and G3 is a literal
Controller list. A live read-only OVH audit on 2026-12-14 confirmed G1 in
production: OVH (`vps-b5bef6a4`) carries a global IPv6 default route
(`2604:2dc0:202:300::1`), running `claude-code` workers lacked
`RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK` (unlike `antigravity`
workers), and active IPv6 HTTPS sockets to Cloudflare edge (`:443`) were
present. Adding `"network": "ipv4_only_v1"` to `plugins/claude-code/provider.json`
is an immediate pre-P3 mitigation; P3 makes process confinement mandatory even
when a manifest omits it. The invariant concerns Matrix-controlled requests and
credential delivery. Upstream account decisions remain outside Matrix.

## Options & Trade-offs

An enlarged list still depends on package names. Editable tags would let the
caller grant itself placement. A Controller-only rule cannot constrain a local
process. Use two independent host-owned policies, signed Backend metadata and
verified process controls. Accept temporary refusal on stale or incomplete
evidence. Preserve the old exact pin through rollback and defer consolidation.

## Decision & Invariants

### P2 Controller and infrastructure

Columbus `machines/<id>/machine.ts` generates NixOS root-owned immutable
`/etc/matrix/placement.toml`. Read through the host launch argument
`--placement-policy /etc/matrix/placement.toml` (alias `--placement-floor`).
An old binary must reject that argument. Validate file and parent ownership,
immutable store targets and absence of untrusted writes. No DB, UI, MCP,
Service or Device config override. This is host wiring. Expose only redacted
effective readiness and reason codes to authorized readers.

```toml
version = 1
[machines."<ovh-enrollment-sha256>"]
trusted_tags = ["egress-ovh", "ipv4-static", "antigravity-runtime"]
ipv4_egress = "40.160.141.233"
floor_file_digest = "<ovh-floor-sha256>"

[machines."<hawk-enrollment-sha256>"]
trusted_tags = ["antigravity-runtime"]
floor_file_digest = "<hawk-floor-sha256>"

[machines."<falcon-enrollment-sha256>"]
trusted_tags = ["antigravity-runtime"]
floor_file_digest = "<falcon-floor-sha256>"

[vendor.anthropic]
require_all = ["egress-ovh", "ipv4-static"]
require_network = "ipv4_only_v1"
exactly_one_machine = true

[vendor.google.runtime.antigravity]
require_all = ["antigravity-runtime"]
require_network = "ipv4_only_v1"
exactly_one_machine = false
```

Use lowercase 64-hex SHA-256 digests. Hash the decoded public key blob for
the authenticated enrollment and the exact local floor file bytes for
`floor_file_digest`. Hostname, display ID, self-reported tags and scheduler
hints cannot satisfy either check. Rotation requires explicit infrastructure
replacement and fresh evidence. Reject unknown versions, fields, tags,
duplicates, wildcards, regexes and empty selectors.

Count the entire inventory including offline entries. Exactly one enrollment
may carry `egress-ovh`. It must match the original OVH pin, carry `ipv4-static`
and satisfy the Anthropic rule. Require both tags, `exactly_one_machine = true`
and `ipv4_only_v1` for Anthropic on every Runtime. Only Google Antigravity
may set `exactly_one_machine = false`. Require at least one match in that
mode and exactly one when true. Require the explicit `antigravity-runtime`
tag for the multi-host set, and keep legacy single-OVH selectors valid only
in single-machine mode. Preserve the independent legacy Antigravity pins
for each authorized Runtime Machine. Require `ipv4_only_v1` in both modes.

Require a valid non-special `ipv4_egress` on every `ipv4-static` enrollment
and whenever a rule requires that tag. Match every configured address
exactly against the signed observation. Hawk and Falcon may omit the
Antigravity address pin because Stormbird routes their traffic through OVH
while the witness observes a local LAN address. Still require a valid observed
IPv4 address, authorized enrollment, exact floor digest, fresh signed
challenge response and verified confinement. Reject weaker rules. Invalid
configuration inhibits affected admission immediately, never a permissive
fallback. On unreadable global policy deny all vendor effects until repaired.

Resolve an immutable context from the installed signed generation, validated
Backend, exact Credential schema and custody, bound Identity, operation and
authenticated runtime connection. Translate legacy claude-code,
claude-code.anthropic and claude-code.anthropic.subscription to the Anthropic
Backend, and matrix-pi-anthropic to Pi with Anthropic API access. Resolve
claude-deepseek separately by signed integration. Never infer Vendor from a
model, name prefix or caller string. Missing, contradictory or ambiguous
evidence denies. Operations without a Credential use a closed signed operation
mapping or retained Browser family evidence. Intersect all implicated Floors.

In `src/project_placement.rs` implement PlacementFloor. Validate before candidate
selection and again under current authority immediately before dispatch,
credential materialization and reuse. Invalidate pending eligibility on
registry, connection, release, policy or enrollment change.

- Guard A preserves PINNED_VENDOR_PROVIDERS and exact host restrictions,
  including fail-closed missing pins and existing alias handling. Require the
  unique original OVH pin for legacy Anthropic IDs. Map registered successors
  to their legacy guard. A new floor Backend with no approved guard mapping
  is ineligible until covered. Ordinary providers retain existing restrictions.
- Guard B independently checks canonical Vendor minimum, trusted enrollment,
  all required tags, verified capability and current egress facts. Check the
  runtime Machine even in Split placement. Workspace and parent preferences
  cannot confer eligibility.
- Require **Guard A AND Guard B** in allows_vendor_request, runtime admission,
  credential_delivery_allowed and credential_apply_allowed. Keep protocol,
  account, generation, browser and caller checks conjunctive. Apply before
  literal-ID shortcuts. Neither allow result overrides any denial.
- Compile FORBIDDEN_SCHEMA_RUNTIME = {(pi, anthropic.*oauth*)} in Controller
  and Machine. The notation denotes the entire typed Anthropic OAuth family,
  including legacy subscription aliases and future versions, never a configurable
  pattern. Pi accepts only explicitly supported Anthropic API key schemas.
  Reject unknown schemas before saving, resolving, projecting or launching.
- Emit typed refusal signals for missing policy, pin mismatch, invalid evidence,
  forbidden schema and failed confinement. Count A/B outcomes by bounded
  operation, Vendor and reason, including A-only and B-only refusals. No
  identifiers or secrets in labels. A logging failure cannot grant admission.

### P3 Machine authority and process boundary

Generate a separate root-owned `/etc/matrix/machine-floor.toml` with the same
ownership and closed parsing rules, schema version, local enrollment digest,
deny_vendors and required network policy. Hawk and Falcon must have
`deny_vendors=["anthropic"]`. Only the exact authorized OVH key may have an
Anthropic allow entry, with static IPv4 and ipv4_only_v1 mandatory. Deny wins.
Pass `--machine-floor /etc/matrix/machine-floor.toml`. Require a local
`[vendor.google]` entry with `require_network = "ipv4_only_v1"` for direct-native
Antigravity. Pin the static address for both vendors on OVH. Require exact
agreement with the local witness for every supplied pin. Only Google on a
non-static host may omit its pin. Missing, unreadable, stale, mismatched or
unknown local policy denies floor work.

OVH:

```toml
version = 1
enrollment_key_sha256 = "<ovh-enrollment-sha256>"
deny_vendors = []

[vendor.anthropic]
ipv4_egress = "40.160.141.233"
require_network = "ipv4_only_v1"

[vendor.google]
ipv4_egress = "40.160.141.233"
require_network = "ipv4_only_v1"
```

Hawk and Falcon each use their own enrollment digest:

```toml
version = 1
enrollment_key_sha256 = "<local-enrollment-sha256>"
deny_vendors = ["anthropic"]

[vendor.google]
require_network = "ipv4_only_v1"
```

Validate locally from installed generation and operation context even if a
Controller sends a positive decision. Require the host floor AND existing
auth.pinned_custody_allowed wherever that Device predicate applies. An allowlist
edit never overrides the host. Do not extend portable replication to native
Credentials. Preserve generation fences and local wipe semantics.

Keep `MachineHello` (`components/wire/src/machine_protocol/account_admission.rs`)
byte-identical so the retained-worker compatibility boundary enforced by
`flake.nix` (`cowboy-retained-worker-interface`) stays green without forcing a
worker-generation bump. Report `egress_facts` via a **resident-only post-hello
message** negotiated strictly outside the retained-worker boundary, containing
`ipv4_egress`, `global_ipv6_route`, `floor_file_digest`, enforcement capability,
boot ID, connection challenge and observation time. Bind evidence to the
authenticated enrollment and current connection with a signed challenge
response. Treat `egress_facts` strictly as a **unidirectional fail-closed
narrowing signal**: it can never grant `egress-ovh` eligibility (eligibility
comes exclusively from NixOS root-owned `/etc/matrix/placement.toml`), and OVH
is a runtime-only host with zero direct-native user workspaces. Verify every configured
address pin and the mandatory digest from infrastructure, effective `ipv4_only_v1` confinement
probe (global IPv6 route presence on OVH is tolerated only when verified
process-level `RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK` is enforced
and attested, or when IPv6 route remediation is verified), and freshness. Treat
unknown as failure. Refresh every 30 seconds and expire after 90 seconds on
Controller monotonic time. Invalidate immediately on disconnect, route, boot or
policy change. Refuse stale challenges and replay. A resident without post-hello
evidence remains usable for unrelated work, but cannot authorize any floor
operation after enforcement activates. Never include raw network facts on Cards.

Force `ipv4_only_v1` (`RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK`)
before any floor process receives credentials or can connect, even if the signed
manifest omits `network`. Intersect stricter declared policy. Because
`RestrictAddressFamilies` is a kernel-enforced unit restriction applied at
launch, every P3-launched worker, helper, and browser retains IPv4-only
confinement for its entire process lifetime — surviving resident restarts,
Controller disconnects, and host route drift without relying on runtime
revocation. Require verified containment before releasing execution; refuse
unsupported platforms, unverifiable host exceptions, proxy bypasses and
unconfined reuse. Never retry unwrapped. A positive attestation cannot
substitute for the process check. Keep credentials and vendor clients off a
Split workspace. Pre-P3 `claude-code` workers launched without
`RestrictAddressFamilies` must be inventoried and cycled at safe idle boundaries
during the OVH cutover rather than left running unconfined indefinitely.

### Coverage contract

Apply these checks at every boundary in the P0 source audit, including direct
launch, prompt delivery, recovery, switch, fork, duplicate, managed review and
continuation, delegated and native children, scheduled runs, retries, login,
refresh, projected homes, usage and both reset starts, eval dispatch, browser
launch, adoption, attach, navigation and reuse, and network logout. Preserve
`chg-b11y68` family pins even for retained or revoked memberships, and enforce
its destination guard on non-OVH Machines. On OVH, require verified
`ipv4_only_v1` confinement on **every** browser permitted to reach Anthropic
destinations — including standalone browsers (`standalone_browsers/lifecycle.rs`)
and unrelated-account browsers — or apply the Anthropic destination block to any
unconfined browser, and enforce the same check on existing-instance reuse.
Unknown retained families deny. Local stop, hibernate, credential-free wipe and
tombstone reconciliation must remain possible without vendor connectivity. A
network revocation stays pending until admitted and confirmed. Never report
local deletion as remote logout.

## Migration / Compatibility

1. Immediately add `"network": "ipv4_only_v1"` to
   `plugins/claude-code/provider.json` so all new `claude-code` workers inherit
   `RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK` even before P3 ships.
2. Inventory legacy pins, enrollment keys, approved static address, actual
   routes, process enforcement, live workers (specifically flagging any pre-P3
   unconfined `claude-code` workers) and credentials under separate
   authorization. Require `chg-x6anpd` continuity checks. Resolve
   incompatibilities before cutover.
3. Stage Columbus files and P2 readers before P3 post-hello writers. Enforce both
   guards for new work. Before the final pre-cutover inventory and OVH
   activation (and before any rollback), engage a **durable admission freeze /
   Machine drain barrier** that blocks new launches, queued prompts, scheduled
   runs, credential refreshes, and usage probes for floor vendors until fresh P3
   post-hello evidence is verified; drain outstanding effects and cycle pre-P3
   unconfined `claude-code` workers at safe idle boundaries. Do not use shadow
   admission or mutate existing snapshots.
4. Upgrade retained-worker resident hosts only in the approved P3 window,
   Hawk and Falcon first, then OVH (`MachineHello` unchanged, keeping
   `cowboy-retained-worker-interface` compatible). Verify negative custody,
   post-hello freshness, process containment (including standalone browsers on
   OVH), health, Machine presence, worker digests, keeper and conversation
   continuity after each, then lift the admission freeze. Preserve installed
   deletion capability. No Pi consolidation before enforcement.
5. Class B rollback keeps both policies and legacy pins and requires the same
   durable admission freeze before reverting. Roll P3 back only with P2
   rejecting absent evidence. A P2 predecessor retaining only Guard A may serve
   unrelated work only with floor effects independently disabled. Otherwise
   refuse downgrade. Never remove required launch arguments for compatibility.
   Keep both guards through P10. P11 requires approved downgrade barrier, zero
   unresolved divergence and permanent legacy subset coverage.

## Delta

### ADDED req-v2f001: Vendor eligibility is an intersection

In `specs/architecture/platform-topology.md`, require legacy pin AND canonical
Vendor PlacementFloor AND independent Machine policy AND verified IPv4-only
process confinement for Anthropic. Require exact OVH enrollment, all trusted
tags and fresh connection-bound egress_facts. Keep Anthropic exclusive to
the unique static OVH enrollment. Permit direct-native Antigravity on the
explicitly tagged host set with legacy pins, independent local Google policy,
exact enrollment and floor digest, fresh signed evidence and verified IPv4-only
confinement. Only non-static Antigravity hosts may omit an address pin.
Forbid Pi with Anthropic OAuth.
All new vendor effects and credential projections fail closed on missing
evidence. Preserve stricter rules, narrowing cleanup and active bindings.

- Verified-by: manual:Require the P2 and P3 negative matrix and signed deployment evidence before enabling floor work

## Verification

Verify Antigravity on OVH, Hawk and Falcon with signed static and LAN
observations. Refuse unauthorized keys, missing Google rules, wrong digests,
missing confinement, empty selectors and stale proofs. Reject duplicate OVH
tags, multi-host Anthropic, missing static pins and changed pinned addresses.
Verify Anthropic denial on Hawk and Falcon even with valid Google evidence.

Extend anthropic_never_leaves_floor without removing legacy assertions. Flip G3
at P2 for aliases and synthetic Backend. Flip G2 and G1 at P3 using permissive
Device values and missing manifest policy. Exercise all four A/B combinations
and every audited path on OVH, Hawk, Falcon, local and unknown enrollment.
Assert no process, materialization or request on refusal. Include wrong key with
same name, copied hints, duplicate tag matches, key rotation, lost hello,
stale or replayed facts, digest drift, IPv6 route, disabled enforcement, child
escape, reused browser, stale generation, incompatible schemas, split runtime,
upgrade and rollback. Verify permitted API-only Pi, Claude on valid OVH,
unrelated DeepSeek, Antigravity and offline wipe controls. Use isolated fixtures,
no upstream traffic. Run check-compact and test-postgres, validate signal
registry and no ratchet reductions, then require independent authorized host
receipts. P0 supplies no such receipts.
