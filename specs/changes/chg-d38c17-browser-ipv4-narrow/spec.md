# Keep Antigravity and shared browsers IPv4-only while allowing dual-stack browsing

## Goal

Allow ordinary account and standalone browsers on OVH to use IPv6 while
keeping Antigravity and every shared profile IPv4-only. The owner reported
on 2026-12-12 that OVH received a redirect to google.com.hk over IPv6 and
HTTP 200 over IPv4. Earlier runtime evidence is in
`docs/antigravity-provider-plan.md` under “Phase 1 progress — OVH”.

The change covers browser placement, opening, reuse and viewer access.
Antigravity agent execution, native login/logout and collection keep their
existing IPv4 confinement. No change to host networking, AppArmor rules,
worker generation, credentials, profile keys, storage or membership.
Approval covers Matrix implementation and tests only. Production rollout
and the Columbus documentation change are separate work.

## Decision

| Browser on a Device using per-unit selection | Open.network | Sealed AppArmor profile |
| --- | --- | --- |
| Own Antigravity or another Provider declaring `ipv4_only_v1` | `ipv4_only_v1` | `cowboy-browser-sealed-ipv4` |
| Every shared browser, regardless of past or present members | `ipv4_only_v1` | `cowboy-browser-sealed-ipv4` |
| Other own accounts, including Claude, Codex, Grok and DeepSeek with ordinary manifests | absent | `cowboy-browser-sealed` |
| Standalone | absent | `cowboy-browser-sealed` |

Dual-stack permits both address families subject to the existing sandbox
and host connectivity. A share can retain Google cookies across membership
changes. Making the share itself the deciding factor avoids a race on join
and any need to inspect cookies or persist a history flag. Even Claude-only
shares will need a capable Machine. Existing placements keep their profiles
and keys. If unsupported it cannot be driven or reopened
until the Machine qualifies. Never move or reset it automatically.

### Device and wire compatibility

Keep both keys in the restart class of the schema 1 Device document.
Add boolean `browser.ipv4_per_unit` with default `false`. Resolve once
at startup in `components/machine/src/machine_browser/{settings,manager}.rs`.

| ipv4_only | ipv4_per_unit | Behavior |
| --- | --- | --- |
| true | either | Existing force-all override wins, including survivor checks and the existing `Capability.network` guarantee |
| false or omitted | false or omitted | Legacy behavior, no advertised IPv4 guarantee |
| false or omitted | true | Check the ordinary sealed profile for base availability and separately check the IPv4 profile for restricted opens |

The updated Controller refuses restricted opens on legacy Machines without
a positive guarantee, even if they understand protocol 48. Ordinary opens
remain available. Keep the legacy force-all wire shape and never overload
`Capability.network` to mean support. Add the following to
`components/wire/src/machine_protocol/machine_browser.rs`.

- Optional `Capability.supports_ipv4_only` reports per-unit support only
  when the runtime is available and the extra enforced profile passes the
  host checks. False or absent supplies no evidence. Losing only that
  profile withdraws support while keeping ordinary browsing available.
- Optional `StateEvent.network` reports the actual verified policy of the
  instance on per-unit Machines, including adopted units. Omission cannot
  prove IPv4. Keep the existing `Open.network` and protocol floors of 45
  for plain opens and 48 for opens naming a policy.

Both wire types reject unknown fields. Introduce the next negotiated
Machine protocol version (76 at this baseline) in
`components/wire/src/machine_protocol.rs`. Leave the minimum unchanged.
In per-unit mode omit the browser capability from the pre-negotiation
hello. After Welcome, `components/machine/src/machine_cli.rs` passes the
negotiated version to the manager. On a supporting connection immediately
publish `Event::Capability`, then current instance observations and
subsequent capability changes, including loss and recovery. Seed the
watcher from the first publication so it cannot miss a change.

With an older Controller, keep the Machine connected for other work.
Per-unit mode withholds browser availability and new fields, refuses
opens, attachment and driving commands locally, and preserves compatible
query, detach and cleanup paths. This prevents a legacy Controller from
opening a share without a policy. Force-all and default modes keep their
existing messages. No worker/runtime protocol or browser Plugin change.
Update protocol assertions (including the current-version assertion in
`machine_protocol/portable_usage.rs`), generated contracts and affected
fixtures. Account for exact wire drift in the existing
`nix/retained-worker-interface-pending.json` check alongside the current
pending change. Preserve its pin and unrelated entries, the release
assertion and the separate worker maintenance boundary.

### Controller and Machine behavior

1. In `components/server-accounts/src/server/provider_accounts/browser/network.rs`
   and `browser.rs`, make IPv4 unconditional for shares in the chooser,
   state, join preflight, placement and dispatch. Retain the fences in
   `browser/shares.rs`, unreadable-binding refusals, family constraints,
   installed Provider and native-login placement checks. A confirmed
   mismatch returns `browser_share_machine_unsupported`, uncertainty
   returns `browser_share_machine_unknown`. Leaving and cleanup stay possible.
2. Resolve own accounts against the exact installed signed generation.
   Keep Antigravity restricted even when resolution fails. For a confirmed
   absent installation, fall back to the signed Provider catalog's
   `declares_ipv4_only` rule. Refuse an unknown policy or an unreadable
   inventory. Keep retired cards on their existing
   cleanup paths. `standalone_browsers/lifecycle.rs` continues to omit
   `Open.network`. No client selects a policy.
3. Check the exact connection before placement and again at dispatch.
   Require an available capability and a sufficient protocol. For
   restricted use, check the incarnation in `browser/coordinator.rs` and
   `browser/viewer.rs` against the observed network or the existing
   force-all guarantee. Apply this to Open results, attach, renewals,
   heartbeat, navigation, resize and snapshot. Invalidate stale evidence on
   capability loss, reconnect or replacement. An adopted dual-stack share
   cannot serve even a previously attached viewer. Keep hibernate, reset
   and revoke available.
4. Under `components/machine/src/machine_browser/`, retain
   `manager/launch.rs` profile selection and label verification. In
   `manager/lifecycle.rs` recheck `host.rs` before returning a matching
   restricted instance as well as before launching. Missing or complain-mode
   IPv4 policy yields `host_requirements` even after a positive advertisement.
   Never retry unrestricted. Keep the existing confinement failure stops.
5. In `manager/reconcile.rs` verify the recorded invocation, policy and
   live labels before trusting survivors. Switching to per-unit mode never
   relaunches a healthy unit at startup. Only a new Open can replace a
   mismatch. Serialize replacement under the existing lifecycle and
   incarnation fences, end the old viewer, publish the flushed stop-time
   copy, confirm exit, then restore it into the new unit. On failed flush
   or publication surface `unsaved_state_lost` and fail that Open. Keep
   the last good snapshot. Unconfirmed exit remains fenced and busy.
   Independent safety stops, expiry and force-all startup remain mandatory.

### Documentation

Update `src/config/schema.rs`, `config/cowboy-device.example.toml`,
`docs/configuration.md`, `docs/machine-browser.md` (including shared
placement and known gaps), `docs/antigravity-real-accounts-design.md` and
the share help in `components/server-runtime/src/agent_api.rs`. Expose the
typed Device schema and explain in `docs/agent-api.md` why this host-local
confinement switch stays operator-controlled like the existing override.
It requires local AppArmor verification and a coordinated resident restart.
Carry this rule forward for the shared origin in `chg-dn35k8` without
editing its approved package. Follow up separately in Columbus
`machines/ovh/docs/machine-browser-policy.md` after activation.

## OVH rollout and rollback

These are future operator steps. Do not run them as part of this change.

1. Inventory existing shares and their Machines before Controller cutover.
   Verify the bootstrap and both sealed profiles are enforced, record
   current worker identities, host release and Device file, and plan for
   unsupported shares to be unavailable. Use the exact clean, gated,
   published revision. Upgrade the Controller first. Verify its receipt,
   health, version, Machine presence and OVH's existing force-all report.
2. Follow `docs/ovh-machine-maintenance.md` on Hawk. The OVH driver accepts
   the immutable `.#cowboy-machine-release` path. Run
   `tools/ovh-machine-host-release.sh "$release"` **without `--workers`**
   with the old TOML still in place. This changes only the resident host.
   Verify the committed receipt, retained worker identities, unchanged
   worker command and desired generation, and force-all behavior. This
   first pass keeps the automatic rollback binary compatible with the file.
3. Preserve schema 1 and all other Device settings. In the existing
   `[browser]` table of the service's `config/matrix-device.toml` (or
   existing legacy `cowboy-device.toml`) set `ipv4_only = false` and
   `ipv4_per_unit = true`. Check the candidate with the new release's
   `cowboy config check --scope device --file "$candidate"`, then install
   atomically with owner `ubuntu` and mode `0600`. Repeat the same guarded
   host-only command to apply it. Never use a plain service restart.
4. Verify the second committed receipt and workers, Machine reconnect,
   per-unit support and absence of force-all. Check surviving units first,
   then reopen sequentially within capacity. Verify effective process
   labels, IPv6 denial for Antigravity and shares, ordinary browser IPv6
   availability, profile continuity and unchanged Antigravity runtime.
5. To roll back, restore the validated original Device file
   (`ipv4_only = true`, new key removed) and repeat the guarded host-only
   operation. The driver's timer restores only the drop-in.
   Verify force-all and retained workers before reverting binaries or the
   Controller. Existing force-all startup snapshots and stops weaker units.
   Keep restricted browsing unavailable if enforcement cannot be verified.

## Delta

### MODIFIED req-z3w7sn @ sha256:e5104239b964: Owner-operated browser transit is not credential custody

Owner-operated Machine browsers are explicitly enabled, scope-bound separate
capabilities. Only authenticated owners interact with their chosen browser;
the Controller forwards the authorized interactive display/input, does not
extract or persist authorization secrets, and does not turn native-only
credentials into portable ones. A browser profile is Machine-local state
with independently fenced reset/revocation. No implicit shared state between
accounts; deliberately configured owner browser shares are separate identities
with at most one member of a given account family, each member's own enable
and current identity checked. Revoking one member is not authority to remove a
shared browser belonging to another valid member.

The Controller requests `ipv4_only_v1` on every Open of a shared profile,
including a share that never held a Google identity and one whose last
Antigravity member left. Joining, leaving, revocation, binding release and
reset cannot weaken this rule. An own account uses its installed Provider's
signed runtime policy. Antigravity always requires IPv4. Other known
unrestricted own accounts use the ordinary dual-stack profile unless the
Device forces all browsers to IPv4.

Every restricted Open names the policy explicitly and requires evidence
from the current Machine connection of either universal enforcement or
per-unit support. Per-unit support also requires proof of the applied restriction for
the exact running incarnation before attachment or use. Missing capability,
unverified confinement or a stale connection cannot authorize a weaker
launch, reuse or viewer. Owner cleanup remains available.

A change from universal enforcement to per-unit selection leaves verified
survivors in their original confinement until reopened or normally stopped.
On a policy mismatch, Open requires a flushed stop-time snapshot and
confirmed exit before starting a new incarnation under the requested
policy. A failed replacement reports failure and any unsaved state loss.

Source: `components/server-accounts/src/server/provider_accounts/browser/network.rs`,
`components/machine/src/machine_browser/manager/lifecycle.rs`,
`components/server-accounts/src/server/provider_accounts/browser.rs`,
`components/server-accounts/src/server/provider_accounts/browser/viewer.rs`,
`components/server-accounts/src/server/provider_accounts/browser/shares.rs`,
`docs/machine-browser.md`.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts/browser.rs::every_card_and_named_account_has_its_own_instance_on_a_machine`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/browser/viewer.rs::the_viewer_attaches_only_to_the_running_named_instance`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/browser/shares_tests.rs::resolution_blocks_a_share_that_would_mix_one_family`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/browser/shares_tests.rs::a_member_opens_the_share_only_with_its_own_browser_enabled`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/browser/shares_tests.rs::only_deleting_a_share_revokes_its_browser`
- Verified-by: manual:Planned regression coverage for per-unit admission, membership changes, stale evidence and snapshot replacement in the verification matrix below.

### MODIFIED req-sbr4a3 @ sha256:b691b70d0cf2: Standalone browsers run on the unchanged sealed Machine runtime

A standalone browser opens only on its creation Machine, which must be
connected with protocol 45 or newer and an available browser capability.
Creation and every open also require the Machine's reported
`max_instances` to be positive. It runs under the same launcher, namespaces,
sealed confinement and capacity rules as every Machine browser. Its own
key holds its published snapshots. A standalone Open omits the network
restriction and uses the ordinary dual-stack profile even when the Machine
advertises per-unit IPv4 support. A Device forcing all units to IPv4 still
overrides that request. Reopening after the override is lifted follows the
same snapshot and replacement rules as an account browser.
The start URL is limited to the intersection of the Machine's
and the launcher's URL rules (HTTPS only). After the first open answers
`detached` or `attached`, the start URL is navigated at most once, behind
a durable claim committed before dispatch. Clear data resets the profile
with the expected revision, behind a persisted request id that is retried
until it settles.

- Verified-by: test:components/server-accounts/src/server/standalone_browsers/lifecycle_tests.rs::a_standalone_browser_opens_on_its_machine_and_navigates_its_start_page_once
- Verified-by: test:components/server-accounts/src/server/standalone_browsers/lifecycle_tests.rs::creation_needs_the_gate_and_a_machine_with_a_browser_slot
- Verified-by: test:components/server-accounts/src/server/standalone_browsers/tests.rs::start_pages_satisfy_both_the_machine_and_the_launcher
- Verified-by: manual:2026-12-12 OVH acceptance (owner-approved): created, opened with the start page once, hibernated, reopened from snapshot, reclaimed by a second standalone browser at max_instances 1, cleared and deleted with the derived revoke receipt; the designated test account was disabled, so the account-browser coexistence checks were not run. S4 OVH acceptance opens a standalone browser beside a test account browser and checks the ready confinement evidence, separate profile directories, the start URL on first open only, persistence across hibernate and reopen, and, at OVH's unchanged max_instances of 1, the sequential checks plus the capacity refusal and reclaim tests
- Verified-by: manual:Planned standalone reopen test under per-unit and force-all Device settings.

## Verification

Planned tests before close, with concrete test anchors replacing the
planned notes above.

| Suite | Required observations |
| --- | --- |
| Controller `browser/network.rs`, `shares_tests.rs`, `navigate_tests.rs` | Own Antigravity always sends IPv4, including unresolved manifest. Another declaring Provider does too. Claude sends no policy. A Claude-only share requires IPv4 before join, during Antigravity membership, after leave with a retained binding and after reset. Preserve pinned placement, unreadable-binding and replay checks. |
| Controller viewer and coordinator | Missing or lost capability, a replaced connection, a stale incarnation or an unrestricted adopted share cannot authorize use. Reopen restores access only with matching evidence. Cleanup still works. |
| Standalone `lifecycle_tests.rs` | A per-unit Machine receives a plain Open, including on reopen. Preserve the separate profile and at-most-once start page. |
| Machine `host.rs`, `manager/tests.rs` | Exercise both profile labels. Missing or complain-mode IPv4 profile refuses restricted starts and reuse while ordinary opens work. Verify loss and recovery announcements. Force-all still overrides plain requests. |
| Machine lifecycle and reconciliation | A verified survivor keeps its label until reopen. Same policy reuses it. Both mismatch directions snapshot, exit and restore in order with a fresh incarnation. Failed snapshot, unconfirmed exit, wrong invocation and stale commands cannot produce an unsafe success. |
| Wire, handshake and Device config | Round-trip both optional fields, legacy omission and strict decoding. Check old/new peers in both orders, initial publication, reconnect and command refusal below the new floor. Check defaults, override precedence, restart-only reload, schema and example. |

After explicit approval and its checkpoint, run focused pinned-shell
`just test-rust-filter` suites and `just check-compact`. Integrate latest
`origin/main` and repeat verification on the merged tree. Run
`vasco spec check`, close with the living deltas and real anchors, then
verify the closing commit with `vasco spec check-diff`. No push, deploy,
host changes or live account tests in this delegation.
