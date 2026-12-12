# Standalone remote browser

## Context

The owner wants to create a general-purpose remote browser from the Desktop
Create dialog, next to Session (`1`) and Folder (`2`). The owner asked for a
fresh capability that is independent of the existing account browser and
that will later be refactored together with work another session is
building.

What exists today (surveyed at `origin/main` `7bbbdcb6a`):

- **Machine browser** ([`docs/machine-browser.md`](../../../docs/machine-browser.md)):
  one owner-operated Chromium per *browser identity*: a named Provider
  account, a retired legacy card key, or an owner-defined browser share. It
  exists for sign-in and is explicitly "not a general remote desktop". Its
  layers:
  - the signed `machine_browser` Plugin (`plugins/machine-browser`): sealed
    Chromium runtime plus `cowboy-browser-launcher`
    ([`PROTOCOL.md`](../../../plugins/machine-browser/PROTOCOL.md)). The launcher runs each
    instance in its own user, mount, PID and IPC namespaces, with a tmpfs
    profile restored from and published to `--staging-dir`/`--snapshot-dir`,
    a private X server reachable only through a Unix RFB socket, managed
    policy (no DevTools, no extensions, no downloads, `file://` and
    `chrome://` blocked) and the host AppArmor `cowboy-browser-sealed`
    profile (TCP connect only: no listeners, no UDP, no abstract sockets);
  - the core Machine instance manager
    (`components/machine/src/machine_browser/`), keyed by a
    `ProviderAccountId` *key*. `manager.rs::account_dir` only refuses the
    `default` key and prepares `provider-auth/accounts/<key>/`; it never
    prepares a Provider credential scope. The host AppArmor bootstrap profile
    admits snapshot and staging binds by the pattern
    `accounts/*/browser/{snapshots,staging}/gen-*`;
  - Machine protocol 45 (`BrowserOpen/Attach/Lease/Detach/Resize/Navigate/
    Snapshot/Hibernate/Reset/Revoke/Query/State`), all keyed by that key;
  - Controller routes under `/api/provider-accounts/{account}/browser*`
    (`components/server-accounts/src/server/provider_accounts/browser.rs`,
    `browser/{coordinator,viewer,machine_stream,shares,network}.rs`), the
    `browser_placements` table and the account revocation plan;
  - the Web viewer stack (`web/src/machineBrowser/*`). Its API client and
    stream URL are built from `/api/provider-accounts/{account}`
    (`api.ts::accountPath`, `browserStreamUrl`), but the canvas, RFB stream,
    input, clipboard, touch and resize code does not depend on accounts.
- **Precedent for a non-account identity.** Browser shares already run on
  Machines under a Controller-derived key,
  `sha256("cowboy-browser-share-v1\0" ‖ owner ‖ "\0" ‖ share_id)[..16]` as
  a version 8 UUID. The Machine keys the share's profile, instance, fences
  and snapshots by it "like any account key and needs no change". The legacy
  card keys use the same pattern.
- **Desktop.** `CreateVariant = "session" | "folder"`
  (`web/src/CreateVariantPicker.tsx`). Digits `1`/`2` pick a tab and
  `[`/`]` (and `H/L` off text fields) step between tabs. The Stage already
  declares a `"browser"` surface kind (`web/src/desktop/stage/tilingStore.ts`)
  that is only a label stub ("Browser" in `DesktopWorkTabStrip.tsx`) with
  no renderer. Account browsers open on Desktop in `DesktopBrowserModal`
  from the top-bar usage cards. `web/src/desktop/FOCUS.md` "Create" still
  says `1 2 3` pick Session, Draft or Folder, which is out of date.
- **Where browsers run.** Only Machines with the Plugin installed, the host
  AppArmor policy loaded and protocol ≥ 45 report a browser capability.
  Today that is OVH. Its `browser.max_instances` is 1 (Device setting, live
  reload), so an open on a full Machine reclaims an idle detached instance.

## Options & Trade-offs

**A. New Machine-side browser kind (new storage root, new protocol
commands).** Gives the most independence, but needs a Machine release (a
separate maintenance boundary), new host AppArmor mount patterns (Columbus
`machines/ovh`, a high-blast-radius cross-host change) and a protocol bump.
This is heavy for a first version, and the owner has said the work will be
refactored later anyway. Rejected for v1.

**B. Extend the account browser (a "general" pseudo-account or a share
without members).** Takes the least code, but runs against the owner's
"independent" request. It would put a non-account identity into the account
registry, revocation plans, share family rules and `owned_account`, which
are the paths whose correctness protects real credentials. Rejected.

**C. (Chosen) New Controller and Web capability on the unchanged Machine
runtime.** A standalone browser is its own owner-scoped record with its own
table, routes, admission, deletion fence and Web surface. On the Machine it
is just another opaque browser key in its own hash domain, the same
mechanism shares already use. The Machine binary, protocol 45, Plugin
artifact and host policy stay unchanged, so v1 needs only a Controller
release (with a store migration) and a Web release. The cost is a narrow
refactor seam in the Controller (`BrowserSubject`) and Web (`BrowserEndpoint`)
so the account browser's well-tested lower layers (dispatch, observation
cache, viewer relay and continuing authorization, viewer components) serve
both, without either identity's resolution reaching the other.

Sub-decisions:

- **Profile persistence.** Persistent per browser (chosen) or ephemeral
  (wiped at every stop). The Machine stops a detached browser after
  `browser.hibernate_after` (120 s) and every run after `browser.max_runtime`
  (30 min). With an ephemeral profile, every app switch on a phone or every
  half hour would sign the owner out of every site. Tabs are not restored
  either way (`RestoreOnStartup: 5`). Ephemeral mode is deferred (see Open
  questions); "Clear data" (reset) is available from v1.
- **Machine placement.** Fixed at creation (chosen). The profile is
  Machine-local, and moving it would need a cross-Machine snapshot copy that
  no layer supports.
- **Where it shows.** As a Sessions-tree row that opens a Stage work tab
  (chosen), rather than a Stage tab only or the Desktop modal. A row is what
  "lands beside the current session/folder" means, survives reloads, and
  gives a place to show running state. The Stage tab lets the browser sit in
  a pane next to a session, which the modal cannot do.
- **List transport.** A REST list (chosen for v1) rather than a new product
  sync dataset. There are a handful of rows and one owner. The list is
  re-read after every local mutation, on window focus and on reconnect.
  Cross-device updates arrive on the next refresh; a sync dataset is the
  integration seam.

## Decision & Invariants

### Identity and record

A **standalone browser** is an owner-scoped row in a new table
`standalone_browsers` (PostgreSQL and SQLite migrations):

| Column | Meaning |
|---|---|
| `owner_user_id`, `browser_id` | primary key; `browser_id` is `brw-<6>` (`short_id::mint_s("brw")`, req-g10005) |
| `label` | owner-visible name, 1–80 characters after the folder-name normalization rule; default `Browser N` |
| `machine_id`, `instance_id` | the fixed placement; `instance_id` is derived exactly as for accounts from `(owner, key, machine)` |
| `start_url` | optional; it must pass both the Machine's `validate_url` (`components/wire/src/machine_protocol/machine_browser.rs`: `https://` only, ≤ 2048 bytes, no whitespace or control bytes) and the launcher's `navigate` rules (printable ASCII, no quotes or backslashes), and it must parse with a non-empty host. Create and the Controller enforce the same intersection. `http://` is refused in v1 because protocol 45 cannot navigate it |
| `start_navigation_ms` | null until the start page's single navigation is durably claimed (see Lifecycle); never reset |
| `pending_reset_request_id`, `pending_reset_expected_revision` | a Clear data request persisted before dispatch, so the same request id can be retried until the Machine settles it |
| `folder_id` | nullable Sessions-tree folder (top level when null or when the folder no longer exists or is in Trash) |
| `position` | ordering key inside its folder, so the row lands right after the item the owner created it from |
| `profile_revision` | last revision the Machine reported (expected revision for reset) |
| `created_ms`, `revision` | creation time and optimistic-concurrency revision for rename, move and delete |
| `deleting_ms`, `revoke_operation_id` | durable deletion fence (see Lifecycle). `revoke_operation_id` is the Machine revoke id, derived by the Controller as `sbrv-` ‖ the first 16 hex characters of `sha256("cowboy-standalone-browser-revoke-v1\0" ‖ owner ‖ "\0" ‖ browser_id ‖ "\0" ‖ deleting_ms)`. It never equals a client operation id or a reset request id |

Owner-scoped operation receipts live in a second table,
`standalone_browser_operations (owner_user_id, operation_id, request_hash,
result, created_ms)`, written in the same transaction as each create, rename,
move or delete. A replay with the same request hash returns the stored result;
a different hash is `operation_reused`. Rows are pruned after 7 days.

The **browser key** is
`sha256("cowboy-standalone-browser-v1\0" ‖ owner ‖ "\0" ‖ browser_id)[..16]`
formatted as a version 8 UUID with the RFC variant (same construction as
`browser_shares::share_key`, different domain). The key is a Machine-wire
value only. It is never returned to clients, and no client route accepts it.

Limits: at most **8** standalone browsers per owner (`browser_limit`). How
many run at once is not a separate limit: it is the Machine's
`browser.max_instances`, shared with account browsers. An open that finds
every slot taken reclaims an idle detached instance of *any* identity under
the existing reclaim rules, and answers `capacity` when nothing is idle.

### Placement and capability

- At creation the owner picks a Machine from `capable_machines`: Machines
  whose current connection speaks protocol ≥ 45 and reports a capability
  with `available: true` **and `max_instances > 0`**. `Capability.available`
  comes from host checks alone, so a Device configured with
  `browser.max_instances = 0` would otherwise be offered and then refuse
  every open. The standalone eligibility check adds the capacity condition
  to the existing `capable_machines` helper and applies it to create and to
  every open. Hibernate, clear data, delete and reconciliation never require
  it. The
  default is the Machine of the owner's most recently created standalone
  browser if it is still capable, else the single capable Machine, else the
  first in Machine order. With no capable Machine the Browser tab shows why
  and Create is disabled.
- The placement never changes. If the Machine is gone or no longer capable,
  the row stays and shows `browser_machine_unavailable`. Delete then waits
  for the Machine (see Lifecycle).
- The `Open` names no network policy (`network: None`). A Machine that
  enforces `browser.ipv4_only` runs it under its enforced policy as it does
  for every unit. Standalone browsers take no part in Provider network
  gates, share gates or family tables.

### Lifecycle

```text
created ──open──▶ (Machine lifecycle: starting → detached ⇄ attached → stopping → hibernated)
   │                                                   ▲ reset ("Clear data")
   └──delete──▶ deleting (fence) ──BrowserRevoke confirmed──▶ row removed
```

- **Create** inserts the row only; it starts nothing. The Web client opens
  it immediately afterwards (see UI), which is the first `open`.
- **Open** runs under the key's lifecycle lock (the same per-key lock map
  the coordinator keeps for accounts). The Controller re-reads the row
  (exists, owned, not deleting), checks the Service gate, checks the
  capability against the exact connection it dispatches on, and sends
  `BrowserOpen{account_id: key, purpose: Tab}`. An open succeeds when the
  Machine answers a `BrowserState` of `detached` or `attached`. (`ready` is a
  launcher event and never reaches the Controller.)
- **Start page, at most once.** After a successful open, still under the
  lifecycle lock, if `start_url` is set and `start_navigation_ms` is null,
  the Controller first commits `start_navigation_ms` (the durable claim) and
  only then sends `BrowserNavigate`. A crash or connection loss after the
  claim never repeats the navigation. The outcome is reported to the viewer
  as `navigated`, `failed` or `uncertain` ("the start page may not have
  opened"), and none of them fails the open or re-arms the claim. Delivery is
  at most once by design.
- **Close the tab** detaches the viewer. The Machine hibernates after its
  detached grace and publishes the profile snapshot, exactly as for accounts.
- **Hibernate** (explicit), **Navigate**, **Resize** and **Snapshot** reuse
  the account browser's instance-command path with the standalone
  authorization.
- **Clear data**: under the lifecycle lock, the Controller persists
  `pending_reset_request_id` (a Controller-minted `sbrs-` id) and
  `pending_reset_expected_revision` before it dispatches `BrowserReset`.
  It then retries with that same id and revision (on reconnect, from the
  reconciler, or on the owner's retry) until the Machine reports a terminal
  outcome for that id: completed with an advanced `profile_revision`, or
  `superseded`. Only a terminal outcome clears the fields. The Machine
  persists a pending reset before wiping, and it answers `busy` to any other
  operation id until that reset settles
  (`components/machine/src/machine_browser/manager/lifecycle.rs`), so a
  reset id that was lost would block every later reset and revoke. Clear
  data keeps the row, label and placement.
- **Delete** follows the share deletion pattern
  (`browser/shares.rs` deletion and resume path):
  1. One revision-checked transaction sets `deleting_ms` and the derived
     `revoke_operation_id`, and writes the operation receipt. From then on
     every open, attach and command except delete retries is refused.
  2. In the same request, the Controller cancels registered and pending
     viewers of the browser directly, as account disable does. The relay
     checks that cancellation before forwarding each frame in either
     direction, so no frame crosses after the fence commits.
  3. Every revoke attempt (the first, the reconciler and retries) takes the
     key's lifecycle lock, re-reads the row (still deleting, same
     `revoke_operation_id`), and settles any pending reset first with its
     own id (step above). Only then does it send
     `BrowserRevoke{account_id: key, operation_id: revoke_operation_id}` on
     the placement Machine's current connection. Because opens take the same
     lock and re-check the fence, an open admitted before the fence has
     either reached the Machine (and is stopped by the revoke) or is refused.
  4. The row is deleted only on a correlated terminal receipt: a
     `hibernated` answer (reason `revoked`) for that `revoke_operation_id` on the connection
     that was current when the revoke was sent, with an advanced
     `profile_revision`. `busy`, `failed`, a timeout, a connection change or
     any other uncertainty keeps the row deleting for the next attempt. The
     Machine deduplicates by operation id without checking the operation
     kind, so the domain-separated derived id is what keeps a reset's
     receipt or a client id from passing as revoke evidence.
  A reconciler (started like `shares::start_deletion_reconciler`) resumes
  pending deletions and pending resets at Controller start and when the
  placement Machine connects. The Machine keeps
  `accounts/<key>/browser-state.json` (a few hundred bytes) as its fence
  record. This matches account revocation and is accepted.
- **Reconnect inventory.** `refresh_placements` loads standalone placements
  for the connecting Machine together with `browser_placements`, and passes
  their keys to `placements_loaded` and `query_machine`. Session selection,
  memory reclaim and the "unresolved inventory" wait therefore treat a
  running standalone browser exactly like an account browser.

### Isolation

- **Profile, display and process isolation** come from the unchanged
  launcher and instance manager. The browser gets its own unit and cgroup,
  user/mount/PID/IPC namespaces, X server, tmpfs profile, `/tmp`,
  `/dev/shm` and snapshot directory under its own key. The sealed profile
  hides the Machine state root, `/home` and the user runtime directory, so a
  standalone browser cannot read any account's credentials, any account's
  or share's browser profile, or another standalone browser's profile. Two
  standalone browsers never share a key, because the key binds
  `(owner, browser_id)`.
- **Identity separation in the Controller** (the new invariant):
  - Standalone keys never appear in `browser_placements`, account revocation
    plans, share tables, legacy card tables or the Provider account registry.
    Their placement lives only in `standalone_browsers`.
  - Account browser routes refuse a standalone key or id:
    `owned_account` already answers `account_unavailable` for a key that is
    not a registry account, share key or retained legacy card, and v1 adds a
    regression test for it.
  - Standalone routes accept only a `brw-` id the requesting owner owns. A
    Provider account id, share id or browser key is `browser_not_found`.
  - At create and at every open, the Controller refuses (`browser_key_conflict`)
    a derived key that equals a registry account id, a share key or a legacy
    card key of the same owner. This is defense in depth: the hash domains
    are distinct, but adopted legacy cards also use version 8 ids.
  - Clients never see the key. The account wire types cannot carry a `brw-`
    id: `InstanceRef.account_id` and the viewer's outbound
    `BrowserStateEvent` are typed `ProviderAccountId`
    (`components/wire/src/provider_account.rs`,
    `components/wire/src/machine_protocol/machine_browser.rs`), so standalone
    routes use their own client-facing types, `StandaloneInstanceRef
    {browser_id, instance_id, incarnation}` and `StandaloneStateEvent`. Every
    echoed `browser_id` must equal the route's `{id}`
    (`browser_instance_mismatch` otherwise). Translation to and from the key
    happens only at the Machine boundary, for the initial viewer state and for
    every later relayed state update. Account DTOs are unchanged.
- **No Provider coupling.** A standalone browser has no account, family,
  share membership, login binding or Provider network gate. Revoking or
  disabling any Provider account, or disabling `accounts.machine_browser`,
  does not affect it, and it never affects them, apart from the shared
  capacity and memory reclaim above.
- **Network.** The same posture as account browsers, which the owner should
  know before using it as a general browser:
  - egress is the Machine's own address, with outbound TCP to any address,
    DNS over TCP, QUIC and UDP refused, and no listener of any kind;
  - the launcher does not create a network namespace. A page can therefore
    connect to services on the Machine's loopback and private networks, and
    only Chromium's built-in local-network protections stand in the way.
  v1 accepts this and documents it. It requires the gate below to be
  enabled explicitly and the Create form to show a one-line notice. Closing
  it is listed under Open questions (a Plugin policy release that blocks
  loopback and private literal hosts, or a Machine/host change that adds a
  network namespace with egress-only routing).

### Access control

- **Owner-only.** Routes are product routes under `enforce_product_api` with
  owner, device identity and session checks. The viewer `GET` upgrade runs
  the same Origin check as `/ws`. The viewer relay reuses the account
  viewer's continuing authorization (principal re-validation, authorization
  deadline, 25 s heartbeat, lease renewals). The subject check becomes
  "row exists, owned, not deleting; gate open; Machine connection current
  and capable". It is evaluated at pairing, on every renewal and heartbeat,
  and (for the gate and the direct cancellation that delete triggers) on each
  relayed frame. Owner credentials never reach the Machine. The stream token
  binds the owner principal, device, `brw-` id, key, instance, incarnation,
  attachment and `ConnectionToken`, as today.
- **Human caller only.** A static product API bearer resolves to
  `RequestCaller::Automation` with no device identity
  (`components/server-auth/src/server/product_auth_api.rs`), and the account
  viewer refuses only automation *devices*
  (`browser/viewer.rs`). Every standalone mutation (create, rename/move,
  open, navigate, resize, snapshot, hibernate, clear data, delete) and the
  stream upgrade therefore require `caller == Person`: a cookie session
  whose `principal_class` is `human`, or a non-automation device identity.
  Any other caller gets `403 human_required`. Continuing authorization
  re-checks the same caller class, not only the user id, on every
  revalidation. `GET /api/browsers` and the MCP `browsers.list` read are the
  only routes open to automation callers.
- **Service gate.** A new Service configuration setting
  `browsers.standalone` (`"enabled" | "not_enabled"`, default
  `not_enabled`, reload class `Live`), owned by the Controller config file
  (see the "Where a setting belongs" rule). When it is closed, create and
  open are refused (`standalone_browser_disabled`) and live viewers end, but
  hibernate, clear data, delete and the deletion reconciler keep working, so
  closing the gate never strands a unit or a profile. It is independent of
  `accounts.machine_browser`.
- **Machines.** No new capability is advertised. A Machine is eligible
  exactly when it is eligible for account browsers; there is no per-Machine
  opt-in in v1.

### Routes

| Route | Effect |
|---|---|
| `GET /api/browsers` | the owner's rows: id, `revision`, label, Machine, folder, position, deleting, pending reset, `start_navigated`, cached state and reason, `capable_machines`, gate state, `limit` |
| `POST /api/browsers` | create `{operation_id, label?, machine_id, start_url?, folder_id?, after?}`; idempotent through the durable operation receipt (same request hash → stored result, different → `operation_reused`); answers the full row including `revision` |
| `PATCH /api/browsers/{id}` | rename or move `{operation_id, expected_revision, label?, folder_id?, after?}`; answers the row with its new `revision` (`revision_conflict` with the current row otherwise) |
| `GET /api/browsers/{id}/state` | live state (asks the Machine when stopped, as the account state read does) |
| `POST /api/browsers/{id}/{open,navigate,resize,snapshot,hibernate,reset}` | same bodies as the account routes, with the instance named by `brw-` id |
| `DELETE /api/browsers/{id}` | `{operation_id, expected_revision}`; answers `deleting` until the Machine confirms |
| `GET /api/browsers/{id}/stream` | viewer WebSocket (`machine_id`, `instance_id`, `incarnation`, viewport, `takeover`) |

The Machine-side `GET /api/machine/browser-stream` is unchanged. Its stream
token now also identifies standalone subjects.

**Matrix MCP.** v1 exposes a read-only `browsers.list` projection (id,
label, Machine, state). Agent-driven create, open or navigate is not
exposed: the browser is an owner-interactive surface with no automation
surface by design (`docs/machine-browser.md` non-goals). This is the
documented exception to the "typed discovery and scoped AI control" default
for everything except the read and the gate setting. The setting is
discoverable through the existing typed configuration reads.

### UI

**Desktop Create dialog.** `CreateVariant` gains `"browser"`, which is the
third tab, "Browser" (icon `Public`), keycap `3`. Digits `1` `2` `3`,
`[`/`]` and `H/L` (off text fields) select tabs exactly as now. The tab is
shown only on Desktop, and only when the gate is enabled. When the gate is
enabled but no Machine is capable, the tab is shown disabled with the
reason. Fields, in `J` order:

1. **Name** (title field; opens in Insert, like Session's title). The
   placeholder is the default `Browser N`.
2. **Start page**, an optional URL. A bare host gets `https://` prepended
   by the client. An explicit `http://` is refused with "HTTPS only". The
   value must pass the Machine-and-launcher intersection above before
   Create is enabled.
3. **Machine**, a compact choice among `capable_machines` with the default
   rule above. It is hidden when exactly one Machine is capable, and the
   chosen Machine is then shown as hint text.
4. A one-line notice: "Runs on <Machine>; pages can reach that Machine's
   network."
5. Cancel / Create (`Mod+Enter` creates from either mode).

No dropdown is added to the navigator chip. `␣N` still opens Create on
Session, and Browser is `3` away. The location rule is the same as for
Session and Folder: the row lands in the folder under the sidebar cursor,
else the focused folder, else at the top level, positioned directly after
the current item.

**After Create.** The row appears in the Sessions tree, with a globe glyph,
the label, and a muted state suffix (running / hibernated / deleting /
Machine unavailable). The browser opens as a Stage work tab
`{kind: "browser", itemId: "brw-…"}` in the focused pane, and the tab is
focused. Activating the row later focuses its existing tab or opens one.
Only one tab per browser can exist; a second activation focuses the
existing tab. Row actions: Rename, Clear data (with confirmation), Delete
(with confirmation); they are reachable from the row menu and the Command
Palette.

**Stage browser tile.** It renders the shared viewer (canvas, address bar,
toolbar, clipboard) for the `brw-` endpoint. Keyboard ownership follows the
modal's existing capture model: the focused tile captures keys into the
remote page, and `DESKTOP_SHORTCUTS.browserRelease` returns focus to the
cockpit. The tile header always names "Browser · <label> · <Machine>" and
never an account. Closing the tab detaches; it does not delete. Another
device or tab taking over shows the existing takeover notice.

**Mobile (deferred).** Creating a browser on Mobile is out of v1 scope, and
the Create sheet shows no Browser tab. Rows created on Desktop appear in the
Mobile Sessions list and open in the existing `MachineBrowserSheet` through
the same `BrowserEndpoint`. If that turns out to need more than wiring
during implementation, it slips to a follow-up and the Mobile rows are
hidden.

### Code seams (for implementation and later integration)

- **Controller:** a new module `standalone_browsers` (routes, store access,
  admission, deletion reconciler). Inside the browser coordinator, a
  `BrowserSubject` enum (`Account(Resolved)` | `Standalone(StandaloneResolved)`)
  is what `dispatch_open`, `instance_command`, the state read and the viewer
  relay take. Each variant supplies its own `authorize`, key, display id,
  gate and placement store. No account resolution code can produce a
  `Standalone` subject, and the reverse also holds. The module layering
  ratchet must not grow a cycle: the shared lower layer depends on neither
  identity module.
- **Web:** `machineBrowser/api.ts` takes a `BrowserEndpoint { basePath,
  subjectId, title }` instead of an account string (account callers pass
  `/api/provider-accounts/{id}`). A new `web/src/standaloneBrowser/` holds
  the list client, Create form, sidebar row and Stage tile, and reuses the
  viewer, stream, input, clipboard and touch modules unchanged.
- **Integration with the other session's work.** The `standalone_browsers`
  record, the `/api/browsers` route family, `BrowserSubject` and
  `BrowserEndpoint` are the only new surfaces. A later unified browser
  registry can adopt standalone rows as one subject kind without changing
  any Machine profile (the key stays derivable from `(owner, browser_id)`),
  or replace the REST list with a sync dataset. Neither path needs a Machine
  change.

### Invariants

1. A standalone browser is owned by exactly one owner. Every route,
   relay frame and lifecycle command re-checks that ownership.
2. A standalone browser's Machine key is derived only from
   `(owner, browser_id)` in the `cowboy-standalone-browser-v1` domain. It
   never equals, resolves to or is resolvable from any Provider account,
   share or legacy card key, and no client ever sees it.
3. No standalone browser reads or writes another identity's profile,
   credentials, placement, revocation plan or share state. No account
   operation reads or writes a standalone browser.
4. A deleting browser is never opened or attached again. Its row disappears
   only after the Machine confirms the revoke.
5. Closing the gate, losing the Machine or deleting the row never strands a
   running unit: hibernate, delete and reconciliation stay available.
6. v1 requires no change to the Machine binary, protocol 45, the
   `machine_browser` Plugin or host policy.

### Non-goals

- Mobile creation; ephemeral/private profiles; moving a browser between
  Machines; several windows or profiles inside one standalone browser.
- Automation: no DevTools, WebDriver, extensions, downloads, file upload
  dialogs (the Plugin policy is unchanged) or agent-driven navigation.
- Merging with account browsers or browser shares, or letting a standalone
  browser stand in for a sign-in browser.
- A network namespace or loopback blocking (Open question 3).
- Per-Machine opt-in, quotas beyond `browser_limit`, or a sync dataset.

### Phases (implementation slices)

1. **S1 Store and Controller core** (Controller lane): migrations for
   `standalone_browsers` (PostgreSQL + SQLite), key derivation with
   domain-separation tests, the `browsers.standalone` setting, create, list,
   rename/move and delete routes with idempotency and the revision CAS, the
   deletion reconciler, and the `refresh_placements` union.
2. **S2 Subject seam and lifecycle** (Controller lane): `BrowserSubject`
   refactor with no behavior change for accounts (the existing browser test
   suites stay green unchanged), standalone open/state/commands/viewer
   stream, first-open start URL, cross-identity refusal tests, and the MCP
   `browsers.list` read.
3. **S3 Web** (Web lane): the `BrowserEndpoint` refactor, the Create
   "Browser" tab (`3`), the Sessions-tree row, the Stage browser tile with
   keyboard capture/release, the FOCUS.md Create section update, Storybook
   stories for the tab and the tile.
4. **S4 Acceptance and enablement** (operations): enable the gate on the
   Controller and run the acceptance below on OVH. Simultaneous standalone
   and account browsers need `browser.max_instances >= 2` on OVH (Open
   question 4). An attached browser is never reclaimed, so at 1 slot the
   acceptance instead runs the isolation checks sequentially and adds two
   capacity tests: an open refused with `capacity` while the other identity
   is attached, and an open that reclaims the other identity once it is
   detached. Mobile sheet wiring
   follows here or slips per the UI note.

## Migration / Compatibility

- New tables only. No existing row, migration or account path changes
  meaning. Rollback of the Controller leaves the table unread. A
  predecessor Controller rejects the unknown `browsers.standalone` key at
  startup even when its value is `not_enabled`. A rollback therefore first
  removes the key from the Service config (or restores the predecessor's
  config file) and runs the predecessor's `cowboy config check` on it, and
  only then activates the predecessor. The rollback runbook in
  `docs/configuration.md` records this step. Running units
  of a rolled-back Controller are still hibernated by the Machine's own
  grace and runtime cap; their profiles stay on the Machine until a forward
  Controller deletes them.
- The Web lane depends on the Controller lane (routes). It ships after the
  Controller and hides the tab when `GET /api/browsers` is absent (404) or
  the gate is closed. A Controller without a Web release exposes nothing in
  the UI.
- **No Machine maintenance.** The Machine already accepts any non-`default`
  key, and the AppArmor patterns match `accounts/<key>/browser/...`. Machines
  older than protocol 45 are not capable and are never offered.
- `docs/machine-browser.md` gains a short "Standalone browsers" section that
  points to this spec and records the network posture. `docs/configuration.md`
  documents `browsers.standalone`.

## Delta

### ADDED req-sbr4a1: A standalone browser is an owner-scoped identity with a domain-separated Machine key

A standalone browser is an owner-owned record (`brw-` id, label, fixed
Machine, optional start URL, Sessions-tree location) that is independent of
every Provider account, account browser share and legacy card. Its Machine
browser key is derived from `(owner, browser_id)` in the
`cowboy-standalone-browser-v1` domain and is never returned to clients or
accepted by a client route. Creation refuses a key that equals an existing
account, share or legacy key of the owner (`browser_key_conflict`) and
enforces a per-owner limit of 8 (`browser_limit`).

- Verified-by: manual:S1 adds unit tests for key derivation, domain separation against share and legacy keys, the conflict refusal and the per-owner limit

### ADDED req-sbr4a2: Standalone and account browsers never resolve each other

Account browser routes, resolution, placements, revocation plans and share
membership never contain or act on a standalone key. Standalone routes act
only on a `brw-` id owned by the requesting owner. Responses name the
instance by the `brw-` id. Revoking, disabling or deleting a Provider
account or share does not change a standalone browser, and the reverse also
holds; only Machine capacity and memory reclaim are shared.

- Verified-by: manual:S2 adds Controller tests showing account routes refuse a standalone key and id, standalone routes refuse account, share and other-owner ids, and an account revocation plan captures no standalone placement

### ADDED req-sbr4a3: Standalone browsers run on the unchanged sealed Machine runtime

A standalone browser opens only on its creation Machine, which must be
connected with protocol 45 or newer and an available browser capability.
Creation and every open also require the Machine's reported
`max_instances` to be positive. It runs under the same launcher, namespaces,
sealed confinement, Machine network policy and capacity rules as every
Machine browser, and its profile persists as published snapshots under its
own key. The start URL is limited to the intersection of the Machine's
and the launcher's URL rules (HTTPS only). After the first open answers
`detached` or `attached`, the start URL is navigated at most once, behind
a durable claim committed before dispatch. Clear data resets the profile
with the expected revision, behind a persisted request id that is retried
until it settles.

- Verified-by: manual:S4 OVH acceptance opens a standalone browser beside a test account browser and checks the ready confinement evidence, separate profile directories, the start URL on first open only, persistence across hibernate and reopen, and either simultaneous operation at max_instances >= 2 or the sequential checks plus the capacity refusal and reclaim tests at 1

### ADDED req-sbr4a4: Deleting a standalone browser is fenced until the Machine confirms

Delete durably fences the row in one revision-checked transaction, refuses
every later open, attach and command, and cancels live and pending viewers
directly so that no frame is relayed after the fence. Every revoke attempt
holds the browser key's lifecycle lock (the same lock opens take), settles
any persisted Clear data request with its own id first, and uses a
Controller-derived, domain-separated revoke operation id. The row is
removed only on a correlated terminal revoke receipt from the placement
Machine's current connection. `busy`, failure or uncertainty keeps it
deleting. Pending deletions and resets resume after a Controller restart
and when the Machine reconnects. Closing the Service gate never blocks
hibernate, clear data, delete or reconciliation.

- Verified-by: manual:S1 adds store and reconciler tests for the fence, idempotent replay, Machine-offline pending state and resume on reconnect

### ADDED req-sbr4a5: Standalone browsers are owner-only and gated

Every standalone route is an owner product route with device identity and,
for the viewer upgrade, the Origin check. Every mutation and the viewer
upgrade require a human caller; automation bearers and automation devices
are refused (`human_required`), and continuing authorization re-checks the
caller class. Clients address instances only by `brw-` id through
standalone-specific types. The viewer relay keeps the account
viewer's continuing authorization and re-checks ownership, deletion, the
`browsers.standalone` Service gate (default `not_enabled`, independent of
`accounts.machine_browser`) and the Machine connection. Matrix MCP exposes
only a read-only list; open, navigate and create are not agent actions.

- Verified-by: manual:S2 adds route classification and viewer tests that end a live viewer on delete (no frame forwarded after the fence), gate close and Machine reconnect, refuse automation callers (static bearer and automation device) with human_required, and reject a mismatched echoed browser_id

### ADDED req-sbr4a6: Desktop Create offers Browser as the third tab

On Desktop, when the gate is enabled, the Create dialog's Type tabs are
Session `1`, Folder `2` and Browser `3`, with the existing tab grammar. The
Browser form has Name, optional Start page, Machine (hidden when only one is
capable) and a network notice. Create adds a Sessions-tree row next to the
current item, using the same location rule as Session and Folder, and opens
the browser as a focused Stage work tab that names the browser and Machine,
never an account. Mobile shows no Browser tab in v1.

- Verified-by: manual:S3 adds Create dialog tests for tab digits, the hidden or disabled tab states and validation, plus Storybook stories for the tab and the Stage browser tile

## Verification

- Verified-by: check:check-compact
- Verified-by: manual:the existing account browser and share test suites pass unchanged after the S2 subject refactor
- Verified-by: manual:the release receipts show S1+S2 shipped as a Controller release and S3 as a Web release, with no Machine, Plugin or host-policy release
- Verified-by: manual:the S4 OVH acceptance is recorded with receipts; it uses only the designated test account browser for the coexistence checks and never opens, reads or resets the protected accounts' homes (docs/machine-browser.md test-time prohibitions)

## Open questions (owner decision)

1. **Profile persistence.** Persistent per browser with Clear data
   (recommended), or ephemeral by default? Ephemeral loses every sign-in at
   each 120 s detach or 30 min cap.
2. **Where it shows.** A Sessions-tree row plus Stage tab (recommended), or
   a Stage tab only, which is simpler but leaves no durable list on reload.
3. **Network posture.** Accept the account-browser posture for v1 behind the
   default-off gate with a notice (recommended), or block v1 on a Plugin
   policy release that adds loopback and private-network literal hosts to
   `URLBlocklist`. A Plugin release is a separate lane, not Machine
   maintenance, but it is not a complete boundary because DNS names can
   still resolve to private addresses. A real boundary (network namespace
   with egress-only routing) needs Machine and host work and is a follow-up.
4. **Capacity on OVH.** Keep `browser.max_instances = 1` (opening a
   standalone browser can reclaim an idle account browser, and the reverse
   holds too) or raise it to 2 (recommended if OVH memory allows; Device
   setting, live reload, no maintenance).

## Design review record

One design review round (`call-5hj06n7t`, Astra 6.3 High, risk high,
verdict request changes: 5 high and 7 medium). All 12 findings were checked
against the code and folded in. They cover: revokes serialized with opens
under the lifecycle lock; a persisted Clear data request id settled before
revoke; a derived, domain-separated revoke id with a correlated terminal
receipt; a human-caller requirement; the config-key rollback step; an
HTTPS-only start page; a durable at-most-once start-page claim keyed on
`detached`/`attached`; standalone-specific client DTOs; `max_instances > 0`
eligibility; durable operation receipts and `revision` in responses;
direct viewer cancellation on delete; and the capacity-aware OVH acceptance.
The reviewer confirmed that the host-network description is accurate.
