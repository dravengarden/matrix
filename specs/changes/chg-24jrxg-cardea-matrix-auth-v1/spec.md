# Cardea identity and Home connectivity v1

## Context

Matrix Next-Gen v5.3, Phase 0.5. A single owner needs two independent
Homes, a runtime with no inbound listener and mobile access during either
a Cloudflare or an overlay-network outage. A change of route must preserve the
peer, SessionHome, operation identity and authority.

## Options & Trade-offs

- Overlay-only access strands an unenrolled phone and couples recovery to
  the overlay network. Edge-only access loses local latency and depends on Cloudflare.
  Keep direct and overlay paths usable independently of the edge.
- A separate device PKI or certificate cache would create a second
  revocation decision. Cardea publishes one signed map. Local owner pins
  constrain enrollment even if the publishing Worker misbehaves. Offline
  peers can miss a removal until the cache expires.
- Cloudflare can serve browser code on the edge path. A device proof limits
  cookie reuse but cannot protect against a malicious script served to that
  origin. Rust peers can authenticate end to end through the same edge.

## Decision & Invariants

**Tailnet as Optional First-Class Citizen.** Each Home enforces
`HomeAdmission v1` locally. Cardea on Cloudflare supplies identity and
approval evidence. The overlay network supplies reachability. Neither owns Session
state. No Matrix D1, custom Durable Objects, new overlay stack, WebRTC or
Pack transport hooks enter this design.

## Migration / Compatibility

1. Phase 1a installs the root-owned floor and moves Cloudflare deploy tokens
   out of `operator`'s home, including Wrangler state. Apply the two permission
   levels before allowing Worker updates. Keep Product sign-in, one-use
   installation approval and online consumption (req-kymd02 through
   req-kymd04). Receipt v5 needs explicit version support.
2. Phase 1b wires the standalone `matrix-dialer` Rust crate into existing
   binaries. Enroll each identity explicitly before cutover. Require an
   owner-approved LAN-interface/trusted-subnet Matrix mTLS firewall rule
   on both Homes. Gate the protocol per peer under req-4p2k7c. A failed
   proof never triggers legacy authentication. Rollback preserves both
   revocation floors and disables routes the previous release cannot verify.
3. Update [device transport security](../../../docs/device-transport-security.md)
   at adoption. Its same-host TLS termination rule gains one remote browser
   TLS proxy path. Nodes keep inner mTLS. Existing CLI/ACP device credentials
   and software Manager keys do not become hardware Node Keys.
4. Preserve [Session deletion](../../domains/session-deletion-lifecycle.md)
   across all paths. Check terminal IDs before reconnect, forwarding or
   replay. Device replacement grants no new incarnation or deletion writer.
   The companion Actor ABI change (chg-zvd8v2) owns journal replay and
   writer versus reader admission.
5. Align downstream overlay work (`chg-y2eyh0`) with the 24 h remote-auth
   limit and domestic relay retention. In the overlay network's
   `docs/transparent-overlay-transport.md` keep bidirectional JMS cross-border
   policy on Leg 2 and scope Leg 3 to Matrix emergency fallback. These are
   external coordination items. This draft changes no deployed policy.

## Delta

### ADDED req-ca5301: Peers verify stable identities against one revocation map

Cardea's signed `netmap` is the sole device membership and revocation
source. Enroll Nodes and individual browser profiles as distinct entries.
Every peer verifies the owner's hardware passkey assertion locally against
one or two pinned public keys in root-owned `machine-floor.toml`. The
assertion binds exactly `{node_id, role, pubkey, generation}`. No email
fallback. A Node signs its dynamic LAN endpoint hints separately so DHCP
changes require no owner action. A hint conveys no authority.

Persist the highest accepted `netmap.seq` and each node's highest
`revoked_generation` outside backup rollback. Reject sequence regression,
different content at the same sequence and identities at or below the
revoked floor, even with a valid old assertion in a newer map. Cardea's
signature alone suffices for removal. Persist the floors before admitting
from a new map and immediately close revoked connections. Restoration must
never lower either floor.

Sync at boot and wake. After a 10 s timeout use only a verified cache
within `not_after` and a maximum 24 h validity window. Re-reading a map
cannot extend it. At expiry fence remote authentication and ongoing remote
access while local sessions continue. Resume remote access only with
current verified authority.

- Verified-by: `test:components/server-auth/src/netmap/tests.rs::only_locally_pinned_owners_are_trusted`
- Verified-by: `test:components/server-auth/src/netmap/tests.rs::webauthn_checks_signed_client_fields_and_authenticator_data`
- Verified-by: `test:components/server-auth/src/netmap/tests.rs::dhcp_update_needs_only_node_signature`
- Verified-by: `test:components/server-auth/src/netmap/tests.rs::sequence_and_content_survive_restart`
- Verified-by: `test:components/server-auth/src/netmap/tests.rs::revocations_are_monotonic_even_when_omitted_or_lowered`
- Verified-by: `test:components/server-auth/src/netmap/tests.rs::remote_deadline_is_inclusive_and_never_renewed_by_rereading`
- Verified-by: `test:components/server-runtime/src/home_admission/tests.rs::revocation_survives_a_failed_floor_write_and_is_delivered_once`
- Verified-by: `test:components/server-runtime/src/server/home_admission_http/tests.rs::only_authenticated_local_updates_disconnect_and_status_is_redacted`
- Verified-by: `test:components/machine/src/peer_router/tests.rs::revoke_all_sessions_fence_replays_and_leave_other_peers_live`
- Verified-by: `test:components/server-runtime/src/actor_runtime/tests.rs::revoked_peer_fenced_before_commit_and_after_restore`
- Verified-by: manual:Revoke a connected profile, restore a pre-revocation backup, replay its assertion in a higher sequence and require denial. Change DHCP hints and verify only the correctly signed hint is usable.
- Verified-by: manual:Disconnect Cardea at wake, test timeout and both sides of expiry, and observe continued local turns.

### ADDED req-ca5302: Exactly two permission levels govern changes

| Level | Permitted scope |
| --- | --- |
| `normal` | Everyday turns, workspace read/edit, development builds and hot deployment of strictly unprivileged first-party TypeScript Actor Packs. Forward changes to host/NixOS and Kernel (Controller) through the Columbus activators, including those started by an agent |
| `cardea-approved` | Device enrollment or replacement, Cloudflare Worker deployment, forward changes to Watchdog or Domain A and every Pack holding any of `secret`, `custody`, `deploy`, `netmap` or `host-admin` after deployment |

Evaluate the complete resulting capability set on the exact artifact
digest, including retained privileges. Require matching consumed approval
before the privileged effect. A cached map cannot approve a deployment.
Host and Kernel changes are recorded by their activation receipts and need no
human approval. This is owner decision D3 in `docs/host-isolation-design.md`,
confirmed on 2026-12-22. The Pack activator is not their path and still refuses
a core binary or host configuration without approval.
Under req-ab5307 the host activator may roll back to the last accepted
release without new online approval after checking the reader floor.
Existing owner, scope and local policy checks still apply.

Node and browser identity stays P-256. Hybrid-PQC scope is TLS key exchange
`X25519MLKEM768`, Cardea composite JWS and Receipt v4/v5
`cardea-mldsa65-ed25519-v1`, and R2 transit envelopes `X-Wing 0x647A`.

- Verified-by: `test:contracts/actor-sdk-v1/actor-sdk-v1.test.ts::only known unprivileged first-party TypeScript artifacts classify as normal`
- Verified-by: `test:components/server-auth/src/netmap/tests.rs::retained_pack_privileges_require_approval_even_with_empty_diff`
- Verified-by: `test:components/server-auth/src/deploy_approval/tests.rs::only_unprivileged_first_party_actor_is_normal`
- Verified-by: `test:components/server-auth/src/deploy_approval/tests.rs::signed_deploy_then_replay_and_scoped_rollback`
- Verified-by: `test:components/server-auth/src/deploy_approval/tests.rs::approved_components_can_recover_offline_without_cross_component_authority`
- Verified-by: manual:Deploy an unprivileged Pack on a live Home, then take Cardea offline. Allow compatible rollback to the last accepted release and refuse an unapproved privileged Pack.

### ADDED req-ca5303: MatrixDialer chooses an authenticated path by logical node

Agents, Packs and MCP tools address only `node_id`. Keep routing details
out of prompts and ordinary responses. Expose path and health on demand
through scoped read-only `matrix_read`. Use one ordered dialer and the
same pinned P-256 Node Key mTLS on all three legs.

| Priority | Route and selection |
| --- | --- |
| 1 | Direct LAN IP from signed hints. On Wi-Fi/Ethernet give LAN a 150–200 ms Happy Eyeballs head start. Reject a colliding address at peer authentication. On cellular 5G skip LAN and start Leg 2 at once. |
| 2 | Healthy overlay IP via `sing-box` P2P NAT traversal and Multi-DERP. Include Cloudflare WS DERP and retain domestic non-Cloudflare `relay` DERP 999 until a domestic non-Cloudflare replacement exists. Exclude overseas `derp17`. |
| 3 | Dial the target Home's dedicated public-DNS-only edge over WSS. Carry pinned Node mTLS **inside** WSS so Cloudflare sees only ciphertext for peer payloads. Studio opens outbound WSS and the Home reuses it for calls back. |

Use a 10 s probe timeout and complete dead-socket detection and redial
in under 30 s within executor retention when a path survives. Fail back
by planned Machine WSS reconnect only after three consecutive healthy
probes and 60 s stability on the preferred route. Replay in-flight requests
with the original `operation_id` under req-g10003. A route change cannot
repeat an uncertain effect.

- Verified-by: `test:components/machine/src/dialer/tests.rs::blackhole_or_ip_collision_yields_to_tailnet_at_200_ms`
- Verified-by: `test:components/machine/src/dialer/tests.rs::cellular_never_touches_lan`
- Verified-by: `test:components/machine/src/dialer/tests.rs::half_open_session_times_out_in_ten_seconds_and_recovers_inside_retention`
- Verified-by: `test:components/machine/src/dialer/tests.rs::failback_needs_three_successes_even_after_a_minute_and_only_signals`
- Verified-by: `test:components/machine/src/peer_router/tests.rs::r1_r5_tailnet_loss_falls_back_then_requires_stable_recovery`
- Verified-by: `test:components/machine/src/peer_router/tests.rs::r2_r6_shared_lan_survives_total_wan_loss`
- Verified-by: `test:components/machine/src/peer_router/tests.rs::r1_silent_tailnet_times_out_and_redials_edge_within_retention`
- Verified-by: `test:components/machine/src/peer_runtime/tests.rs::heartbeat_drives_r1_r5_revokes_and_stops`
- Verified-by: manual:Trace leg start times on cellular and Wi-Fi, force a half-open socket, flap the preferred leg, then recover it. Verify one receipt and no route details outside explicit inspection.

### ADDED req-ca5304: Edge fallback survives overlay and DNS failure

Run `cloudflared` only on Workshop and Attic. Use `workshop-edge.example.com`
and `attic-edge.example.com` respectively, outside Tailnet `dns_names`,
with direct DNS and routing. The overlay network captures by cgroup. Run each
connector outside both `system.slice` and `user.slice` with its own
resolver. Bind Leg 1 and 3 sockets to the physical uplink without elevated
privileges and cache the last good edge IP without relaxing hostname or
peer verification.

Each Home's root-owned local `cloudflared` configuration pins exactly two
ingress hostnames. Match only that Home's public-DNS-only peer edge
hostname above for WSS with inner mTLS and its split-DNS browser origin
hostname for Web and Native Shell traffic. Route both exact matches to
dedicated Matrix loopback listeners, then return 404 for every other
hostname. Never target Caddy, whose overlay guard trusts loopback.
Reject caller URLs, redirects and recursive edge forwarding. Keep
loopback-only internal routes outside this ingress.

Web and Native Shell clients use one stable, valid HTTPS origin per Home.
Split DNS selects the Tailnet IP with the overlay network on and Cloudflare Edge
when off or absent. Preserve IndexedDB and proof scope across routes.
On loader timeout with a wedged overlay the native shell prompts to turn
the overlay network off and retry the same origin.

- Verified-by: `test:components/machine/src/dialer/socket.rs::dns_failure_uses_each_homes_own_last_good_address`
- Verified-by: `test:components/machine/src/dialer/tests.rs::only_exact_peer_edge_names_are_valid`
- Verified-by: `test:apps/matrix-edge-worker/src/routing.test.ts::only the exact pinned pairs can form a nonempty binding`
- Verified-by: `test:apps/matrix-edge-worker/src/routing.test.ts::unknown, recursive and internal paths never reach assets or a tunnel`
- Verified-by: `test:apps/matrix-edge-worker/src/routing.test.ts::tunnel hostnames cannot recursively route to either Home`
- Verified-by: `test:apps/matrix-edge-worker/src/routing.test.ts::redirects and upstream errors fail closed without reflecting details`
- Verified-by: manual:Wedge the TUN and force DNS SERVFAIL. Verify uplink fallback, hostname checks and refusal of arbitrary loopback, redirected and recursive destinations.
- Verified-by: manual:Test each connector with both local hostnames, both other-Home hostnames and an arbitrary subdomain. Only the local pair reaches Matrix. All others receive 404.

### MODIFIED req-a8k3sa @ sha256:5ab296a1c349: HTTPS-only transport (CR-12)

- Every public origin must be `https://`. On the ordinary listener only a
  same-host proxy forwarding `X-Forwarded-Proto: https` over loopback
  attests HTTPS. Reject external plaintext with `426 Upgrade Required`.
- For Home browser traffic only, allow Cloudflare TLS termination via
  the dedicated local connector in req-ca5304. Overwrite forwarded
  headers and enforce the configured origin and device proof. Never
  grant loopback exemptions to tunnel requests. Peer WSS requires
  inner mTLS under req-ca5303.
- A closed set of loopback internal routes (`/healthz`, `/version`,
  `/metrics`, `/api/machine/*`, device bearers, `/api/auth/status`,
  `/api/auth/device/*`) skips that rule with browser cookies stripped.
- Non-internal responses carry `Strict-Transport-Security: max-age=31536000`.

Source: `components/server-auth/src/server/secure_transport.rs`,
`components/server/src/server.rs`.

- Verified-by: `test:components/server-auth/src/server/secure_transport.rs::forwarded_tls_requires_a_same_host_proxy`
- Verified-by: `test:components/server-auth/src/server/secure_transport.rs::transport_rejects_plaintext_stolen_cookies_unsigned_tokens_and_replays`
- Verified-by: `test:components/server-runtime/src/server/home_admission_http/tests.rs::secure_transport_only_exempts_direct_loopback_from_https`
- Verified-by: `test:components/server-runtime/src/server/home_admission_http/tests.rs::disabled_and_unauthenticated_precede_body_and_ignore_forwarded_headers`
- Verified-by: `test:apps/matrix-edge-worker/src/routing.test.ts::strips proxy claims and connection options while retaining Home credentials`
- Verified-by: `test:apps/matrix-edge-worker/src/routing.test.ts::rejects plaintext and unsupported schemes before dispatch`
- Verified-by: manual:Compare direct and edge HTTPS, forged forwarding headers and tunneled internal routes.

### MODIFIED req-a8k3sp @ sha256:5a2b30034e78: Machine enrollment and connect proof (CR-12)

Home peers authenticate with pinned P-256 mTLS Node Keys under
req-ca5301. Use TPM 2.0 on Workshop and Attic, Secure Enclave on Mac and iOS,
and root-only key storage on Studio. Keep legacy Machine enrollment confined
to pre-cutover peers.

- Legacy enrollment tokens are 32 random bytes stored as SHA-256, bound to one
  Machine ID, and consumed atomically with the Ed25519 and X25519 keys.
- Legacy connect challenges are verified in memory as OpenSSH SSHSIG (Ed25519,
  sha256/sha512, closed namespaces, 16 KiB cap) against the enrolled key.

Source: `src/machine_auth.rs`.

- Verified-by: `test:src/machine_auth.rs::verify_namespaced_rejects_malformed_sshsig_blobs`
- Verified-by: `test:src/machine_auth.rs::verify_in_memory_matches_openssh_for_sha512_and_base64_armor`
- Verified-by: `test:components/machine/src/peer_router/tests.rs::reject_mismatched_binding_generation_destination_and_dialed_identity`
- Verified-by: `test:components/server-runtime/src/home_admission/tests.rs::verified_peers_require_an_allowed_role_and_exact_live_generation`
- Verified-by: manual:Refuse a wrong Node Key on every leg and deny legacy proof after migration.

### MODIFIED req-a8k3sb @ sha256:60d47fdd2d41: Device-bound browser cookies (CR-12)

- On each Home require a registered `netmap` browser profile and a
  non-extractable origin-local WebCrypto P-256 key. Home verifies proof
  on every request and WebSocket upgrade even through the edge.
- Requests carry a P-256 device proof in a header or WebSocket subprotocol,
  never the URL, binding boot epoch, origin, method, path+query, time and a
  one-time nonce. Primary-login endpoints without one get 401
  `device_proof_required`.
- Issued user/admin session cookies are bound (by SHA-256) to the
  proving key until Max-Age. A cookie without its key is stripped.
- Only `cow_access_`/`cow_automation_` bearers (and `cow_refresh_` on
  refresh) are accepted. `POST /api/auth/tokens` is 410.

Source: `components/server-auth/src/server/secure_transport.rs`.

- Verified-by: `test:components/server-auth/src/server/secure_transport.rs::websocket_proof_is_carried_in_protocol_not_url`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::mandatory_transport_binds_real_password_sessions_and_honors_logout`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::auth_me_accepts_device_proofs_once_and_reuses_middleware_identity`
- Verified-by: `test:components/server-auth/src/server/secure_transport.rs::transport_rejects_plaintext_stolen_cookies_unsigned_tokens_and_replays`
- Verified-by: `test:apps/matrix-edge-worker/src/routing.test.ts::strips proxy claims and connection options while retaining Home credentials`
- Verified-by: manual:Replay a copied cookie without its profile key on both DNS paths and require denial.

### MODIFIED req-4p2k7a @ sha256:e3c407e089fe: One Service endpoint per Home, separate execution lifetimes

Only `workshop` and `attic` are Homes. Each runs independent `HomeAdmission v1`,
a Controller, static SPA, local writer, CAS and verified map. `studio` is
runtime-only with zero ingress. Allow only brain stream/result/blob and
hosted-session MCP forwarding after Home validates the caller, active
hosted session and requested scope. Reject `home`, `exec`, `deploy` and
all unlisted RPCs on every path.

Within each Home the Controller is one axum HTTP/WebSocket process. Its
static fallback serves the separately deployable SPA. Clients do not
connect directly to Provider processes.

- The Controller composes platform, Provider, Machine, Session, Code and
  agent API routes with shared application state. Product authentication
  and secure transport are host middleware.
- A Machine owns local execution, installed Plugin generations and worker
  lifetimes. A session's native process is not a Controller request lifetime.
- Static requests resolve the current Web root. Previously served shell
  generations retain lazy-chunk availability across a Web release. The
  admin document is not the session SPA.

Source: `components/server/src/server.rs`,
`components/server-runtime/src/server/static_web.rs`,
`components/server-runtime/src/server/web_roots.rs`.

- Verified-by: `test:components/server-runtime/src/server/static_asset_tests.rs::successful_shell_reads_retain_lazy_chunks_after_the_next_web_release`
- Verified-by: `test:components/server-runtime/src/server/static_asset_tests.rs::missing_admin_html_is_not_the_session_spa`
- Verified-by: `test:components/server-runtime/src/home_admission/tests.rs::homes_with_no_map_can_each_reserve_the_full_cap`
- Verified-by: `test:components/server-runtime/src/home_admission/tests.rs::non_homes_never_open_a_writer`
- Verified-by: `test:components/server-runtime/src/home_admission/tests.rs::target_is_explicit_and_requires_a_verified_reachable_home`
- Verified-by: `test:components/machine/src/passthrough_policy/tests.rs::runtime_only_host_has_no_ingress`
- Verified-by: `test:components/machine/src/passthrough_policy/tests.rs::forwarding_requires_the_home_grant_for_this_caller_session_and_scope`
- Verified-by: `test:components/machine/src/peer_router/tests.rs::runtime_isolation_is_directional_and_precedes_every_dial`
- Verified-by: `test:components/machine/src/peer_runtime/tests.rs::hosted_session_forwarding_requires_a_home_destination`
- Verified-by: manual:Stop Workshop. Verify Attic-native sessions continue, Workshop-bound Claude reports `HomeUnavailable` and Studio rejects out-of-session forwarding and forbidden RPCs.

### MODIFIED req-kymd02 @ sha256:56df7458d55a: Cardea Principal and OIDC admission

In product authentication, sign fresh `cardea-assertion+jwt` proofs
binding X, kid, generations, epoch, method, exact URL, byte digest, bounded
times and unique jti. Disable redirects. For PAR and code exchange sign the
sorted RFC 3986 form including assertion type before appending the assertion
last. Require pushed openid code flow, S256, one-use state, nonce and
request URI. Send only client ID and request URI to authorization.

Pin each closed JWS profile to `EdDSA` (Ed25519) or
`cardea-mldsa65-ed25519-v1` according to its registered keys and version.
Require both signatures for the composite profile. Reject algorithm
substitution and fallback to EdDSA after composite verification fails.
Require a unique kid from the correct key set, exact issuer,
type, audience and validity for each closed profile. Reject duplicate or
unknown fields, key confusion and remote key references. Bind `id+jwt`
to X.id, allowed subject, nonce, auth_time, request ID and receipt jti.
Verify the paired PoP `cardea-at+jwt` against the identity audience, scope,
X subject, cnf thumbprint and kid, epoch and both generations. Require live
signed `/v4/introspect` for every access use. Never issue Matrix authority
from bearer presentation. Require fresh endpoint-bound holder proof and
durable replay admission for any resource request. Fail closed on uncertainty.

- Verified-by: `test:src/oidc/cardea_v4/tests.rs::cardea_v4_signed_login_introspection_and_replay`
- Verified-by: `test:components/server-auth/src/server/product_auth_api/oidc.rs::cardea_v4_accepts_only_registered_tls_route_and_unambiguous_callback`
- Verified-by: `test:src/oidc/cardea_v4/tests.rs::cardea_v4_independent_identity_and_access_mutations`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::oidc_callback_validates_rfc9207_iss_and_rejects_duplicates_and_mismatches`
- Verified-by: `test:src/oidc/cardea_v4/tests.rs::cardea_v4_duplicate_claims_and_remote_header_keys_fail_closed`
- Verified-by: manual:Run PAR, callback, exchange and introspection against Cardea under both registered profiles. Reject legacy proofs in both directions, incomplete composite signatures and algorithm substitution.

### MODIFIED req-kymd03 @ sha256:956a6f366764: Cardea one-use action approval

Keep the v4 Plugin installation contract at `POST /v4/actions`. For
each `cardea-approved` action in req-ca5302 require a registered, closed,
versioned `action.execute` schema and a Cardea-Assertion over the actual
body. Bind Principal, audience, environment, resource, idempotency ID,
action kind, target revision and local policy to the typed parameters.

| Action | Required binding |
| --- | --- |
| Plugin installation | Exact Plugin, version, artifact, envelope and Machine |
| Device enrollment or replacement | Stable identity tuple from req-ca5301 and the prior generation on replacement |
| Cloudflare Worker deployment | Worker identity and exact artifact digest |
| Forward Watchdog or Domain A change | Machine, component and exact release or configuration digest |
| Privileged Pack deployment | Target, Pack identity, exact digest and complete post-deploy capability set |

Reject unknown schemas, extra fields and changed retries. Hash RFC 8785
action bytes and canonical null UI independently with SHA-256 and unpadded
base64url. Obtain the signed receipt from the review response via an
authenticated operator submission bound to the pending request.

Recompute both digests locally. Accept Receipt v4/v5 only under the
explicitly supported version bound to the pending action. Verify
`cardea-receipt+jwt` with receipt keys only and the pinned `EdDSA` or
`cardea-mldsa65-ed25519-v1` profile under req-kymd02. Require exact
issuer, subject, audience, Principal, generations, epoch,
kind, request, mode, approve decision, UV and issue times, expiry and jti.
Never treat submission, denial or an offline signature as effect admission.
Require online consumption for the bound version with the durable replay
and single-start guarantees of req-kymd04. Require local authority
restricted to the reviewed intent. Preserve freeze, current membership,
release trust, device restrictions where applicable and Machine CAS
through dispatch.

- Verified-by: `test:src/oidc/cardea_v4/tests.rs::cardea_v4_review_consume_status_and_single_start`
- Verified-by: `test:src/oidc/cardea_v4/tests.rs::cardea_v4_receipt_claims_are_closed`
- Verified-by: `test:components/server-auth/src/server/operator_approval/tests/installation.rs::cardea_v4_install_requires_consumption_current_membership_and_exact_target`
- Verified-by: `test:components/server-auth/src/deploy_approval/tests.rs::every_deploy_fact_is_bound`
- Verified-by: `test:components/server-auth/src/deploy_approval/tests.rs::signed_but_wrong_profile_or_claims_are_rejected`
- Verified-by: `test:components/server-auth/src/deploy_approval/tests.rs::consumption_must_confirm_exact_intent_revision_and_deadline`
- Verified-by: `test:components/server-auth/src/deploy_approval/tests.rs::uncertain_persistence_fences_receipt_without_accepting_release`
- Verified-by: manual:Exercise a live reviewed install through dispatch. Verify Cardea v4 and v5 consumption under their registered profiles and reject version swaps, cross-action reuse and incomplete composite signatures.

### MODIFIED req-a8k3sn @ sha256:d9f2f5a63428: Provider credential vault (CR-8, CR-12)

- The vault lives in files under the Service data directory behind an
  exclusive lock. Keep its 32-byte `vault.key` (0600) outside the database.
- Bundles use XChaCha20-Poly1305 with AAD binding provider, generation,
  contract fingerprint, account and recipient. Commits CAS on
  `auth_generation`. Logout bumps it and Machines receive a `Wipe`.
- Before cutover seal portable bundles to the Machine's legacy X25519
  enrollment key. After cutover the Machine publishes a separate X25519
  sealing public key in `netmap`. Its P-256 Node Key signs the sealing
  purpose, algorithm, public key, `node_id` and enrollment generation.
  No legacy SSHSIG enrollment is required.
- Before delivery verify the current authorized recipient under req-ca5301
  and the Node signature over that exact binding. Seal each portable copy
  to the verified recipient key. Withhold delivery on missing, mismatched,
  expired or revoked evidence. Never fall back to a legacy key or transmit
  plaintext. Credentials under `NativeOwned` stay outside portable delivery.
- In-progress login state is Service-wide and never sealed or replicated.

Source: `components/store/src/provider_service.rs`,
`components/server-auth/src/server/provider_auth_sync.rs`.

- Verified-by: `test:components/store/src/provider_service.rs::service_generation_is_durable_cas_and_sealed_per_machine`
- Verified-by: `test:components/store/src/provider_service.rs::transient_login_state_is_service_wide_but_not_replicated`
- Verified-by: `test:components/server-auth/src/server/provider_auth_sync/tests.rs::conflicting_generation_metadata_is_not_joined`
- Verified-by: `test:components/server-auth/src/server/provider_auth_sync/tests.rs::replacement_even_with_the_same_epoch_never_joins_or_retargets`
- Verified-by: manual:Deliver to a netmap-only Machine and verify only its sealing key opens the bundle. Substitute another key, replay an old generation and revoke the Node. Each failure must withhold delivery.

## Verification

Phase 0.5 requires strict Vasco validation, a Cardea composite JWS,
Receipt v4/v5 and consume interoperability probe, a read-only Cloudflare
inventory audit and a Workshop China uplink stability probe for `cloudflared`.
These are separate from subsequent rollout drills.

- Phase 1b tests an iPhone on 5G without the overlay network via Edge, then with
  the overlay network and Cloudflare blocked via `relay` 999. Kill Tailnet and
  flush DNS. Workshop–Attic stays on LAN and Workshop–Studio recovers via inner
  mTLS on Leg 3 in under 30 s.
- Phase 1c repeats with a wedged TUN and flushed DNS. Reuse the overlay
  trial acceptance and watchdogs, remove Attic-only `overlay_ssh` probe
  dependence and verify Workshop trials and sessions with Attic asleep 14 days.
