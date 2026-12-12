# Unified browsers with OVH-pinned Anthropic identities

## Goal

Owner request (2026-12-12): integrate the shipped standalone browser
(`chg-9c8gx3`) into the browser and account model of the approved
architecture `chg-dn35k8` (Decisions 24-28), and make it impossible for an
Anthropic (Claude) identity to be used in a browser outside OVH, so the
Claude account never appears from two egress addresses. Browser traffic
should leave from OVH wherever the owner has no reason to choose otherwise.

Non-goals: moving any browser profile between Machines; a network proxy or
tunnel for browsers on other Machines (host networking, out of scope); agent
control of browsers; the Browser record table of `chg-dn35k8` Migration
step 6 (it needs the Account columns of step 2 and follows in a later change).

### What is wrong at origin/main 38374bdb1

| Gap | Evidence |
|---|---|
| An own Claude account browser has no host placement check: `machine_for` picks existing placements, then credential Machines, or any capable Machine the owner names for a never-signed-in account, and nothing under `components/server-accounts` consults the host's runtime restrictions | `components/server-accounts/src/server/provider_accounts/browser.rs:227-238,393-528`; `browser/legacy.rs:36-66`; `browser/network.rs:372-381` |
| A share with a Claude member is checked only through `RuntimeRestrictions::allows`, which passes when no restriction is configured (fail-open) | `browser/network.rs:200-217,343-353`; `src/supervisor/runtime_policy.rs:20`; `src/project_placement.rs:55-59` |
| Standalone browsers accept any capable Machine, default to the first capable one or the last one remembered in the browser, and apply no destination rule, so a general browser on hawk or falcon can sign in to claude.ai | `components/server-accounts/src/server/standalone_browsers.rs:200`; `standalone_browsers/lifecycle.rs:82-159`; `web/src/standaloneBrowser/CreateBrowserFields.tsx:17-53` |
| Every browser's new-tab page offers a Claude sign-in tile from one static policy file | `plugins/machine-browser/policy.json` (`NTPShortcuts`) |
| Account browsers open in a Desktop modal; standalone browsers in a Stage tab and a Sessions-tree row; the owner manages them in two places | `web/src/machineBrowser/DesktopBrowserModal.tsx`; `web/src/standaloneBrowser/*` |

## Decisions

### Anthropic identities stay on the pinned Machine (B1)

1. **Pinned family.** A browser identity is *pinned* when it is an own
   account browser of an Account whose Provider is host-pinned (today
   `claude-code`, via `NATIVE_ONLY_PROVIDERS` and the host's
   `RuntimeRestrictions`), or a share with any current member or retained
   family binding of such an Account (the `anthropic` family in
   `browser_families.rs`, including unreadable bindings, which are treated as
   pinned).
2. **Fail-closed placement.** Every open, placement admission, owner Machine
   pick and `capable_machines` listing for a pinned identity requires
   `RuntimeRestrictions::allows_vendor_request` for that Provider and Machine:
   with no restriction configured, or on any other Machine, it is refused
   (`browser_machine_restricted`). This covers never-signed-in accounts,
   existing placements, credential Machines and shares, through one helper
   used by `machine_for`, `ShareGate::admit` and the Machine lists.
3. **Existing violating placements.** A pinned identity's placement on a
   Machine the rule refuses is never opened again. The owner sees it in the
   account card with "Reset on <Machine>" (the existing person-only reset,
   which clears that profile); the Controller logs one structured warning per
   such placement at startup. No profile is moved.
4. **Destination guard elsewhere.** Every browser that runs on a Machine
   outside the pinned Machine set (standalone browsers and unpinned account
   or share browsers) blocks the pinned vendors' sign-in and app hosts:
   `claude.ai`, `*.claude.ai`, `claude.com`, `*.claude.com`, `anthropic.com`,
   `*.anthropic.com`. The host list is code-owned next to the family table,
   versioned, and derived from pinned families, not from Provider manifests.
   The Controller sends it on `Open` as a new optional field
   (`destination_block: Vec<String>`); the Machine passes it to the launcher,
   which writes one merged `policy.json` (static policy plus these hosts
   appended to `URLBlocklist`, and the Claude `NTPShortcuts` tile removed) into
   the instance's read-only policy mount. The guard is defense in depth; the
   guarantee is Decision 2 (pinned cookies never exist elsewhere).
5. **Capability and fail-closed rollout.** Machines advertise
   `browser.destination_block_v1` in the browser capability. The Controller
   sends `destination_block` only to Machines that advertise it, and refuses
   to open a browser outside the pinned Machine set on a Machine that does not
   (`browser_destination_guard_unavailable`), so an older Machine can never
   run an unguarded browser there. Release order: Machine and Plugin first,
   then Controller.

### Traffic leaves from OVH by default (B1)

6. A new Service setting `browsers.default_machine` (owner-only, Decision 33
   of `chg-dn35k8`; set to `ovh` on this deployment) is the default Machine
   for new standalone browsers and the first candidate for unpinned account
   browsers that have no placement yet. The Create form preselects it instead
   of the first capable Machine or the remembered one, and choosing another
   Machine shows one line: "Traffic leaves from <Machine>; Claude and
   Anthropic sites are blocked there."
7. Capacity is unchanged: OVH's `browser.max_instances` is a host setting
   outside this change. The owner decides separately whether to raise it
   (see Open question).

### One browser surface (B2)

8. **Read-only unified list.** `GET /api/browsers` returns every Browser of
   the owner with its origin (`account`, `shared`, `general`), label,
   Machine(s), state and linked Account labels, projected from today's
   tables (account placements, shares, standalone rows). Keys are never
   returned. Mutations keep their origin's existing routes and rules; this
   change adds no cross-origin write.
9. **Sessions tree and Stage.** The Sessions-tree Browser rows and the Stage
   browser tab of `chg-9c8gx3` show all three origins. Opening an account or
   shared Browser on Desktop uses the Stage tab through the existing account
   and share viewer routes; `DesktopBrowserModal` stays only for sign-in
   flows that need a modal and for mobile.
10. **Account card.** Each Account card shows its linked Browser (its own
    browser, or the share it is a member of) with Open (Stage tab) and
    Change (today's share join/leave dialog, person-only).
11. **Pinned marking.** Pinned Browsers show "OVH only" and offer no Machine
    choice; general Browsers on other Machines show the destination-guard
    note.

### Order

B1 ships first (it closes a live gap), as Machine/Plugin release then
Controller release. B2 is Web plus a read-only Controller route and can ship
after B1. The Browser records of `chg-dn35k8` step 6 come later and reuse
Decisions 1-5 unchanged.

## Open question for the owner

- Raise OVH `browser.max_instances` from 1 so a general browser and an account
  browser can run at once? It is a Columbus host setting (memory budget on
  OVH), not part of this change.

## Delta

### ADDED req-brx4p1: Pinned browser identities run only on the pinned Machine

In `specs/domains/accounts/provider-account-admission-and-acceptance.md`: an
own account browser of a host-pinned Provider's Account, and a share with any
member or retained family binding of such an Account (unreadable bindings
count), opens, is placed and is offered only on a Machine for which
`RuntimeRestrictions::allows_vendor_request` holds; without a configured
restriction it is refused everywhere (`browser_machine_restricted`). Existing
placements that violate this are never opened again and can be reset by a
person.

- Verified-by: manual:planned B1 — test:components/server-accounts/src/server/provider_accounts/browser.rs::pinned_account_browser_placement_matrix
- Verified-by: manual:planned B1 — test:components/server-accounts/src/server/provider_accounts/browser/network.rs::share_with_pinned_member_or_binding_fails_closed

### ADDED req-brx4p2: Browsers outside the pinned Machines block pinned vendor hosts

In `specs/domains/standalone-browsers.md`: every browser opened on a Machine
outside the pinned Machine set carries the code-owned pinned-vendor host
list in `Open.destination_block`; the launcher merges it into the instance's
single read-only `policy.json` (`URLBlocklist`, Claude new-tab tile removed).
The Controller refuses such an open on a Machine without
`browser.destination_block_v1`.

- Verified-by: manual:planned B1 — test:components/server-accounts/src/server/standalone_browsers/lifecycle.rs::open_outside_pinned_machines_requires_destination_guard
- Verified-by: manual:planned B1 — test:plugins/machine-browser/launcher/src/policy.rs::merged_policy_blocks_pinned_vendor_hosts
- Verified-by: manual:planned B1 — test:components/wire/src/machine_protocol/machine_browser.rs::open_destination_block_is_optional_and_omitted_when_empty

### ADDED req-brx4p3: The default browser Machine is owner-configured

In `specs/domains/standalone-browsers.md`: `browsers.default_machine` is a
person-only Service setting; the Create form preselects it and states the
egress and guard consequence of choosing another Machine.

- Verified-by: manual:planned B1 — test:components/server-agent-api/src/server/agent_api/control_tests.rs::browsers_default_machine_is_person_only
- Verified-by: manual:planned B1 — story:web/src/standaloneBrowser/CreateBrowserFields.stories.tsx::DefaultMachine

### ADDED req-brx4p4: One read-only Browser list across origins

In `specs/domains/standalone-browsers.md`: `GET /api/browsers` lists account,
shared and general Browsers with origin, label, Machines, state and linked
Account labels and never a Machine-wire key; Desktop opens all origins in the
Stage tab through each origin's own routes.

- Verified-by: manual:planned B2 — test:components/server-accounts/src/server/standalone_browsers.rs::unified_list_projects_all_origins_without_keys
- Verified-by: manual:planned B2 — story:web/src/standaloneBrowser/StandaloneBrowserTile.stories.tsx::AccountOrigin

## Verification

- Verified-by: manual:B1 acceptance on OVH and hawk with test accounts only — a pinned test account browser refuses hawk, a hawk general browser cannot load claude.ai, an OVH general browser can
- Verified-by: check:check-compact
