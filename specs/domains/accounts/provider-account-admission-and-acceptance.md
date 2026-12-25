---
description: Read before changing named-account identity, credential admission, browser ownership, revocation or release acceptance.
---

# Provider account admission and acceptance

### req-wnx0qs: Stable account identity is independent of placement

Account IDs are opaque, stable, owner-scoped DB identities, not emails,
display labels, tiers, credential generations or Machines. Creation resolves
an explicit account or applicable documented default once; changing a default
only changes future creation. Persist the account independently of runtime
and workspace placement. Readiness is checked for the selected pair, with
actionable sign-in/refusal on that Machine; no fallback to another account
or Machine on failure. Reopen, reload, fork/child derivation and recovery
must preserve the admitted identity where reusing native context, not switch
the subscription. An invalid historical identity is quarantined, not coerced
to the default. Keep the legacy reserved default only where req-a8k2pa allows
it; no account ID rekey.

Source: `components/store/src/store/provider_accounts.rs`,
`components/server-accounts/src/server/provider_accounts/registration.rs`,
`components/server-accounts/src/server/provider_accounts.rs`.

- Verified-by: `test:components/store/src/store/provider_accounts.rs::account_metadata_is_closed_and_contains_no_credentials_or_machine_placement`
- Verified-by: `test:components/store/src/store/provider_accounts.rs::sqlite_accounts_are_atomic_owner_scoped_and_persistent`
- Verified-by: `test:components/store/src/store/provider_accounts.rs::invalid_session_account_is_quarantined_without_default_fallback`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/login/tests.rs::one_subscription_can_login_independently_on_two_machines`
- Verified-by: `test:components/machine/src/machine_plugins.rs::a_portable_named_account_launches_from_its_own_delivered_replica`
- Verified-by: `test:components/server-runtime/src/server/machine_provider_tests.rs::session_scheduling_requires_the_exact_ready_service_auth_generation`
- Verified-by: `test:components/server-runtime/src/server/machine_provider_tests.rs::native_scheduling_uses_its_own_exact_generation_and_identity`

### req-9e1sep: Credential scope and trust are not execution placement

For each admitted credential path keep independent writable state,
authentication generations, delivery and revocation. Native-only Claude
credentials remain Machine-local; even encrypted Controller vault storage
does not permit them. Permitted portable scopes use the Service's protected
per-account vault, sealed recipient-bound copies and generation CAS.
Provider sharing is possible only for an explicitly supported portable scope,
never across distinct accounts. Rotation/refresh/log-out of one account may
not substitute or overwrite another account's state.

Where an upstream grant is rotating or Machine-bound, do not clone an
independent writable refresh lineage or redistribute a grant beyond its
permitted recipient. Verify signed identity, exact grant/generation and current
admission before commit and delivery; a historical receipt is not live
authority. CAS after renewal is not proof of safe upstream concurrency.
Real-runtime validation of the native grant/refresh contract is required
before widening admission. The supported-path isolation does not claim
protection from the trusted Controller, Machine supervisor or host root;
directory separation by itself is not hostile-process isolation.

Source: `components/store/src/provider_service.rs`,
`components/machine/src/machine_plugins.rs`,
`components/server-accounts/src/server/provider_accounts/registration.rs`.

- Verified-by: `test:components/store/src/provider_service.rs::named_claude_credentials_cannot_enter_the_portable_vault`
- Verified-by: `test:components/store/src/provider_service.rs::account_vaults_have_independent_credentials_generations_and_owners`
- Verified-by: `test:components/store/src/provider_service.rs::runtime_refresh_is_a_single_service_generation_cas`
- Verified-by: `test:components/store/src/provider_service.rs::refresh_grant_lookup_never_creates_or_crosses_authorization`
- Verified-by: `test:components/machine/src/machine_plugins.rs::account_replicas_cannot_be_relabelled_or_overwrite_each_other`
- Verified-by: `test:components/machine/src/machine_plugins.rs::account_projection_rejects_directory_aliases`

### req-68fdks: Named login admission and cleanup require distinct receipts

A native login reserves its owner/account, exact signed release/method and
chosen Machine/enrollment, operation and generation before dispatch.
Only its initial claimant may send; retries observe the original operation.
Fresh identity evidence is verified against the signed contract in the
scoped native home, not metadata labels or cached usage. A late/stale identity
binding cannot make a cancelled, disabled, re-enrolled or superseded login
ready. Candidate completion, verified native leader/tree termination,
credential commit, and replica materialization are separate observations.

Cancellation fences further input before cleanup and retains the original
request until correlated evidence arrives. A missing or failed cleanup is
not success, and a new request cannot reuse an unresolved exclusive native
home. Signed-out/disabled state is not proof of process exit. Temporary homes
and file reads stay scope-bound; credentials and native challenge secrets do
not enter durable operation metadata, shared diagnostics or ordinary responses.

Source: `components/server-accounts/src/server/provider_accounts/login/`,
`components/store/src/store/provider_accounts/logins/`,
`components/machine/src/machine_plugins.rs`.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts/login/tests.rs::http_login_operations_are_stable_and_separate_from_mcp`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/login/tests.rs::reserved_login_id_cannot_resume_a_different_request`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/login/tests.rs::binding_preparation_requires_exact_typed_current_connection_receipt`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/login/tests.rs::correlated_cancel_ignores_login_ack_and_preserves_refused_request_for_retry`
- Verified-by: `test:components/machine/src/machine_plugins.rs::login_candidate_cleanup_stays_within_the_selected_account`

### req-hem4x7: Account selection and sign-in UI preserve exact operation identity

Desktop/mobile account selection is independent of workspace and runtime
Machine. Explicit disabled/unavailable selections and registry failure
refuse rather than silently use a different default; creation returns the
immutable binding. Only the server resolves defaults. Login UI keeps
only scoped attempt metadata in tab storage, never authorization input.
A 202 code acknowledgement is admission, not completed sign-in.
Persist the submission marker before transport; after a lost reply or
remount inspect the original operation, not send the code again.
Definite pre-send rejection may clear only that marker for an explicit
retry; cancellation remains fenced. Challenge/account/request changes
retire stale input and replies, same challenge polls retain input.
Completion, cancellation and native cleanup are separate states; exact
verified completion alone offers Done. Do not automatically launch a login
on another Machine.

Source: `web/src/subscriptionLoginController.ts`,
`components/server-accounts/src/server/provider_accounts/login/`.

- Verified-by: `test:web/src/subscriptionLogin.test.ts::lost sign-in reply and panel remount retain the exact operation without automatically dispatching`
- Verified-by: `test:web/src/subscriptionLogin.test.ts::an empty accepted code reply reconciles the original login without declaring completion`
- Verified-by: `test:web/src/subscriptionLogin.test.ts::definite code rejection preserves the original login and permits an explicit retry`
- Verified-by: `test:web/src/subscriptionLogin.test.ts::a code submission survives a lost reply and reload without ever posting the code twice`
- Verified-by: `test:web/src/subscriptionLogin.test.ts::login readiness and cleanup completion reject mismatched or incomplete evidence`

### req-b826me: Account revocation is an immutable evidence-led operation

An explicit confirmed account revocation is separate from metadata edits.
The DB transaction disables admission, marks revoking, removes defaults,
fences reserved logins and captures the immutable scoped worklist (including
offline/deleted references) before working on the targets. Repeated requests
read that operation; neither restart nor an Enable edit replaces its intent.
Current scope/enrollment and exact generation are rechecked for every effect.
Retain unresolved work (including unknown stop, cleanup, wipe and native
logout outcomes); only complete evidence advances the operation to revoked.
History and worktrees are not removed. A successful enqueue, leader exit,
empty inventory or local wipe alone is not proof of all effects.

Source: `components/store/src/store/provider_accounts.rs`,
`components/server-accounts/src/server/provider_accounts/revocation/`.

- Verified-by: `test:components/store/src/store/provider_accounts.rs::sqlite_revocation_fence_survives_restart`
- Verified-by: `check:test-postgres`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/revocation/native/tests.rs::native_logout_reconciles_typed_results_and_recovers_without_redispatch`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/revocation/sandbox/tests.rs::a_revoked_named_only_account_completes_only_after_its_sandbox_is_removed`

### req-z3w7sn: Owner-operated browser transit is not credential custody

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

Opening a browser does not initiate or authorize login. Login does not
require a paired browser. For pinned Providers, the login executor and
any browser used for sign-in must each run on the single designated Machine
under the [remote browser contract](../../architecture/platform-topology.md#req-b7m4rx-owner-operated-remote-browsers).
Never open, export or copy verification links to the viewer device.
The owner completes authorization. Tests and retries must not borrow
another account's credentials or profile.

Every shared Open requests `ipv4_only_v1` regardless of membership history,
revocation, binding release or reset. Own accounts honor the installed
Provider's signed policy. Antigravity and all browsers permitted to reach
Claude require verified IPv4-only confinement even if the manifest omits it.
Unrestricted accounts use dual-stack only if the Device permits it.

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
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/browser/navigate_tests/network_tests.rs::own_opens_follow_provider_and_shares_stay_restricted_after_antigravity_leaves`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/browser/navigate_tests/network_tests.rs::restricted_use_needs_current_capability_and_exact_incarnation_evidence`
- Verified-by: `test:components/machine/src/machine_browser/manager/tests/network.rs::per_unit_support_requires_enforcement_without_disabling_regular_browsing`
- Verified-by: `test:components/machine/src/machine_browser/manager/tests/network.rs::per_unit_announcement_precedes_state_and_legacy_peers_can_only_clean_up`
- Verified-by: `test:components/machine/src/machine_browser/manager/tests/network.rs::policy_replacement_publishes_only_flushed_snapshots_in_both_directions`
- Verified-by: `test:src/config/tests.rs::browser_policy_switches_only_on_restart`

### req-tz2gen: Named-account release acceptance is scope- and native-contract-specific

Before enabling or widening a credential/runtime path, run isolated
negative tests with synthetic credentials for cross-account read/write,
relabelled envelopes, concurrent login/refresh/cancel/logout, stale receipts,
revoked accounts, restart and worker recovery, including old peers.
Verify both Store backends and the exact native runtime/Provider contract:
matching real identity in a clean home, appropriate grant ownership and
refresh/renewal behavior, two independent account identities, selected
Machine readiness, and proof-based worker/grant/native cleanup. Synthetic
fixtures alone cannot prove real-provider licensing, refresh lineage
independence or completed deployment acceptance. Provider terms and the
owner's acceptance must be assessed at the particular runtime boundary; do
not widen admission from the historical prototype or an SDK/protocol bump.

Source: `components/store/src/provider_service.rs`,
`components/store/src/store/provider_accounts.rs`,
`components/server-accounts/src/server/provider_accounts/login/tests.rs`,
`components/server-accounts/src/server/provider_accounts/revocation/`.

- Verified-by: `test:components/store/src/provider_service.rs::corrupt_named_vault_does_not_disable_default_authentication`
- Verified-by: `test:components/store/src/store/provider_accounts.rs::identity_binding_rejects_duplicates_disabled_accounts_and_wrong_providers`
- Verified-by: `check:test-postgres`
- Verified-by: `test:components/server-auth/src/server/provider_auth_sync/tests.rs::account_identity_is_bound_and_not_coalesced_with_the_default`
- Verified-by: `manual:Record exact-native, owner-authorized account acceptance for the affected path separately; never infer it from synthetic tests.`

### req-zvd62w: Antigravity has a narrow named-account custody contract

The owner chose personal consumer subscriptions only, via the official pinned
native binary, not a Google-supported integration claim. No account sharing,
automatic quota-driven switching, credential impersonation or alternative
account fallback. The 2026-12-05 owner decision is current: Antigravity
is named-only, permitted admitted portable credentials are held in the
account vault and delivered by scope/generation; an existing verified
native profile may be explicitly promoted to portable custody with a higher
generation floor without replacing the original native session identity.
This exception does not change Claude's native-only custody.
Credential renewal uses the applicable signed contract; quota-only reads
are not renewal. The pinned executable must not auto-update.

Source: `plugins/antigravity/provider.json`,
`components/server-accounts/src/server/provider_accounts/registration.rs`,
`components/server-accounts/src/server/provider_accounts/portable/`,
`components/provider-runtime/packages/antigravity-acp/`.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts/login/tests.rs::claude_sign_ins_stay_native_and_others_land_in_the_account_vault`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts.rs::native_evidence_must_match_the_signed_recipe`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/registration.rs::a_fork_keeps_only_a_service_refresh_generation`
- Verified-by: `check:provider-antigravity-check`

### req-9d9b13: Antigravity work remains owner-scoped and bounded by admission

Ordinary session turns include owner prompts, admitted peer/call notices and
owner-scheduled drafts. Do not offer the Provider to unattended automation
or automatic continuation loops. Default Tools targets do not silently select
it; explicit owner Tools opt-in for allowed read-only managed calls still
requires the current eligible account and preset. Match the existing structured
review contract and read-only managed scope; same-model choice follows
req-ct2g2g. Do not treat a native or remote tool as an authorization outside that scope.
Suspension/rate-limit/kill-switch behavior follows req-a8k4mf, req-a8k4mg, req-a8k4mh and never
rotates accounts to continue work. No arbitrary historical artificial cap or
pre-December "only human direct prompt" rule is reintroduced.

The recorded idle-renewal policy (default 60 minutes, configurable)
renews on owner prompts, admitted owner-scheduled drafts and tracked
completion notices after expiry; no unattended renewal requests. Bounded
active-wait cache observation is separately opt-in and needs demonstrated
non-polluting delivery, cadence and net-positive cost evidence. Ordinary
turns may admit native-scoped subagents in the supported proxy lane,
one level deep, with lifecycle bounded by their owning turn and real
resource budget; no artificial concurrency cap, no unmanaged child
escaping that scope. These are admission rules, not a rollout claim.

Source: `components/server-runtime/src/server/agent_tools.rs`,
`components/server-runtime/src/server/managed_calls/selection.rs`,
`components/wire/src/automations/spec.rs`.

- Verified-by: `test:components/server-runtime/src/server/agent_tools.rs::antigravity_serves_explicit_fresh_read_only_rounds`
- Verified-by: `test:components/server-runtime/src/server/agent_tools.rs::antigravity_sessions_may_opt_antigravity_into_auto_while_defaulting_off`
- Verified-by: `test:components/server-runtime/src/server/managed_calls/selection.rs::antigravity_reviews_admit_gemini_neon_hydrogen_and_opus_for_any_caller_model`
- Verified-by: `test:components/store/src/account_controls_tests.rs::a_rate_limit_parks_until_it_ends_then_the_next_dispatch_resumes`
- Verified-by: `test:src/core/core_tests.rs::antigravity_drafts_are_scheduled_and_notices_queue_like_any_session`
- Verified-by: `test:components/wire/src/automations/spec.rs::closed_matrix_rejects_antigravity_and_mismatched_combinations`
- Verified-by: `test:components/server-runtime/src/server/session_context/rollover.rs::rollover_allows_owner_prompts_verified_owner_drafts_and_completion_notices_only`
- Verified-by: `test:components/provider-runtime/packages/antigravity-acp/subagents.test.mjs::the facade offers unified 5 subagent tools to ordinary sessions only`

### req-br3k92: Only owner-derived card keys admit retained browser operations

A retained card must match `browser_key(owner, card)` for a member of
`CARDS` (anthropic, deepseek, openai, xai) and have a retained placement
for that owner. Registry accounts including adopted cards and shares take
precedence. A retired card permits state, stop and person-only reset,
never open. UUID version alone admits nothing.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts/browser.rs::a_retired_card_browser_can_be_stopped_and_reset_but_never_opened`
- Verified-by: `test:components/server-accounts/src/server/standalone_browsers/tests.rs::only_a_person_drives_a_standalone_browser`
- Verified-by: `test:components/server-accounts/src/server/standalone_browsers/lifecycle_tests.rs::standalone_and_account_browsers_never_resolve_each_other`
- Verified-by: `test:components/store/src/store/provider_accounts/legacy_cards.rs::only_exact_owner_card_keys_match`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/browser.rs::retained_card_placement_matrix`
