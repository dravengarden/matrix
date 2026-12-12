# Person-only account, browser and Service writes

## Goal

Ship Decisions 28 and 33 of chg-dn35k8 in the first release. Close both
entry points before introducing new readers. No new Agent, Route, gate,
Browser or confirmation API. Keep existing execution, read redaction and
permission checks. General Browser policy stays with chg-9c8gx3 (req-sbr4a5).
Decisions 34–35 introduce no override or translation
surface here.

### Inventory and test matrix at e4e8b1509

Paths below use A = `components/server-agent-api/src/server/agent_api`,
P = `components/server-accounts/src/server/provider_accounts`,
R = `components/server-accounts/src/server/routes.rs`. HTTP suffixes follow
`/api/provider-accounts`, with `/{account_id}` abbreviated as `/:id`.
MCP names in the table have prefix `accounts.` unless qualified otherwise.
Each row supplies parameter cases for the named suites below.

Direct actions run through A/actions.rs:1127–1136 and A/account_actions.rs:111.
Control writes use A/control/apply.rs:44 before reservation, A/control.rs:468,
507 and 1003 at admission and dispatch, and the product handler with the
Agent caller from A/control.rs:61. Validate the same typed variant at both
layers before any effect. An owner string passed to a domain function loses
caller information. Check before that conversion. Keep public deserialization
closed to `BeginRevocation` and `BindIdentity`.

| Suite | MCP adapter | HTTP method, route and handler | Cases |
| --- | --- | --- | --- |
| Registry | `update` A/account_actions.rs:191 | PUT root R:10 P.rs:382 | Person only for `create`, `set_default`, true `set_enabled`, true `set_browser_enabled`, `create_browser_share`, `rename_browser_share`, `delete_browser_share`, `set_browser_share` with an id or null. Keep `rename` and both false cases including browser hibernation. See `components/store/src/store/provider_accounts.rs:78–148`. |
| Control | `control` A/control/account_routes.rs:15 | POST /:id/controls R:72 P/controls/http.rs:47 | Person only for `admit`, `clear`, `unblock`, `logout`. Keep `unadmit`, `block`, `stop_units` with existing owner, confirmation and fence checks (enum at :12). |
| Login | `login_start` A/account_actions.rs:73,188 | POST /:id/login R:66 P/login.rs:131 | Person only across sign-in methods. |
| Login | `promote_native_login` A/account_actions.rs:60,188 | POST /:id/promote-native-login R:57 P/portable/promotion.rs:88 | Person only for native promotion. |
| Login | HTTP only | POST /:id/credentials R:62 P/portable.rs:130 | Direct secret submission establishes the same portable access. Require a person before commit. |
| Transition | `transition_plan` A/account_actions.rs:119,212 | No HTTP plan route. P/transitions.rs:60 | Person only. No new agent intent even with a valid target login receipt. |
| Revoke | `revoke` A/account_actions.rs:172 | POST /:id/revocation R:33 P/lifecycle.rs:122 | Person only before starting revocation. |
| Browser | `browser_reset` A/control/browser_routes.rs:34 | POST /:id/browser/reset R:111 P/browser.rs:1465 | Person only for all reachable placement types, including retained profiles. |
| Recovery | `transition_reconcile`, `reconcile` A/account_actions.rs:120,132 | POST /:id/revocation/reconcile R:39 P/lifecycle.rs:163. Transition recovery P/transitions.rs:111 has no HTTP counterpart. | Keep existing operation recovery, including stop retries. Never create a plan or start revocation via resume. |
| Recovery | `login_cancel`, `login_cancel_request` A/account_actions.rs:160,159 | DELETE /login-operations/{operation} R:43 P/login.rs:200 and /:id/logins/{request} R:52 P/login/continuation.rs:40 | Keep scoped cancellation. |
| Browser | `browser_open`, `browser_navigate`, `browser_snapshot`, `browser_hibernate` A/control/browser_routes.rs:14,19,24,29 | POST /:id/browser/{open,navigate,snapshot,hibernate} R:90,94,102,106 P/browser.rs:1327,1352,1419,1442 | Preserve account and shared rules. POST /:id/browser/resize and GET /:id/browser/stream R:98,115 unchanged. |
| Reads | `list`, `transition_status`, `revocation_status`, `logins`, `login_status`, `usage`, `browser`, `login_options` A.rs:402,409,426,437,451,478,479,487 and receipt A/actions.rs:1339 | GET root, /usage, /:id/usage, /:id/revocation, /login-operations/{operation}, /:id/logins, /:id/logins/{request}, /:id/login, /:id/browser R:10,16,20,33,43,48,52,66,86 | Keep redacted reads including MCP-only transition status. Keep `cache_metrics` A/control/context_routes.rs:70 and `components/server-routes/src/lib.rs:210`. |
| Usage | `usage.account_reset`, `usage.account_reset_schedule`, `usage.account_reset_cancel` A/control/account_routes.rs:20,25,30 | POST /:id/usage/reset R:24, PUT and DELETE /:id/usage/reset/schedule R:28, POST /:id/usage R:20 | Keep existing checks for usage operations. Browser reset is a separate operation. |

### Provider and Plugin authentication aliases

Run the HTTP caller matrix twice, once for each base
`/api/providers/{id}/auth` and `/api/plugins/{id}/auth`. Both mount the
same handlers in `components/server-runtime/src/server/provider_api.rs`
(H) through `components/server-routes/src/lib.rs` (T). They bypass the
named-account router. Apply the same person predicate inside the handlers,
adding `Extension<AuthenticatedProductRequest>` to commit and logout.
Check before catalog lookup, executor interaction, vault changes or fan-out.

| Method and suffix | Providers / Plugins | Handler | HTTP caller matrix |
| --- | --- | --- | --- |
| POST /start | T:252 / 266 | H:194 `api_provider_auth_start` | Person only, no login reservation or dispatch on refusal. |
| POST /{request_id} | T:256 / 270 | H:460 `api_provider_auth_submit` | Person only, no forwarded code even with a valid request id. |
| POST base | T:248 / 262 | H:44 `api_provider_auth_commit` | Person only, no credential write or distribution. |
| DELETE base | T:248 / 262 | H:126 `api_provider_auth_logout` | Person only, no vault clear, replica wipe or shared-scope logout. |
| GET /{request_id} | T:256 / 270 | H:376 `api_provider_auth_events` | Keep existing scoped event read. |
| DELETE /{request_id} | T:256 / 270 | H:476 `api_provider_auth_cancel` | Keep existing request cancellation. |

Exercise all twelve mounted paths with `provider_auth_alias_caller_matrix`
alongside `account_http_caller_matrix`, including both DELETE forms with
the same authenticated principal. Retain role, request ownership, release
and retirement checks for allowed calls.

### Standalone browser regression cases

Preserve req-sbr4a5. In `components/server-accounts/src/server/standalone_browsers.rs:22–29`
the human guard separately excludes automation devices. Exercise that
combination even with a Person caller at both this guard and the new
account guards. For standalone mutations and viewer upgrades preserve
`human_required`. The new `owner_only_preference` refusal applies to the
Service patch and protected account actions. No standalone mutation enters MCP.

| Existing entry | Cases for `account_http_caller_matrix` and `retained_card_placement_matrix` |
| --- | --- |
| GET /api/browsers R:126, GET /api/browsers/{browser_id}/state R:138 | Preserve scoped reads and the redacted `browsers.list` at A.rs:480. No Machine key in the result. |
| POST /api/browsers R:126, PATCH and DELETE /api/browsers/{browser_id} R:132 | Preserve authorized human operations and refuse automation, including with the Service gate open. |
| POST /api/browsers/{browser_id}/{open,navigate,resize,snapshot,hibernate,reset} R:142,146,150,154,158,162 and GET /api/browsers/{browser_id}/stream R:166 | Preserve human checks, viewer reauthorization and gate-dependent availability. Derive the same profile key with `components/store/src/store/standalone_browsers.rs:29`, seed its placement and prove even a person cannot read, stop or reset it via the retired-card branch at P/browser.rs:205. |

### Service writer and test cases

`configuration.service_set` is owner-gated at A/control.rs:154. Extend the
write gate alongside :409, then enforce on the direct dispatch path at
A/control.rs:1055 and A/control/config_routes.rs:9,21–32 before `patch_checked`.
There is no generic Service PUT here. Preserve the human admission handler
P/controls/http.rs:185–221 and its constrained `unadmit` removal path.
Keep `configuration.service` (A/control/config_routes.rs:16) and schema reads.

| `src/config/schema.rs` | Service suite |
| --- | --- |
| 347,354,361,368,385 | Deny `accounts.native_claude_sessions`, `accounts.native_claude_login`, `accounts.antigravity_admitted`, `accounts.antigravity_orchestrator_grants`, `accounts.machine_browser`. Cover the `accounts.native_claude_` family. |
| 378,392 | Preserve validation for ignored `accounts.antigravity_admission` and operational `accounts.revocation_retry_interval`. Neither grants access. |
| 402 | Deny `browsers.standalone` for true, false and null. Verify that the live gate and existing viewer authorization remain unchanged on refusal. |

### Decision 0 — Claude placement cannot be changed by an agent

Under chg-dn35k8 Decision 0 (8d9ed0a5b), the Anthropic subscription
identity stays on its host-pinned Machine, currently OVH. The pin is a
host CLI restriction (`src/serve_args.rs:230–231`,
`components/server/src/server.rs:94–95`). There is no writable
`RuntimeRestrictions` Service key at this revision. Keep it host-owned.
The two native Claude switches in `src/config/schema.rs:347,354` gate
features only. Even a person enabling them cannot supply or waive a pin.

| Decision 0 test row | Exercise both layers | Required evidence |
| --- | --- | --- |
| `claude_placement_writes_refused_at_both_layers` | Submit owner-principal Agent patches for both `accounts.native_claude_*` keys, all Service keys controlling runtime restrictions or capable of moving a Claude identity, and browser enablement. Exercise A/control/apply.rs:44 and A/control.rs:468, then call A/control/config_routes.rs:9–32 independently of that gate. | Refuse with `owner_only_preference` on both paths, including null resets, mixed patches and attempts to clear or redirect the pin. No partial file write, revision change, reload, credential movement or Machine dispatch. |
| `claude_pin_survives_direct_http_writes` | Independently invoke the named-account and Provider/Plugin HTTP handlers in the matrices above with an Agent or automation credential. Try enabling, changing defaults, shares, login, credential submission and transition to an off-pin Machine wherever supported. | HTTP 403 on protected writes. No profile, login, vendor request or cookie-bearing browser moves off pin. Keep reads and narrowing writes subject to existing gates. |

Enumerate the Service schema in the test. Require explicit classification
of every placement-affecting setting, including any future Service
projection of `RuntimeRestrictions` or alias that could relax, replace
or bypass the host pin. Exercise synthetic placement-key fixtures through
both checks without registering a new setting. Also submit the host-only
`provider_runtime_machines` as an unknown patch key and prove it cannot
reach the writer. An unknown-key error alone does not prove the protected
key classifier. There is no generic Service HTTP endpoint to test.

Repeat with `claude-code=ovh` and with no restriction. Compare the effective
policy before and after each rejected patch. Require OVH alone for the
first case and refusal everywhere for the second, using the explicit
`allows_vendor_request` semantics at `src/project_placement.rs:74–89`.
Agent-selectable preferences cannot override this check. Preserve the
browser placement and destination rules owned by chg-b11y68.

## Delta

### MODIFIED req-a8k4mc @ sha256:259fbe48cb89: Person-only scopes and session-keyed agent writes

- `delegation`, `skills` and `doc_translation` are person-only: the Agent API
  refuses them with `owner_only_preference`; HTTP refuses non-person callers
  with 403. A `doc_translation` write validates only its patched account and
  Machine references, for a new operation
  ([req-9d4t6f](../../domains/doc-translation.md#req-9d4t6f-translation-account-and-machine-selection)).
- Agent operation IDs become `agent-sha256(parent_session, operation)`, and
  the owner is re-checked from the live parent session.
- HTTP writes must carry a `dataset` (body or `x-cowboy-dataset`) matching the
  authenticated account, else 409 `dataset_changed`.
- Commits announce scope and revision only to the affected user.

- Account authority follows the verified `RequestCaller::is_person()` at both
  boundaries. Agent API writes that create an Account, enable it or its
  browser, select a default, mutate shares or links, admit, clear, unblock,
  start login, promote credentials, plan a transition, revoke, log out or
  reset a browser fail with `owner_only_preference`. Equivalent HTTP writes
  including credential submission and both Provider and Plugin auth
  aliases for start, submit, commit and logout return 403 with that code for every
  non-person and for any automation device even with inconsistent caller
  metadata. An owner principal, revision and confirmation flag confer no
  exception. Person writes retain the existing authorization and concurrency
  checks. Reads, ordinary account rename, disabling, blocking, unadmitting,
  retrying stop fences and cancelling or reconciling existing operations
  keep their current permissions, including auth event reads and request
  cancellation through both aliases.

- Verified-by: test:components/server-accounts/src/server/provider_accounts.rs::http_account_edits_never_accept_authority_or_credentials
- Verified-by: manual:planned R1 — test:components/server-agent-api/src/server/agent_api/account_actions.rs::account_action_caller_matrix
- Verified-by: manual:planned R1 — test:components/server-agent-api/src/server/agent_api/control_tests.rs::account_control_caller_matrix
- Verified-by: manual:planned R1 — test:components/server-auth/src/server/product_auth_api_tests.rs::provider_auth_alias_caller_matrix
- Verified-by: manual:planned R1 — test:components/server-accounts/src/server/routes.rs::account_http_caller_matrix

Source: `components/server-agent-api/src/server/agent_api/actions.rs`,
`components/server-runtime/src/server/preferences.rs`.

- Verified-by: `test:components/server-agent-api/src/server/agent_api/actions.rs::skills_scope_refuses_agents_at_both_write_layers`
- Verified-by: `test:components/server-agent-api/src/server/agent_api/actions.rs::document_operation_identity_is_parent_scoped_and_stable`
- Verified-by: `test:components/server-runtime/src/server/preferences.rs::skills_http_is_dataset_bound_person_only_and_migrates_by_group`
- Verified-by: `test:components/server/src/doc_translation_preference_tests.rs::doc_translation_preferences_are_person_only_and_validated`

### ADDED req-br3k92: Only owner-derived card keys admit retained browser operations

In `specs/domains/accounts/provider-account-admission-and-acceptance.md`,
a retained card must match `browser_key(owner, card)` for a member of
`CARDS` (anthropic, deepseek, openai, xai) and have a retained placement
for that owner. Registry accounts including adopted cards and shares take
precedence. A retired card permits state, stop and person-only reset,
never open. UUID version alone admits nothing.

- Verified-by: test:components/server-accounts/src/server/provider_accounts/browser.rs::a_retired_card_browser_can_be_stopped_and_reset_but_never_opened
- Verified-by: test:components/server-accounts/src/server/standalone_browsers/tests.rs::only_a_person_drives_a_standalone_browser
- Verified-by: test:components/server-accounts/src/server/standalone_browsers/lifecycle_tests.rs::standalone_and_account_browsers_never_resolve_each_other
- Verified-by: manual:planned R1 — test:components/store/src/store/provider_accounts/legacy_cards.rs::only_exact_owner_card_keys_match
- Verified-by: manual:planned R1 — test:components/server-accounts/src/server/provider_accounts/browser.rs::retained_card_placement_matrix

### ADDED req-cf3w93: Service admission and browser settings require a person

In `specs/domains/platform-configuration.md`, reject an agent patch containing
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

- Verified-by: manual:planned R1 — test:components/server-agent-api/src/server/agent_api/control_tests.rs::claude_placement_writes_refused_at_both_layers
- Verified-by: manual:planned R1 — test:components/server-accounts/src/server/routes.rs::claude_pin_survives_direct_http_writes
- Verified-by: test:src/config/tests.rs::patch_rechecks_original_authority_after_waiting_for_the_shared_writer
- Verified-by: manual:planned R1 — test:components/server-agent-api/src/server/agent_api/control_tests.rs::service_person_key_matrix

## Verification

Run the named tests with `nix develop -c just test-rust-filter` and finish
with `nix develop -c just check-compact` on implementation. These are
prospective test identities. Map `account_action_caller_matrix` to Registry,
Login, Transition, Revoke, Recovery and Reads. Map `account_control_caller_matrix`
to Control, Browser, Usage and cache reads. Run `account_http_caller_matrix`
against every mounted counterpart independently of MCP.

Use identical authorized owner fixtures with Agent, automation bearer,
automation device, non-human session, human cookie and human device
(`components/server-auth/src/server/product_auth_api.rs:454–476`,
`components/store/src/delivery_origin.rs:12–30`). Exercise handlers directly
where ingress already denies a credential. Assert the exact refusal with
current and stale revisions and confirm true, no domain receipt, mutation,
credential access, stop, reset or Machine dispatch. Verify allowed writes
reach their effect, reads retain redaction and cross-owner or invalid
requests still fail. Preserve prior receipts without replaying effects.
Align discovery examples at `components/server-runtime/src/agent_api.rs:199`
and `agent_api/control.rs:21,121–126` with the refusal.

`service_person_key_matrix` exercises every row at admission and dispatch,
including mixed valid patches, nulls, no file/revision change on refusal,
successful unrelated patches, prior operator-only keys and owner admission.
`only_exact_owner_card_keys_match` covers all four derivations, another owner,
unknown card, default, v4 and unrelated v8 at
`components/store/src/store/provider_accounts/legacy_cards.rs:34,53`.
`retained_card_placement_matrix` exercises P/browser.rs:183,247 and P/browser/legacy.rs:15–28 with
and without placement, including an actual standalone key with placement, adopted
and shared keys, and state, hibernate, open and reset permissions.
