# Authentication Plugins

Status: normative public API for product-login extensions.

Matrix Authentication Providers are signed, data-only `.cowboy-plugin`
packages. A package declares an identity protocol and presentation; it does not
execute in the Controller, read the database, receive a client secret, choose a
local account, or issue a Matrix session. Matrix's built-in drivers retain all
of those effects.

This is intentionally the same Plugin publication boundary used by Agent
Providers and code intelligence. `authentication_provider` is a payload kind,
not a parallel plugin system.

## Trust and configuration split

The public package contains:

- an exact plugin ID, version, publisher, component release, and contract
  fingerprint;
- display and button labels;
- HTTPS protocol endpoints, scopes, allowed client-authentication methods,
  accepted ID-token algorithms, and non-reserved authorization parameters; and
- no credentials, account mapping, email address, private key, or deployment
  secret.

The protected Controller configuration contains:

- an exact `(plugin_id, plugin_version, artifact_digest)` selection from the
  signed Plugin Catalog;
- the registered client ID and exact redirect URI;
- one exact upstream `sub` mapped to one existing Matrix account; and
- only the credential fields required by the selected method, referenced by
  absolute mode-`0600` files.

The Controller rejects symlinks, group/world-readable files, unknown fields,
unpinned or unsigned packages, algorithm downgrade, duplicate methods, reserved
authorization-parameter overrides, more than 16 configured providers, a
redirect URI outside the selected provider callback, and configurations with
no login method.

Example server configuration:

```json
{
  "schema": "dravengarden.cowboy.authentication/v2",
  "password": { "enabled": true },
  "login_method_order": ["google", "password"],
  "passkeys": {
    "enabled": true,
    "prompt_after_login": true,
    "session_refresh_enabled": true
  },
  "session": {
    "activity_sliding_enabled": true,
    "idle_timeout_ms": 86400000,
    "passkey_max_age_ms": 259200000,
    "passkey_warning_ms": 1800000,
    "primary_max_age_ms": 2592000000,
    "primary_warning_ms": 86400000
  },
  "capacity": {
    "enforcement": "enforce",
    "authorized_clients_per_user": 12,
    "signed_in_sessions_per_user": 10,
    "active_clients_per_user": 4,
    "active_clients_service": 32,
    "websocket_channels_per_client": 8,
    "active_lease_ms": 120000,
    "heartbeat_ms": 30000,
    "reservation_ms": 30000,
    "session_overflow": "revoke_oldest_inactive",
    "active_overflow": "wait_or_reclaim_own",
    "single_session_mode": "off"
  },
  "logout": {
    "provider_logout": "offer",
    "backchannel_logout": true
  },
  "automation": {
    "enabled": false,
    "active_clients": 32,
    "credential_max_age_ms": 600000
  },
  "providers": [
    {
      "plugin_id": "google",
      "plugin_version": "1.0.0",
      "artifact_digest": "sha256:<exact signed release digest>",
      "oidc": {
        "client_id": "<registered client id>",
        "redirect_uri": "https://matrix.example/api/auth/providers/google/callback",
        "subject": "<exact Google sub, never an email address>",
        "account": "owner",
        "admin_account": "owner",
        "client_authentication": {
          "method": "client_secret_post",
          "client_secret_file": "/run/credentials/cowboy/google-client-secret"
        }
      }
    }
  ]
}
```

Set `MATRIX_AUTH_CONFIG` to this protected file. The legacy
`MATRIX_CARDEA_OIDC_CONFIG` remains accepted and is projected as provider ID
`cardea`; it can coexist during migration but does not override a signed
`cardea` selection.

Schema v1 remains readable with capacity forced to observation mode. Schema v2
owns enforced authorized-client, signed-session, active-client, WebSocket,
logout, and automation policies. See
[Authentication capacity, SSO logout, and automation](18-auth-capacity-sso.md)
for the admission and upgrade contract.

Password login is enabled when `password` is omitted. It may be disabled only
when at least one signed provider is configured. Initial instance setup still
creates the local account and grant to which upstream subjects are mapped.
When present, `login_method_order` must list `password` (when enabled) and every
configured provider ID exactly once. Without it, Cardea is first when available,
then Password, followed by the remaining providers in stable ID order. Servers
without Cardea retain Password first. A malformed, duplicate, missing, or unknown
entry fails Controller startup instead of silently hiding a login method.

## OpenID Connect driver

The `open_id_connect` driver always uses Authorization Code plus S256 PKCE,
random single-use state, and a nonce. The package cannot override those
parameters. The callback consumes its transaction before exchanging a code and
binds the transaction to the exact provider ID.

An Authentication Provider may declare an HTTPS
`pushed_authorization_request_endpoint`. Matrix sends the complete request
directly to that endpoint, authenticates it with the configured client method,
accepts only a bounded JSON `request_uri` plus expiry, and navigates the browser
with only `client_id` and `request_uri`. This is the generic path for approval
gateways such as Cardea: the browser needs no pre-existing provider cookie to
create a request, while an unauthenticated caller cannot manufacture requests
for a registered client.

The driver currently supports these closed methods:

| Method | Intended use | Secret behavior |
|---|---|---|
| `private_key_jwt_ed25519` | Cardea or a compatible private-key client | Signs a five-minute client assertion from a protected OKP JWK |
| `client_secret_post` | Google and compatible confidential clients | Reads the client secret from a protected file |
| `apple_client_secret_es256` | Sign in with Apple | Generates a five-minute Apple client-secret JWT from a protected P-256 key; no long-lived generated JWT is stored |

ID tokens accept only a package-declared `EdDSA` or `RS256` algorithm. Matrix
validates the exact issuer, audience membership, nonce, expiry, bounded issued
time, signature, and configured subject. JWKS responses are HTTPS-only and
size-bounded. A provider email claim is descriptive and never becomes the
identity key.

After verification, the built-in driver normalizes only security evidence that
Matrix can independently validate: Provider ID, exact issuer and subject,
ID-token issuance time, optional `auth_time`, optional `acr`, and a bounded set
of unique `amr` values. Missing `auth_time` remains unknown; token issuance time
must never be substituted as proof of a recent upstream authentication. These
claims are audit and policy inputs only. The package still cannot select a
Matrix account, assert a role, or issue or extend a Matrix session.

Apple `form_post` callbacks are accepted in addition to query callbacks.
Provider discovery is deliberately not trusted at runtime in v1: endpoints are
reviewable signed package data, while rotating public signing keys still come
from the signed `jwks_uri` location.

## Human approval over OIDC

Cardea keeps the public Matrix driver standard: its package uses OpenID Connect
PAR and adds the reviewed `approval_mode=manual` authorization parameter. The
registered Matrix backend signs the pushed request, the browser confirms that
exact request without entering Cardea credentials, Cardea publishes it to the
assigned identity's approval inbox, and only a separate Cardea approval may
release the one-time OIDC code. A Cardea login session alone is not approval.
Other approval systems should expose the same security properties behind OIDC
rather than asking Matrix to execute provider code or accept a
provider-specific session token.

## Custom logic and provider state

Authentication Provider packages remain data-only in v1. A custom email,
Google, Apple, enterprise, or private identity system should expose an OIDC
facade and keep its provider-owned database behind that service. This gives the
provider full freedom over enrollment, mail delivery, approval, account
recovery, and upstream credentials without placing that code or its database
authority inside Matrix's session-signing process.

Matrix deliberately does not expose generic `save JSON`, `get JSON`, SQL, or
database-handle APIs to these packages. Such an API would turn a presentation
and protocol manifest into Controller code execution, make package compromise a
Matrix database compromise, and create an ambiguous second source of truth for
accounts and sessions.

If a future protocol has a demonstrated need that cannot be represented by a
built-in driver or a provider-side OIDC facade, its executable adapter must be
isolated out of process or in a restricted WebAssembly runtime. The only
eligible persistent interface is a host-owned, versioned state service with all
of these properties:

- the namespace is fixed by plugin ID, exact artifact digest, deployment, and
  optional upstream subject; the adapter cannot choose or enumerate another
  namespace;
- the closed operations are `get`, compare-and-swap `put`, and
  compare-and-swap `delete`; no SQL, joins, prefix scans, or database handles;
- keys and canonical JSON values are size-bounded, writes have a per-plugin
  quota, and authentication-transaction records require a short expiry;
- values are encrypted and integrity-bound to the namespace by the host, while
  every mutation is audited without logging secrets;
- Matrix account, grant, role, credential, token, Passkey, and session records
  are never addressable; and
- stored JSON is always untrusted state. It can never itself mean
  `authenticated`, select a local user, or authorize session issuance.

This state service is a reserved extension boundary, not a v1 package
capability. It will be added only with a concrete non-OIDC protocol, a separate
versioned contract, quotas, lifecycle semantics, and adversarial tests. Until
then, a provider service owns provider state and Matrix owns Matrix state.

## Login UI

Local Password, setup and Passkey presentation is now a
[core client boundary](../core-security-client-boundary.md), not a Plugin slot.
The explicit Service policy controls visibility and core owns local field copy.
External OIDC still contributes its signed presentation through the Plugin host.
The Controller's historical local host/storage prerequisites remain unchanged
pending the separate ownership migration.

`GET /api/auth/status` returns `password_enabled`, `login_method_order`, the
Passkey and session server policies, and every enabled provider's stable ID,
display label, button label, and start URL. When more than one method exists,
Web renders a generic tab per method in the server-provided order and selects
the first one.
The built-in fallback gives Cardea priority when it is available. Web rejects an
incomplete or duplicate response order and reconstructs the same safe default so
a malformed response cannot hide an enabled login method. Native clients can
consume the same explicit order without inferring it from the Provider array.
That ordering applies only to a fresh login. Matrix persists the exact method
used by each browser session and primary reauthentication exposes and accepts
only that method. Password and provider proofs remain independent even when
their configured identities resolve to the same Matrix account; changing proof
sources requires an explicit sign-out and fresh login. A legacy session with no
recorded source shows all enabled methods once, tells the user to choose its
original method, and binds the successful choice server-side.
Matrix owns the full-page gate, tabs, warning bar, responsive dialog or bottom
sheet, locked backdrop, cancellation, and recovery path. A package contributes
signed protocol and presentation data only; it cannot render arbitrary UI or
cover Matrix's security state.

Native clients derive all follow-up routes from the provider's fixed returned
start URL; packages cannot supply a callback or return destination. Matrix
Manager uses its existing PKCE query and the provider-scoped
`/native/exchange`. The iOS browser shell uses `client=browser-shell` with two
independent S256 challenges, opens the start URL outside the app's sole
`WKWebView`, and retains the provider-scoped `/native/poll` only as the
one-time cookie exchange. Waiting uses a provider-scoped `/native/events`
WebSocket whose URL contains no proof; the window sends both raw PKCE proofs
only as its first WebSocket message. A `ready` event is only an invalidation
signal, after which the window performs exactly one `/native/poll` exchange to
consume the handoff and receive its Matrix cookies.
Closing the native authorization browser dispatches a shell event; the
original window uses both proofs to cancel the server handoff and clear the
waiting UI immediately. Only the original window retains those secrets and
receives Matrix cookies; the authorization browser receives neither. Legacy
Cardea keeps the equivalent fixed `/api/auth/oidc/*` aliases.

## Passkey and session lifetime

Passkeys are a server feature flag and remain optional for each user. The
default server policy enables registration, recommends setup once after login,
and permits the user to turn periodic verification on later. The per-user
toggle remains off by default. Adding or deleting a credential requires a
session-local login or Passkey step-up from the last five minutes; a long-lived
cookie alone cannot replace credential state. Enabling the policy performs an
immediate, separate WebAuthn assertion before it becomes effective.

If that five-minute window has elapsed, Web presents the server-configured
Passkey, password, and Authentication Provider methods. Verification completed
inside a native shell or the current browser window repeats the pending
operation once; a full-page provider redirect asks the user to repeat it after
returning. Cancellation and failed verification leave credential state
unchanged. Matrix never converts the HTTP 428 gate into a client-side bypass,
and a provider response for a different account clears cached product data
instead of continuing the original operation under another identity.

The Controller applies three independent deadlines. Trusted visible-document
input may slide the idle window, which defaults to 24 hours. An enabled
periodic Passkey policy requires a fresh assertion by the user's selected
interval, bounded by the service maximum (three days by default). Password or
provider login has a non-sliding hard maximum of 30 days by default. Service
configuration also owns the warning windows: 30 minutes for Passkey and one day
for primary login. Values are validated at startup and published read-only to
clients.

Repeated Passkey verification is safe only because every refresh is a new,
origin-bound, user-verifying WebAuthn assertion and the old cookie is revoked
during rotation. The new cookie retains the original primary-authentication
timestamp, so Passkey never extends the service's full-login hard cap and never
extends another device. Matrix does not treat a stored credential, background
timer, agent output, WebSocket heartbeat, or upstream provider session as proof
of user presence. Disabling periodic verification or revoking the final
Passkey removes that deadline but does not rewrite the primary cap.

Controller enforces the earliest deadline for REST and WebSocket access and
pushes per-cookie deadline snapshots over the authenticated product socket.
The client records real input at most once per minute, updates a single local
timer, and performs no session-policy polling. The responsive warning and lock
surfaces are Matrix-owned: mobile respects safe areas and avoids automatic
keyboard focus, while Desktop uses a compact dialog and direct password focus.
At expiry the product view is blurred and locked, but agents continue and local
drafts plus queued prompts remain intact until verification succeeds or the
user signs out.

### Passkey ceremony transports

Passkeys are not Authentication Provider plugins. The Controller remains the
Relying Party and owns challenge issuance, credential storage, verification,
cookie rotation, and audit. Clients select one presentation transport from a
shared ordered registry; every direct transport must return the same standard
WebAuthn credential JSON before the existing completion endpoint accepts it:

- browser/PWA uses `navigator.credentials` at the Matrix origin, with
  `hints: ["client-device", "hybrid"]` (this-device first) so Chromium does not
  open the hybrid QR sheet when a local fingerprint passkey exists. Installed
  PWAs also request `authenticatorAttachment: "platform"` on registration.
  Chromium desktop PWAs still cannot see iCloud Keychain passkeys
  ([crbug 364926914](https://issues.chromium.org/issues/364926914)); a Passkey
  created in the PWA is stored in Chrome's own manager and can use Touch ID.
- an Apple shell may use AuthenticationServices only when its build explicitly
  declares the exact Relying Party, carries the matching Associated Domains
  entitlement, and the origin publishes the matching `webcredentials`
  association; and
- a native shell without that signed capability uses the PKCE-bound external
  browser ceremony below.

Transport fallback is closed. A user cancellation, invalid credential, or
server rejection never tries a different transport. Only a missing native
capability or a browser `SecurityError` caused by an unavailable origin-bound
WebAuthn context may fall back to the external ceremony. A local biometric or
Secure Enclave key that is not a WebAuthn credential is never accepted as a
Passkey or as evidence for session extension.

The Web core port accepts exactly the installed native ceremony ABI v1 and
decodes its registration/assertion results separately. A rejected promise after
native dispatch is an unknown outcome, not a missing capability; it never
automatically starts another ceremony. The unchanged native v1 driver's explicit
`not_configured`/`unsupported_os` refusal retains its existing fallback.

An iOS shell without an active Associated Domains entitlement runs the WebAuthn
prompt in an `ASWebAuthenticationSession`, not its
embedded `WKWebView`. This preserves the normal origin-bound Safari ceremony.
Assertion begins automatically from the user's Matrix tap; registration still
requires the explicit trusted-page gesture. The handoff does not transfer the
product cookie:

1. the authenticated Matrix window creates an S256 PKCE challenge and starts a
   120-second transaction bound to the exact user and cookie-session hash;
2. only a random transaction token is placed in the fragment of the fixed
   `/passkey.html` URL, so it is absent from HTTP requests and referrers;
3. system Safari performs WebAuthn and can only stage the verified result; and
4. the original window must present the verifier from the same exact session
   before Matrix persists a registration or rotates that window's cookie.

The browser page omits credentials on its API calls, removes the fragment from
history before invoking WebAuthn, uses a restrictive CSP and no-referrer policy,
and cannot choose an account, return URL, or session. Transactions are bounded,
single-use, and fail closed on expiry, cancellation, origin mismatch, session
mismatch, or PKCE mismatch. A browser close, app resume, or focus return wakes a
single bounded finalize path, and the initiating modal retains an AbortSignal so
user cancellation cannot strand its busy state. Ordinary Safari, installed
PWAs, and desktop browsers continue to use direct WebAuthn.

## Public examples

- [`../../examples/authentication/google`](../../examples/authentication/google)
  follows Google's published OIDC endpoints, RS256 JWKS verification, and
  `sub` identity.
- [`../../examples/authentication/apple`](../../examples/authentication/apple)
  uses Apple's Services ID flow, `form_post`, RS256 ID tokens, and a freshly
  generated ES256 client-secret JWT.
- [`../../examples/authentication/better-auth`](../../examples/authentication/better-auth)
  is a hardened OpenID Connect profile for a self-hosted Better Auth (`v1.7+`)
  deployment using `private_key_jwt_ed25519`, `EdDSA` JWKS verification,
  `max_age=0`, RFC 9207 `iss` verification, and Back-Channel Logout. Replace
  its example origin with your deployment's HTTPS origin before packaging and
  signing.

Reference protocol sources:

- [OpenID Connect Core](https://openid.net/specs/openid-connect-core-1_0-18.html)
- [Google OpenID Connect](https://developers.google.com/identity/openid-connect/openid-connect)
- [Sign in with Apple REST API](https://developer.apple.com/documentation/signinwithapplerestapi)
- [Better Auth OAuth Provider](https://better-auth.com/docs/plugins/oauth-provider)
- [RFC 9207: OAuth 2.0 Authorization Server Issuer Identification](https://www.rfc-editor.org/rfc/rfc9207.html)
- [Web Authentication Level 3](https://www.w3.org/TR/webauthn-3/)
