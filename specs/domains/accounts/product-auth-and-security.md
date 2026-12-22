---
description: Read before changing product sign-in, sessions, passkeys, OIDC, device credentials, transport security, the Provider credential vault or Machine enrollment.
---

# Product authentication and security

Product authentication is mandatory: the Controller refuses to start with it
disabled. Credentials never enter UI IR, logs, telemetry or ordinary database
rows; trust is re-established at every boundary (CR-12).

### req-a8k3sa: HTTPS-only transport (CR-12)

- Every public origin must be `https://`. A request is HTTPS only when a
  loopback peer forwards `X-Forwarded-Proto: https`; other external requests
  get `426 Upgrade Required`.
- A closed set of loopback internal routes (`/healthz`, `/version`,
  `/metrics`, `/api/machine/*`, device bearers, `/api/auth/status`,
  `/api/auth/device/*`) skips that rule with browser cookies stripped.
- Non-internal responses carry `Strict-Transport-Security: max-age=31536000`.

Source: `components/server-auth/src/server/secure_transport.rs`,
`components/server/src/server.rs`.

- Verified-by: `test:components/server-auth/src/server/secure_transport.rs::forwarded_tls_requires_a_same_host_proxy`
- Verified-by: `test:components/server-auth/src/server/secure_transport.rs::transport_rejects_plaintext_stolen_cookies_unsigned_tokens_and_replays`

### req-a8k3sb: Device-bound browser cookies (CR-12)

- Requests carry a P-256 device proof in a header or WebSocket subprotocol,
  never the URL, binding boot epoch, origin, method, path+query, time and a
  one-time nonce. Primary-login endpoints without one get 401
  `device_proof_required`.
- Issued `cowboy_user`/`cowboy_admin` cookies are bound (by SHA-256) to the
  proving key until Max-Age; a cookie without its key is stripped.
- Only `cow_access_`/`cow_automation_` bearers (and `cow_refresh_` on
  refresh) are accepted; `POST /api/auth/tokens` is 410.

Source: `components/server-auth/src/server/secure_transport.rs`.

- Verified-by: `test:components/server-auth/src/server/secure_transport.rs::websocket_proof_is_carried_in_protocol_not_url`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::mandatory_transport_binds_real_password_sessions_and_honors_logout`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::auth_me_accepts_device_proofs_once_and_reuses_middleware_identity`

### req-a8k3sc: Passwords, session tokens and throttling (CR-12)

- Usernames: trimmed, lowercased, 1–64 of `[a-z0-9._-]`. Passwords: 10–128
  characters, not equal to the username, stored as argon2id PHC.
- Unknown users verify against a dummy hash so timing hides existence.
- Session tokens are 32 random bytes; only their SHA-256 is stored. The
  cookie is `HttpOnly; SameSite=Lax`, `Secure` on HTTPS.
- Failures per `(username, IP)` delay attempts after 5 failures: 1 s
  doubling to 16 s; success resets.

Source: `components/store/src/credentials.rs`,
`components/store/src/product_auth.rs`.

- Verified-by: `test:components/store/src/product_auth.rs::hash_password_is_argon2id_phc_and_round_trips`
- Verified-by: `test:components/store/src/product_auth.rs::unknown_user_dummy_verify_does_not_accept_caller_password`
- Verified-by: `test:components/store/src/product_auth.rs::rate_limiter_delays_after_five_failures_and_resets`

### req-a8k3sd: Session lifetime and step-up

- Sessions record their primary method and time; hard expiry is that time
  plus `primary_max_age_ms`. Re-login keeps the session ID but is 409 when
  user, method or OIDC issuer/subject differ.
- New sessions pass per-user capacity admission
  (`signed_in_session_capacity_full`).
- Fresh routes return 428 `session_reauthentication_required` (`passkey` or
  `primary`); passkey management and logout-all need a recent step-up.
- Config bounds: idle 15 min–24 h, passkey max age 1 h–3 d from a fixed
  list, primary 1–90 d, warnings shorter than their maximum.

Source: `components/server-auth/src/server/product_auth_api.rs`,
`src/auth_plugins.rs`.

- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::session_deadlines_keep_passkey_and_primary_proofs_independent`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::all_session_logout_requires_recent_proof_before_revoking_anything`
- Verified-by: `test:src/auth_plugins.rs::session_policy_rejects_unsafe_or_confusing_windows`

### req-a8k3se: Passkey step-up

- Passkeys are a second proof on a product session, not a primary sign-in.
  RP ID and origin come from an allow-listed request `Origin`.
- Ceremonies are single-use, user-bound and expire after 300 s. A successful
  assertion stores its counter state and step-up time; session refresh
  rotates the cookie secret but never extends the primary deadline.
- The external-Safari flow exposes only options/complete publicly; only the
  originating cookie session, with PKCE, can finalize.

Source: `components/server-auth/src/server/product_auth_api/passkeys.rs`,
`components/store/src/passkey.rs`.

- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::passkey_management_requires_a_recent_session_local_step_up`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::external_passkey_handoff_is_public_only_in_safari_and_bound_to_one_session`
- Verified-by: `test:components/store/src/passkey.rs::external_registration_is_session_bound_pkce_and_idempotent`

### req-a8k3sf: Core-owned passkey storage (CR-12)

- The `core-security/v1` policy is an absolute, private, non-link regular
  file of at most 8 KiB; parse errors report only category and position.
- Legacy passkeys are adopted once, rows and receipt in one transaction; a
  non-empty destination without receipt is refused, never overwritten.
- Missing or linked namespaces and corrupt markers fail closed; a Controller
  lock is held for its lifetime.

Source: `components/store/src/core_security.rs`,
`components/store/src/core_passkeys.rs`.

- Verified-by: `test:components/store/src/core_security/tests.rs::core_policy_is_private_closed_bounded_and_redacted`
- Verified-by: `test:components/store/src/core_security/tests.rs::sqlite_core_adoption_keeps_current_credentials_and_never_reimports`
- Verified-by: `test:components/store/src/core_security/tests.rs::core_symlinked_namespace_and_corrupt_marker_fail_closed`

### req-a8k3sg: OIDC sign-in (CR-12)

- Authorization Code + PKCE transactions live 5 min (256 total, 8 per IP)
  and are removed before state/provider comparison (single use).
- ID tokens verify against a pinned Ed25519 key (`EdDSA`, pinned `kid`) or
  a JWKS limited to configured `EdDSA`/`RS256`, and must match issuer,
  audience and nonce. RFC 9207 `iss` is enforced.
- Client secret and key files are absolute, private, non-link, at most
  8 KiB. Response caps: token 32 KiB, PAR 8 KiB, JWKS 64 KiB.
- Only the configured issuer and subject are admitted.

Source: `src/oidc.rs`,
`components/server-auth/src/server/product_auth_api/oidc.rs`.

- Verified-by: `test:src/oidc.rs::id_token_verification_pins_signature_and_exact_claims`
- Verified-by: `test:src/oidc.rs::oidc_trust_files_must_be_private_regular_files_without_symlinks`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::oidc_callback_validates_rfc9207_iss_and_rejects_duplicates_and_mismatches`

### req-a8k3sh: OIDC handoffs and back-channel logout

- Native handoff codes (128 max) are stored hashed and consumed before the
  PKCE check, so a wrong verifier burns the code.
- Browser-shell polls need token and verifier, return `Pending` without
  consuming and `Ready` once.
- Once a browser-shell callback consumes its transaction, the exchange runs to
  a `Ready` or `Failed` handoff even if the sign-in window disconnects.
- A back-channel logout records a revocation (512 max) that blocks pending
  native and browser handoffs for that identity.

Source: `src/oidc_handoffs.rs`, `src/oidc.rs`.

- Verified-by: `test:src/oidc.rs::native_handoff_wrong_verifier_fails_closed_and_consumes_code`
- Verified-by: `test:src/oidc.rs::browser_handoff_is_pending_then_ready_and_single_use`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::browser_shell_oidc_callback_finishes_after_the_window_disconnects`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::backchannel_logout_blocks_pending_native_and_browser_handoff_redemption`

### req-a8k3sj: Key-bound device credentials (CR-12)

- CLI/ACP clients use browser-approved device authorization with an Ed25519
  key and PKCE. Access tokens (`cow_access_`) need a key proof per request
  (90 s skew).
- Refresh tokens are stored hashed, rotate on use and keep a one-year
  absolute deadline. The key proof is checked before reuse detection: an
  unsigned replay revokes nothing; a signed replay revokes the device.
- Exchange replay is 410; disabled users cannot authenticate.

Source: `components/store/src/client_auth.rs`,
`components/server-auth/src/server/product_auth_api/devices.rs`.

- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::browser_approved_device_rotates_sender_constrained_credentials`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::auth_me_rejects_disabled_device_users`

### req-a8k3sk: Origin policy and admin plane

- Cookie mutations reject `Sec-Fetch-Site` `cross-site`/`same-site` and
  require an exact allow-listed `Origin`.
- Admin login requires a loopback peer plus HTTPS; roles are Viewer <
  Operator < Owner. Admin cookies are hashed at rest; legacy SHA-256 admin
  hashes upgrade to argon2id on login.

Source: `components/server-auth/src/server/http_policy.rs`,
`components/server-auth/src/server/admin_api.rs`.

- Verified-by: `test:components/store/src/product_auth.rs::origin_allow_list_accepts_host_and_rejects_evil`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::admin_login_rejects_forwarded_cleartext`
- Verified-by: `test:components/store/src/admin.rs::legacy_sha256_admin_login_upgrades_to_argon2id_and_replaces_sessions`

### req-a8k3sm: Document isolation headers

- App documents get a CSP with hashed inline scripts, `object-src`,
  `base-uri` and `frame-ancestors` `'none'`; unauthored bytes get
  `default-src 'none'; sandbox`.
- Static responses carry `nosniff`; only documents carry CSP and
  `X-Frame-Options: DENY`.

Source: `components/server-auth/src/server/web_security.rs`.

- Verified-by: `test:components/server-auth/src/server/web_security.rs::the_app_shell_denies_every_destination_and_hashes_its_script`
- Verified-by: `test:components/server-auth/src/server/web_security.rs::only_documents_carry_the_document_policy`

### req-a8k3sn: Provider credential vault (CR-8, CR-12)

- The vault lives in files under the Service data directory behind an
  exclusive lock; its 32-byte `vault.key` (0600) is not in the database.
- Bundles use XChaCha20-Poly1305 with AAD binding provider, generation,
  contract fingerprint, account and recipient. Commits CAS on
  `auth_generation`; logout bumps it and Machines receive a `Wipe`.
- Each Machine receives a copy sealed to its X25519 enrollment key.
- In-progress login state is Service-wide and never sealed or replicated.

Source: `components/store/src/provider_service.rs`,
`components/server-auth/src/server/provider_auth_sync.rs`.

- Verified-by: `test:components/store/src/provider_service.rs::service_generation_is_durable_cas_and_sealed_per_machine`
- Verified-by: `test:components/store/src/provider_service.rs::transient_login_state_is_service_wide_but_not_replicated`
- Verified-by: `test:components/server-auth/src/server/provider_auth_sync/tests.rs::conflicting_generation_metadata_is_not_joined`

### req-a8k3sp: Machine enrollment and connect proof (CR-12)

- Enrollment tokens are 32 random bytes stored as SHA-256, bound to one
  Machine ID, and consumed atomically with the Ed25519 and X25519 keys.
- Connect challenges are verified in memory as OpenSSH SSHSIG (Ed25519,
  sha256/sha512, closed namespaces, 16 KiB cap) against the enrolled key.

Source: `src/machine_auth.rs`.

- Verified-by: `test:src/machine_auth.rs::verify_namespaced_rejects_malformed_sshsig_blobs`
- Verified-by: `test:src/machine_auth.rs::verify_in_memory_matches_openssh_for_sha512_and_base64_armor`

### req-kymd02: Cardea Principal and OIDC admission

In product authentication, sign fresh Ed25519 `cardea-assertion+jwt` proofs
binding X, kid, generations, epoch, method, exact URL, byte digest, bounded
times and unique jti. Disable redirects. For PAR and code exchange sign the
sorted RFC 3986 form including assertion type before appending the assertion
last. Require pushed openid code flow, S256, one-use state, nonce and
request URI. Send only client ID and request URI to authorization.

Require strict EdDSA, unique kid from the correct key set, exact issuer,
type, audience and validity for each closed profile. Reject duplicate or
unknown fields, key confusion and remote key references. Bind `id+jwt`
to X.id, allowed subject, nonce, auth_time, request ID and receipt jti.
Verify the paired PoP `cardea-at+jwt` against the identity audience, scope,
X subject, cnf thumbprint and kid, epoch and both generations. Require live
signed `/v4/introspect` for every access use. Never issue Matrix authority
from bearer presentation. Require fresh endpoint-bound holder proof and
durable replay admission for any resource request. Fail closed on uncertainty.

- Verified-by: manual: Exercise signed PAR through callback and exchange with independent ID and access keys, stale grants, replay and legacy rejection in both directions.
- Verified-by: `test:src/oidc/cardea_v4/tests.rs::cardea_v4_signed_login_introspection_and_replay`
- Verified-by: `test:components/server-auth/src/server/product_auth_api/oidc.rs::cardea_v4_accepts_only_registered_tls_route_and_unambiguous_callback`
- Verified-by: `test:src/oidc/cardea_v4/tests.rs::cardea_v4_independent_identity_and_access_mutations`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::oidc_callback_validates_rfc9207_iss_and_rejects_duplicates_and_mismatches`

### req-kymd03: Cardea one-use installation approval

In product authentication, submit only closed version 4 `action.execute`
facts to `POST /v4/actions` with a Cardea-Assertion over the actual body.
Bind Principal, audience, environment, resource, idempotency ID and typed
parameters to one exact Plugin, version, artifact, envelope, Machine,
target revision and local policy. Reject changed retries. Hash RFC 8785
action bytes and canonical null UI independently with SHA-256 and unpadded
base64url. Obtain the signed receipt from the review response via an
authenticated operator submission bound to the pending request.

Recompute both digests locally. Verify `cardea-receipt+jwt` with receipt
keys only, exact issuer, subject, audience, Principal, generations, epoch,
kind, request, mode, approve decision, UV and issue times, expiry and jti.
Never treat submission, denial or an offline signature as effect admission.
Require online consumption and local installation authority restricted to
the reviewed intent. Preserve freeze, current membership, release trust,
device restrictions where applicable and Machine CAS through dispatch.

- Verified-by: manual: Exercise a reviewed install and refuse wrong keys, altered facts, denial, expiry, revoke, changed preconditions and duplicate dispatch.
- Verified-by: `test:src/oidc/cardea_v4/tests.rs::cardea_v4_review_consume_status_and_single_start`
- Verified-by: `test:src/oidc/cardea_v4/tests.rs::cardea_v4_receipt_claims_are_closed`
- Verified-by: `test:components/server-auth/src/server/operator_approval/tests/installation.rs::cardea_v4_install_requires_consumption_current_membership_and_exact_target`
