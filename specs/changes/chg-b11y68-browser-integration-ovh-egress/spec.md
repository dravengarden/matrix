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

Design review round 1: Neon High `call-kr6z19yc` (3 critical, 4 high, all
folded in below).

### Anthropic identities stay on the pinned Machine (B1)

1. **Pinned identity.** A browser identity is *pinned* when it is an own
   account browser of an Account whose Provider is host-pinned (today
   `claude-code`), or a share whose current members **or retained family
   bindings** include the `anthropic` family. Pinning is decided by family
   (`browser_families.rs`), not by a resolvable Provider id, so a revoked
   Claude member's retained binding and a retired `card:anthropic` binding
   keep the share pinned. Unreadable bindings keep today's stronger rule (the
   share is admitted nowhere until a confirmed reset).
2. **One fail-closed admission check on every path.** A single helper
   `pinned_machine_allowed(identity, machine)` requires
   `RuntimeRestrictions::allows_vendor_request` for the pinned Provider
   (refused when no restriction is configured). For pinned identities it is
   evaluated by: `machine_for` (every candidate, including owner picks for
   never-signed-in accounts), `capable_machines`, `ShareGate::admit`,
   `network::gate`/`admitted_on` (which today return no gate for own
   browsers), `viewer::attach`, `AccountSubject::still_admitted`, every
   `instance_command` (navigate, resize, snapshot, hibernate excepted as a
   narrowing stop), Machine instance adoption after restart, and the named
   sign-in paths `login::prepare` and `login::options_value` (which today use
   the fail-open `runtime_allowed`). A refusal is `browser_machine_restricted`.
3. **Running violators are stopped.** On Controller start and on every
   restriction or membership change, a reconciler hibernates any running
   instance of a pinned identity on a Machine the helper refuses and ends its
   viewers.
4. **Retiring a violating placement.** Reset clears a profile but keeps the
   `browser_placements` row, which would leave a share stuck on that Machine.
   A new person-only operation, *retire placement*, revokes the identity's
   profile on that one Machine through the existing revocation dispatch and
   deletes the placement row only on Machine-confirmed revocation evidence;
   the identity can then be placed on the pinned Machine. The account card
   offers it for each violating placement; the Controller logs one warning per
   violating placement at startup. No profile is moved or copied.
5. **Destination guard elsewhere, as a signed policy variant.** The
   `machine-browser` Plugin ships a second static policy artifact,
   `policy-guarded.json`: the current policy plus `URLBlocklist` entries
   `claude.ai`, `claude.com` and `anthropic.com` (Chromium host filters
   without a leading dot also block every subdomain) and without the Claude
   `NTPShortcuts` tile. The launcher gains `--policy-variant guarded`, which
   bind-mounts that artifact instead of `policy.json`; the Machine verifier
   (`verify::check_policy_bind`) accepts exactly the artifact of the variant
   it launched and rejects the other. A Controller test asserts the guarded
   host list equals the code-owned list derived from pinned families. Every
   browser started on a Machine outside the pinned Machine set (standalone,
   unpinned account and share browsers) uses the guarded variant. The guard
   is defense in depth; Decision 2 is the guarantee.
6. **Rollout in reader-first order.** `Capability`, `Open`, `StateEvent`,
   `InstanceRecord` and the Plugin's `MachineBrowserContract` /
   `MachineBrowserRuntime` / `MachineBrowserPolicy` are all
   `deny_unknown_fields`, so every new field ships behind a reader first:
   - **Step 1, Controller reader:** the Controller's Plugin catalog accepts an
     optional `policy_variants` map in the runtime contract
     (`{"default": "policy.json", "guarded": "policy-guarded.json"}`,
     artifact-relative paths) and Machine protocol version N+1 with an
     optional `Open.policy_variant` and an optional reported
     `policy_variant` on `StateEvent`; it emits none of them.
   - **Step 2, Machine and Plugin:** the Machine accepts protocol N+1, passes
     `--policy-variant` to the launcher, records the launched variant in
     `InstanceRecord`, reports it in `StateEvent`, and its policy bind check
     verifies exactly the artifact the contract maps that variant to. The new
     Plugin release (with `policy-guarded.json` and the contract map) is
     published only after step 1 is deployed. On each host the Machine is
     upgraded before the Plugin is installed, and a default open passes the
     mapped file through the existing `--policy-file` flag rather than a new
     flag, so an older launcher never sees an unknown argument.
   - **Step 3, Controller enable:** the Controller sends
     `Open.policy_variant = guarded` for every browser on a non-pinned Machine
     whose protocol is N+1 and whose installed Plugin declares the variant.
     On a non-pinned Machine without both it refuses to start, attach to or
     command any browser (`browser_destination_guard_unavailable`).
7. **Running and adopted instances.** On a non-pinned Machine, attach,
   `still_admitted` and every driving command require the instance's reported
   variant to be `guarded`; an instance that reports `default` or no variant
   (started before step 3, or adopted after a Machine restart) is refused and
   hibernated by the reconciler, never reused. Pinned identities follow
   Decisions 2-3 on the pinned Machine.

### Traffic leaves from OVH by default (B1)

8. A new Service setting `browsers.default_machine` (classified
   `ConfigWriteClass::OperatorHostOnly` like other host placement settings, so
   agent callers cannot write it; set to `ovh` on this deployment) is the default Machine for
   new standalone browsers and the first candidate for unpinned account
   browsers that have no placement yet. The Create form preselects it instead
   of the first capable or remembered Machine; choosing another Machine shows
   one line: "Traffic leaves from <Machine>; Claude and Anthropic sites are
   blocked there."
9. Capacity is unchanged: OVH's `browser.max_instances` is a host setting
   outside this change (see Open question).

### One browser surface (B2, after B1 and after `chg-zq1ncj`)

`chg-zq1ncj` (person-only account, browser and Service writes; drafted on
branch `cowboy/sess-avvymbra`, awaiting owner approval) makes share
join/leave person-only. B2's Change action ships only after `chg-zq1ncj` is
merged and deployed; until then the account card shows the linked Browser
with Open only.

10. **A new read-only index, not a wider list.** `GET /api/browsers` and MCP
   `browsers.list` stay exactly as `chg-9c8gx3` shipped them (standalone only,
   `brw-` ids, the limit of 8). A new `GET /api/browser-index` returns every
   Browser with its origin (`account`, `shared`, `general`), label, Machine(s),
   state, pinned flag and linked Account labels, with origin-scoped ids
   (account id, share id, `brw-` id) and never a Machine-wire key.
11. **Sessions tree and Stage.** The Sessions tree and Stage tab show all
    three origins from the index. Account Browsers open through the account
    browser routes; shared Browsers open through the share's member account
    routes, exactly as account cards open them today (the owner chooses the
    member when there are several). Standalone routes, ids and limits are
    unchanged. `DesktopBrowserModal` stays for sign-in flows and mobile.
12. **Account card.** Each Account card shows its linked Browser (own or the
    share it belongs to) with Open (Stage tab) and Change (today's share
    join/leave, which `chg-zq1ncj` makes person-only; B2 ships after it).
13. **Pinned marking.** Pinned Browsers show "OVH only" and offer no Machine
    choice; Browsers on other Machines show the destination-guard note.

### Order

B1 ships first (it closes a live gap) in the three steps of Decision 6:
Controller reader, then Machine protocol and Plugin, then Controller enable. B2 is Web plus one read-only Controller route and ships
after B1 and `chg-zq1ncj`. The Browser records of `chg-dn35k8` step 6 come
later and reuse Decisions 1-6 unchanged.

## Open question for the owner

- Raise OVH `browser.max_instances` from 1 so a general browser and an account
  browser can run at once? It is a Columbus host setting (memory budget on
  OVH), not part of this change.

## Delta

### ADDED req-brx4p1: Pinned browser identities run only on the pinned Machine

In `specs/domains/accounts/provider-account-admission-and-acceptance.md`: an
own account browser of a host-pinned Provider's Account, and a share whose
members or retained bindings include the `anthropic` family, is opened,
placed, offered, attached, commanded, adopted and signed in only on a Machine
for which `RuntimeRestrictions::allows_vendor_request` holds; without a
configured restriction it is refused everywhere (`browser_machine_restricted`).
Running violators are hibernated, and a person can retire a violating
placement through Machine-confirmed revocation.

- Verified-by: manual:planned B1 — test:components/server-accounts/src/server/provider_accounts/browser.rs::pinned_account_browser_placement_matrix
- Verified-by: manual:planned B1 — test:components/server-accounts/src/server/provider_accounts/browser/network.rs::share_with_pinned_member_or_binding_fails_closed
- Verified-by: manual:planned B1 — test:components/server-accounts/src/server/provider_accounts/browser/viewer.rs::pinned_attach_and_commands_refuse_restricted_machines
- Verified-by: manual:planned B1 — test:components/server-accounts/src/server/provider_accounts/login.rs::pinned_sign_in_fails_closed_without_restriction
- Verified-by: manual:planned B1 — test:components/server-accounts/src/server/provider_accounts/browser.rs::retire_placement_removes_row_only_on_revocation_evidence

### ADDED req-brx4p2: Browsers outside the pinned Machines block pinned vendor hosts

In `specs/domains/standalone-browsers.md`: every browser started on a Machine
outside the pinned Machine set runs the signed `guarded` policy variant
(`URLBlocklist` `claude.ai`, `claude.com`, `anthropic.com`; no Claude new-tab
tile), verified by the Machine's policy bind check; the Controller refuses to
start a browser there when the Machine's protocol or installed Plugin cannot
select the variant, and never reuses a default-variant instance there.

- Verified-by: manual:planned B1 — test:components/server-accounts/src/server/standalone_browsers/lifecycle.rs::open_outside_pinned_machines_requires_guarded_variant
- Verified-by: manual:planned B1 — test:components/machine/src/machine_browser/verify.rs::policy_bind_accepts_only_the_launched_variant
- Verified-by: manual:planned B1 — test:components/server-accounts/src/server/provider_accounts/browser/families.rs::guarded_policy_hosts_match_pinned_families

### ADDED req-brx4p3: The default browser Machine is owner-configured

In `specs/domains/standalone-browsers.md`: `browsers.default_machine` is a
person-only Service setting; the Create form preselects it and states the
egress and guard consequence of choosing another Machine.

- Verified-by: manual:planned B1 — test:components/server-agent-api/src/server/agent_api/control_tests.rs::browsers_default_machine_is_person_only
- Verified-by: manual:planned B1 — story:web/src/standaloneBrowser/CreateBrowserFields.stories.tsx::DefaultMachine

### ADDED req-brx4p4: One read-only Browser list across origins

In `specs/domains/standalone-browsers.md`: a new read-only
`GET /api/browser-index` lists account, shared and general Browsers with
origin, origin-scoped id, label, Machines, state, pinned flag and linked
Account labels and never a Machine-wire key; `GET /api/browsers` and MCP
`browsers.list` are unchanged; Desktop opens all origins in the Stage tab
through each origin's own routes.

- Verified-by: manual:planned B2 — test:components/server-accounts/src/server/standalone_browsers.rs::browser_index_projects_all_origins_without_keys_and_leaves_list_unchanged
- Verified-by: manual:planned B2 — story:web/src/standaloneBrowser/StandaloneBrowserTile.stories.tsx::AccountOrigin

## Verification

- Verified-by: manual:B1 acceptance on OVH and hawk with test accounts only — a pinned test account browser refuses hawk, a hawk general browser cannot load claude.ai, an OVH general browser can
- Verified-by: check:check-compact
