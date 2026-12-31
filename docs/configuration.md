# Configuration

> **Canonical contract:** See [platform configuration](../specs/domains/platform-configuration.md) in the [Living Specs](../specs/README.md).
> This document remains a configuration guide.

Matrix owns its configuration. The Service (Controller) and every Device
(Machine) each read one independent TOML file through the same framework
(`components/config/src/lib.rs`). Settings that need no UI are changed by editing that file;
nothing about them belongs in Columbus host configuration or the database.

## Files

| Scope | File | Read by |
| --- | --- | --- |
| Service | `<data-dir>/config/matrix-service.toml` (legacy `cowboy-service.toml`; Workshop: `/var/lib/cowboy/config/`) | `matrix serve` |
| Device | `<state-dir>/config/matrix-device.toml` (legacy `cowboy-device.toml`; Studio: `…/services/svc-…/config/`) | `matrix-machine` |

The files live in Matrix's own writable state, not in a Nix store or a host
repository, so an agent can change them without a deployment. A missing file
means "all defaults"; existing deployments need no change. `config/history/`
keeps the previous 50 files written by `matrix config apply`.

Commented templates listing every setting are generated from the schema:
[`config/cowboy-service.example.toml`](../config/cowboy-service.example.toml) and
[`config/cowboy-device.example.toml`](../config/cowboy-device.example.toml).
A test fails when they drift from the code.

The examples use `https://matrix.example.com` as the control-plane origin. Its
former origin can stay as a transition origin after a rename. Control-plane
environment settings prefer `MATRIX_*` and fall back to `COWBOY_*` when unset.
Zion memory enrollment variables are separate. Existing on-disk names, client
storage keys, and package IDs are not renamed by the branding transition.

## Pinned credential custody

The live Device setting `auth.pinned_custody_allowed` defaults to an empty list.
Only Studio should list `matrix-pi-anthropic`. Removing it wipes that Provider’s
local replicas, runtime homes and Pi state for all accounts. **This ends the
Provider’s sessions on that Machine permanently.** The owner sees
`provider_custody_removed` on exit and on attempts to resume. After the
operator restores custody and the account synchronizes, start a new session.
Restoring the same key cannot recover deleted homes.

The Controller separately
requires `--provider-runtime-machine matrix-pi-anthropic=studio`. Changing the
Controller pin alone does not remove previously delivered credentials.
The Device operator owns custody. Matrix MCP cannot widen it because a
Controller that can deliver credentials must not also grant itself permission
to store them on another Device.

## Commands

`matrix config` exists in every Matrix build, including Device releases.
Every subcommand accepts `--format json` with stable fields.

| Command | Purpose |
| --- | --- |
| `matrix config check --scope S [--file F]` | Validate without changing anything; exit 1 on errors |
| `matrix config show --scope S` | Effective values and whether each came from the file or the default |
| `matrix config explain --scope S [KEY]` | Meaning, accepted values, default and reload class |
| `matrix config schema --scope S` | Machine-readable schema of every setting |
| `matrix config diff --scope S --candidate F` | What a candidate changes and which changes need a restart |
| `matrix config apply --scope S --candidate F` | Validate, keep history, atomically install |
| `matrix config init --scope S [--print]` | Write or print the commented template |
| `matrix config path --scope S` | The file that would be used |

The Service file is located with `--data-dir` (default `/var/lib/cowboy`,
env `MATRIX_DATA_DIR`), the Device file with `--state-dir`
(env `MATRIX_MACHINE_STATE_DIR`), or either with `--file`.

Diagnostics name the dotted key, line and column, what was expected and found,
and a concrete fix: unknown keys get a "did you mean" suggestion, and every
value error states the accepted range and the default. Codes are stable:
`syntax`, `missing-schema`, `unsupported-schema`, `unknown-key`, `wrong-type`,
`out-of-range`, `out-of-order`, `invalid-value`, `not-a-regular-file`, `file-too-large`,
`unreadable`. `out-of-order` names a pair of byte settings whose effective
values (from the file or the default) must stay ordered, such as
`browser.memory_reserve <= browser.memory_high <= browser.memory_max`.

## Applying changes

Each setting declares when it takes effect:

- **live**: the running process polls its file every few seconds. A valid
  edit applies within seconds; an invalid edit is logged and ignored, so the
  running values never change because of a typo.
- **restart**: read once at startup. The running process logs that the change
  waits for the next restart.

Startup refuses an invalid file and prints the full report, before any state
is created. Together with `check` this gives the rolling-update rule: a release
or configuration change that replaces a running instance first runs the
candidate binary's `matrix config check` against the configuration it will
read, and replaces the old instance only when it passes. A new release must
also accept the current file; a schema change ships an explicit migration.

### Rolling back a binary

Unknown keys are refused (`unknown-key`) by design, so a Service file that
sets a key a release introduced is not accepted by the release before it:
rolling the Controller back to a predecessor binary also requires a
predecessor-compatible Service file. Validate against the exact binary you
are rolling back to, since `matrix config check` is part of every build:

```bash
<predecessor-release>/bin/cowboy config check --scope service \
  --file /var/lib/cowboy/config/cowboy-service.toml
```

If it reports `unknown-key`, restore the file the predecessor ran with from
`config/history/` (kept by `matrix config apply`), or remove the new keys
with `matrix config apply --candidate` using the current binary, and check
again with the predecessor before switching. Removing a key restores its
default in the newer binary too, so this is safe to do first. The same holds
for a Device file and the Machine binary. The standalone browser gate
(`browsers.standalone`, chg-9c8gx3) is such a key: remove it before rolling
the Controller back past the release that introduced it. For example, the HTML widget
settings (`widgets.html_apps`, `widgets.html_bytes_per_hour`,
`widgets.html_bytes_burst`, `widgets.html_bytes_total`) are unknown to
Controllers before html_app step 2.

Command-line flags and environment variables are wiring inputs. Where a legacy
flag overlaps a setting during migration (for example `--max-sessions`), the
explicit flag still wins and the setting's documentation says so.

### Retired workflows

Startup reports unfinished workflow IDs and unconfirmed children in the
Controller log. It leaves them alone. Account removal waits for confirmed
cleanup. Drain these runs on the last workflow-capable release before upgrading.
If a restore brings one back, check the rollback constraints above first.

1. For a run in the main SQLite Store, open the database read-only with
   `?mode=ro`. Bind the reported ID in
   `SELECT parent_session_id FROM workflows WHERE workflow_id = ?`.
   If WORK moved, the main copy cannot establish ownership. Stop here and
   reconcile the ledger with the operator responsible for the restore.
2. With a compatible workflow-capable Controller and Machines, the owner can
   use `workflows.stop` from that parent session or send
   `POST /api/sessions/{parent_session_id}/workflows/{workflow_id}/stop`
   through the authenticated owner API. The retired Controller refuses this
   action. A `cancelling` response only acknowledges the request.
3. Read `GET /api/sessions/{parent_session_id}/workflows/{workflow_id}` on the
   same release. Wait for a terminal workflow and for every child to be
   `killed` or `failed`. Verify that `workflow.cleanup_state` and every
   `agents[].cleanup_state` are `confirmed`. If the workflow is already
   terminal, let the old release reconcile outstanding cleanup.
4. Check that the next startup no longer reports the ID. WORK still requires
   empty legacy tables. Closing a run preserves its history.

If rollback is unsafe, the parent is unknown, or cleanup cannot be confirmed,
leave the hold in place and escalate to the responsible operator. Never infer
cleanup from a timeout or edit rows by hand.

## Where a setting belongs

Decide in this order; the first match wins.

1. **Identity, wiring or secret** (IDs, enrollment, URLs, sockets, paths,
   database URL, credentials): command-line or environment input supplied by
   the host. Never the configuration file. A configuration value may reference
   a secret by path or ID, never contain it.
2. **Created or changed through the product UI or API at runtime**, owned by a
   user, session, project or Machine record, needing concurrent edits,
   per-user permission or synchronization to clients (for example project
   placement policy, session options, accounts): the **database**.
3. **Operator-owned behaviour that needs no UI** (limits, thresholds,
   intervals, retention, feature switches, tuning): the **configuration file**.

Then choose the scope: a setting lives with the process that enforces it.

- **Device**: facts and budgets of that host and its local data, such as
  session capacity, memory and disk thresholds, local log and cache retention,
  disabled Providers.
- **Service**: fleet-wide behaviour and decisions across Devices, such as
  scheduling and reclaim choices, Plugin generation retention, usage refresh,
  authentication and telemetry policy.

A behaviour that spans both is split, never duplicated: the Device declares
its budget, the Service decides what to do when a budget is exceeded.

Choose `live` unless the value is consumed only while starting (sockets,
thread pools, capacity advertised at connect).

## Adding a setting

### Workspace storage paths

The Machine accepts repeatable
`--workspace-storage-root /absolute/source=/absolute/storage` path wiring.
Both directories must already exist. After mounting the intended storage, the
host provisions a regular, storage-owner-owned `.cowboy-storage` file containing
exactly `cowboy-workspace-storage-v1` and a newline. Matrix never creates this
marker: an empty mountpoint is not sufficient startup admission. The host
must also gate startup on its mounts (system services can use
`RequiresMountsFor=`; user services need a mount precheck and retry).
New sessions for that source (including
source aliases and subdirectories) use `storage/worktrees/sessions`. Existing
sessions keep their previous root; all configured roots remain discoverable
and trusted for workspace adapters and bounded deleted-session Cargo cleanup.
Overlapping storage destinations, repeated sources and destinations inside a
source checkout or default worktree root are rejected. A missing or replaced
storage root fails closed instead of falling back to the default disk.

New execution environments and local ACP workers receive these cache paths:

| Variable | Value |
| --- | --- |
| `CARGO_BUILD_BUILD_DIR` | `{workspace-root}/target` |
| `GOCACHE` | `<storage>/cache/go` |
| `BUN_INSTALL_CACHE_DIR` | `<storage>/cache/bun` |
| `TMPDIR` | `<storage>/tmp` |

Cargo keeps each worktree's intermediates inside its marked `target` directory,
so bounded session-deletion cleanup reclaims them with the final outputs. Its
workspace template also keeps independent build locks and incremental state.
Existing caller-owned checkouts must already be on the intended disk; this
option does not relocate them.
Go and Bun share their project cache. Provider homes, credentials and shared
toolchain installations keep their existing ownership. Already running keepers
retain their original launch contract; this option does not move active
worktrees or rewrite admitted environments. Commands outside Matrix keep their
host defaults unless the caller supplies these variables.

This is operator-owned host path wiring, so it deliberately uses CLI discovery
(`matrix-machine --help`) rather than a UI/MCP setting. Applying a change needs
the host's Machine maintenance boundary.

### Behaviour settings

1. Append a `Field` to `SERVICE_FIELDS` or `DEVICE_FIELDS` in
   `components/config/src/schema.rs`: dotted key inside a section, kind with bounds,
   default, reload class and documentation.
2. Add a typed `Key` constant beside it and read it with `Config::get` (startup)
   or `Handle::get` (live). Re-read live values where they are used rather than
   caching them.
3. Regenerate the template:
   `matrix config init --scope <scope> --print > config/cowboy-<scope>.example.toml`.
4. Add the key to the typed-key test in `components/config/src/tests.rs`.

Never add a new behavioural environment variable or a separate JSON policy
file. Existing ones move into these files one at a time, keeping the old input
as a deprecated override for one release.

## Deprecated settings

`accounts.antigravity_admission` (Service, boolean) was replaced by
`accounts.antigravity_admitted`, the list of admitted Antigravity account IDs.
The old key is still accepted so an existing configuration starts, but it is
ignored: it admits nothing. Remove it and list the admitted accounts instead.

## Agent write restrictions

The Service rejects an entire agent patch if it includes
`accounts.native_claude_*`, `accounts.antigravity_admitted`,
`accounts.antigravity_orchestrator_grants`, `accounts.machine_browser`
or `browsers.standalone`, including null resets. The scoped `unadmit` action
remains available to remove an admission. See the
[account write rules](agent-api.md#provider-account-metadata).

## Current settings

| Scope | Key | Default | Reload |
| --- | --- | --- | --- |
| Service | `plugins.generation_retention_interval` | `"6h"` | live |
| Service | `accounts.revocation_retry_interval` | `"1m"` | live |
| Service | `accounts.native_claude_login` | `false` | live |
| Service | `accounts.native_claude_sessions` | `false` | live |
| Service | `accounts.antigravity_admitted` | `[]` | live |
| Service | `accounts.antigravity_admission` | `false` (deprecated, ignored) | live |
| Service | `accounts.quota_holds` | `true` | live |
| Service | `accounts.hold_after_restore` | `false` | live |
| Service | `accounts.machine_browser` | `false` | live |
| Service | `browsers.standalone` | `false` | live |
| Service | `plugins.urgent_retention_cooldown` | `"1h"` | live |
| Service | `plugins.catalog_keep_releases` | `3` | live |
| Service | `plugins.repin_dormant_sessions` | `false` | live |
| Service | `plugins.repin_dormant_after` | `"7d"` | live |
| Service | `plugins.auto_update_idle_sessions` | `false` | live |
| Service | `plugins.auto_update_idle_after` | `"1h"` | live |
| Service | `plugins.auto_update_idle_limit` | `"12h"` | live |
| Service | `notifications.delivery` | `true` | live |
| Service | `projects.picker_hidden` | `[]` | live |
| Service | `capabilities.commands` | `["antigravity:remote"]` | live |
| Service | `capabilities.swarm` | `[]` | live |
| Service | `capabilities.code_reads` | `[]` | live |
| Service | `capabilities.code_extras` | `[]` | live |
| Service | `capabilities.post_edit_observe` | `[]` | live |
| Service | `capabilities.post_edit_inject` | `[]` | live |
| Service | `delegation.codex_min_remaining_percent` | `1` | live (deprecated) |
| Service | `delegation.sol_max_active_per_parent` | `3` | live (deprecated) |
| Service | `sessions.reclaim_on_capacity` | `false` | live |
| Service | `sessions.reclaim_min_idle` | `"1h"` | live |
| Service | `sessions.hibernate_after` | `"0s"` | live (new Service only) |
| Service | `accounts.max_sessions_per_account` | `1024` | live (new Service only) |
| Service | `accounts.max_turns_per_account` | `1024` | live (new Service only) |
| Service | `accounts.max_starts_per_hour_per_account` | `1024` | live (new Service only) |
| Service | `calls.max_active_per_parent` | `3` | live (new Service only) |
| Service | `calls.max_children_per_parent` | `1024` | live (new Service only) |
| Service | `calls.max_per_hour_per_parent` | `1024` | live (new Service only) |
| Service | `calls.max_per_hour` | `1024` | live (new Service only) |
| Service | `widgets.html_apps` | `false` | live |
| Service | `widgets.html_bytes_total` | `"4GiB"` | live |
| Service | `widgets.html_bytes_per_hour` | `"64MiB"` | live |
| Service | `widgets.html_bytes_burst` | `"64MiB"` | live |
| Device | `capacity.max_sessions` | `8` | restart |
| Device | `capacity.draining` | `false` | restart |
| Device | `disk.low_watermark` | `"15GiB"` | live |
| Device | `retention.artifact_cache_unreferenced_after` | `"7d"` | live |
| Device | `file_buffers.enabled` | `true` | live |
| Device | `file_buffers.max_file_size` | `"2MiB"` | live |
| Device | `file_buffers.excluded` | secrets, media, notebooks, databases | live |
| Device | `file_buffers.cache_max_bytes` | `"64MiB"` | live |
| Device | `file_buffers.cache_max_age` | `"1d"` | live |
| Device | `file_buffers.target_temp_max_age` | `"1h"` | live |
| Device | `execution.mcp_idle_stop_sec` | `900` (`0` = never) | live (next opened server) |
| Device | `browser.max_instances` | `1` | live |
| Device | `browser.memory_max` | `"2GiB"` | live |
| Device | `browser.memory_high` | `"1.5GiB"` | live |
| Device | `browser.memory_reserve` | `"768MiB"` | live |
| Device | `browser.cpu_quota_percent` | `200` | live |
| Device | `browser.tasks_max` | `512` | live |
| Device | `browser.hibernate_after` | `"2m"` | live |
| Device | `browser.max_runtime` | `"30m"` | live |
| Device | `browser.profile_max_bytes` | `"256MiB"` | live |
| Device | `browser.instance_max_bytes` | `"128MiB"` | live |
| Device | `browser.snapshot_interval` | `"10m"` | live |
| Device | `browser.staging_max_bytes` | `"1GiB"` | live |
| Device | `browser.max_width` | `2560` | live |
| Device | `browser.max_height` | `1600` | live |
| Device | `browser.ipv4_only` | `false` | restart |
| Device | `browser.ipv4_per_unit` | `false` | restart |

`matrix config explain --scope <scope>` is authoritative; this table is a
convenience. The `browser.*` keys govern Machine browser instances
([`machine-browser.md`](machine-browser.md)); a changed value applies to the
next open, and running units keep the properties they were started with
(both network switches below require a restart).

## Session capability defaults

The Service's `[capabilities]` settings accept up to 32 selectors per key.
Each selector uses `<provider>:<mode>`. A Provider is an exact lowercase ID
of 1–64 ASCII letters, digits or hyphens, starting with a letter or digit.
`*` matches any Provider. A session with an execution binding uses
`remote` mode. A session without one uses `native`. Use `*` in the mode
position to match both. An empty list matches no sessions.
The operator edits these fleet-wide defaults in the Service configuration.
The Agent API cannot change the selectors through `configuration.service_set`.

The Service warns and ignores legacy `capabilities.workflows` and
`capabilities.subagents` settings. Commands and Swarm
remain unavailable for system, closing, trashed, orchestrated child and
managed child sessions.

`code_reads` controls diagnostics, hover and summaries. `code_extras`
controls search, outlines, symbols and checks. For the post-edit policy,
a match in `post_edit_inject` selects `inject`. Otherwise a match in
`post_edit_observe` selects `shadow`, and an unmatched session uses `off`.

Read a session's defaults, overrides, effective policy and revision from
`GET /api/sessions/{id}/capabilities` or `tools.capabilities` in Matrix MCP.
An authenticated owner can use `PUT /api/sessions/{id}/capabilities` with a
body such as `{"revision":0,"values":{"commands":true,"post_edit":"off"}}`.
Omitted fields keep their overrides and `null` restores the Service default.
A stale revision returns HTTP 409 with `revision_conflict` and the current
override document. The Agent API operation `tools.capabilities_set` can
narrow the target's effective policy. It returns `tools_widening_denied`
for a wider policy.

Continuations and duplicates that inherit settings copy explicit overrides
and start at revision 0. Existing background commands and Swarm records
remain readable and stoppable when their capability is turned off. Before rolling back to a Controller that predates these keys,
remove any explicit `[capabilities]` settings and validate the configuration
with the predecessor's `matrix config check`.

### Legacy Sol delegation transition

The deprecated Service TOML `[delegation]` keys remain accepted:
`codex_min_remaining_percent` is an integer from 0 to 100 (default 1);
`sol_max_active_per_parent` is an integer from 1 to 16 (default 3).
They affect only existing native contexts with surviving legacy Sol guidance
or opt-in state, not new sessions or ordinary delegation. They remain live
and owner-managed during the transition; agents cannot edit or reset them
through `configuration.service_set`.

The old owner `delegation` preference is no longer snapshotted, and new
preference writes and session toggles are retired. The legacy read envelopes,
stored revisions and committed operation receipts remain compatible with
older clients. Clear and context rollover retire the admission marker and
legacy delivery state; native forks alone inherit surviving context state.
No new Sol reminders are appended to prompts, even when retrying a claim
recorded by an older Controller.

## Project picker visibility

`projects.picker_hidden` is a Service setting for hiding integration-managed
projects from the default Web picker lists. It accepts up to 64 case-sensitive
project IDs or ID prefixes ending in one `*`. The ID or prefix uses ASCII
letters, digits, dots, underscores, and hyphens. A bare `*` is invalid.

```toml
[projects]
picker_hidden = ["od-*"]
```

The running Service publishes the new visibility to connected browsers after
a valid edit. Operators can use the Service TOML file or the Owner-scoped
`configuration.service_set` action. Remove this key before rolling back to a
Controller that predates it. See [Native projects](native-projects.md#projects-in-pickers)
for how to find a hidden project.

## Machine browser network policy

Both switches are Device booleans read once at Machine startup. The host
owner configures them locally after verifying AppArmor enforcement.

| `ipv4_only` | `ipv4_per_unit` | Machine behavior |
| --- | --- | --- |
| true | either | Force every unit to IPv4. At startup snapshot and stop any survivor without proof of that policy. |
| false | true | Advertise IPv4 support when the extra sealed profile is enforced. Apply the requested policy at each open. Requires Machine protocol 78 for browser use. |
| false | false | Default. Advertise no IPv4 guarantee. Ordinary browsing remains available. |

The Controller requires a positive guarantee for **every shared profile**
and for own accounts whose Provider requires IPv4, including Antigravity.
Other own accounts and standalone browsers use the ordinary dual-stack
profile unless the Device forces IPv4. Existing placements stay on their
Machine. Verify all share placements before upgrading the Controller as
unsupported shares will be unavailable until their Machine qualifies.

### Studio transition to per-unit selection

1. Record the previous host release, worker identities, Device file and
   placements. Verify `cowboy-browser-bootstrap`, `cowboy-browser-sealed`
   and `cowboy-browser-sealed-ipv4` are all enforced. Upgrade the Controller
   first from the clean, gated revision on main. Check its receipt, health,
   version, Machine presence and Studio's force-all capability.
2. Follow Studio Machine maintenance on Workshop.
   With the original file still forcing IPv4, run
   `tools/ovh-machine-host-release.sh "$release"` using the immutable
   `.#matrix-machine-release` path accepted by the Studio driver. Omit
   `--workers`. Check the committed receipt, worker identities, worker
   command, desired generation and force-all report. This makes the
   rollback binary understand both settings.
3. Preserve schema 1, other settings and the active service's Device path
   (`config/matrix-device.toml` or existing `config/cowboy-device.toml`).
   In its `[browser]` table set `ipv4_only = false` and `ipv4_per_unit = true`.
   Validate with the new release's
   `matrix config check --scope device --file "$candidate"`. Install
   atomically as `ubuntu` with mode `0600`. Apply through the same guarded
   host-only command, never a plain restart.
4. Check the second receipt and workers, reconnect, per-unit support
   and absence of universal enforcement. Check survivor labels before
   reopening. Within capacity, reopen one browser at a time and verify
   snapshot continuity, effective labels, IPv6 denial for Antigravity and
   shares, IPv6 availability for ordinary browsers and unchanged IPv4
   confinement of the Antigravity agent.
5. For rollback restore and validate the original file with
   `ipv4_only = true` and the new key removed. The driver's rollback
   timer restores only the drop-in. Repeat the guarded command and verify
   force-all and retained workers before reverting binaries or Controller.
   If enforcement cannot be verified, leave restricted access disabled.

After activation update the host browser policy
with the actual mode and receipts. See [Machine browsers](machine-browser.md#host-sandbox-policy-outside-matrix)
for confinement and replacement behavior.

## Dormant session re-pinning

Generation retention keeps every Provider generation a recoverable session
pins, so one forgotten session can hold an old release indefinitely. Every
scheduled retention pass records which sessions are dormant (exited, no worker,
nothing in flight, not a system session) in one persisted setting, so dormancy
is measured across Controller restarts; opening a session clears it.

Off by default. With `plugins.repin_dormant_sessions = true`, a session dormant
for `plugins.repin_dormant_after` is moved to its Device's installed release
through exactly the gate of an explicit Reload: the Device is connected, a
native session is saved, and the authentication and native session contracts
are unchanged. Nothing is started; the binding change is persisted, and the
next open resumes the native session on the new release. The same retention
pass can then retire the old generation. A session that fails the gate keeps
its generation.

## Idle session Provider updates

Re-pinning covers sessions without a worker. A session that keeps an idle
worker still holds its generation, so with frequent releases the retained
generations grow with the number of long-lived sessions. Off by default; with
`plugins.auto_update_idle_sessions = true`, every running, idle, non-system
session with no event for `plugins.auto_update_idle_after` moves to its
Device's newer installed release. It uses the existing per-session automatic
update path: the explicit Reload gate (connected Device, saved native session,
unchanged authentication and native contract), a recheck of the exact binding
and idle state under the Hub lock, native resume, and never a downgrade or
pre-release. A session that opted in individually still updates as soon as it
is idle. A dormant (exited, workerless) session under the same policy is only
re-pinned after the idle period, exactly like `plugins.repin_dormant_sessions`
but without its longer wait, so its next open starts the new release and no
Device slot is spent. Updates are paced: each 30-second pass starts at most one per Device,
and none while another session on that Device is still starting (one that has
been starting for over 10 minutes is logged and no longer waited for), so a whole
idle fleet never relaunches at once. An unattended update never replaces a
worker that reports background work, and when one leaves a session crashed,
further unattended updates to that release pause on the Device for 30 minutes
(an explicit Reload or update request still applies), and a session whose own
unattended update crashed is left alone until it is used or opened. Every
update logs `Provider update finished` or `Provider update left the session
crashed` with its duration.

A session nobody has used for `plugins.auto_update_idle_limit` is not kept
current in the background: restarting its worker on every release would resume
the native session many times for nobody. Its offer reports `on_open`, and
opening it (any client selecting the session, including after a reconnect)
records the same one-shot request as "update when idle", so it adopts the
installed release within seconds, before the first prompt. Workerless sessions
are still re-pinned regardless of the limit. Together with re-pinning, a
generation is retained only while a recently active session uses it.

Each pass also publishes, per session, the newer compatible release it could
adopt (`provider_update_available` on the session list) even while a turn is
running. Clients offer it in place: Desktop shows an `Update` top-bar action
(`␣TP`), Mobile badges the session Options button and shows an update card in
the session sheet. Updating an idle session reloads it now; a busy session
records a persisted one-shot request (`PUT /api/sessions/{id}/reload` with
`{"when_idle": true}`) that the pass applies within seconds of the session
becoming idle, and a dormant session is re-pinned without starting. A request
whose release is no longer newer is dropped rather than firing later.

## Session reclaim on capacity

Capacity (`capacity.max_sessions`) counts workers and admitted cold launches.
Creating a Web session prepares its isolated workspace and durable record;
it stays workerless until a message is sent or the user explicitly starts it
with Reload. Both direct and split placements can create records on a full Machine.
Workspace preparation, dormant history and workerless crashed records do not
consume worker slots. Legacy caller-owned and system creation retain their
eager startup behavior.

Cold prompts reserve admission under the same per-Machine decision fence as
memory reclaim and Provider maintenance. The Controller checks the worker
limit, draining flag and recent memory observation before dispatch. Messages
waiting for capacity remain in the existing durable queue, with a persisted
reason and original wait timestamp. Queue pause is also persisted, so a
Controller restart cannot resume deliberately paused work. Editing and
cancellation keep their ordinary semantics. Waiting queues resume oldest first within each
retry pass; a fresh interactive submission can arrive between passes. Crashed
or interrupted work requires its ordinary explicit recovery.

With `sessions.reclaim_on_capacity = true`, a waiting message on a full
Device allows the Service to hibernate its longest-idle eligible session,
wait up to 20 seconds for release, and count again (at most two reclaims per
pass). Disabling the policy leaves messages waiting until a slot is freed.
A session is eligible only when it holds
a slot, is idle (no turn, queued prompt or background task), is not a system
session, does not have Provider cache protection enabled, and has had no event
for `sessions.reclaim_min_idle`.

Opening a hibernated session shows its history without waking it: the
transcript lives in the Controller, so a dormant session costs its Device
nothing until it is used. The first prompt wakes it (the client shows
Starting for the whole launch) after admission. A waiting indicator explains
why it has not started. Recent wakes are protected for ten minutes. The
existing post-wake rebalance also covers legacy eager startup paths.

Settings remain available before the first message and throughout hibernation.
The focused bootstrap projects the exact signed Provider generation's defaults
and presets without starting a worker. Matching Machine, account and generation
snapshots can supply option labels and choices; they never supply another
session's selected values or add undeclared option ids. Providers
without a published preset/default contract expose their native options after
their first run. Existing sessions retain their own last advertised options.
The preview is not an ACP acknowledgement and is not persisted as one. Only
the selected preferences are durable; the worker validates and replays them
before the first prompt. Opening settings, editing preferences and clearing a
dormant conversation require no Machine connection or worker slot. Clear keeps
settings and the workspace. Compact performs model work and therefore wakes
the session through ordinary admission. Inspecting a failed session preserves
its failure until a prompt or explicit recovery is requested.

Desktop and Mobile share Settings → Resources & automatic maintenance.
Each Machine has independent switches for low-memory reclaim, capacity
reclaim and automatic idle Provider updates. UI overrides are persisted in
the database; unspecified fields inherit the Service TOML defaults. The
inventory is `GET /api/session-maintenance`; an operator changes only the
supplied fields with `PUT /api/machines/{id}/maintenance`. Background
Provider reloads yield to foreground resource waiters and memory pressure.
Dormant updates only change the retained Provider pin.

## Memory reclaim

Off by default. With `sessions.memory_reclaim = true`, the Service keeps each
Device's Agent workers below the cgroup limit that contains them. A Device
reports `memory_headroom_bytes` with every heartbeat (every 15 seconds): for
the worker slice and each ancestor, it takes the smaller finite
`memory.high`/`memory.max`, subtracts usage after discounting inactive file
cache, and floors the result at zero. It then takes the minimum across these
limits and host `MemAvailable`. This ordering does not overstate headroom
when usage already exceeds a limit. Inactive cache remains an estimate.
If host or ancestor memory PSI `full avg10` reaches 1%, the reported admission
budget becomes zero until pressure subsides. The UI labels it as an estimate,
separately from physical available memory.

When the headroom falls below `sessions.memory_reclaim_below` (1 GiB), the
Service hibernates the longest-idle eligible session on that Device, waits
until its worker has released and a report taken afterwards has arrived, and
repeats until the headroom reaches `sessions.memory_reclaim_until` (2 GiB).
Eligibility is that of capacity reclaim with its own idle threshold,
`sessions.memory_reclaim_min_idle` (15 minutes), and excludes sessions woken
in the last ten minutes. With nothing eligible it logs once every ten minutes
and waits. The Controller serializes cold admission with reclaim and reserves
512 MiB for each starting worker beside a 1 GiB minimum observation; a report
older than 60 seconds pauses cold admission. The Machine checks live headroom
(two at a time, 512 MiB reserved per launch beside a 512 MiB floor). A launch
that finds no headroom within 60 seconds is refused as resource exhaustion
rather than started, so a wake or create on a Device whose sessions are all
busy fails visibly instead of stalling the Device. A Controller-side wait
does not start a model turn or repeatedly transfer the queued message.

Hibernation sends no model request and the wake makes none before the
prompt (`docs/hibernation-token-audit-2026-10-06.md`). That is not proof that
the next prompt costs the same as after a warm idle: a Provider prompt cache
is kept by the Provider, not by the process, and survives a hibernation only
while it is unexpired and the resumed request repeats the same prefix. Cache
lifetimes differ by Provider and billing (for Claude Code, one hour on
included subscription usage and five minutes otherwise), and a relaunch can
change the prefix, so a threshold below the lifetime can turn a cache read
into a cache write. Idle time counts from a session's newest activity: prompts, agent
output, tool calls and permissions. Lifecycle edges and the command, mode,
configuration and usage updates a worker replays when it starts or reconnects
do not count. A Controller restart restores the clock from the newest such
durable event, so a deploy does not restart the wait for reclaim or idle
Provider updates; a session without one counts as freshly active.

## Disk retention

Disk growth from Plugin releases is retired automatically:

- Every `plugins.generation_retention_interval` the Service asks each Device
  to retire Plugin generations no recoverable session pins. The Service also
  keeps every generation a worker it currently observes was launched with,
  and the Device keeps every generation a resident Session there was launched
  with (its launch registry and each live worker's self-reported launch),
  whatever the Service pins: a worker generation cutover relaunches each
  registered Session on its exact generation, and a surviving worker is
  reconciled with the session record only on reconnect. A Device without a
  running broker refuses the request rather than guessing. In the same
  request, under the installation lock, the Device removes artifact-cache
  blobs that no retained generation references and that were not written
  within its `retention.artifact_cache_unreferenced_after`.
- A session whose Device refuses to launch its pinned generation because that
  generation is not installed there (retired before these guards, or pinned
  on another Device) is moved to the installed release by the Provider update
  pass within seconds, through the same gate as an explicit Reload and
  regardless of the update policy; a queued prompt is delivered by reviving
  it. A session that fails the gate keeps its generation and needs a Reset or
  Reload, and the Service logs why.
- Each Device reports its `disk.low_watermark` with its host resources. When
  its available disk falls below that watermark the Service runs an extra
  pass for that Device at once, then waits `plugins.urgent_retention_cooldown`
  before another. A Device without the setting (older release) or with
  `"0B"` never triggers one.

- In the same scheduled pass the Service retires its own Catalog releases
  that nothing resolves any more: no recoverable session pins them, no Device
  reports them installed or targets them in an install operation, the host
  policy does not select them, and they are not among the newest
  `plugins.catalog_keep_releases` versions of their Plugin. A release or
  artifact directory younger than a day is never retired. Every Catalog read
  root is swept, and an artifact directory goes only when no retained release
  in any root still names it. `0` keeps every published release.

The budget is the Device's; the decision is the Service's, because only the
Service knows which generations sessions still pin.

## Remote file buffers

The `file_buffers.*` settings decide which files a remote session keeps a
verified local copy of, so an Edit or Write sends only a hash-checked splice
to the target. They also bound how long and how much of those copies, and of
the target's leftover temporary files, is kept. The Machine projects them to
`<state>/file-buffers.json` for running sessions. See
[`remote-file-buffers.md`](remote-file-buffers.md).
