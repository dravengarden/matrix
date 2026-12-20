# Cardea identity and Home connectivity v1

## Context

Matrix Next-Gen v5.3, Phase 0.5. A single owner needs two independent
Homes, a runtime with no inbound listener and mobile access during either
a Cloudflare or a Stormbird outage. A change of route must preserve the
peer, SessionHome, operation identity and authority.

## Options & Trade-offs

- Overlay-only access strands an unenrolled phone and couples recovery to
  Stormbird. Edge-only access loses local latency and depends on Cloudflare.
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
approval evidence. Stormbird supplies reachability. Neither owns Session
state. No Matrix D1, custom Durable Objects, new overlay stack, WebRTC or
Pack transport hooks enter this design.

## Migration / Compatibility

1. Phase 1a installs the root-owned floor and moves Cloudflare deploy tokens
   out of `draven`'s home, including Wrangler state. Apply the two permission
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
   limit and domestic relay retention. In Stormbird's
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

- Verified-by: manual:Revoke a connected profile, restore a pre-revocation backup, replay its assertion in a higher sequence and require denial. Change DHCP hints and verify only the correctly signed hint is usable.
- Verified-by: manual:Disconnect Cardea at wake, test timeout and both sides of expiry, and observe continued local turns.

### ADDED req-ca5302: Exactly two permission levels govern changes

| Level | Permitted scope |
| --- | --- |
| `normal` | Everyday turns, workspace read/edit, development builds and hot deployment of strictly unprivileged first-party TypeScript Actor Packs |
| `cardea-approved` | Device enrollment or replacement, Cloudflare Worker deployment, host/NixOS, Kernel, Watchdog or Domain A changes and every Pack holding any of `secret`, `custody`, `deploy`, `netmap` or `host-admin` after deployment |

Evaluate the complete resulting capability set on the exact artifact
digest, including retained privileges. Require matching consumed approval
before the privileged effect. A cached map cannot approve a deployment.
Existing owner, scope and local policy checks still apply.

Node and browser identity stays P-256. Hybrid-PQC scope is TLS key exchange
`X25519MLKEM768`, Cardea composite JWS and Receipt v4/v5
`cardea-mldsa65-ed25519-v1`, and R2 transit envelopes `X-Wing 0x647A`.

- Verified-by: manual:Deploy an unprivileged Pack, then test each retained privilege with an empty capability diff. Reject missing approval, changed digest and reused receipt.

### ADDED req-ca5303: MatrixDialer chooses an authenticated path by logical node

Agents, Packs and MCP tools address only `node_id`. Keep routing details
out of prompts and ordinary responses. Expose path and health on demand
through scoped read-only `matrix_read`. Use one ordered dialer and the
same pinned P-256 Node Key mTLS on all three legs.

| Priority | Route and selection |
| --- | --- |
| 1 | Direct LAN IP from signed hints. On Wi-Fi/Ethernet give LAN a 150–200 ms Happy Eyeballs head start. Reject a colliding address at peer authentication. On cellular 5G skip LAN and start Leg 2 at once. |
| 2 | Healthy Tailnet/Stormbird IP via `sing-box` P2P NAT traversal and Multi-DERP. Include Cloudflare WS DERP and retain domestic non-Cloudflare `sparrow` DERP 999 until a domestic non-Cloudflare replacement exists. Exclude overseas `derp17`. |
| 3 | Dial the target Home's dedicated public-DNS-only edge over WSS. Carry pinned Node mTLS **inside** WSS so Cloudflare sees only ciphertext for peer payloads. OVH opens outbound WSS and the Home reuses it for calls back. |

Use a 10 s probe timeout and complete dead-socket detection and redial
in under 30 s within executor retention when a path survives. Fail back
by planned Machine WSS reconnect only after three consecutive healthy
probes and 60 s stability on the preferred route. Replay in-flight requests
with the original `operation_id` under req-g10003. A route change cannot
repeat an uncertain effect.

- Verified-by: manual:Trace leg start times on cellular and Wi-Fi, force a half-open socket, flap the preferred leg, then recover it. Verify one receipt and no route details outside explicit inspection.

### ADDED req-ca5304: Edge fallback survives overlay and DNS failure

Run `cloudflared` only on Hawk and Falcon. Use `hawk-edge.stormbird.xyz`
and `falcon-edge.stormbird.xyz` respectively, outside Tailnet `dns_names`,
with direct DNS and routing. Stormbird captures by cgroup. Run each
connector outside both `system.slice` and `user.slice` with its own
resolver. Bind Leg 1 and 3 sockets to the physical uplink without elevated
privileges and cache the last good edge IP without relaxing hostname or
peer verification.

Root-owned local configuration admits one ingress rule to a dedicated
Matrix loopback listener and a 404 catch-all. Never target Caddy, whose
overlay guard trusts loopback. Reject caller URLs, redirects and recursive
edge forwarding. Keep loopback-only internal routes outside this ingress.

Web and Native Shell clients use one stable, valid HTTPS origin per Home.
Split DNS selects the Tailnet IP with Stormbird on and Cloudflare Edge
when off or absent. Preserve IndexedDB and proof scope across routes.
On loader timeout with a wedged overlay the native shell prompts to turn
Stormbird off and retry the same origin.

- Verified-by: manual:Wedge the TUN and force DNS SERVFAIL. Verify uplink fallback, hostname checks and refusal of arbitrary loopback, redirected and recursive destinations.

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
- Verified-by: manual:Compare direct and edge HTTPS, forged forwarding headers and tunneled internal routes.

### MODIFIED req-a8k3sp @ sha256:5a2b30034e78: Machine enrollment and connect proof (CR-12)

Home peers authenticate with pinned P-256 mTLS Node Keys under
req-ca5301. Use TPM 2.0 on Hawk and Falcon, Secure Enclave on Mac and iOS,
and root-only key storage on OVH. Keep legacy Machine enrollment confined
to pre-cutover peers.

- Legacy enrollment tokens are 32 random bytes stored as SHA-256, bound to one
  Machine ID, and consumed atomically with the Ed25519 and X25519 keys.
- Legacy connect challenges are verified in memory as OpenSSH SSHSIG (Ed25519,
  sha256/sha512, closed namespaces, 16 KiB cap) against the enrolled key.

Source: `src/machine_auth.rs`.

- Verified-by: `test:src/machine_auth.rs::verify_namespaced_rejects_malformed_sshsig_blobs`
- Verified-by: `test:src/machine_auth.rs::verify_in_memory_matches_openssh_for_sha512_and_base64_armor`
- Verified-by: manual:Refuse a wrong Node Key on every leg and deny legacy proof after migration.

### MODIFIED req-a8k3sb @ sha256:60d47fdd2d41: Device-bound browser cookies (CR-12)

- On each Home require a registered `netmap` browser profile and a
  non-extractable origin-local WebCrypto P-256 key. Home verifies proof
  on every request and WebSocket upgrade even through the edge.
- Requests carry a P-256 device proof in a header or WebSocket subprotocol,
  never the URL, binding boot epoch, origin, method, path+query, time and a
  one-time nonce. Primary-login endpoints without one get 401
  `device_proof_required`.
- Issued `cowboy_user`/`cowboy_admin` cookies are bound (by SHA-256) to the
  proving key until Max-Age. A cookie without its key is stripped.
- Only `cow_access_`/`cow_automation_` bearers (and `cow_refresh_` on
  refresh) are accepted. `POST /api/auth/tokens` is 410.

Source: `components/server-auth/src/server/secure_transport.rs`.

- Verified-by: `test:components/server-auth/src/server/secure_transport.rs::websocket_proof_is_carried_in_protocol_not_url`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::mandatory_transport_binds_real_password_sessions_and_honors_logout`
- Verified-by: `test:components/server-auth/src/server/product_auth_api_tests.rs::auth_me_accepts_device_proofs_once_and_reuses_middleware_identity`
- Verified-by: manual:Replay a copied cookie without its profile key on both DNS paths and require denial.

### MODIFIED req-4p2k7a @ sha256:e3c407e089fe: One Service endpoint per Home, separate execution lifetimes

Only `hawk` and `falcon` are Homes. Each runs independent `HomeAdmission v1`,
a Controller, static SPA, local writer, CAS and verified map. `ovh` is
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
- Verified-by: manual:Stop Hawk. Verify Falcon-native sessions continue, Hawk-bound Claude reports `HomeUnavailable` and OVH rejects out-of-session forwarding and forbidden RPCs.

## Verification

Phase 0.5 requires strict Vasco validation, a Cardea composite JWS,
Receipt v4/v5 and consume interoperability probe, a read-only Cloudflare
inventory audit and a Hawk China uplink stability probe for `cloudflared`.
These are separate from subsequent rollout drills.

- Phase 1b tests an iPhone on 5G without Stormbird via Edge, then with
  Stormbird and Cloudflare blocked via `sparrow` 999. Kill Tailnet and
  flush DNS. Hawk–Falcon stays on LAN and Hawk–OVH recovers via inner
  mTLS on Leg 3 in under 30 s.
- Phase 1c repeats with a wedged TUN and flushed DNS. Reuse Stormbird
  trial acceptance and watchdogs, remove Falcon-only `overlay_ssh` probe
  dependence and verify Hawk trials and sessions with Falcon asleep 14 days.
