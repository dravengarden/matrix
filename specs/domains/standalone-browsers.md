---
description: Read before changing standalone Machine browsers, their Controller routes, browser keys, deletion fence, gate or Desktop entry points.
---

# Standalone browsers

Owner-created general-purpose Machine browsers that belong to no Provider
account, browser share or legacy card. They run on the unchanged Machine
browser runtime ([`docs/machine-browser.md`](../../docs/machine-browser.md),
"Standalone browsers") under a Controller-derived key of their own.

### req-sbr4a1: A standalone browser is an owner-scoped identity with a domain-separated Machine key

A standalone browser is an owner-owned record (`brw-` id, label, fixed
Machine, optional start URL, Sessions-tree location) that is independent of
every Provider account, account browser share and legacy card. Its Machine
browser key is derived from `(owner, browser_id)` in the
`cowboy-standalone-browser-v1` domain and is never returned to clients or
accepted by a client route. Creation refuses a key that equals an existing
account, share or legacy key of the owner (`browser_key_conflict`) and
enforces a per-owner limit of 8 (`browser_limit`).

- Verified-by: test:components/store/src/store/standalone_browsers_tests.rs::the_browser_key_is_domain_separated_from_shares_and_legacy_cards
- Verified-by: test:components/store/src/store/standalone_browsers_tests.rs::standalone_browsers_are_receipted_fenced_and_limited

### req-sbr4a2: Standalone and account browsers never resolve each other

Account browser routes, resolution, placements, revocation plans and share
membership never contain or act on a standalone key. Standalone routes act
only on a `brw-` id owned by the requesting owner. Responses name the
instance by the `brw-` id. Revoking, disabling or deleting a Provider
account or share does not change a standalone browser, and the reverse also
holds; only Machine capacity and memory reclaim are shared.

- Verified-by: test:components/server-accounts/src/server/standalone_browsers/lifecycle_tests.rs::standalone_and_account_browsers_never_resolve_each_other
- Verified-by: test:components/server-accounts/src/server/standalone_browsers/tests.rs::clients_name_instances_by_browser_id_and_never_see_the_key

### req-sbr4a3: Standalone browsers run on the unchanged sealed Machine runtime

A standalone browser opens only on its creation Machine, which must be
connected with protocol 45 or newer and an available browser capability.
Creation and every open also require the Machine's reported
`max_instances` to be positive. It runs under the same launcher, namespaces,
sealed confinement and capacity rules as every Machine browser. Its own
key holds its published snapshots. On a Machine authorized for Claude,
standalone Open requires verified IPv4-only confinement under the
[remote browser contract](../architecture/platform-topology.md#req-b7m4rx-owner-operated-remote-browsers).
All other Machines block Claude and Anthropic destinations and default to
dual-stack unless the Device enforces IPv4. Reopening after the override is lifted follows the
same snapshot and replacement rules as an account browser.
The start URL is limited to the intersection of the Machine's
and the launcher's URL rules (HTTPS only). After the first open answers
`detached` or `attached`, the start URL is navigated at most once, behind
a durable claim committed before dispatch. Clear data resets the profile
with the expected revision, behind a persisted request id that is retried
until it settles.

All Claude and Anthropic browsing, including sign-in, verification and
ordinary use in standalone browsers, must run on the Machine the operator
designates for those accounts, through that Machine's approved native public
egress. Never open those pages on another Machine or the viewer device. Use a
separate standalone browser for each Claude account.

- Verified-by: manual:Before opening Claude or Anthropic pages, verify the browser runs on the designated Machine with approved native public egress and has a dedicated profile for the intended account.

- Verified-by: test:components/server-accounts/src/server/standalone_browsers/lifecycle_tests.rs::a_standalone_browser_opens_on_its_machine_and_navigates_its_start_page_once
- Verified-by: test:components/server-accounts/src/server/standalone_browsers/lifecycle_tests.rs::creation_needs_the_gate_and_a_machine_with_a_browser_slot
- Verified-by: test:components/server-accounts/src/server/standalone_browsers/tests.rs::start_pages_satisfy_both_the_machine_and_the_launcher
- Verified-by: manual:2026-12-12 Studio acceptance (owner-approved): created, opened with the start page once, hibernated, reopened from snapshot, reclaimed by a second standalone browser at max_instances 1, cleared and deleted with the derived revoke receipt; the designated test account was disabled, so the account-browser coexistence checks were not run. S4 Studio acceptance opens a standalone browser beside a test account browser and checks the ready confinement evidence, separate profile directories, the start URL on first open only, persistence across hibernate and reopen, and, at Studio's unchanged max_instances of 1, the sequential checks plus the capacity refusal and reclaim tests
- Verified-by: test:components/machine/src/machine_browser/manager/tests.rs::an_ipv4_only_device_runs_every_unit_ipv4_only_and_reports_it

### req-sbr4a4: Deleting a standalone browser is fenced until the Machine confirms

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

- Verified-by: test:components/server-accounts/src/server/standalone_browsers/lifecycle_tests.rs::deletion_stays_fenced_until_the_machine_confirms_the_revocation

### req-sbr4a5: Standalone browsers are owner-only and gated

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

- Verified-by: test:components/server-accounts/src/server/standalone_browsers/tests.rs::only_a_person_drives_a_standalone_browser
- Verified-by: manual:a viewer cancelled by delete forwards no further frame (relay checks cancellation before each frame); gate close and Machine reconnect end it through the shared continuing authorization

### req-sbr4a6: Desktop Create offers Browser as the third tab

On Desktop, when the gate is enabled, the Create dialog's Type tabs are
Session `1`, Folder `2` and Browser `3`, with the existing tab grammar. The
Browser form has Name, optional Start page, Machine (hidden when only one is
capable) and a network notice. Create adds a Sessions-tree row next to the
current item, using the same location rule as Session and Folder, and opens
the browser as a focused Desktop workspace tab (`browser:<id>`, rendered in
the main pane) that names the browser and Machine, never an account.

The Sessions tree keeps foldered browsers in their folders and groups root
browsers after the workspace rows under Browsers. Its locally remembered
disclosure shows the running count even when folded. Running browsers lead,
followed by placed accounts, shared profiles and general browsers. Other
accounts expands to reveal accounts without a placement or running browser.
The Desktop shortcut opens the gated Browser tab at the root. Rows distinguish
the Machine and lifecycle from placement and destination restrictions.

Mobile Create keeps its existing tabs. Mobile Sessions lists the owner's
existing standalone browsers in their folders. Tapping a browser row closes
the drawer and opens that browser over the current session. Closing the
viewer detaches and returns to the session. The row opens only the standalone
browser route. The viewer names the browser and Machine and offers the
touch keyboard, navigation, paste, address paste and remote clipboard.

- Verified-by: test:web/src/standaloneBrowser/standaloneBrowser.test.ts::start_pages_are_https_pages_the_machine_and_the_launcher_accept
- Verified-by: test:web/src/sessions/SessionListRows.test.ts::root_browsers_follow_sessions_in_one_section
- Verified-by: test:web/src/standaloneBrowser/standaloneBrowser.test.ts::browser_rows_join_the_sessions_tree_in_their_folder
- Verified-by: story:storybook/src/stories/App/StandaloneBrowser.stories.tsx::CreateBrowser
- Verified-by: story:storybook/src/stories/App/StandaloneBrowser.stories.tsx::MobileTile
- Verified-by: test:web/src/standaloneBrowser/standaloneBrowser.test.ts::mobile_browser_rows_follow_folder_expansion_and_keep_the_standalone_key
- Verified-by: test:web/src/standaloneBrowser/browserPresentation.test.ts::mobile_browser_rows_offer_open_only
- Verified-by: story:storybook/src/stories/App/MatrixLiveApp.stories.tsx::MobileBrowserSessions

### req-brc4p1: Browser admission keeps a session reserve

A browser open is admitted only if
the Device headroom, after every outstanding reservation and the browser's
budget, still holds `max(512 MiB, browser.session_reserve)`; worker admission
keeps the 512 MiB floor.

- Verified-by: test:components/machine/src/launch_ledger.rs::browser_admission_keeps_session_reserve_and_workers_keep_floor

### req-brc4p2: Browsers yield memory to workers

A browser is granted at most
`browser.memory_initial` at open and grows in 256 MiB ledger-reserved steps up
to `browser.memory_max` only while the session reserve holds; a worker launch
short of memory first hibernates detached browsers before refusing; a browser open
short of memory runs make-room before refusing; the Web viewer detaches a view
hidden for 10 minutes.

- Verified-by: test:components/machine/src/machine_browser/manager/supervision.rs::budget_grows_in_reserved_steps_and_never_past_session_reserve
- Verified-by: test:components/machine/src/machine_browser/unit.rs::raise_is_invocation_bound_and_stale_dropins_are_reverted_before_start
- Verified-by: test:components/config/src/tests.rs::memory_initial_zero_keeps_existing_byte_order_valid
- Verified-by: test:components/machine/src/machine_browser/manager/eviction.rs::memory_short_open_and_worker_wait_hibernate_detached_browsers_first
- Verified-by: test:web/src/machineBrowser/viewerVisibility.test.ts::hidden_view_detaches_after_ten_minutes
