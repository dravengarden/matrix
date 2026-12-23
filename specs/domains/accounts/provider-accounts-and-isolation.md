---
description: Read before changing Provider sign-in, named-account credential storage, generation delivery, retention or per-account Machine admission.
---

# Provider accounts and isolation

Provider credentials belong to the Matrix Service (CR-8), scoped per
Provider account. The `default` account is the legacy Service account;
every other account is a named, owner-registered `ProviderAccountId`.

### req-a8k2pa: Card-family defaults are retired (CR-8)

- Card-family Providers (cards `anthropic`, `deepseek`, `openai`, `xai`)
  have no usable `default` account: sign-in, credential commit and session
  creation refuse with `named_account_required`, even without a root vault
  entry. Non-card Providers may still create on `default`.
- Controller startup refuses to run while any card-family root-vault
  credential is not `signed_out`.
- Named-only Providers (Antigravity) need an admitted, unblocked account.
- Named creation needs a named credential path and the rollout gate; it never
  falls back to `default`.

Source: `components/server-accounts/src/server/provider_accounts.rs`,
`components/server-accounts/src/server/provider_accounts/retirement.rs`.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts/retirement.rs::no_session_is_created_on_a_card_default_even_without_a_root_entry`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/retirement.rs::startup_refuses_a_live_card_credential_until_it_is_signed_out`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts.rs::rollout_cannot_enable_unsupported_provider_or_fall_back_to_default`

### req-a8k2pb: Named sign-in storage (CR-8)

A named sign-in runs on one owner-selected Machine; `default` is refused.

| Provider kind | Credential home | Generation source |
| --- | --- | --- |
| Native-only (Claude) | That Machine's per-account native home; no vault | DB claim at dispatch |
| Other | The account's own vault, serving every Machine | Portable scope `auth_generation` |

A vault sign-in needs a vault-capable Machine (`machine_update_required`
otherwise). Providers sharing a portable scope share one vault.

Source: `components/server-accounts/src/server/provider_accounts/login.rs`.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts/login/tests.rs::claude_sign_ins_stay_native_and_others_land_in_the_account_vault`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/login/tests.rs::one_subscription_can_login_independently_on_two_machines`

### req-a8k2pc: Owner-scoped login requests (CR-8)

- A login executor is managed only when owner and Provider both match.
  Another user's concurrent login on the same scope gets 409 without
  disclosure; the same owner resumes without a second `BeginLogin`.
- Default-account reconciliation never reaps or resumes a named request.
- Start/commit/submit bodies reject `owner_user_id`, `account_id`,
  `provider_id` and `credentials`; legacy default bodies reject
  `account_id`/`subscription_id` instead of defaulting.

Source: `components/server-runtime/src/server/provider_auth_flow.rs`,
`components/server-accounts/src/server/provider_accounts/login/operations.rs`.

- Verified-by: `test:components/server-runtime/src/server/provider_auth_resume_tests.rs::login_management_requires_both_owner_and_provider`
- Verified-by: `test:components/server-runtime/src/server/provider_auth_resume_tests.rs::legacy_auth_requests_reject_unsupported_scope_instead_of_using_default`

### req-a8k2pd: Fenced resume, submission and promotion (CR-8)

- Resume repeats machine, method, Provider version, generation digest and
  owner; any difference is 409.
- A code with newline, NUL or over 4096 bytes is 400 and never sent.
- Submission is checked under the executor lock shared with cancellation and
  promotion: refused (404) after `promotion_started`, removal, deadline, or
  Machine connection replacement (even with a reused epoch string).
- Promotion commits against `expected_generation` at most once; failure stays
  retryable, a duplicate after success is a no-op.

Source: `components/server-runtime/src/server/provider_auth_flow.rs`.

- Verified-by: `test:components/server-runtime/src/server/provider_auth_resume_tests.rs::login_resume_requires_the_same_method_and_signed_release`
- Verified-by: `test:components/server-runtime/src/server/provider_auth_resume_tests.rs::rejected_and_cancelled_login_submissions_never_reach_the_machine`
- Verified-by: `test:components/server-runtime/src/server/provider_auth_resume_tests.rs::failed_credential_promotion_can_retry_but_success_commits_only_once`

### req-a8k2pe: Forward-only generations per scope (CR-8)

- A fork of the Service `default` account may retain a generation at or below
  current (Service token refresh); never above current, never none.
- A named account's generation advances only on a real sign-in.
- A vault promoted from a native login starts above the native generation;
  nothing below that floor is retained.

Source: `components/server-accounts/src/server/provider_accounts/registration.rs`.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts/registration.rs::a_fork_keeps_only_a_service_refresh_generation`

### req-a8k2pf: Per-account delivery reconciler (CR-8)

- One durable loop (10 s, plus nudges on Machine connect/inventory) sends the
  current root-vault and per-account portable generations to each connected
  enrolled Machine lacking an acknowledgement, then recomputes distribution.
- Failed recipients back off 5 s, 15 s, 60 s, 5 m, 15 m, 1 h (cap), keyed by
  Machine ID; reconnect resets it and a newer generation sends immediately.
- Only inventory reporting materialization `Failed` or an older generation
  forgets an acknowledgement; `NotInstalled` or newer does not.

Source: `components/server-runtime/src/server/provider_auth_flow/reconciler.rs`.

- Verified-by: `test:components/server-runtime/src/server/provider_auth_flow/reconciler.rs::a_failed_recipient_backs_off_until_it_reconnects`
- Verified-by: `test:components/server-runtime/src/server/provider_auth_flow/reconciler.rs::only_contradicting_evidence_forgets_an_acknowledgement`

### req-a8k2pg: Portable API-key credentials (CR-8, CR-12)

- The credential body accepts only `method` and `secret`.
- The trimmed secret becomes the Provider's signed portable bundle. Blank,
  multi-line, NUL-bearing or oversized secrets and unknown methods refuse
  with a constant code that never echoes the secret.
- Commit responses carry `Cache-Control: no-store`; reads expose only state
  and generation, never the key.
- Scheduling requires a `Ready` generation; `SignedOut`, `Expired` and
  `Error` refuse with sign-in guidance.

Source: `components/server-accounts/src/server/provider_accounts/portable.rs`.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts/portable.rs::credential_requests_accept_only_method_and_secret`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/portable.rs::an_entered_key_becomes_the_signed_bundle_without_echoing_it`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/portable.rs::scheduling_needs_a_ready_account_key`

### req-a8k2ph: Secrets out of metadata and diagnostics (CR-12)

- The shared account metadata writer (HTTP, CLI, MCP) rejects `owner`,
  `machine_id`, `token` and `password`, and requires `dataset`.
- Shared Machine diagnostics hide `LoginChallenge` events and
  `provider-login-*` command results.
- Native identity evidence must match the signed recipe; an owner-declared
  subject must equal the named card's own ID.

Source: `components/server-accounts/src/server/provider_accounts.rs`,
`components/server-runtime/src/server/provider_auth_flow.rs`.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts.rs::http_account_edits_never_accept_authority_or_credentials`
- Verified-by: `test:components/server-runtime/src/server/provider_auth_resume_tests.rs::shared_machine_diagnostics_exclude_native_login_details`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts.rs::native_evidence_must_match_the_signed_recipe`

### req-a8k2pj: Default vs named retention adapters

| Adapter | Scope | Request |
| --- | --- | --- |
| `AUTH_ADAPTER` | `default` only | `AuthRequest { provider_id, referenced }` |
| `NAMED_ACCOUNT_AUTH_ADAPTER` (`provider-account-auth-generation-retention`) | named only | `NamedAccountAuthRequest { provider_id, account_id, referenced, native }` |

- The default wire shape is unchanged so older Machines keep serving it.
- Both deny unknown fields, reject generation 0 and cap at `MAX_REFERENCED`.
- `NativeAuthRetention` is `KeepAll`, `ActiveNative{generation}` or
  `Portable{generation}`; the latter two require a positive generation in
  `referenced`.
- The Controller snapshots admission before session pins, requests every
  named account with a nonzero generation (even idle) and never drops a
  session pin; `Portable` applies only to a `Ready` account.
- Session pins come from every session agent, active or retired, of every
  unpurged session.

Source: `src/generation_retention.rs`,
`components/server-runtime/src/server/background_jobs/auth_retention.rs`.

- Verified-by: `test:src/generation_retention.rs::named_auth_request_requires_a_named_scope_and_pinned_admission_floor`
- Verified-by: `test:src/generation_retention.rs::auth_requests_bound_and_reject_generation_zero`
- Verified-by: `test:components/server-runtime/src/server/background_jobs/auth_retention.rs::named_auth_generation_retention_scopes_include_idle_accounts_and_never_drop_session_pins`
- Verified-by: `test:components/server-runtime/src/server/background_jobs/auth_retention.rs::named_retention_includes_retired_agent_pins`

### req-a8k2pk: Machine-side generation retention

- Kept: `referenced`; `runtime/current` and `materialized/current`; the latest
  envelope and reconciled generations; the two newest per tree; anything
  within `AUTH_GENERATION_GRACE` (24 h); live process homes; for named
  accounts, active worker journal pins and donors of every session agent,
  read from the legacy slot for agent 1 and the session-agent namespace
  otherwise.
- Removal uses a unique tombstone, runtime copy before materialized copy. A
  missing or invalid `current` link retires nothing.
- A named pass never creates or follows an account path (links refused),
  skips while a non-worker admission holder exists, and holds the account
  fence, observation guard and lifecycle lock.
- Native profiles are a separate lineage; pending login/logout defers them.

Source: `components/machine/src/machine_plugins/retirement/auth.rs`,
`components/machine/src/machine_plugins/native_profile/retention.rs`.

- Verified-by: `test:components/machine/src/machine_plugins/retirement/auth.rs::retire_auth_named_keeps_scope_current_reconciled_referenced_grace_and_live`
- Verified-by: `test:components/machine/src/machine_plugins/retirement/auth.rs::retire_auth_named_does_not_create_or_follow_an_account_path`
- Verified-by: `test:components/machine/src/machine_plugins/native_profile/retention.rs::native_profile_retirement_defers_pending_login_and_logout`
- Verified-by: `test:components/machine/src/machine_plugins/retirement/auth.rs::retire_auth_named_keeps_retired_agent_journal_pins`

### req-a8k2pm: Vault wipe and revocation receipts (CR-8)

- Wiping an account vault commits one `SignedOut` generation for every
  Provider in the scope; a replay does not advance it. Machines receive a
  sealed `Wipe` envelope.
- Stop fences go only to Machines holding the account's sandbox or replica.
- Revocation captures every session with any agent, active or retired, on
  the account, and records stop evidence per session agent. A retired agent
  is satisfied from the exit evidence recorded when it was retired, with no
  Machine stop or quiesce. Only the current agent is stopped on the Machine,
  and a stop naming any other agent is refused without effect. A session
  completes only when all its captured agents are satisfied.
- A revocation receipt reports `revoking`/`unconfirmed` until completion is
  durably recorded.

Source: `components/server-accounts/src/server/provider_accounts/portable/revocation.rs`,
`components/server-accounts/src/server/provider_accounts/revocation.rs`.

- Verified-by: `test:components/server-accounts/src/server/provider_accounts/portable/revocation.rs::the_vault_wipe_is_one_generation_and_replays_without_advancing`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts.rs::revocation_receipt_projects_persisted_completion_only`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation.rs::begin_revocation_captures_retired_agents_on_the_account`
- Verified-by: `test:components/store/src/store/provider_accounts/revocation.rs::retired_agent_target_is_stopped_from_exit_evidence`

### req-a8k2pn: Per-account Machine admission

- Admission is keyed per `(provider, account_id)`. Without a policy file it is
  `Concurrent`; a `Serialized` policy admits one holder (Worker, Usage, Login
  or Logout) at a time and returns the incumbent's `AccountBusy` to others.
- Each claim raises the fence; only the same session may replace its worker
  reservation, invalidating the old lease immediately.
- After a stop begins, the lease cannot spawn and new claims are refused.
- Callers below `SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION` get
  `CAPABILITY_MISSING` when a policy or holder exists.

Source: `components/machine/src/account_admission.rs`.

- Verified-by: `test:components/machine/src/account_admission/tests.rs::account_admission_simultaneous_claimants_and_concurrent_policy`
- Verified-by: `test:components/machine/src/account_admission/tests.rs::account_admission_replacement_keeps_operation_and_fences_old_owner`
- Verified-by: `test:components/machine/src/account_admission/tests.rs::account_admission_cancel_between_reserve_and_spawn`

### req-pa7k02: Pinned Provider credentials exist only on the pinned Machine

The Service checks `allows_vendor_request` before sealing or delivering a
pinned vendor Provider’s credential on every branch. A Machine may hold a
`MACHINE_PINNED_CUSTODY_PROVIDERS` credential only when its live Device
setting `auth.pinned_custody_allowed` names the Provider. Otherwise it refuses
Apply before writing, accepts Wipe and removes replicas and projections in all
account scopes on startup and on live policy changes. Apply requires Machine
protocol 79 or later for these Providers. The Machine checks before account
admission, fences launches and verifies worker exit before deleting credentials.
It retains a secret-free generation and action fence. Account-scoped removal
evidence invalidates the matching delivery acknowledgement so the same
generation can be restored when custody resumes. Other portable Providers
outside the pinned vendor list replicate independently of runtime placement.

Matrix Pi Anthropic ignores inherited Pi and XDG directory overrides. Pi state,
including temporary configuration containing the key, stays under the account’s
Provider home even if the worker is killed. The Machine exports an absolute home
and rejects symlinked projection directories before writing credentials.
Removing custody destroys these homes
and ends the affected sessions on that Machine with `provider_custody_removed`.
The broker replays account-bound terminal notices for hibernated sessions
and after restart. Resume reports the same reason even after rotation and
restoration of custody.
The owner continues in a new session.

Matrix Pi Anthropic requires a named account. Its `anthropic-api-key-v1`
secret input accepts API keys only and rejects subscription OAuth tokens
with `anthropic_subscription_token_refused`.

- Verified-by: `test:components/server-accounts/src/server/helpers.rs::pinned_provider_envelope_only_for_pinned_machines`
- Verified-by: `test:components/machine/src/machine_broker/account_unit.rs::custody_removal_fences_launch_and_waits_for_worker_exit`
- Verified-by: `test:components/machine/src/machine_plugins.rs::anthropic_relative_state_home_is_independent_of_adapter_cwd`
- Verified-by: `test:components/machine/src/machine_plugins.rs::anthropic_rejects_projection_symlinks_before_apply_repair_and_launch`
- Verified-by: `test:components/machine/src/machine_broker/account_unit.rs::custody_removal_notifies_hibernated_journal_only_session`
- Verified-by: `test:components/machine/src/machine_broker/account_unit.rs::custody_removal_replays_after_broker_restart_and_reconnect`
- Verified-by: `test:src/remote_runtime/custody.rs::custody_notice_only_ends_the_matching_machine_account_and_agent`
- Verified-by: `test:components/machine/src/machine_plugins.rs::anthropic_state_cannot_escape_via_inherited_home_links`
- Verified-by: `test:components/machine/src/machine_plugins.rs::custody_removal_after_rotation_refuses_resume_but_allows_fresh_session`
- Verified-by: `test:src/remote_runtime/snapshot.rs::custody_removal_exit_reason_reaches_session_history`
- Verified-by: `test:components/machine/src/machine_cli/command_provider_auth.rs::custody_denial_precedes_serialized_admission`
- Verified-by: `test:components/server-runtime/src/server/provider_auth_flow/reconciler.rs::custody_removal_reopens_only_matching_account_delivery`
- Verified-by: `test:components/machine/src/machine_plugins.rs::pinned_custody_apply_refused_before_write_wipe_accepted_and_wiped_on_start`
- Verified-by: `test:components/server-accounts/src/server/provider_accounts/portable.rs::anthropic_api_key_form_required_and_oauth_refused`

### req-rf4kd4: Account credential readers preserve one identity and lineage

For `specs/domains/accounts/provider-accounts-and-isolation.md`, credential
lifecycle (`unset`, `ready`, `expiring`, `needs_reauth`, `revoking`, `revoked`)
is independent of control severity, revisions, fences and admission.
Read frozen custody by method and credential compatibility by schema.
Preserve legacy method ids, portable schemas, contract fingerprints and
refresh lineage. Treat unversioned identity as `v1:<legacy provider_id>`,
accept `v2:<credential_schema>` only with verified provenance, and never
advance identity on read or infer verification from `owner_declared_v1`.
Require compatible signed native layout for cross-format home carry.

- Verified-by: test:components/store/src/store/provider_accounts.rs::native_identity_fingerprint_is_scoped_and_unambiguous
- Verified-by: test:components/wire/src/provider_account/portable_contract.rs::native_recipes_do_not_change_legacy_credentials_but_remain_signed
- Verified-by: test:components/wire/src/provider_account.rs::versioned_identity_and_native_layout_matrix

### req-rf4wr3: Backend and Account custody survive every reader boundary

For `specs/domains/accounts/provider-accounts-and-isolation.md`, read Backend
and custody on launch, named retention, sealed proof, portable usage and
worker recovery. Only legacy absence defaults to the single mapped Backend
and existing native-only rules. Preserve per-Backend isolation and require
host pins where declared for login, refresh, launch, usage, vendor requests
and resets. Use explicit custody for native lookup and retention, scoped
auth, Service-key pinning, carry evidence, donor admission, vault roll,
portable login, secret export, usage and replica CAS scans. Never fall back
from missing native credentials to portable auth. Require a portable method
for portable apply and refuse conflicts with machine-native lineage for the
same account and Backend. Preserve promotable Antigravity legacy lineage.
Bind Backend and custody into the versioned proof for apply and wipe.
Verify the source fingerprint before native-layout carry or promotion.
Authenticate portable method and lineage before any pending roll or
replica write even without an active package. Keep legacy signatures
and payload formats unchanged. Protocol 76 carries optional paired scope
on enclosing commands and events, unused by R2 writers. Explicit homes
and auth material live in sibling Backend trees outside `providers/`.
An explicit worker launch requires the retained executable's Backend flag
and authenticated launch-frame capability. Verify Account custody from
the broker's signed per-launch frame before preparing any Provider. Use
one verified Backend for package launch, behavior, the worker's own
declaration and Hub pin checks. Legacy workers receive no new arguments
or frames.

An Anthropic subscription always requires the single host-pinned Machine.
Only verified predecessor records omitting both fields resolve legacy
`claude-code` to `claude-code.anthropic` and `machine_native`. Reject
missing or unknown custody otherwise, portable projection and any
conflicting evidence. Preserve a `claude-code=<machine>` pin through Backend lookup.
Missing pin denies every identity use, including on rollback.

| Decision 0 test row | Assertion |
| --- | --- |
| Launch and retention | `StartSession` and `NamedAccountAuthRequest` normalize to the native pair. Only the pinned Machine may use the identity. |
| Portable boundaries | `SealedProviderAuth` and `PortableUsageRequest` normalize legacy Claude subscription scope to native and refuse portable operations before effects. |
| Worker and recovery | Old worker bindings keep native scope. Missing or invalid explicit custody fails closed. Copy, restart and predecessor rollback preserve the pin or refuse activation. |

- Verified-by: test:src/project_placement.rs::pinned_vendor_providers_need_an_explicit_pinned_machine
- Verified-by: test:components/wire/src/machine_protocol.rs::claude_subscription_legacy_and_explicit_custody_matrix
- Verified-by: test:src/generation_retention.rs::claude_retention_never_defaults_to_portable
- Verified-by: test:components/machine/src/machine_plugins/account_stop/worker_exit.rs::claude_worker_recovery_requires_native_scope
- Verified-by: test:src/project_placement.rs::anthropic_backend_preserves_legacy_pin_and_refuses_absence
- Verified-by: test:src/supervisor.rs::claude_reader_floor_rollback_preserves_host_pin

- Verified-by: test:components/machine/src/machine_broker/worker_launch.rs::retained_worker_requires_backend_flag_and_scope_reader
- Verified-by: test:src/worker/startup_gate.rs::worker_scope_authenticates_custody_and_launch
- Verified-by: test:src/provider/mod.rs::package_launch_and_behavior_select_the_same_backend

- Verified-by: test:components/machine/src/machine_plugins/account_stop/worker_exit.rs::agent_one_keeps_the_legacy_slot_formats
- Verified-by: test:components/machine/src/machine_plugins.rs::portable_source_tuple_matrix
- Verified-by: test:components/machine/src/machine_plugins.rs::scoped_auth_failure_preserves_replica_tree
- Verified-by: test:src/core/hub_provider_pins.rs::worker_backend_declaration_matches_pins
- Verified-by: test:src/provider/mod.rs::backend_homes_preserve_legacy_paths
- Verified-by: test:components/wire/src/machine_protocol.rs::backend_custody_proof_vectors
- Verified-by: test:src/generation_retention.rs::legacy_and_explicit_custody_requests
- Verified-by: test:components/machine/src/machine_plugins/account_stop/worker_exit.rs::backend_sidecar_recovery_matrix
- Verified-by: test:components/machine/src/machine_plugins.rs::mixed_custody_boundary_matrix

### req-v2e001: Identity reader floor preserves Credential identity

In `specs/domains/accounts/provider-accounts-and-isolation.md`, require additive
owner-bound Identity, Entitlement and Quota Pool reads with nullable
provider_accounts.entitlement_id. Backfill one independent triple per existing
eligible Credential, preserving all IDs and handles without auto-merging.
Both databases and the copier must agree. Missing enrichment has no admission
effect. Readers must tolerate legacy rows and Class A rollback.

- Verified-by: manual:Require migration fixtures and copy round trips on both engines before enabling writers
